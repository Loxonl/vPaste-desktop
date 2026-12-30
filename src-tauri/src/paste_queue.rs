use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, TryLockError};

use lazy_static::lazy_static;
use rusqlite::{params, OptionalExtension, Row, Transaction};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::clipboard;
use crate::clipboard::db::db;
use crate::clipboard::item::Item;
use crate::clipboard::{RichClipboardMeta, StoredItem};

pub const CAPACITY: usize = 100;
pub const UNDO_WINDOW_MS: u64 = 5_000;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static REVISION: AtomicU64 = AtomicU64::new(0);
static ACTIVATION_EPOCH: AtomicU64 = AtomicU64::new(0);
static DEACTIVATING: AtomicBool = AtomicBool::new(false);
static REMOVAL_UNDO: Mutex<Option<RemovalUndo>> = Mutex::new(None);

lazy_static! {
    static ref LAST_ERROR: Mutex<Option<PasteQueueError>> = Mutex::new(None);
    static ref UNDO: Mutex<Option<UndoEntry>> = Mutex::new(None);
    static ref OPERATION: Mutex<()> = Mutex::new(());
    static ref DEACTIVATION_FINISHED: Condvar = Condvar::new();
}

#[derive(Clone, Debug, Serialize)]
pub struct PasteQueueError {
    pub hash: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug)]
struct QueueRecord {
    stored: StoredItem,
    queued_at: u64,
}

#[derive(Clone, Debug)]
struct UndoEntry {
    record: QueueRecord,
    expires_at: u64,
}

struct RemovalUndo {
    record: QueueRecord,
    index: usize,
    id: u64,
}

pub(crate) struct DeferredCleanup {
    records: Vec<QueueRecord>,
}

impl DeferredCleanup {
    pub(crate) fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PasteQueueState {
    pub active: bool,
    pub busy: bool,
    pub capacity: usize,
    pub items: Vec<Item>,
    pub error: Option<PasteQueueError>,
    pub undo_hash: Option<String>,
    pub undo_expires_at: Option<u64>,
    pub revision: u64,
    #[cfg(target_os = "macos")]
    #[serde(skip)]
    pub(crate) activation_epoch: u64,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    #[serde(skip)]
    pub(crate) removal_undo: Option<u64>,
}

const QUEUE_RECORD_COLUMNS: &str = "
    0 AS id,
    item_type,
    hash,
    content,
    preview_content,
    source,
    app_source,
    app_icon_path,
    source_is_remote,
    source_bundle_id,
    title_color,
    time,
    search_index,
    label,
    queued_at
";

fn now_ms() -> u64 {
    clipboard::current_timestamp_millis()
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

#[cfg(target_os = "macos")]
#[derive(Default)]
pub(crate) struct ToolbarStatus {
    pub(crate) active: bool,
    pub(crate) revision: u64,
    pub(crate) activation_epoch: u64,
}

#[cfg(target_os = "macos")]
pub(crate) fn toolbar_status() -> ToolbarStatus {
    // Read the version first so a concurrent activation cannot pair an old
    // active value with its newer version and overwrite a newer toolbar event.
    let revision = REVISION.load(Ordering::SeqCst);
    ToolbarStatus {
        active: is_active(),
        revision,
        activation_epoch: activation_epoch(),
    }
}

pub fn set_active(active: bool) {
    if !active {
        match deactivate_with_deferred_cleanup() {
            Ok(cleanup) => run_deferred_cleanup(cleanup),
            Err(err) => {
                clear_undo();
                set_error(None, err);
            }
        }
        return;
    }
    let mut operation = lock_operation();
    while DEACTIVATING.load(Ordering::SeqCst) {
        operation = DEACTIVATION_FINISHED
            .wait(operation)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    ACTIVE.store(active, Ordering::SeqCst);
    ACTIVATION_EPOCH.fetch_add(1, Ordering::SeqCst);
    bump_revision();
}

pub(crate) fn deactivate_with_deferred_cleanup() -> Result<DeferredCleanup, String> {
    DEACTIVATING.store(true, Ordering::SeqCst);
    mark_inactive();

    let _operation = lock_operation();
    let result = detach_all_records();
    DEACTIVATING.store(false, Ordering::SeqCst);
    DEACTIVATION_FINISHED.notify_all();
    result
}

fn mark_inactive() {
    ACTIVE.store(false, Ordering::SeqCst);
    ACTIVATION_EPOCH.fetch_add(1, Ordering::SeqCst);
    BUSY.store(false, Ordering::SeqCst);
    bump_revision();
    #[cfg(target_os = "macos")]
    crate::native_panel::queue_selection::deactivate();
}

pub(crate) fn ensure_can_exit() -> Result<(), String> {
    if is_active() && is_busy() {
        return Err(crate::language::translate_current(
            "Paste in progress. Please try again shortly.",
        ));
    }
    Ok(())
}

fn detach_all_records() -> Result<DeferredCleanup, String> {
    // 严格遵守 L3 (REMOVAL_UNDO) -> L4 (UNDO) -> L5 (SQLite Immediate 事务) 锁序，
    // 先提交删库并释放 L5，再在 L4/L3 内清空两处撤销槽，最后于锁外执行磁盘清理。
    let mut removal = lock_removal_undo();
    let mut undo = lock_undo();
    let mut conn = db();
    let transaction = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|err| err.to_string())?;
    let mut records = ordered_records_with_conn(&transaction)?;
    transaction
        .execute("DELETE FROM paste_queue", [])
        .map_err(|err| err.to_string())?;
    transaction.commit().map_err(|err| err.to_string())?;
    drop(conn);
    if let Some(entry) = undo.take() {
        records.push(entry.record);
    }
    if let Some(entry) = removal.take() {
        records.push(entry.record);
    }
    Ok(DeferredCleanup { records })
}

pub(crate) fn run_deferred_cleanup(cleanup: DeferredCleanup) {
    let _cleanup = crate::auto_cleanup::pause();
    cleanup_records(&cleanup.records);
}

fn lock_operation() -> MutexGuard<'static, ()> {
    OPERATION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn run_user_operation<T>(operation: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let _cleanup = crate::auto_cleanup::pause();
    let _operation = match OPERATION.try_lock() {
        Ok(operation) => operation,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => {
            return Err(crate::language::translate_current(
                "Paste in progress. Please try again shortly.",
            ));
        }
    };
    if BUSY.load(Ordering::SeqCst) {
        return Err(crate::language::translate_current(
            "Paste in progress. Please try again shortly.",
        ));
    }
    if !is_active() {
        return Err(crate::language::translate_current(
            "Paste queue is not active",
        ));
    }
    operation()
}

pub fn run_paste_operation<T>(operation: impl FnOnce() -> T) -> T {
    let _cleanup = crate::auto_cleanup::pause();
    let _operation = lock_operation();
    operation()
}

pub fn activation_epoch() -> u64 {
    ACTIVATION_EPOCH.load(Ordering::SeqCst)
}

pub(crate) fn is_busy() -> bool {
    BUSY.load(Ordering::SeqCst)
}

pub fn set_busy(busy: bool) {
    BUSY.store(busy, Ordering::SeqCst);
    bump_revision();
}

pub fn set_error(hash: Option<String>, message: impl Into<String>) {
    let raw = message.into();
    let display = crate::strip_paste_error_code(&raw).to_string();
    *LAST_ERROR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(PasteQueueError {
        hash,
        message: display,
    });
    bump_revision();
}

pub fn clear_error() {
    *LAST_ERROR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

fn bump_revision() -> u64 {
    REVISION.fetch_add(1, Ordering::SeqCst) + 1
}

fn read_queue_record(row: &Row<'_>) -> rusqlite::Result<QueueRecord> {
    Ok(QueueRecord {
        stored: clipboard::read_stored_item(row)?,
        queued_at: row.get("queued_at")?,
    })
}

fn ordered_records_with_conn(conn: &rusqlite::Connection) -> Result<Vec<QueueRecord>, String> {
    let sql = format!("SELECT {QUEUE_RECORD_COLUMNS} FROM paste_queue ORDER BY position ASC");
    let mut statement = conn.prepare(&sql).map_err(|err| err.to_string())?;
    let records = statement
        .query_map([], read_queue_record)
        .map_err(|err| err.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| err.to_string())?;
    Ok(records)
}

fn record_with_conn(
    conn: &rusqlite::Connection,
    hash: &str,
) -> Result<Option<QueueRecord>, String> {
    let sql = format!("SELECT {QUEUE_RECORD_COLUMNS} FROM paste_queue WHERE hash = ?1");
    conn.query_row(&sql, [hash], read_queue_record)
        .optional()
        .map_err(|err| err.to_string())
}

fn history_record_with_conn(
    conn: &rusqlite::Connection,
    hash: &str,
) -> Result<Option<QueueRecord>, String> {
    conn.query_row(
        "SELECT * FROM clipboard WHERE hash = ?1",
        [hash],
        clipboard::read_stored_item,
    )
    .optional()
    .map(|stored| {
        stored.map(|stored| QueueRecord {
            stored,
            queued_at: now_ms(),
        })
    })
    .map_err(|err| err.to_string())
}

fn record_from_capture(item: &Item, source: &str) -> QueueRecord {
    QueueRecord {
        stored: StoredItem {
            id: 0,
            item_type: item.item_type.to_string(),
            hash: item.hash.clone(),
            content: item.content.clone(),
            preview_content: item.preview_content.clone(),
            source: source.to_string(),
            app_source: item.app_source.clone(),
            app_icon_path: item.app_icon_path.clone(),
            source_metadata: item.source_metadata.clone(),
            title_color: item.title_color.clone(),
            time: item.time,
            search_index: item.search_index,
            label: item.label,
            pinned: item.pinned,
            pinned_at: item.pinned_at,
        },
        queued_at: now_ms(),
    }
}

fn insert_record(
    transaction: &Transaction<'_>,
    record: &QueueRecord,
    position: usize,
) -> Result<(), String> {
    transaction
        .execute(
            "INSERT INTO paste_queue(
                hash, position, queued_at, time, content, preview_content, item_type,
                search_index, source, app_source, app_icon_path, title_color, label, source_is_remote, source_bundle_id
             ) VALUES(
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15
             )",
            params![
                record.stored.hash,
                position as i64,
                record.queued_at,
                record.stored.time,
                record.stored.content,
                record.stored.preview_content,
                record.stored.item_type,
                record.stored.search_index,
                record.stored.source,
                record.stored.app_source,
                record.stored.app_icon_path,
                record.stored.title_color,
                record.stored.label,
                record.stored.source_metadata.is_remote,
                record.stored.source_metadata.bundle_id,
            ],
        )
        .map_err(|err| err.to_string())?;
    Ok(())
}

fn rewrite_records(transaction: &Transaction<'_>, records: &[QueueRecord]) -> Result<(), String> {
    transaction
        .execute("DELETE FROM paste_queue", [])
        .map_err(|err| err.to_string())?;
    for (position, record) in records.iter().enumerate() {
        insert_record(transaction, record, position)?;
    }
    Ok(())
}

fn normalized_requested_hashes(hashes: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    hashes
        .iter()
        .filter(|hash| seen.insert((*hash).clone()))
        .cloned()
        .collect()
}

fn merged_queue_order(current: &[String], requested: &[String]) -> Result<Vec<String>, String> {
    let requested = normalized_requested_hashes(requested);
    let current_set = current.iter().cloned().collect::<HashSet<_>>();
    let requested_set = requested.iter().cloned().collect::<HashSet<_>>();
    let new_count = requested
        .iter()
        .filter(|hash| !current_set.contains(*hash))
        .count();
    if current.len().saturating_add(new_count) > CAPACITY {
        return Err(crate::language::translate_current_with(
            "Paste queue holds up to {capacity} items",
            &[("{capacity}", &CAPACITY.to_string())],
        ));
    }
    let mut next = current
        .iter()
        .filter(|hash| !requested_set.contains(*hash))
        .cloned()
        .collect::<Vec<_>>();
    next.extend(requested);
    Ok(next)
}

fn restored_undo_order(current: &[String], hash: &str) -> Result<Vec<String>, String> {
    let mut next = current
        .iter()
        .filter(|candidate| candidate.as_str() != hash)
        .cloned()
        .collect::<Vec<_>>();
    if next.len() >= CAPACITY {
        return Err(crate::language::translate_current_with(
            "Paste queue holds up to {capacity} items",
            &[("{capacity}", &CAPACITY.to_string())],
        ));
    }
    next.insert(0, hash.to_string());
    Ok(next)
}

fn reorder_records(records: Vec<QueueRecord>, hashes: &[String]) -> Vec<QueueRecord> {
    let mut by_hash = records
        .into_iter()
        .map(|record| (record.stored.hash.clone(), record))
        .collect::<HashMap<_, _>>();
    hashes
        .iter()
        .filter_map(|hash| by_hash.remove(hash))
        .collect()
}

pub fn ordered_hashes() -> Result<Vec<String>, String> {
    Ok(ordered_records_with_conn(&db())?
        .into_iter()
        .map(|record| record.stored.hash)
        .collect())
}

pub fn add_items(hashes: &[String]) -> Result<(), String> {
    let requested = normalized_requested_hashes(hashes);
    if requested.is_empty() {
        return Ok(());
    }
    let mut conn = db();
    let transaction = conn.transaction().map_err(|err| err.to_string())?;
    let current = ordered_records_with_conn(&transaction)?;
    let current_hashes = current
        .iter()
        .map(|record| record.stored.hash.clone())
        .collect::<Vec<_>>();
    let next_hashes = merged_queue_order(&current_hashes, &requested)?;
    let current_set = current_hashes.iter().cloned().collect::<HashSet<_>>();
    let mut records = current;
    for hash in requested
        .iter()
        .filter(|hash| !current_set.contains(hash.as_str()))
    {
        let record = history_record_with_conn(&transaction, hash)?.ok_or_else(|| {
            crate::language::translate_current_with(
                "Clipboard item does not exist: {hash}",
                &[("{hash}", hash)],
            )
        })?;
        records.push(record);
    }
    let next = reorder_records(records, &next_hashes);
    rewrite_records(&transaction, &next)?;
    transaction.commit().map_err(|err| err.to_string())?;
    clear_error();
    bump_revision();
    Ok(())
}

pub(crate) fn capture_item_for_epoch(
    item: &Item,
    source: &str,
    expected_epoch: u64,
) -> Result<(), String> {
    let incoming = record_from_capture(item, source);
    let result: Result<Option<QueueRecord>, String> = if !is_active() {
        Err(crate::language::translate_current(
            "Paste queue is not open",
        ))
    } else {
        let _operation = lock_operation();
        if !is_active() || activation_epoch() != expected_epoch {
            Err(crate::language::translate_current("Paste queue is closed"))
        } else {
            (|| {
                let mut conn = db();
                let transaction = conn
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .map_err(|err| err.to_string())?;
                let current = ordered_records_with_conn(&transaction)?;
                let replaced = current
                    .iter()
                    .find(|record| record.stored.hash == item.hash)
                    .cloned();
                let current_hashes = current
                    .iter()
                    .map(|record| record.stored.hash.clone())
                    .collect::<Vec<_>>();
                let next_hashes = merged_queue_order(&current_hashes, &[item.hash.clone()])?;
                let mut records = current
                    .into_iter()
                    .filter(|record| record.stored.hash != item.hash)
                    .collect::<Vec<_>>();
                records.push(incoming.clone());
                let next = reorder_records(records, &next_hashes);
                rewrite_records(&transaction, &next)?;
                transaction.commit().map_err(|err| err.to_string())?;
                bump_revision();
                Ok(replaced)
            })()
        }
    };
    match result {
        Ok(Some(replaced)) => {
            // 释放 L1 (OPERATION) 后再在锁外清除错误并清理被替换旧队列记录的附件，避免锁嵌套。
            clear_error();
            cleanup_records(&[replaced]);
            Ok(())
        }
        Ok(None) => {
            clear_error();
            Ok(())
        }
        Err(err) => {
            cleanup_records(&[incoming]);
            Err(err)
        }
    }
}

fn record_paths(record: &QueueRecord) -> HashSet<std::path::PathBuf> {
    clipboard::internal_paths_for_stored_item(&record.stored)
}

fn cleanup_records(records: &[QueueRecord]) {
    let paths = records
        .iter()
        .flat_map(record_paths)
        .collect::<HashSet<_>>();
    clipboard::delete_unreferenced_internal_paths(paths);
}

fn detach_item(hash: &str) -> Result<Option<(usize, QueueRecord)>, String> {
    let mut conn = db();
    let transaction = conn.transaction().map_err(|err| err.to_string())?;
    let mut records = ordered_records_with_conn(&transaction)?;
    let Some(index) = records.iter().position(|record| record.stored.hash == hash) else {
        return Ok(None);
    };
    let record = records.remove(index);
    rewrite_records(&transaction, &records)?;
    transaction.commit().map_err(|err| err.to_string())?;
    Ok(Some((index, record)))
}

pub(crate) fn remove_item_with_deferred_cleanup(hash: &str) -> Result<DeferredCleanup, String> {
    let removed = detach_item(hash)?;
    clear_error();
    bump_revision();
    Ok(DeferredCleanup {
        records: removed.map(|(_, record)| record).into_iter().collect(),
    })
}

fn lock_removal_undo() -> MutexGuard<'static, Option<RemovalUndo>> {
    REMOVAL_UNDO
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg_attr(
    not(any(
        target_os = "macos",
        all(target_os = "windows", feature = "winui"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn remove_native_item(hash: &str) -> Result<DeferredCleanup, String> {
    let cleanup = {
        // Cleanup must see either the queued row or the retained snapshot.
        let mut undo = lock_removal_undo();
        let Some((index, record)) = detach_item(hash)? else {
            return Ok(DeferredCleanup {
                records: Vec::new(),
            });
        };
        let id = bump_revision();
        let previous = undo.replace(RemovalUndo { record, index, id });
        DeferredCleanup {
            records: previous.map(|entry| entry.record).into_iter().collect(),
        }
    };
    // 释放 L3 (REMOVAL_UNDO) 后再操作 LAST_ERROR，杜绝跨锁嵌套。
    clear_error();
    Ok(cleanup)
}

pub(crate) fn native_removal_undo() -> Option<u64> {
    lock_removal_undo().as_ref().map(|entry| entry.id)
}

#[cfg_attr(
    not(any(
        target_os = "macos",
        all(target_os = "windows", feature = "winui"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn undo_native_removal(id: u64) -> Result<bool, String> {
    {
        let mut undo = lock_removal_undo();
        let Some(entry) = undo.as_ref().filter(|entry| entry.id == id) else {
            return Ok(false);
        };
        let mut conn = db();
        let transaction = conn.transaction().map_err(|err| err.to_string())?;
        let mut records = ordered_records_with_conn(&transaction)?;
        if records
            .iter()
            .any(|record| record.stored.hash == entry.record.stored.hash)
        {
            return Err(crate::language::translate_current(
                "This item is already in the paste queue",
            ));
        }
        if records.len() >= CAPACITY {
            return Err(crate::language::translate_current_with(
                "Paste queue holds up to {capacity} items",
                &[("{capacity}", &CAPACITY.to_string())],
            ));
        }
        records.insert(entry.index.min(records.len()), entry.record.clone());
        rewrite_records(&transaction, &records)?;
        transaction.commit().map_err(|err| err.to_string())?;
        undo.take();
        bump_revision();
    }
    // 释放 L3 (REMOVAL_UNDO) 与 L5 后再操作 LAST_ERROR，确保 LAST_ERROR 为独立叶子锁。
    clear_error();
    Ok(true)
}

pub fn remove_item(hash: &str) -> Result<(), String> {
    let cleanup = remove_item_with_deferred_cleanup(hash)?;
    run_deferred_cleanup(cleanup);
    Ok(())
}

pub(crate) fn clear_with_deferred_cleanup() -> Result<DeferredCleanup, String> {
    let cleanup = detach_all_records()?;
    clear_error();
    bump_revision();
    Ok(cleanup)
}

pub fn clear() -> Result<(), String> {
    let cleanup = clear_with_deferred_cleanup()?;
    run_deferred_cleanup(cleanup);
    Ok(())
}

pub fn reverse() -> Result<(), String> {
    let mut conn = db();
    let transaction = conn.transaction().map_err(|err| err.to_string())?;
    let mut records = ordered_records_with_conn(&transaction)?;
    records.reverse();
    rewrite_records(&transaction, &records)?;
    transaction.commit().map_err(|err| err.to_string())?;
    clear_error();
    bump_revision();
    Ok(())
}

pub fn reorder(hashes: &[String]) -> Result<(), String> {
    let requested = normalized_requested_hashes(hashes);
    let mut conn = db();
    let transaction = conn.transaction().map_err(|err| err.to_string())?;
    let current = ordered_records_with_conn(&transaction)?;
    let current_hashes = current
        .iter()
        .map(|record| record.stored.hash.clone())
        .collect::<Vec<_>>();
    if requested.len() != current_hashes.len()
        || requested.iter().cloned().collect::<HashSet<_>>()
            != current_hashes.iter().cloned().collect::<HashSet<_>>()
    {
        return Err(crate::language::translate_current(
            "Queue order has changed. Refresh and try again.",
        ));
    }
    let next = reorder_records(current, &requested);
    rewrite_records(&transaction, &next)?;
    transaction.commit().map_err(|err| err.to_string())?;
    clear_error();
    bump_revision();
    Ok(())
}

pub fn paste_target(requested_hash: Option<&str>) -> Result<Option<String>, String> {
    let hashes = ordered_hashes()?;
    match requested_hash {
        Some(hash) if hashes.iter().any(|candidate| candidate == hash) => {
            Ok(Some(hash.to_string()))
        }
        Some(_) => Err(crate::language::translate_current(
            "This item is no longer in the paste queue",
        )),
        None => Ok(hashes.first().cloned()),
    }
}

pub(crate) fn restore_item(hash: &str) -> Result<(Item, Option<RichClipboardMeta>), String> {
    let record = record_with_conn(&*clipboard::db::try_db().map_err(|e| e.to_string())?, hash)?
        .ok_or_else(|| crate::language::translate_current("Clipboard item does not exist"))?;
    clipboard::restore_item(record.stored, false)
}

#[cfg(test)]
pub fn item(hash: &str) -> Result<Option<Item>, String> {
    Ok(record_with_conn(&db(), hash)?.map(|record| clipboard::materialize_item(record.stored)))
}

#[cfg(test)]
pub fn plain_text_content(hash: &str) -> Result<String, String> {
    let record = record_with_conn(&db(), hash)?
        .ok_or_else(|| crate::language::translate_current("Clipboard item does not exist"))?;
    clipboard::plain_text_from_stored_item(&record.stored)
}

#[cfg(test)]
pub fn rich_clipboard_meta(hash: &str) -> Option<RichClipboardMeta> {
    restore_item(hash).unwrap().1
}

pub fn touch(hash: &str) -> Result<usize, String> {
    db().execute(
        "UPDATE paste_queue SET time = ?1 WHERE hash = ?2",
        params![now_ms(), hash],
    )
    .map_err(|err| err.to_string())
}

fn lock_undo() -> MutexGuard<'static, Option<UndoEntry>> {
    UNDO.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn clear_undo() {
    if let Some(undo) = take_undo() {
        cleanup_records(&[undo.record]);
    }
}

fn take_undo() -> Option<UndoEntry> {
    lock_undo().take()
}

pub(crate) fn with_undo_internal_paths<T>(
    action: impl FnOnce(HashSet<std::path::PathBuf>) -> T,
) -> T {
    let removal = lock_removal_undo();
    let undo = lock_undo();
    let mut paths: HashSet<_> = undo
        .as_ref()
        .map(|undo| record_paths(&undo.record))
        .unwrap_or_default();
    if let Some(removal_undo) = removal.as_ref() {
        paths.extend(record_paths(&removal_undo.record));
    }
    action(paths)
}

fn live_undo_with_before_cleanup_hook(before_cleanup: impl FnOnce()) -> Option<UndoEntry> {
    // 将过期判定与 take() 合并到单次 L4 锁内，避免并发新写入的 UNDO 被误清。
    let (live, expired_record) = {
        let mut guard = lock_undo();
        if guard
            .as_ref()
            .is_some_and(|undo| undo.expires_at <= now_ms())
        {
            (None, guard.take().map(|entry| entry.record))
        } else {
            (guard.clone(), None)
        }
    };
    if let Some(record) = expired_record {
        before_cleanup();
        cleanup_records(&[record]);
    }
    live
}

fn live_undo() -> Option<UndoEntry> {
    live_undo_with_before_cleanup_hook(|| {})
}

fn consume_with_after_commit_hook(hash: &str, after_commit: impl FnOnce()) -> Result<(), String> {
    let stale_paths = {
        // 严格遵守 L4 (UNDO) -> L5 (SQLite Immediate 事务) 锁序：
        // 清理线程按 L2 -> L3 -> L4 -> L5 扫描时，记录要么仍在表中，要么已在 UNDO 槽中，零窗口且零死锁。
        let mut undo = lock_undo();
        let mut conn = db();
        let transaction = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|err| err.to_string())?;
        let records = ordered_records_with_conn(&transaction)?;
        let record = records
            .iter()
            .find(|record| record.stored.hash == hash)
            .cloned()
            .ok_or_else(|| {
                crate::language::translate_current("This item is no longer in the paste queue")
            })?;
        let remaining = records
            .into_iter()
            .filter(|record| record.stored.hash != hash)
            .collect::<Vec<_>>();
        rewrite_records(&transaction, &remaining)?;
        transaction.commit().map_err(|err| err.to_string())?;
        drop(conn);
        after_commit();

        let replacement_paths = record_paths(&record);
        let previous = undo.replace(UndoEntry {
            record,
            expires_at: now_ms().saturating_add(UNDO_WINDOW_MS),
        });
        bump_revision();
        previous.map(|prev| {
            record_paths(&prev.record)
                .difference(&replacement_paths)
                .cloned()
                .collect::<HashSet<_>>()
        })
    };
    // 释放 L4 (UNDO) 后再清除 LAST_ERROR 并于锁外回收被替换的旧 UNDO 附件，杜绝锁环。
    clear_error();
    if let Some(stale_paths) = stale_paths {
        clipboard::delete_unreferenced_internal_paths(stale_paths);
    }
    Ok(())
}

pub fn consume(hash: &str) -> Result<(), String> {
    consume_with_after_commit_hook(hash, || {})
}

pub fn undo_consume() -> Result<bool, String> {
    enum UndoOutcome {
        Empty,
        Expired(QueueRecord),
        Restored,
    }
    let outcome = {
        // 严格遵守 L4 (UNDO) -> L5 (SQLite Immediate 事务) 锁序：
        // 事务重插成功提交后再清空 UNDO 槽；若失败则无损保留 UNDO。
        let mut undo = lock_undo();
        let Some(entry) = undo.as_ref() else {
            return Ok(false);
        };
        if entry.expires_at <= now_ms() {
            undo.take()
                .map(|entry| UndoOutcome::Expired(entry.record))
                .unwrap_or(UndoOutcome::Empty)
        } else {
            let record = entry.record.clone();
            let mut conn = db();
            let transaction = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|err| err.to_string())?;
            let current = ordered_records_with_conn(&transaction)?;
            let current_hashes = current
                .iter()
                .map(|item| item.stored.hash.clone())
                .collect::<Vec<_>>();
            let hashes = restored_undo_order(&current_hashes, &record.stored.hash)?;
            let mut records = current
                .into_iter()
                .filter(|item| item.stored.hash != record.stored.hash)
                .collect::<Vec<_>>();
            records.push(record);
            let next = reorder_records(records, &hashes);
            rewrite_records(&transaction, &next)?;
            transaction.commit().map_err(|err| err.to_string())?;
            drop(conn);
            undo.take();
            bump_revision();
            UndoOutcome::Restored
        }
    };
    match outcome {
        UndoOutcome::Empty => Ok(false),
        UndoOutcome::Restored => {
            // 释放 L4 (UNDO) 后再调用 clear_error()，确保绝不与 L3/L4 嵌套形成死锁环。
            clear_error();
            Ok(true)
        }
        UndoOutcome::Expired(record) => {
            // 已过期项在释放 L4 后于锁外安全清理。
            cleanup_records(&[record]);
            Ok(false)
        }
    }
}

pub fn state() -> Result<PasteQueueState, String> {
    let revision = REVISION.load(Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    let activation_epoch = activation_epoch();
    let items = ordered_records_with_conn(&db())?
        .into_iter()
        .map(|record| clipboard::materialize_item(record.stored))
        .collect();
    let undo = live_undo();
    // 独立语句读取并立刻释放 LAST_ERROR 锁，严禁把临时 MutexGuard 跨过 native_removal_undo() (L3)。
    let last_error = LAST_ERROR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let removal_undo = native_removal_undo();
    Ok(PasteQueueState {
        active: is_active(),
        busy: BUSY.load(Ordering::SeqCst),
        capacity: CAPACITY,
        items,
        error: last_error,
        undo_hash: undo.as_ref().map(|entry| entry.record.stored.hash.clone()),
        undo_expires_at: undo.map(|entry| entry.expires_at),
        revision,
        #[cfg(target_os = "macos")]
        activation_epoch,
        removal_undo,
    })
}

pub(crate) fn truncate_queue_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

/// 仅供 WinUI 桥接协议使用的轻量队列状态视图，避免把大体积富文本/正文塞入 4 MiB 响应信道。
#[cfg(all(target_os = "windows", feature = "winui"))]
pub(crate) fn winui_state_value() -> Result<serde_json::Value, String> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct WinUiQueueItem<'a> {
        hash: &'a str,
        item_type: &'a str,
        preview_text: String,
        content: String,
        preview_content: String,
        /// 由后端按 MediaIntent::Card 生成的静态 PNG 缩略图路径；超限/不可解码时为空串，严禁下发原图或原始 GIF。
        thumbnail_path: String,
        app_source: &'a str,
        time: u64,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct WinUiQueueState<'a> {
        active: bool,
        busy: bool,
        capacity: usize,
        items: Vec<WinUiQueueItem<'a>>,
        error: Option<PasteQueueError>,
        undo_hash: Option<String>,
        undo_expires_at: Option<u64>,
        removal_undo: Option<u64>,
        revision: u64,
    }

    let (revision, records, removal_undo) = {
        let removal = lock_removal_undo();
        (
            REVISION.load(Ordering::SeqCst),
            ordered_records_with_conn(&db())?,
            removal.as_ref().map(|entry| entry.id),
        )
    };
    let items = records
        .iter()
        .map(|record| {
            let stored = &record.stored;
            let raw_preview = if !stored.preview_content.is_empty() {
                stored.preview_content.as_str()
            } else {
                stored.content.as_str()
            };
            let preview_text = match stored.item_type.as_str() {
                "Image" => String::new(),
                "Link" => truncate_queue_preview(
                    crate::clipboard::item::LinkContent::parse(&stored.content).title_or_url(),
                    512,
                ),
                _ => truncate_queue_preview(raw_preview, 512),
            };
            let content = match stored.item_type.as_str() {
                "Image" => stored.content.clone(),
                "Link" => {
                    let url = crate::clipboard::item::LinkContent::parse(&stored.content).url;
                    truncate_queue_preview(url, 2048)
                }
                "File" => {
                    // WinUiQueueView 仅解析首个路径文件名与总文件数量（+N）。
                    if let Ok(paths) = serde_json::from_str::<Vec<String>>(&stored.content) {
                        if let Some(first) = paths.first() {
                            let mut slim = vec![truncate_queue_preview(first, 512)];
                            if paths.len() > 1 {
                                slim.resize(paths.len(), String::new());
                            }
                            serde_json::to_string(&slim).unwrap_or_else(|_| "[]".into())
                        } else {
                            "[]".into()
                        }
                    } else {
                        String::new()
                    }
                }
                "TextFile" => truncate_queue_preview(&stored.content, 512),
                _ => String::new(),
            };
            let preview_content = if stored.item_type == "Image" {
                stored.preview_content.clone()
            } else {
                String::new()
            };
            let thumbnail_path = if stored.item_type == "Image" {
                let source = if !stored.preview_content.is_empty() {
                    stored.preview_content.as_str()
                } else {
                    stored.content.as_str()
                };
                crate::media_resources::card_thumbnail_path_for_queue(source)
            } else {
                String::new()
            };
            WinUiQueueItem {
                hash: &stored.hash,
                item_type: &stored.item_type,
                preview_text,
                content,
                preview_content,
                thumbnail_path,
                app_source: &stored.app_source,
                time: stored.time,
            }
        })
        .collect();
    let undo = live_undo();
    let last_error = LAST_ERROR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    serde_json::to_value(WinUiQueueState {
        active: is_active(),
        busy: BUSY.load(Ordering::SeqCst),
        capacity: CAPACITY,
        items,
        error: last_error,
        undo_hash: undo.as_ref().map(|entry| entry.record.stored.hash.clone()),
        undo_expires_at: undo.map(|entry| entry.expires_at),
        removal_undo,
        revision,
    })
    .map_err(|err| err.to_string())
}

pub fn emit_state(app: &AppHandle) {
    match state() {
        Ok(state) => {
            #[cfg(target_os = "macos")]
            if crate::main_panel_mode::native() {
                crate::native_panel::queue_window::publish(app, &state);
            }
            if let Ok(payload) = serde_json::to_value(state) {
                let _ = app.emit("paste-queue-state-changed", payload);
            }
        }
        Err(err) => log::error!("failed to publish paste queue state: {err}"),
    }
}

pub fn destroy_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("pasteQueue") {
        let _ = crate::auxiliary_windows::destroy(&window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_test_database(test: impl FnOnce()) {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let previous = {
            let mut data_dir = crate::GLOBAL_APP_DATA_DIR.lock().unwrap();
            data_dir.replace(root.path().to_string_lossy().to_string())
        };
        crate::clipboard::db::init();
        clear().unwrap();
        set_active(false);

        test();

        clear().unwrap();
        set_active(false);
        let mut data_dir = crate::GLOBAL_APP_DATA_DIR.lock().unwrap();
        *data_dir = previous;
    }

    fn seed_history(hashes: &[String]) {
        let mut conn = db();
        let transaction = conn.transaction().unwrap();
        for (index, hash) in hashes.iter().enumerate() {
            transaction
                .execute(
                    "INSERT INTO clipboard(
                        hash, time, content, preview_content, item_type, search_index, source,
                        app_source, app_icon_path, title_color, icon, label
                     ) VALUES(?1, ?2, ?1, ?1, 'Text', 1, '', '', '', '', '', 0)",
                    params![hash, index as u64],
                )
                .unwrap();
        }
        transaction.commit().unwrap();
    }

    #[test]
    fn buffered_capture_from_an_old_activation_stays_out_of_the_new_queue() {
        with_test_database(|| {
            set_active(true);
            let context = clipboard::CaptureContext {
                time: 1234,
                queue_epoch: Some(activation_epoch()),
            };
            set_active(false);
            set_active(true);

            let hash = clipboard::capture_text_from_app(
                "old session snapshot".to_string(),
                "Browser",
                "",
                context,
            )
            .unwrap();

            assert!(ordered_hashes().unwrap().is_empty());
            assert_eq!(clipboard::try_get_by_hash(&hash).unwrap().time, 1234);
            assert!(state().unwrap().error.is_none());
        });
    }

    #[test]
    fn requested_hashes_are_deduplicated_in_first_seen_order() {
        assert_eq!(
            normalized_requested_hashes(&["b".into(), "a".into(), "b".into()]),
            vec!["b".to_string(), "a".to_string()]
        );
    }

    #[test]
    fn requested_items_move_to_the_back_in_request_order() {
        let current = vec!["a".into(), "b".into(), "c".into()];
        let requested = vec!["b".into(), "d".into()];
        assert_eq!(
            merged_queue_order(&current, &requested).unwrap(),
            vec!["a", "c", "b", "d"]
        );
    }

    #[test]
    fn repeated_capture_moves_the_existing_item_to_the_back() {
        with_test_database(|| {
            set_active(true);
            let hashes = ["1", "2", "3", "4", "5"]
                .into_iter()
                .map(|content| {
                    clipboard::capture_text_from_app(content.to_string(), "Browser", "", true)
                        .unwrap()
                })
                .collect::<Vec<_>>();

            assert_eq!(
                clipboard::capture_text_from_app("3".to_string(), "Browser", "", true),
                Some(hashes[2].clone())
            );
            assert_eq!(
                ordered_hashes().unwrap(),
                vec![
                    hashes[0].clone(),
                    hashes[1].clone(),
                    hashes[3].clone(),
                    hashes[4].clone(),
                    hashes[2].clone(),
                ]
            );
        });
    }

    #[test]
    fn manually_readding_an_existing_item_moves_it_to_the_back() {
        with_test_database(|| {
            let hashes = ["1", "2", "3", "4", "5"].map(str::to_string);
            seed_history(&hashes);
            add_items(&hashes).unwrap();

            add_items(&[hashes[2].clone()]).unwrap();

            assert_eq!(
                ordered_hashes().unwrap(),
                vec![
                    hashes[0].clone(),
                    hashes[1].clone(),
                    hashes[3].clone(),
                    hashes[4].clone(),
                    hashes[2].clone(),
                ]
            );
        });
    }

    #[test]
    fn new_items_preserve_fifo_order() {
        assert_eq!(
            merged_queue_order(&[], &["a".into(), "b".into(), "c".into()]).unwrap(),
            vec!["a", "b", "c"]
        );
    }

    #[test]
    fn capacity_rejects_the_entire_batch() {
        let current = (0..CAPACITY)
            .map(|index| format!("h{index}"))
            .collect::<Vec<_>>();
        assert!(merged_queue_order(&current, &["new".into()]).is_err());
        assert_eq!(
            merged_queue_order(&current, &["h9".into()]).unwrap().len(),
            CAPACITY
        );
    }

    #[test]
    fn native_removal_restores_only_the_latest_snapshot_at_its_original_index() {
        with_test_database(|| {
            set_active(true);
            let hashes = ["a", "b", "c", "d"].map(String::from);
            seed_history(&hashes);
            add_items(&hashes).unwrap();
            run_user_operation(|| remove_native_item("b")).unwrap();
            let stale = native_removal_undo().unwrap();
            run_user_operation(|| remove_native_item("c")).unwrap();
            let current = native_removal_undo().unwrap();
            run_user_operation(|| remove_native_item("missing")).unwrap();
            assert_eq!(native_removal_undo(), Some(current));
            assert!(!run_user_operation(|| undo_native_removal(stale)).unwrap());
            assert_eq!(ordered_hashes().unwrap(), ["a", "d"]);
            db().execute("DELETE FROM clipboard WHERE hash = 'c'", [])
                .unwrap();
            reverse().unwrap();
            assert!(run_user_operation(|| undo_native_removal(current)).unwrap());
            assert_eq!(ordered_hashes().unwrap(), ["d", "c", "a"]);
            assert_eq!(state().unwrap().items[1].content, "c");

            run_user_operation(|| remove_native_item("d")).unwrap();
            let current = native_removal_undo().unwrap();
            add_items(&["d".into()]).unwrap();
            assert!(run_user_operation(|| undo_native_removal(current)).is_err());
            assert_eq!(ordered_hashes().unwrap(), ["c", "a", "d"]);
            clear().unwrap();
            assert!(native_removal_undo().is_none());
        });
    }

    #[test]
    fn native_removal_undo_survives_full_capacity_but_not_exit() {
        with_test_database(|| {
            set_active(true);
            let hashes: Vec<_> = (0..=CAPACITY).map(|index| format!("row-{index}")).collect();
            seed_history(&hashes);
            add_items(&hashes[..CAPACITY]).unwrap();
            run_user_operation(|| remove_native_item(&hashes[1])).unwrap();
            let id = native_removal_undo().unwrap();
            add_items(&hashes[CAPACITY..]).unwrap();
            assert!(run_user_operation(|| undo_native_removal(id)).is_err());
            assert_eq!(native_removal_undo(), Some(id));
            assert_eq!(ordered_hashes().unwrap().len(), CAPACITY);
            set_active(false);
            set_active(true);
            assert!(!run_user_operation(|| undo_native_removal(id)).unwrap());
            assert!(ordered_hashes().unwrap().is_empty());
        });
    }

    #[test]
    fn native_removal_keeps_detached_media_and_is_independent_of_consume_undo() {
        with_test_database(|| {
            set_active(true);
            let image = include_bytes!("../icons/32x32.png").to_vec();
            let hash = clipboard::capture_image_with_text_and_app(&image, "", "ImageApp", "", true)
                .unwrap();
            let path = std::path::PathBuf::from(item(&hash).unwrap().unwrap().content);
            seed_history(&["consumed".into()]);
            add_items(&["consumed".into()]).unwrap();
            consume("consumed").unwrap();

            let cleanup = run_user_operation(|| remove_native_item(&hash)).unwrap();
            run_deferred_cleanup(cleanup);
            let token = native_removal_undo().unwrap();
            clipboard::delete_by_hash(&hash).unwrap();
            assert!(path.is_file());
            #[cfg(all(target_os = "windows", feature = "winui"))]
            {
                let state = winui_state_value().unwrap();
                assert_eq!(state["removalUndo"], token);
                assert_eq!(state["undoHash"], "consumed");
            }
            assert!(run_user_operation(|| undo_native_removal(token)).unwrap());
            assert!(path.is_file());
            assert_eq!(live_undo().unwrap().record.stored.hash, "consumed");
            assert!(undo_consume().unwrap());
            assert_eq!(ordered_hashes().unwrap(), ["consumed", hash.as_str()]);
            assert!(native_removal_undo().is_none());
            clear().unwrap();
            assert!(!path.exists());
        });
    }

    #[test]
    fn persisted_operations_keep_payload_after_history_is_deleted() {
        with_test_database(|| {
            let hashes = vec!["a".to_string(), "b".to_string(), "c".to_string()];
            seed_history(&hashes);

            add_items(&hashes).unwrap();
            crate::clipboard::delete_by_hash("b").unwrap();
            assert_eq!(ordered_hashes().unwrap(), hashes);
            assert_eq!(item("b").unwrap().unwrap().content, "b");

            reverse().unwrap();
            assert_eq!(ordered_hashes().unwrap(), vec!["c", "b", "a"]);
            reorder(&["b".into(), "a".into(), "c".into()]).unwrap();
            assert_eq!(ordered_hashes().unwrap(), vec!["b", "a", "c"]);
        });
    }

    #[test]
    fn persisted_capacity_rejection_leaves_the_whole_queue_unchanged() {
        with_test_database(|| {
            let hashes = (0..=CAPACITY)
                .map(|index| format!("h{index}"))
                .collect::<Vec<_>>();
            seed_history(&hashes);
            add_items(&hashes[..CAPACITY]).unwrap();
            let before = ordered_hashes().unwrap();

            assert!(add_items(&[hashes[4].clone(), hashes[CAPACITY].clone()]).is_err());
            assert_eq!(ordered_hashes().unwrap(), before);
        });
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn rapid_shortcuts_resolve_distinct_items_when_the_serial_worker_consumes_them() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, VK_V};

        with_test_database(|| {
            let hashes = (0..5)
                .map(|index| format!("rapid-paste-{index}"))
                .collect::<Vec<_>>();
            seed_history(&hashes);
            set_active(true);
            add_items(&hashes).unwrap();
            let mut input_state = crate::PasteQueueInputState {
                control: true,
                ..Default::default()
            };
            let (sender, receiver) = std::sync::mpsc::channel::<crate::PasteQueueRequest>();
            for _ in &hashes {
                let (intercept, trigger) = crate::handle_paste_queue_windows_key_event(
                    &mut input_state,
                    VK_V.0 as u32,
                    true,
                    0,
                    true,
                    || true,
                );
                assert!(intercept && trigger);
                sender
                    .send(crate::PasteQueueRequest {
                        hash: None,
                        activation_epoch: activation_epoch(),
                        origin: crate::PasteQueueRequestOrigin::Shortcut,
                        target: None,
                    })
                    .unwrap();
                for input in crate::paste_shortcut_inputs(true) {
                    let key = unsafe { input.Anonymous.ki };
                    assert_eq!(
                        crate::handle_paste_queue_windows_key_event(
                            &mut input_state,
                            key.wVk.0 as u32,
                            !key.dwFlags.contains(KEYEVENTF_KEYUP),
                            key.dwExtraInfo,
                            true,
                            || panic!("owned input never samples modifier state"),
                        ),
                        (false, false)
                    );
                }
                assert_eq!(
                    crate::handle_paste_queue_windows_key_event(
                        &mut input_state,
                        VK_V.0 as u32,
                        false,
                        0,
                        true,
                        || false,
                    ),
                    (true, false)
                );
            }
            drop(sender);
            let consumed = receiver
                .into_iter()
                .map(|request| {
                    run_paste_operation(|| {
                        assert_eq!(request.activation_epoch, activation_epoch());
                        let hash = paste_target(request.hash.as_deref()).unwrap().unwrap();
                        consume(&hash).unwrap();
                        hash
                    })
                })
                .collect::<Vec<_>>();
            assert_eq!(consumed, hashes);
            assert!(ordered_hashes().unwrap().is_empty());
            assert!(hashes
                .iter()
                .all(|hash| clipboard::try_get_by_hash(hash).is_some()));
            assert!(undo_consume().unwrap());
            assert_eq!(
                ordered_hashes().unwrap(),
                vec![hashes.last().unwrap().clone()]
            );
        });
    }

    #[test]
    fn undo_restores_the_consumed_snapshot_without_history() {
        with_test_database(|| {
            seed_history(&["saved".to_string()]);
            add_items(&["saved".to_string()]).unwrap();
            crate::clipboard::delete_by_hash("saved").unwrap();

            consume("saved").unwrap();
            assert!(ordered_hashes().unwrap().is_empty());
            assert!(undo_consume().unwrap());
            assert_eq!(item("saved").unwrap().unwrap().content, "saved");
        });
    }

    #[test]
    fn deactivation_detaches_image_undo_cleanup_from_the_close_path() {
        with_test_database(|| {
            set_active(true);
            let image_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let hash =
                clipboard::capture_image_with_text_and_app(&image_bytes, "", "ImageApp", "", true)
                    .unwrap();
            let image_path = std::path::PathBuf::from(item(&hash).unwrap().unwrap().content);
            clipboard::delete_by_hash(&hash).unwrap();

            consume(&hash).unwrap();
            let cleanup = deactivate_with_deferred_cleanup().unwrap();

            assert!(!is_active());
            assert!(live_undo().is_none());
            assert!(image_path.is_file());

            run_deferred_cleanup(cleanup);
            assert!(!image_path.exists());
        });
    }

    #[test]
    fn deferred_cleanup_keeps_an_image_recaptured_after_reactivation() {
        with_test_database(|| {
            set_active(true);
            let image_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let hash =
                clipboard::capture_image_with_text_and_app(&image_bytes, "", "ImageApp", "", true)
                    .unwrap();
            let image_path = std::path::PathBuf::from(item(&hash).unwrap().unwrap().content);
            clipboard::delete_by_hash(&hash).unwrap();
            consume(&hash).unwrap();

            let cleanup = deactivate_with_deferred_cleanup().unwrap();
            set_active(true);
            assert_eq!(
                clipboard::capture_image_with_text_and_app(&image_bytes, "", "ImageApp", "", true),
                Some(hash.clone())
            );

            run_deferred_cleanup(cleanup);
            assert!(image_path.is_file());
            assert!(item(&hash).unwrap().is_some());
        });
    }

    #[test]
    fn rich_restore_rejects_broken_history_and_queue_declarations() {
        with_test_database(|| {
            set_active(true);
            let hash = clipboard::capture_rich_text_from_app(
                "body".into(),
                Some(b"<b>body</b>".to_vec()),
                None,
                None,
                "",
                "",
                true,
            )
            .unwrap();
            for bad in [
                r#"vpaste-rich:{"version":1,"html_path":"missing.html"}"#,
                "vpaste-rich:{",
                r#"vpaste-rich:{"version":2,"html_path":"a","rtf_path":"","png_path":""}"#,
            ] {
                for table in ["clipboard", "paste_queue"] {
                    db().execute(
                        &format!("UPDATE {table} SET source=?1 WHERE hash=?2"),
                        params![bad, hash],
                    )
                    .unwrap();
                }
                assert!(clipboard::copy_meta(Some(&hash)).is_err());
                assert!(clipboard::copy_meta(None).unwrap().is_none());
                assert!(clipboard::copy_meta(Some("")).unwrap().is_none());
                assert!(restore_item(&hash).is_err());
                let stored = clipboard::stored_history_item(&hash).unwrap();
                assert!(clipboard::restore_item(stored.clone(), false).is_err());
                assert_eq!(
                    clipboard::restore_item(stored, true).unwrap().0.content,
                    "body"
                );
                for stored in [
                    history_record_with_conn(&db(), &hash)
                        .unwrap()
                        .unwrap()
                        .stored,
                    record_with_conn(&db(), &hash).unwrap().unwrap().stored,
                ] {
                    assert!(clipboard::restore_meta(&stored.source, false).is_err());
                    assert!(clipboard::restore_meta(&stored.source, true)
                        .unwrap()
                        .is_none());
                    assert_eq!(
                        clipboard::plain_text_from_stored_item(&stored).unwrap(),
                        "body"
                    );
                }
            }
            // A SQLite text decoding error must not silently become an absent declaration.
            for table in ["clipboard", "paste_queue"] {
                db().execute(
                    &format!("UPDATE {table} SET source=CAST(X'FF' AS TEXT) WHERE hash=?1"),
                    [&hash],
                )
                .unwrap();
            }
            assert!(clipboard::copy_meta(Some(&hash)).is_err());
            assert!(clipboard::stored_history_item(&hash).is_err());
            assert!(restore_item(&hash).is_err());
            for table in ["clipboard", "paste_queue"] {
                db().execute(
                    &format!("UPDATE {table} SET source='' WHERE hash=?1"),
                    [&hash],
                )
                .unwrap();
            }
            assert!(clipboard::copy_meta(Some("missing")).unwrap().is_none());
            assert!(clipboard::stored_history_item("missing").is_err());
            assert!(restore_item("missing").is_err());
            assert!(clipboard::restore_meta("", false).unwrap().is_none());
        });
    }

    #[test]
    fn queued_image_and_rich_text_are_also_saved_to_history() {
        with_test_database(|| {
            set_active(true);
            let image_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let image_hash =
                clipboard::capture_image_with_text_and_app(&image_bytes, "", "ImageApp", "", true)
                    .unwrap();
            let rich_hash = clipboard::capture_rich_text_from_app(
                "formatted text".to_string(),
                Some(b"<b>formatted text</b>".to_vec()),
                Some(b"{\\rtf1 formatted text}".to_vec()),
                None,
                "RichApp",
                "",
                true,
            )
            .unwrap();

            assert!(clipboard::try_get_by_hash(&image_hash).is_some());
            assert!(clipboard::try_get_by_hash(&rich_hash).is_some());
            assert_eq!(
                item(&image_hash).unwrap().unwrap().item_type.to_string(),
                "Image"
            );
            assert!(std::path::Path::new(&item(&image_hash).unwrap().unwrap().content).is_file());
            assert_eq!(plain_text_content(&rich_hash).unwrap(), "formatted text");
            let meta = rich_clipboard_meta(&rich_hash).unwrap();
            assert!(std::path::Path::new(&meta.html_path).is_file());
            assert!(std::path::Path::new(&meta.rtf_path).is_file());
        });
    }

    #[test]
    fn queued_rich_capture_updates_history_and_queue_formats_together() {
        with_test_database(|| {
            // Only volatile copies of the same unstyled image-backed symbol share a key.
            let plain_text = "→".to_string();
            let history_html = "<span data-copy-id='history'>→</span>".as_bytes().to_vec();
            let queue_html = "<span data-copy-id='queue'>→</span>".as_bytes().to_vec();
            let hash = clipboard::insert_rich_text_from_app(
                plain_text.clone(),
                Some(history_html.clone()),
                None,
                Some(vec![1, 2, 3]),
                "HistoryApp",
                "",
            )
            .unwrap();
            let history_meta = clipboard::rich_clipboard_meta(&hash).unwrap();
            assert_eq!(
                crate::history_store::read_file(&history_meta.html_path).unwrap(),
                history_html
            );

            set_active(true);
            assert_eq!(
                clipboard::capture_rich_text_from_app(
                    plain_text,
                    Some(queue_html.clone()),
                    None,
                    Some(vec![1, 2, 3]),
                    "QueueApp",
                    "",
                    true,
                ),
                Some(hash.clone())
            );
            let queue_meta = rich_clipboard_meta(&hash).unwrap();
            let updated_history_meta = clipboard::rich_clipboard_meta(&hash).unwrap();

            assert_eq!(queue_meta.html_path, updated_history_meta.html_path);
            assert_ne!(queue_meta.html_path, history_meta.html_path);
            assert!(!std::path::Path::new(&history_meta.html_path).exists());
            assert_eq!(
                crate::history_store::read_file(&queue_meta.html_path).unwrap(),
                queue_html
            );

            let replacement_html = "<span data-copy-id='replacement'>→</span>"
                .as_bytes()
                .to_vec();
            assert_eq!(
                clipboard::capture_rich_text_from_app(
                    "→".to_string(),
                    Some(replacement_html.clone()),
                    None,
                    Some(vec![1, 2, 3]),
                    "QueueApp",
                    "",
                    true,
                ),
                Some(hash.clone())
            );
            let replacement_meta = rich_clipboard_meta(&hash).unwrap();
            let replacement_history_meta = clipboard::rich_clipboard_meta(&hash).unwrap();
            assert_eq!(
                replacement_meta.html_path,
                replacement_history_meta.html_path
            );
            assert_ne!(replacement_meta.html_path, queue_meta.html_path);
            assert!(!std::path::Path::new(&queue_meta.html_path).exists());
            assert_eq!(
                crate::history_store::read_file(&replacement_meta.html_path).unwrap(),
                replacement_html
            );
        });
    }

    #[test]
    fn full_queue_rejects_queue_add_but_keeps_history_capture() {
        with_test_database(|| {
            let hashes = (0..CAPACITY)
                .map(|index| format!("full-{index}"))
                .collect::<Vec<_>>();
            seed_history(&hashes);
            add_items(&hashes).unwrap();
            set_active(true);

            let rejected = clipboard::capture_text_from_app(
                "must not fall back to history".to_string(),
                "FullQueueApp",
                "",
                true,
            );
            let rejected_hash = clipboard::calculate_xxhash64(b"must not fall back to history");

            assert_eq!(rejected, Some(rejected_hash.clone()));
            assert!(clipboard::try_get_by_hash(&rejected_hash).is_some());
            assert_eq!(ordered_hashes().unwrap().len(), CAPACITY);
        });
    }

    #[test]
    fn deactivation_clears_persisted_queue_before_cleanup_runs() {
        with_test_database(|| {
            set_active(true);
            let hash = clipboard::capture_text_from_app(
                "clear on close".to_string(),
                "QueueApp",
                "",
                true,
            )
            .unwrap();
            assert_eq!(ordered_hashes().unwrap(), vec![hash.clone()]);

            let cleanup = deactivate_with_deferred_cleanup().unwrap();

            assert!(ordered_hashes().unwrap().is_empty());
            assert!(clipboard::try_get_by_hash(&hash).is_some());
            run_deferred_cleanup(cleanup);
        });
    }

    #[test]
    fn direct_exit_rejects_when_busy_and_clears_nonempty_queue_preserving_history() {
        with_test_database(|| {
            set_active(true);
            let hashes = ["exit-a", "exit-b"].map(str::to_string);
            seed_history(&hashes);
            add_items(&hashes).unwrap();

            set_busy(true);
            assert!(is_busy());
            assert!(ensure_can_exit().is_err());
            assert!(is_active());
            assert_eq!(ordered_hashes().unwrap(), hashes);

            set_busy(false);
            assert!(!is_busy());
            assert!(ensure_can_exit().is_ok());

            let cleanup = deactivate_with_deferred_cleanup().unwrap();
            assert!(!is_active());
            assert!(ordered_hashes().unwrap().is_empty());
            assert_eq!(cleanup.records.len(), hashes.len());
            for hash in &hashes {
                assert!(clipboard::try_get_by_hash(hash).is_some());
            }
            run_deferred_cleanup(cleanup);
        });
    }

    #[test]
    fn busy_queue_rejects_user_mutations_before_they_run() {
        with_test_database(|| {
            set_active(true);
            set_busy(true);
            let mut called = false;

            let result = run_user_operation(|| {
                called = true;
                Ok(())
            });

            assert!(result.is_err());
            assert!(!called);
            set_busy(false);
        });
    }

    #[test]
    fn deactivation_waits_for_an_in_flight_write_then_clears_it() {
        with_test_database(|| {
            use std::sync::mpsc;

            set_active(true);
            let hash = "late-write".to_string();
            seed_history(std::slice::from_ref(&hash));
            let (started_tx, started_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let worker_hash = hash.clone();
            let worker = std::thread::spawn(move || {
                run_user_operation(|| {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    add_items(&[worker_hash])
                })
            });
            started_rx.recv().unwrap();

            let closer = std::thread::spawn(deactivate_with_deferred_cleanup);
            while is_active() {
                std::thread::yield_now();
            }
            release_tx.send(()).unwrap();

            worker.join().unwrap().unwrap();
            let cleanup = closer.join().unwrap().unwrap();
            assert!(ordered_hashes().unwrap().is_empty());
            run_deferred_cleanup(cleanup);
        });
    }

    #[test]
    fn clipboard_capture_waiting_during_close_stays_in_history_but_not_the_queue() {
        with_test_database(|| {
            set_active(true);
            let content = "capture while closing".to_string();
            let hash = clipboard::calculate_xxhash64(content.as_bytes());
            let operation = lock_operation();
            let capture = std::thread::spawn(move || {
                clipboard::capture_text_from_app(content, "Browser", "", true)
            });
            while clipboard::try_get_by_hash(&hash).is_none() {
                std::thread::yield_now();
            }

            let closer = std::thread::spawn(deactivate_with_deferred_cleanup);
            while is_active() {
                std::thread::yield_now();
            }
            drop(operation);

            assert_eq!(capture.join().unwrap(), Some(hash.clone()));
            let cleanup = closer.join().unwrap().unwrap();
            assert!(ordered_hashes().unwrap().is_empty());
            assert!(clipboard::try_get_by_hash(&hash).is_some());
            run_deferred_cleanup(cleanup);
        });
    }

    #[test]
    fn remove_and_clear_detach_resource_cleanup_from_the_database_change() {
        with_test_database(|| {
            set_active(true);
            let first_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let first_hash = clipboard::capture_image_with_text_and_app(
                &first_bytes,
                "first",
                "ImageApp",
                "",
                true,
            )
            .unwrap();
            let first_path = std::path::PathBuf::from(item(&first_hash).unwrap().unwrap().content);
            clipboard::delete_by_hash(&first_hash).unwrap();

            let remove_cleanup = remove_item_with_deferred_cleanup(&first_hash).unwrap();
            assert!(item(&first_hash).unwrap().is_none());
            assert!(first_path.is_file());
            run_deferred_cleanup(remove_cleanup);
            assert!(!first_path.exists());

            let second_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let second_hash = clipboard::capture_image_with_text_and_app(
                &second_bytes,
                "second",
                "ImageApp",
                "",
                true,
            )
            .unwrap();
            let second_path =
                std::path::PathBuf::from(item(&second_hash).unwrap().unwrap().content);
            clipboard::delete_by_hash(&second_hash).unwrap();

            let clear_cleanup = clear_with_deferred_cleanup().unwrap();
            assert!(ordered_hashes().unwrap().is_empty());
            assert!(second_path.is_file());
            run_deferred_cleanup(clear_cleanup);
            assert!(!second_path.exists());
        });
    }

    #[test]
    fn shared_image_resource_survives_history_delete_until_queue_delete() {
        with_test_database(|| {
            let image_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let hash = clipboard::insert_image_with_text_and_app(&image_bytes, "", "ImageApp", "")
                .unwrap();
            add_items(&[hash.clone()]).unwrap();
            let image_path = std::path::PathBuf::from(item(&hash).unwrap().unwrap().content);

            clipboard::delete_by_hash(&hash).unwrap();
            assert!(image_path.is_file());
            assert!(item(&hash).unwrap().is_some());

            remove_item(&hash).unwrap();
            assert!(!image_path.exists());
        });
    }

    #[test]
    #[cfg(all(target_os = "windows", feature = "winui"))]
    fn winui_queue_preserves_the_image_source_for_each_row_after_reverse() {
        with_test_database(|| {
            let hashes = [
                include_bytes!("../icons/32x32.png").as_slice(),
                include_bytes!("../icons/128x128.png").as_slice(),
            ]
            .map(|bytes| {
                clipboard::insert_image_with_text_and_app(&bytes.to_vec(), "", "ImageApp", "")
                    .unwrap()
            });
            add_items(&hashes).unwrap();
            let check_rows = |order: &[usize]| {
                let state = winui_state_value().unwrap();
                let rows = state["items"].as_array().unwrap();
                assert_eq!(rows.len(), hashes.len());
                for (row, &index) in rows.iter().zip(order) {
                    let hash = &hashes[index];
                    let original = item(hash).unwrap().unwrap().content;
                    assert_eq!(row["hash"], *hash);
                    assert_eq!(row["itemType"], "Image");
                    assert_eq!(row["previewContent"], "");
                    assert_eq!(row["content"], original);
                    assert!(std::path::Path::new(&original).is_file());
                    let thumb = row["thumbnailPath"].as_str().unwrap_or("");
                    assert!(
                        !thumb.is_empty()
                            && thumb != original
                            && crate::valid_png_cache_file(std::path::Path::new(thumb)),
                        "WinUI 队列视图必须消费后端静态 PNG 缩略图而非原图路径"
                    );
                }
            };
            check_rows(&[0, 1]);
            reverse().unwrap();
            check_rows(&[1, 0]);
        });
    }

    #[test]
    fn winui_regression_queue_state_stays_under_4mib_bridge_budget() {
        with_test_database(|| {
            set_active(true);
            let large_html = format!("<p>{}</p>", "x".repeat(220 * 1024)).into_bytes();
            let mut hashes = Vec::new();
            for index in 0..22 {
                let hash = clipboard::capture_rich_text_from_app(
                    format!("rich summary item {index}"),
                    Some(large_html.clone()),
                    None,
                    None,
                    "Browser",
                    "",
                    true,
                )
                .unwrap();
                hashes.push(hash);
            }
            assert_eq!(ordered_hashes().unwrap().len(), 22);

            #[cfg(all(target_os = "windows", feature = "winui"))]
            {
                let payload = winui_state_value().unwrap();
                let encoded = crate::winui_panel::bridge::response(1, "queueState", Ok(payload))
                    .expect("bridge::response should serialize even error envelopes");
                assert!(
                    encoded.len() <= crate::winui_panel::bridge::MAX_RESPONSE_BYTES,
                    "encoded WinUI queue response exceeded 4 MiB bridge budget: {} bytes",
                    encoded.len()
                );
                let parsed: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
                assert!(
                    parsed.get("error").is_none(),
                    "WinUI queueState failed bridge response: {}",
                    parsed["error"]
                );
                let items = parsed["data"]["items"].as_array().unwrap();
                assert_eq!(items.len(), 22);
                assert_eq!(items[0]["hash"], hashes[0]);
                assert_eq!(items[0]["itemType"], "Text");
                assert!(items[0]["previewText"]
                    .as_str()
                    .is_some_and(|text| text.contains("rich summary item 0")));
            }
        });
    }

    #[test]
    fn consume_and_concurrent_cleanup_preserve_undo_attachment_until_real_undo_restore() {
        with_test_database(|| {
            set_active(true);
            let image_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let hash = clipboard::capture_image_with_text_and_app(
                &image_bytes,
                "undo-barrier",
                "Preview",
                "",
                true,
            )
            .unwrap();
            let image_path = std::path::PathBuf::from(item(&hash).unwrap().unwrap().content);
            // 从历史表删除该行，使附件仅由粘贴队列及后续 UNDO 槽唯一引用。
            clipboard::delete_by_hash(&hash).unwrap();
            assert!(image_path.is_file());

            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let cleanup_path = image_path.clone();
            let cleaner = std::thread::spawn(move || {
                entered_rx.recv().unwrap();
                let mut set = HashSet::new();
                set.insert(cleanup_path);
                // 通知主线程已准备触发清理，再执行可能与 consume 交错的外部清理。
                release_tx.send(()).unwrap();
                clipboard::delete_unreferenced_internal_paths(set);
            });

            consume_with_after_commit_hook(&hash, || {
                // 事务已删队列行并释放 L5，但此时仍在 L4 (UNDO) 保护内、尚未写入 UNDO 槽。
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                // 留出短暂时间窗口让清理线程到达 L4 锁争用点，验证绝无死锁且不误删。
                std::thread::sleep(std::time::Duration::from_millis(30));
            })
            .unwrap();

            cleaner.join().unwrap();
            assert!(
                image_path.is_file(),
                "consume 事务提交与写入 UNDO 槽之间绝不能被并发清理误删附件"
            );
            assert!(item(&hash).unwrap().is_none());

            // 真实调用 undo_consume() 验证可完整恢复队列记录且附件可读。
            assert!(undo_consume().unwrap());
            assert!(item(&hash).unwrap().is_some());
            assert_eq!(std::fs::read(&image_path).unwrap(), image_bytes);
        });
    }

    #[test]
    fn undo_consume_preserves_undo_slot_when_queue_restore_fails() {
        with_test_database(|| {
            set_active(true);
            let mut hashes = Vec::new();
            for index in 0..CAPACITY {
                let hash = clipboard::capture_text_from_app(
                    format!("undo-full-item-{index}"),
                    "Editor",
                    "",
                    true,
                )
                .unwrap();
                hashes.push(hash);
            }
            let consumed_hash = hashes[0].clone();
            consume(&consumed_hash).unwrap();

            // 再补满一条使队列达到容量上限，迫使 undo_consume 事务失败。
            let filler_hash = clipboard::capture_text_from_app(
                "undo-full-filler".to_string(),
                "Editor",
                "",
                true,
            )
            .unwrap();
            assert_eq!(ordered_hashes().unwrap().len(), CAPACITY);
            assert!(
                undo_consume().is_err(),
                "队列已满时 undo_consume 必须返回错误"
            );
            assert!(
                live_undo().is_some_and(|entry| entry.record.stored.hash == consumed_hash),
                "undo_consume 失败时必须无损保留 UNDO 槽"
            );

            // 腾出一条空位后重试 undo_consume 必须恢复成功。
            remove_item(&filler_hash).unwrap();
            assert!(undo_consume().unwrap());
            assert!(item(&consumed_hash).unwrap().is_some());
            assert!(live_undo().is_none());
        });
    }

    #[test]
    fn live_undo_expired_cleanup_does_not_clobber_concurrent_new_undo() {
        with_test_database(|| {
            set_active(true);
            let old_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let old_hash = clipboard::capture_image_with_text_and_app(
                &old_bytes,
                "expired-undo",
                "Preview",
                "",
                true,
            )
            .unwrap();
            let old_path = std::path::PathBuf::from(item(&old_hash).unwrap().unwrap().content);
            clipboard::delete_by_hash(&old_hash).unwrap();
            consume(&old_hash).unwrap();

            let new_bytes = include_bytes!("../icons/128x128.png").to_vec();
            let new_hash = clipboard::capture_image_with_text_and_app(
                &new_bytes,
                "fresh-undo",
                "Preview",
                "",
                true,
            )
            .unwrap();
            let new_path = std::path::PathBuf::from(item(&new_hash).unwrap().unwrap().content);
            clipboard::delete_by_hash(&new_hash).unwrap();

            // 令旧 UNDO 立即过期。
            {
                let mut guard = lock_undo();
                guard.as_mut().unwrap().expires_at = 0;
            }

            // 在 live_undo 取出过期项并释放 L4 之后、执行磁盘清理之前，并发消费新项写入新 UNDO。
            let live = live_undo_with_before_cleanup_hook(|| {
                consume(&new_hash).unwrap();
            });
            assert!(live.is_none());
            assert!(
                !old_path.exists(),
                "已过期且无引用的旧 UNDO 附件应被正确清理"
            );
            assert!(
                new_path.is_file(),
                "并发新写入的 UNDO 附件绝不能被过期清理误删"
            );
            assert_eq!(
                live_undo().unwrap().record.stored.hash,
                new_hash,
                "并发新写入的 UNDO 槽绝不能被旧过期路径覆盖清空"
            );
        });
    }

    #[test]
    fn state_consume_undo_and_cleanup_have_no_last_error_deadlock_cycle() {
        with_test_database(|| {
            set_active(true);
            let image_bytes = include_bytes!("../icons/32x32.png").to_vec();
            let hash = clipboard::capture_image_with_text_and_app(
                &image_bytes,
                "three-way-barrier",
                "Preview",
                "",
                true,
            )
            .unwrap();
            let image_path = std::path::PathBuf::from(item(&hash).unwrap().unwrap().content);
            clipboard::delete_by_hash(&hash).unwrap();
            assert!(image_path.is_file());

            // 三方同步起跑高并发交错：线程 A (state + LAST_ERROR) / 线程 B (consume + undo_consume) / 线程 C (delete_unreferenced_internal_paths)。
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
            let rounds = 60usize;

            let b_state = std::sync::Arc::clone(&barrier);
            let h_state = hash.clone();
            let t_state = std::thread::spawn(move || {
                b_state.wait();
                for i in 0..rounds {
                    set_error(Some(h_state.clone()), format!("transient-{i}"));
                    let _ = state().unwrap();
                    clear_error();
                }
            });

            let b_consume = std::sync::Arc::clone(&barrier);
            let h_consume = hash.clone();
            let t_consume = std::thread::spawn(move || {
                b_consume.wait();
                for _ in 0..rounds {
                    consume(&h_consume).unwrap();
                    assert!(undo_consume().unwrap());
                }
            });

            let b_cleanup = std::sync::Arc::clone(&barrier);
            let p_cleanup = image_path.clone();
            let t_cleanup = std::thread::spawn(move || {
                b_cleanup.wait();
                for _ in 0..rounds {
                    let mut paths = HashSet::new();
                    paths.insert(p_cleanup.clone());
                    clipboard::delete_unreferenced_internal_paths(paths);
                }
            });

            t_state.join().unwrap();
            t_consume.join().unwrap();
            t_cleanup.join().unwrap();

            assert!(
                image_path.is_file(),
                "三方并发交错期间不得死锁且不得误删仍在队列/UNDO 保护中的附件"
            );
            assert!(item(&hash).unwrap().is_some());
        });
    }
}
