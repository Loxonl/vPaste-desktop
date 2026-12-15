use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{sync_channel, SyncSender},
    Mutex, MutexGuard, OnceLock,
};
use std::time::Instant;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::{clipboard, config, search::engine};

#[cfg(windows)]
pub(crate) mod models;
#[cfg(windows)]
mod pool;
#[cfg(windows)]
mod ppocr;
#[cfg(test)]
mod tests;
pub(crate) mod worker;

fn version() -> i64 {
    #[cfg(windows)]
    if config::get().image_ocr_engine == config::ImageOcrEngine::LocalPpocrV5 {
        return 100;
    }
    ENGINE_VERSION
}

pub(crate) fn settings_changed() {
    #[cfg(windows)]
    if version() != 100 || !config::get().image_ocr_enabled {
        pool::stop();
    }
    wake();
}

static WAKE: OnceLock<SyncSender<()>> = OnceLock::new();
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static STOPPED: AtomicBool = AtomicBool::new(false);
static STORAGE: Mutex<()> = Mutex::new(());

// macOS previously used Vision's fast model, which does not support Chinese.
// Refresh those derived results only when requested; never backfill old images.
const ENGINE_VERSION: i64 = if cfg!(target_os = "macos") { 1 } else { 0 };

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OcrError {
    ModelUnavailable,
    LanguageUnavailable,
    Unsupported,
    ResourceLimit,
    Timeout,
    Failed,
}

#[derive(Debug, Serialize)]
pub(crate) struct OcrRecord {
    pub stale_engine: bool,
    pub status: String,
    pub text: String,
    pub error: Option<OcrError>,
}

struct Job {
    version: i64,
    database: String,
    hash: String,
    id: i64,
    path: String,
    request_id: i64,
}

pub(crate) fn storage_guard() -> MutexGuard<'static, ()> {
    STORAGE.lock().unwrap_or_else(|error| error.into_inner())
}

pub(crate) fn init_schema(connection: &Connection) -> rusqlite::Result<()> {
    // A derived cache, independent of the supported history payload format.
    // The trigger also covers old clients and every existing cleanup path;
    // SQLite foreign-key enforcement is not enabled on all pooled connections.
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS image_ocr (
            hash TEXT PRIMARY KEY NOT NULL,
            clipboard_id INTEGER NOT NULL,
            status TEXT NOT NULL,
            text TEXT NOT NULL DEFAULT '',
            error TEXT,
            manual INTEGER NOT NULL DEFAULT 0,
            requested_at INTEGER NOT NULL,
            request_id INTEGER NOT NULL,
            engine_version INTEGER NOT NULL DEFAULT 0
        ) STRICT;
        CREATE TRIGGER IF NOT EXISTS delete_image_ocr AFTER DELETE ON clipboard
        BEGIN DELETE FROM image_ocr WHERE hash = OLD.hash; END;
        CREATE INDEX IF NOT EXISTS image_ocr_pending ON image_ocr(status, manual, requested_at);",
    )?;
    let versioned: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('image_ocr') WHERE name='engine_version')",
        [],
        |row| row.get(0),
    )?;
    if !versioned {
        connection.execute_batch(
            "ALTER TABLE image_ocr ADD COLUMN engine_version INTEGER NOT NULL DEFAULT 0",
        )?;
    }
    Ok(())
}

fn record(connection: &Connection, hash: &str) -> Result<OcrRecord, String> {
    connection
        .query_row(
            "SELECT o.status, o.text, o.error, COALESCE(o.engine_version,0) FROM clipboard c LEFT JOIN image_ocr o
         ON o.hash = c.hash AND o.clipboard_id = c.id WHERE c.hash = ?1 AND c.item_type = 'Image'",
            [hash],
            |row| {
                let stale = row.get::<_, i64>(3)? != version();
                if cfg!(target_os = "macos") && stale {
                    return Ok(OcrRecord {
                        stale_engine: false,
                        status: "unrecognized".into(),
                        text: String::new(),
                        error: None,
                    });
                }
                let error: Option<String> = row.get(2)?;
                Ok(OcrRecord {
                    stale_engine: stale && row.get::<_, Option<String>>(0)?.is_some(),
                    status: row
                        .get::<_, Option<String>>(0)?
                        .unwrap_or_else(|| "unrecognized".into()),
                    text: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    error: error.and_then(|value| serde_json::from_str(&value).ok()),
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "image_missing".to_string())
}

fn enqueue(
    connection: &mut Connection,
    hash: &str,
    manual: bool,
    force: bool,
) -> Result<OcrRecord, String> {
    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| error.to_string())?;
    let id: i64 = transaction
        .query_row(
            "SELECT id FROM clipboard WHERE hash = ?1 AND item_type = 'Image'",
            [hash],
            |row| row.get(0),
        )
        .map_err(|_| "image_missing".to_string())?;
    let current = record(&transaction, hash)?;
    if current.status == "unrecognized"
        || ((force || (!manual && current.stale_engine))
            && !matches!(current.status.as_str(), "pending" | "running"))
    {
        transaction.execute(
            "INSERT INTO image_ocr(hash,clipboard_id,status,manual,requested_at,request_id,engine_version)
             VALUES(?1,?2,'pending',?3,?4,?5,?6) ON CONFLICT(hash) DO UPDATE SET
             clipboard_id=excluded.clipboard_id,status='pending',error=NULL,
             text=CASE WHEN ?7 AND image_ocr.engine_version<>excluded.engine_version THEN '' ELSE image_ocr.text END,
             engine_version=CASE WHEN ?7 OR image_ocr.text='' THEN excluded.engine_version ELSE image_ocr.engine_version END,manual=excluded.manual,requested_at=excluded.requested_at,request_id=excluded.request_id",
            params![hash,id,manual,chrono::Utc::now().timestamp_millis(),rand::random::<i64>(),version(),cfg!(target_os="macos")],
        ).map_err(|error| error.to_string())?;
    } else if manual && current.status == "pending" {
        transaction
            .execute("UPDATE image_ocr SET manual = 1 WHERE hash = ?1", [hash])
            .map_err(|error| error.to_string())?;
    }
    let result = record(&transaction, hash)?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(result)
}

pub(crate) fn cached_text(hash: &str) -> String {
    let result = clipboard::db::db().query_row(
        "SELECT o.text FROM image_ocr o JOIN clipboard c ON c.id=o.clipboard_id AND c.hash=o.hash WHERE o.hash=?1 AND c.item_type='Image'",
        [hash], |row| row.get(0),
    ).optional();
    match result {
        Ok(text) => text.unwrap_or_default(),
        Err(error) => {
            log::warn!("Failed to read image OCR search text: {error}");
            String::new()
        }
    }
}

pub(crate) fn completed_hashes<'a>(
    hashes: impl IntoIterator<Item = &'a str>,
) -> std::collections::HashSet<String> {
    let list: Vec<&str> = hashes.into_iter().collect();
    let mut completed = std::collections::HashSet::new();
    if list.is_empty() {
        return completed;
    }
    let conn = clipboard::db::db();
    for chunk in list.chunks(200) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT o.hash FROM image_ocr o \
             JOIN clipboard c ON c.id=o.clipboard_id AND c.hash=o.hash \
             WHERE o.status='complete' AND COALESCE(TRIM(o.text), '') != '' \
             AND c.item_type='Image' AND o.hash IN ({placeholders})"
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            if let Ok(rows) = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                    row.get::<_, String>(0)
                })
            {
                for hash in rows.flatten() {
                    completed.insert(hash);
                }
            }
        }
    }
    completed
}

pub(crate) fn wake() {
    if let Some(sender) = WAKE.get() {
        let _ = sender.try_send(());
    }
}

pub(crate) fn resume_requested_jobs() {
    // A previous process or storage switch may have interrupted these jobs.
    // Untouched historical images have no cache row and are never enqueued.
    if let Err(error) = clipboard::db::db().execute(
        "UPDATE image_ocr SET status='pending' WHERE status='running'",
        [],
    ) {
        log::warn!("Failed to resume image OCR: {error}");
    }
    wake();
}

pub(crate) fn captured(hash: &str) {
    if !config::get().image_ocr_enabled {
        return;
    }
    let result = {
        let _storage = storage_guard();
        enqueue(&mut clipboard::db::db(), hash, false, false)
    };
    if let Err(error) = result {
        log::warn!("Failed to queue image OCR: {error}");
    }
    wake();
}

#[tauri::command]
pub(crate) async fn get_image_ocr(hash: String) -> Result<OcrRecord, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _storage = storage_guard();
        record(&clipboard::db::db(), &hash)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn recognize_image_text(hash: String, force: bool) -> Result<OcrRecord, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let result = {
            let _storage = storage_guard();
            enqueue(&mut clipboard::db::db(), &hash, true, force)
        };
        wake();
        result
    })
    .await
    .map_err(|error| error.to_string())?
}

fn take_job(connection: &mut Connection, automatic: bool) -> Result<Option<Job>, String> {
    let database = connection.path().unwrap_or_default().to_string();
    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| error.to_string())?;
    let job = transaction
        .query_row(
            "SELECT c.id,c.hash,c.content,o.request_id FROM image_ocr o
         JOIN clipboard c ON c.hash=o.hash AND c.id=o.clipboard_id AND c.item_type='Image'
         WHERE o.status='pending' AND (?1 OR o.manual=1)
         ORDER BY o.manual DESC,o.requested_at,c.id LIMIT 1",
            [automatic],
            |row| {
                Ok(Job {
                    version: version(),
                    database,
                    id: row.get(0)?,
                    hash: row.get(1)?,
                    path: row.get(2)?,
                    request_id: row.get(3)?,
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if let Some(job) = &job {
        transaction
            .execute(
                "UPDATE image_ocr SET status='running',
                 text=CASE WHEN ?4 AND engine_version<>?3 THEN '' ELSE text END,engine_version=CASE WHEN ?4 OR text='' THEN ?3 ELSE engine_version END
                 WHERE hash=?1 AND request_id=?2",
                params![job.hash, job.request_id, job.version, cfg!(target_os = "macos")],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(job)
}

fn finish(job: &Job, result: Result<String, OcrError>) -> Result<bool, String> {
    let _storage = storage_guard();
    let mut connection = clipboard::db::db();
    if connection.path() != Some(job.database.as_str()) {
        return Ok(false);
    }
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let (status, text, error) = match result {
        Ok(text) if text.len() <= worker::MAX_TEXT_BYTES => {
            let text = text.trim().to_string();
            (
                if text.is_empty() { "empty" } else { "complete" },
                Some(text),
                None,
            )
        }
        Ok(_) => ("failed", None, Some(OcrError::ResourceLimit)),
        Err(error) => ("failed", None, Some(error)),
    };
    let changed = transaction.execute(
        "UPDATE image_ocr SET status=?1,text=COALESCE(?2,text),error=?3,engine_version=CASE WHEN ?2 IS NULL THEN engine_version ELSE ?8 END
         WHERE hash=?4 AND clipboard_id=?5 AND request_id=?6 AND status='running'
         AND EXISTS(SELECT 1 FROM clipboard WHERE hash=?4 AND id=?5 AND content=?7 AND item_type='Image')",
        params![status,text,error.map(|error| serde_json::to_string(&error).unwrap()),job.hash,job.id,job.request_id,job.path,job.version],
    ).map_err(|error| error.to_string())?;
    if changed == 0 {
        return Ok(false);
    }
    transaction
        .execute(
            "UPDATE clipboard SET search_index=0 WHERE hash=?1 AND id=?2",
            params![job.hash, job.id],
        )
        .map_err(|error| error.to_string())?;
    let stored = transaction
        .query_row(
            "SELECT * FROM clipboard WHERE hash=?1",
            [&job.hash],
            clipboard::read_stored_item,
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;
    drop(connection);
    engine::insert_with_pin(
        &clipboard::stored_item_search_content(&stored),
        &stored.hash,
        &(stored.id as u64),
        stored.time,
        stored.pinned,
        stored.pinned_at,
    );
    Ok(true)
}

pub(crate) fn start(app: AppHandle) {
    let (sender, receiver) = sync_channel(1);
    if WAKE.set(sender).is_err() {
        return;
    }
    let thread = std::thread::spawn(move || {
        resume_requested_jobs();
        while !STOPPED.load(Ordering::Acquire) {
            let next = {
                let _storage = storage_guard();
                take_job(&mut clipboard::db::db(), config::get().image_ocr_enabled)
            };
            match next {
                Ok(Some(job)) => {
                    let started = Instant::now();
                    #[cfg(windows)]
                    let result = if job.version == 100 {
                        pool::run(&app, &job.path)
                    } else {
                        worker::run(&job.path, &STOPPED)
                    };
                    #[cfg(not(windows))]
                    let result = worker::run(&job.path, &STOPPED);
                    log::info!(
                        "Image OCR completed elapsed_ms={} success={}",
                        started.elapsed().as_millis(),
                        result.is_ok()
                    );
                    if STOPPED.load(Ordering::Acquire) {
                        break;
                    }
                    match finish(&job, result) {
                        Ok(true) => {
                            let _ = app.emit("image-ocr-updated", &job.hash);
                        }
                        Ok(false) => {}
                        Err(error) => log::warn!("Failed to save image OCR: {error}"),
                    }
                }
                Ok(None) => {
                    #[cfg(windows)]
                    if let Some(timeout) = pool::idle_timeout() {
                        let _ = receiver.recv_timeout(timeout);
                        continue;
                    }
                    if receiver.recv().is_err() {
                        break;
                    }
                }
                Err(error) => {
                    log::warn!("Image OCR queue failed: {error}");
                    if receiver
                        .recv_timeout(std::time::Duration::from_secs(1))
                        .is_err()
                    {
                        continue;
                    }
                }
            }
        }
    });
    *THREAD.lock().unwrap() = Some(thread);
}

pub(crate) fn stop() {
    STOPPED.store(true, Ordering::Release);
    #[cfg(windows)]
    pool::stop();
    wake();
    if let Some(thread) = THREAD.lock().unwrap().take() {
        let _ = thread.join();
    }
}
