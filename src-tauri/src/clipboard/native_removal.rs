// History and queue undo are independent. Keep one exact database row and its
// owned relationships until the next successful removal or a storage reset.
use super::*;
use rusqlite::{params, params_from_iter, types::Value, Connection, TransactionBehavior};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

const ITEM_COLUMNS: &str = "id, hash, time, content, preview_content, item_type, search_index,
    source, app_source, app_icon_path, source_is_remote, source_bundle_id, title_color, icon, label,
    pinned, pinned_at";
const OCR_COLUMNS: &str = "hash, clipboard_id, status, text, error, manual, requested_at,
    request_id, engine_version";

struct Removed {
    token: u64,
    store: String,
    hash: String,
    id: i64,
    row: Vec<Value>,
    tags: Vec<(i64, i64)>,
    ocr: Option<Vec<Value>>,
    files: HashSet<PathBuf>,
}

static UNDO: Mutex<Option<Removed>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

pub(super) fn with_retained_files<T>(action: impl FnOnce(Option<&HashSet<PathBuf>>) -> T) -> T {
    let undo = UNDO.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    action(undo.as_ref().map(|entry| &entry.files))
}

pub(crate) fn pending() -> Option<(u64, String)> {
    let store = history_storage_dir();
    UNDO.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .filter(|entry| entry.store == store)
        .map(|entry| (entry.token, entry.hash.clone()))
}

fn read_row(
    conn: &Connection,
    table: &str,
    columns: &str,
    hash: &str,
) -> rusqlite::Result<Option<Vec<Value>>> {
    let mut stmt = conn.prepare(&format!("SELECT {columns} FROM {table} WHERE hash = ?1"))?;
    let count = stmt.column_count();
    stmt.query_row([hash], |row| {
        (0..count).map(|index| row.get(index)).collect()
    })
    .optional()
}

fn write_row(
    conn: &Connection,
    table: &str,
    columns: &str,
    values: &[Value],
) -> rusqlite::Result<()> {
    let parameters = vec!["?"; values.len()].join(",");
    conn.execute(
        &format!("INSERT INTO {table} ({columns}) VALUES ({parameters})"),
        params_from_iter(values),
    )?;
    Ok(())
}

pub(crate) fn remove(hash: &str, expected_id: Option<i64>) -> Result<u64, String> {
    let _cleanup = crate::auto_cleanup::pause();
    let _storage = crate::image_ocr::storage_guard();
    let store = history_storage_dir();
    let mut undo = UNDO.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut conn = db();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| err.to_string())?;
    let (row, id, tags, ocr, files) = (|| -> rusqlite::Result<_> {
        let (id, item_type, content, source): (
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = tx.query_row(
            "SELECT id, item_type, content, source FROM clipboard WHERE hash = ?1",
            [hash],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        // 排队时记录的 ID 可能已被同一 hash 的新记录替代。
        if expected_id.is_some_and(|expected| id != expected) {
            return Err(Error::QueryReturnedNoRows);
        }
        let mut row =
            read_row(&tx, "clipboard", ITEM_COLUMNS, hash)?.ok_or(Error::QueryReturnedNoRows)?;
        // 恢复记录后，即使重启也要重新开始尚未完成的索引工作。
        row[6] = Value::Integer(0);
        let files = internal_paths_for_cleanup(
            item_type.as_deref().unwrap_or(""),
            hash,
            content.as_deref().unwrap_or(""),
            source.as_deref().unwrap_or(""),
            None,
        )
        .into_iter()
        .collect();
        let tags = tx
            .prepare("SELECT tag_id, created_at FROM clipboard_tags WHERE clipboard_id = ?1")?
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // The history delete trigger removes this cache. Requeue interrupted jobs.
        let mut ocr = read_row(&tx, "image_ocr", OCR_COLUMNS, hash)?;
        if let Some(values) = &mut ocr {
            if values[2] == Value::Text("running".into()) {
                values[2] = Value::Text("pending".into());
            }
        }
        tx.execute("DELETE FROM clipboard_tags WHERE clipboard_id = ?1", [id])?;
        tx.execute("DELETE FROM clipboard WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok((row, id, tags, ocr, files))
    })()
    .map_err(|error| match error {
        Error::QueryReturnedNoRows => {
            crate::language::translate_current("Clipboard item does not exist")
        }
        _ => error.to_string(),
    })?;
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    let previous = undo.replace(Removed {
        token,
        store,
        hash: hash.into(),
        id,
        row,
        tags,
        ocr,
        files,
    });
    // Re-read the authoritative row if a new capture of the same hash wins the race.
    engine::refresh_stored(hash);
    drop(undo);
    drop(conn);
    release(previous);
    Ok(token)
}

pub(crate) fn restore(token: u64) -> Result<bool, String> {
    let _cleanup = crate::auto_cleanup::pause();
    let _storage = crate::image_ocr::storage_guard();
    let store = history_storage_dir();
    let mut undo = UNDO.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(entry) = undo
        .as_ref()
        .filter(|entry| entry.store == store && entry.token == token)
    else {
        return Ok(false);
    };
    let mut conn = db();
    let result = (|| -> rusqlite::Result<bool> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM clipboard WHERE hash = ?1 OR id = ?2)",
            params![entry.hash, entry.id],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        write_row(&tx, "clipboard", ITEM_COLUMNS, &entry.row)?;
        for (tag_id, time) in &entry.tags {
            // An explicitly removed category must not be recreated by history undo.
            tx.execute(
                "INSERT INTO clipboard_tags SELECT ?1, id, ?3 FROM tags WHERE id = ?2",
                params![entry.id, tag_id, time],
            )?;
        }
        if let Some(ocr) = &entry.ocr {
            write_row(&tx, "image_ocr", OCR_COLUMNS, ocr)?;
        }
        tx.commit()?;
        Ok(true)
    })()
    .map_err(|err| err.to_string())?;
    if !result {
        return Err(crate::language::translate_current(
            "Clipboard item already exists",
        ));
    }
    let hash = undo.take().unwrap().hash;
    drop(undo);
    drop(conn);
    engine::refresh_stored(&hash);
    crate::image_ocr::wake();
    Ok(true)
}

// Call while storage is stable so detached files are only reclaimed in their own store.
pub(crate) fn discard() -> bool {
    let removed = UNDO
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    let changed = removed.is_some();
    release(removed);
    changed
}

fn release(removed: Option<Removed>) {
    if let Some(entry) = removed.filter(|entry| entry.store == history_storage_dir()) {
        delete_unreferenced_internal_paths(entry.files);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_history_removal_restores_identity_files_and_metadata_once() {
        let _test = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().display().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().display().to_string(),
            ..Default::default()
        });
        db::init();
        let asset = data_dir().join("sample");
        fs::create_dir_all(asset.parent().unwrap()).unwrap();
        fs::write(&asset, b"synthetic attachment").unwrap();
        let conn = db();
        conn.execute("INSERT INTO clipboard(id, hash, time, content, preview_content, item_type, label, title_color)
            VALUES(47, 'sample', 62, ?1, 'preview', 'Image', 1, '')", [asset.to_str().unwrap()]).unwrap();
        conn.execute_batch(
            "INSERT INTO tags VALUES(2, 'example', 1, 1);
            INSERT INTO clipboard_tags VALUES(47, 2, 71);
            INSERT INTO image_ocr(hash, clipboard_id, status, text, requested_at, request_id)
              VALUES('sample', 47, 'done', 'visible text', 1, 1);",
        )
        .unwrap();
        assert!(remove("sample", Some(46)).is_err());
        assert_eq!(count_by_hash(&"sample".to_string()), 1);
        let id = remove("sample", Some(47)).unwrap();
        assert_eq!(count_by_hash(&"sample".to_string()), 0);
        assert!(asset.is_file());
        conn.execute(
            "INSERT INTO clipboard(hash,time,content,item_type) VALUES ('alias',1,?1,'Image')",
            [asset.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(delete_by_hash("alias").unwrap(), 1);
        assert!(asset.is_file());
        conn.execute(
            "INSERT INTO clipboard(hash,time,content,item_type) VALUES ('old',2,?1,'Image')",
            [asset.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(cleanup_older_than(1).unwrap().items, 1);
        assert!(asset.is_file());
        assert!(remove("missing", None).is_err());
        conn.execute_batch(
            "CREATE TRIGGER test_reject_restore BEFORE INSERT ON clipboard
            BEGIN SELECT RAISE(ABORT, 'synthetic database failure'); END;",
        )
        .unwrap();
        assert!(restore(id).is_err());
        assert_eq!(count_by_hash(&"sample".to_string()), 0);
        conn.execute_batch("DROP TRIGGER test_reject_restore;")
            .unwrap();
        assert_eq!(pending(), Some((id, "sample".into())));
        assert!(restore(id).unwrap());
        assert!(!restore(id).unwrap());
        let fields = conn.query_row(
            "SELECT c.id, c.time, c.label, ct.created_at, o.text FROM clipboard c
               JOIN clipboard_tags ct ON ct.clipboard_id=c.id JOIN image_ocr o ON o.clipboard_id=c.id",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get::<_, String>(4)?))).unwrap();
        assert_eq!(
            fields,
            (47_i64, 62_i64, 1_i64, 71_i64, "visible text".into())
        );
        assert_eq!(fs::read(&asset).unwrap(), b"synthetic attachment");

        let id = remove("sample", None).unwrap();
        conn.execute("INSERT INTO clipboard(hash, time, content, item_type) VALUES ('sample', 100, 'new', 'Text')", []).unwrap();
        assert!(remove("sample", Some(47)).is_err());
        assert_eq!(pending(), Some((id, "sample".into())));
        assert!(restore(id).is_err());
        assert_eq!(count_by_hash(&"sample".to_string()), 1);
        discard();
        assert!(!asset.exists());
        assert!(!restore(id).unwrap());
        crate::config::save(crate::config::Config::default());
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
    }

    #[test]
    fn successive_removals_preserve_shared_rich_assets_and_restore_only_the_last_record() {
        let _test = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().display().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().display().to_string(),
            ..Default::default()
        });
        db::init();
        let html = root.path().join("shared.html");
        fs::write(&html, "<p>shared</p>").unwrap();
        let html_path = html.to_str().unwrap();
        let directory = crate::rich_card_assets::directory(html_path);
        fs::create_dir_all(&directory).unwrap();
        let asset = directory.join("image.png");
        fs::write(&asset, b"synthetic rich attachment").unwrap();
        let rich = format!(
            "{RICH_META_PREFIX}{}",
            serde_json::json!({"version": 1, "html_path": html_path, "rtf_path": "", "png_path": ""})
        );
        let conn = db();
        for (id, hash, source) in [
            (11, "first", rich.as_str()),
            (12, "second", ""),
            (13, "third", rich.as_str()),
            (14, "fourth", ""),
            (15, "fifth", ""),
        ] {
            conn.execute(
                "INSERT INTO clipboard(id, hash, time, content, preview_content, item_type, source, search_index, title_color, label)
                VALUES (?1, ?2, ?1, 'rolling native removal', 'rolling native removal', 'Text', ?3, 1, '', 0)",
                params![id, hash, source],
            ).unwrap();
        }
        rebuild_search_index().unwrap();
        let first = remove("first", Some(11)).unwrap();
        remove("second", Some(12)).unwrap();
        assert!(html.is_file() && asset.is_file());
        remove("third", Some(13)).unwrap();
        assert!(asset.is_file());
        remove("fourth", Some(14)).unwrap();
        assert!(!html.exists() && !asset.exists());
        let last = remove("fifth", Some(15)).unwrap();
        assert!(engine::search_page("rolling native removal", 0, 10)
            .unwrap()
            .hashes
            .is_empty());
        assert!(!restore(first).unwrap());
        assert!(restore(last).unwrap());
        assert_eq!(
            engine::search_page("rolling native removal", 0, 10)
                .unwrap()
                .hashes,
            vec!["fifth"]
        );
        assert_eq!(
            conn.query_row("SELECT id FROM clipboard", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            15
        );
        engine::shutdown_runtime_for_tests();
        crate::config::save(crate::config::Config::default());
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
    }

    #[test]
    fn snapshot_columns_cover_all_clipboard_and_image_ocr_schema_columns() {
        let conn = Connection::open_in_memory().unwrap();
        db::init_schema(&conn).unwrap();
        for (table, snapshot) in [("clipboard", ITEM_COLUMNS), ("image_ocr", OCR_COLUMNS)] {
            let mut schema = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap()
                .query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            let mut captured: Vec<_> = snapshot.split(',').map(str::trim).collect();
            schema.sort_unstable();
            captured.sort_unstable();
            assert_eq!(captured, schema, "undo snapshot columns for {table}");
        }
    }

    #[test]
    fn native_history_removal_undo_restores_pinned_state_and_search_order() {
        let _test = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().display().to_string());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().display().to_string(),
            ..Default::default()
        });
        db::init();
        let conn = db();
        conn.execute_batch(
            "INSERT INTO clipboard(id, hash, time, content, preview_content, item_type, search_index, title_color, label, pinned, pinned_at)
             VALUES
                (21, 'pinned-undo', 100, 'pin restore needle', 'pin restore needle', 'Text', 1, '', 0, 1, 987654),
                (22, 'normal-newer', 999999, 'pin restore needle', 'pin restore needle', 'Text', 1, '', 0, 0, 0);",
        )
        .unwrap();
        rebuild_search_index().unwrap();
        assert_eq!(
            engine::search_page("pin restore needle", 0, 10)
                .unwrap()
                .hashes,
            vec!["pinned-undo", "normal-newer"]
        );

        let undo_id = remove("pinned-undo", Some(21)).unwrap();
        assert_eq!(
            engine::search_page("pin restore needle", 0, 10)
                .unwrap()
                .hashes,
            vec!["normal-newer"]
        );
        assert!(restore(undo_id).unwrap());

        let (pinned, pinned_at): (i64, u64) = conn
            .query_row(
                "SELECT pinned, pinned_at FROM clipboard WHERE hash = 'pinned-undo'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((pinned, pinned_at), (1, 987654));
        assert_eq!(
            engine::search_page("pin restore needle", 0, 10)
                .unwrap()
                .hashes,
            vec!["pinned-undo", "normal-newer"]
        );

        engine::shutdown_runtime_for_tests();
        crate::config::save(crate::config::Config::default());
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
    }
}
