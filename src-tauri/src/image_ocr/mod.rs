use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{sync_channel, SyncSender},
    Mutex, MutexGuard, OnceLock,
};
#[cfg(any(target_os = "macos", test))]
use std::time::Duration;
use std::time::Instant;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::{clipboard, config, search::engine};

#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod models;
#[cfg(any(windows, target_os = "macos"))]
mod pool;
#[cfg(any(windows, target_os = "macos"))]
mod ppocr;
#[cfg(test)]
mod tests;
pub(crate) mod worker;

pub(crate) fn effective_engine() -> config::ImageOcrEngine {
    #[cfg(any(windows, target_os = "macos"))]
    if config::get().image_ocr_engine == config::ImageOcrEngine::LocalPpocrV5 && models::supported()
    {
        return config::ImageOcrEngine::LocalPpocrV5;
    }
    config::ImageOcrEngine::System
}

fn version() -> i64 {
    if effective_engine() == config::ImageOcrEngine::LocalPpocrV5 {
        return 100;
    }
    ENGINE_VERSION
}

pub(crate) fn settings_changed() {
    #[cfg(any(windows, target_os = "macos"))]
    if version() != 100 || !config::get().image_ocr_enabled {
        pool::stop();
    }
    wake();
}

static WAKE: OnceLock<SyncSender<()>> = OnceLock::new();
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static STOPPED: AtomicBool = AtomicBool::new(false);
static STORAGE: Mutex<()> = Mutex::new(());
static WORKER_EXECUTION: Mutex<()> = Mutex::new(());

#[cfg(target_os = "macos")]
const MACOS_WARMUP_DELAY: Duration = Duration::from_secs(5);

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
    pub engine: config::ImageOcrEngine,
    pub record_engine: config::ImageOcrEngine,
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
    let engine = effective_engine();
    connection
        .query_row(
            "SELECT o.status, o.text, o.error, COALESCE(o.engine_version,0) FROM clipboard c LEFT JOIN image_ocr o
         ON o.hash = c.hash AND o.clipboard_id = c.id WHERE c.hash = ?1 AND c.item_type = 'Image'",
            [hash],
            |row| {
                let stored_version = row.get::<_, i64>(3)?;
                let stale = stored_version != version();
                if cfg!(target_os = "macos") && stored_version == 0 {
                    return Ok(OcrRecord {
                        stale_engine: false,
                        status: "unrecognized".into(),
                        text: String::new(),
                        error: None,
                        engine,
                        record_engine: engine,
                    });
                }
                let error: Option<String> = row.get(2)?;
                let raw_status: Option<String> = row.get(0)?;
                let status = raw_status
                    .clone()
                    .unwrap_or_else(|| "unrecognized".into());
                let record_engine = match raw_status.as_deref() {
                    Some(_) if stored_version >= 100 => config::ImageOcrEngine::LocalPpocrV5,
                    Some(_) => config::ImageOcrEngine::System,
                    None => engine,
                };
                // 旧引擎缓存正在用当前引擎重新识别时，完成前不把过期旧文本直接暴露为识别结果，
                // 同时数据库中的旧文本仍保留至新识别成功（失败时可保留历史搜索与回退）。
                let text = if stale && matches!(status.as_str(), "pending" | "running") {
                    String::new()
                } else {
                    row.get::<_, Option<String>>(1)?.unwrap_or_default()
                };
                Ok(OcrRecord {
                    stale_engine: stale && raw_status.is_some(),
                    status,
                    text,
                    error: error.and_then(|value| serde_json::from_str(&value).ok()),
                    engine,
                    record_engine,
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
    // 手动触发历史图片识别或重复捕获时，若缓存来自旧引擎（stale_engine），均按需以当前启用引擎重新入队。
    if current.status == "unrecognized"
        || ((force || current.stale_engine)
            && !matches!(current.status.as_str(), "pending" | "running"))
    {
        transaction.execute(
            "INSERT INTO image_ocr(hash,clipboard_id,status,manual,requested_at,request_id,engine_version)
             VALUES(?1,?2,'pending',?3,?4,?5,?6) ON CONFLICT(hash) DO UPDATE SET
             clipboard_id=excluded.clipboard_id,status='pending',error=NULL,
             text=CASE WHEN ?7 AND image_ocr.engine_version=0 THEN '' ELSE image_ocr.text END,
             engine_version=CASE WHEN (?7 AND image_ocr.engine_version=0) OR image_ocr.text='' THEN excluded.engine_version ELSE image_ocr.engine_version END,manual=excluded.manual,requested_at=excluded.requested_at,request_id=excluded.request_id",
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
    let conn = match clipboard::db::try_db() {
        Ok(conn) => conn,
        Err(error) => {
            log::warn!("Failed to open history database for OCR cached text: {error}");
            return String::new();
        }
    };
    let result = conn.query_row(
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
    let conn = match clipboard::db::try_db() {
        Ok(conn) => conn,
        Err(error) => {
            log::warn!("Failed to open history database for OCR completed hashes: {error}");
            return completed;
        }
    };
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

#[cfg(target_os = "macos")]
static CANCEL_WARMUP: AtomicBool = AtomicBool::new(false);

pub(crate) fn wake() {
    #[cfg(target_os = "macos")]
    CANCEL_WARMUP.store(true, Ordering::Release);
    if let Some(sender) = WAKE.get() {
        let _ = sender.try_send(());
    }
}

pub(crate) fn resume_requested_jobs() {
    // A previous process or storage switch may have interrupted these jobs.
    // Untouched historical images have no cache row and are never enqueued.
    match clipboard::db::try_db() {
        Ok(conn) => {
            if let Err(error) = conn.execute(
                "UPDATE image_ocr SET status='pending' WHERE status='running'",
                [],
            ) {
                log::warn!("Failed to resume image OCR: {error}");
            }
        }
        Err(error) => {
            log::warn!("Failed to open history database to resume image OCR: {error}");
        }
    }
    wake();
}

pub(crate) fn captured(hash: &str) {
    if !config::get().image_ocr_enabled {
        return;
    }
    let result = {
        let _storage = storage_guard();
        clipboard::db::try_db()
            .map_err(|error| error.to_string())
            .and_then(|mut conn| enqueue(&mut conn, hash, false, false))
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
        let conn = clipboard::db::try_db().map_err(|error| error.to_string())?;
        record(&conn, &hash)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn recognize_image_text(hash: String, force: bool) -> Result<OcrRecord, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let result = {
            let _storage = storage_guard();
            let mut conn = clipboard::db::try_db().map_err(|error| error.to_string())?;
            enqueue(&mut conn, &hash, true, force)
        };
        wake();
        result
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 持久化关闭识图页高精度模型升级提示，并广播配置变更保持设置页与原生视图同步。
#[tauri::command]
pub(crate) fn dismiss_ocr_upgrade_hint(app: AppHandle) -> Result<(), String> {
    let _storage = storage_guard();
    let config = config::try_update(|c| c.ocr_upgrade_hint_dismissed = true)?;
    let _ = app.emit("ocr-upgrade-hint-dismissed", true);
    let _ = app.emit("clipboard-behavior-config-changed", config);
    Ok(())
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
                 text=CASE WHEN ?4 AND engine_version=0 THEN '' ELSE text END,engine_version=CASE WHEN (?4 AND engine_version=0) OR text='' THEN ?3 ELSE engine_version END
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
    let mut connection = clipboard::db::try_db().map_err(|error| error.to_string())?;
    if connection.path() != Some(job.database.as_str()) {
        return Ok(false);
    }
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    if job.version != version() {
        transaction.execute(
            "UPDATE image_ocr SET status='pending' WHERE hash=?1 AND clipboard_id=?2 AND request_id=?3 AND status='running'",
            params![job.hash, job.id, job.request_id],
        ).map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        return Ok(false);
    }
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
    let serialized_error = error.and_then(|err| serde_json::to_string(&err).ok());
    let changed = transaction.execute(
        "UPDATE image_ocr SET status=?1,text=COALESCE(?2,text),error=?3,engine_version=CASE WHEN ?2 IS NULL THEN engine_version ELSE ?8 END
         WHERE hash=?4 AND clipboard_id=?5 AND request_id=?6 AND status='running'
         AND EXISTS(SELECT 1 FROM clipboard WHERE hash=?4 AND id=?5 AND content=?7 AND item_type='Image')",
        params![status,text,serialized_error,job.hash,job.id,job.request_id,job.path,job.version],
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

fn format_ocr_completion_log(elapsed_ms: u128, result: &Result<String, OcrError>) -> String {
    match result {
        Ok(_) => format!("Image OCR completed elapsed_ms={elapsed_ms} success=true"),
        Err(error) => {
            format!("Image OCR completed elapsed_ms={elapsed_ms} success=false error={error:?}")
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn should_run_macos_warmup(
    is_macos: bool,
    ocr_enabled: bool,
    engine: config::ImageOcrEngine,
    is_worker_mode: bool,
    is_headless_or_test: bool,
) -> bool {
    is_macos
        && ocr_enabled
        && engine == config::ImageOcrEngine::System
        && !is_worker_mode
        && !is_headless_or_test
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MacosWarmupState {
    deadline: Option<Instant>,
}

#[cfg(any(target_os = "macos", test))]
impl MacosWarmupState {
    fn new(eligible: bool, now: Instant, delay: Duration) -> Self {
        Self {
            deadline: eligible.then(|| now + delay),
        }
    }

    fn mark_warmed_up(&mut self) {
        self.deadline = None;
    }

    fn next_wait(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    fn take_if_due(&mut self, now: Instant) -> bool {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            self.deadline = None;
            true
        } else {
            false
        }
    }
}

fn run_serialized_worker<T>(action: impl FnOnce() -> T) -> T {
    let _guard = WORKER_EXECUTION
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    action()
}

#[cfg(target_os = "macos")]
fn macos_warmup_eligible_now() -> bool {
    let current = config::get();
    should_run_macos_warmup(
        true,
        current.image_ocr_enabled,
        current.image_ocr_engine,
        worker::is_worker_process(),
        crate::local_acceptance_no_capture() || crate::memory_profile_active(),
    )
}

#[cfg(target_os = "macos")]
fn create_macos_warmup_image() -> Result<tempfile::NamedTempFile, OcrError> {
    let file = tempfile::Builder::new()
        .prefix("vpaste-ocr-warmup-")
        .suffix(".png")
        .tempfile()
        .map_err(|_| OcrError::Failed)?;
    // Tiny synthetic image so Vision warms up ANE/E5RT model caches without
    // touching the user's clipboard, history database, or UI.
    let mut image = image::RgbaImage::from_pixel(64, 32, image::Rgba([255, 255, 255, 255]));
    for x in 16..48 {
        image.put_pixel(x, 16, image::Rgba([0, 0, 0, 255]));
    }
    image.save(file.path()).map_err(|_| OcrError::Failed)?;
    Ok(file)
}

#[cfg(target_os = "macos")]
fn run_macos_warmup(stopped: &AtomicBool) {
    let started = Instant::now();
    let result = create_macos_warmup_image().and_then(|file| {
        let path = file.path().to_str().ok_or(OcrError::Failed)?;
        run_serialized_worker(|| worker::run(path, stopped)).map(|_| ())
    });
    match result {
        Ok(()) => log::info!(
            "macOS Vision OCR warm-up completed elapsed_ms={} success=true",
            started.elapsed().as_millis()
        ),
        Err(error) => log::warn!(
            "macOS Vision OCR warm-up completed elapsed_ms={} success=false error={error:?}",
            started.elapsed().as_millis()
        ),
    }
}

pub(crate) fn start(app: AppHandle) {
    let (sender, receiver) = sync_channel(1);
    if WAKE.set(sender).is_err() {
        return;
    }
    let thread = std::thread::spawn(move || {
        resume_requested_jobs();
        #[cfg(target_os = "macos")]
        let mut warmup = MacosWarmupState::new(
            macos_warmup_eligible_now(),
            Instant::now(),
            MACOS_WARMUP_DELAY,
        );
        while !STOPPED.load(Ordering::Acquire) {
            // Arm before checking the queue so a concurrent enqueue cannot be lost.
            #[cfg(target_os = "macos")]
            CANCEL_WARMUP.store(false, Ordering::Release);
            let next = {
                let _storage = storage_guard();
                clipboard::db::try_db()
                    .map_err(|error| error.to_string())
                    .and_then(|mut conn| take_job(&mut conn, config::get().image_ocr_enabled))
            };
            match next {
                Ok(Some(job)) => {
                    let started = Instant::now();
                    #[cfg(any(windows, target_os = "macos"))]
                    let result = if job.version == 100 {
                        pool::run(&app, &job.path)
                    } else {
                        run_serialized_worker(|| worker::run(&job.path, &STOPPED))
                    };
                    #[cfg(not(any(windows, target_os = "macos")))]
                    let result = run_serialized_worker(|| worker::run(&job.path, &STOPPED));
                    #[cfg(target_os = "macos")]
                    if job.version == ENGINE_VERSION && result.is_ok() {
                        warmup.mark_warmed_up();
                    }
                    log::info!(
                        "{}",
                        format_ocr_completion_log(started.elapsed().as_millis(), &result)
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
                    #[cfg(target_os = "macos")]
                    if let Some(wait) = warmup.next_wait(Instant::now()) {
                        if wait.is_zero() {
                            if warmup.take_if_due(Instant::now())
                                && macos_warmup_eligible_now()
                                && !STOPPED.load(Ordering::Acquire)
                                && !CANCEL_WARMUP.load(Ordering::Acquire)
                            {
                                run_macos_warmup(&CANCEL_WARMUP);
                            }
                            continue;
                        }
                        match receiver.recv_timeout(wait) {
                            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    #[cfg(any(windows, target_os = "macos"))]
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
    #[cfg(any(windows, target_os = "macos"))]
    pool::stop();
    wake();
    if let Some(thread) = THREAD.lock().unwrap().take() {
        let _ = thread.join();
    }
}
