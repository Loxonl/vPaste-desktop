use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::str::Chars;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lazy_static::lazy_static;
use log::{error, warn};
use tantivy::collector::TopDocs;
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{
    Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, WatchCallback, WatchHandle, WritePtr,
};
use tantivy::query::{BooleanQuery, Occur, PhraseQuery, Query, TermQuery};
use tantivy::schema::*;
use tantivy::tokenizer::{Token, TokenStream, Tokenizer};
use tantivy::{DocId, Index, IndexReader, IndexWriter, Searcher, SegmentReader, TantivyDocument};

use crate::app_runtime_dir;

const INDEX_READY_MARKER: &str = ".vpaste-search-v3";
#[cfg(test)]
const LEGACY_INDEX_READY_MARKER: &str = ".vpaste-search-v2";
const ACTIVE_GENERATION_FILE: &str = "active-generation";
const GENERATION_DIR_PREFIX: &str = "gen-";
const INDEX_WRITER_NUM_THREADS: usize = 1;
const INDEX_WRITER_HEAP_BYTES: usize = 50_000_000;
const INDEX_BATCH_DELAY: Duration = Duration::from_millis(120);
const INDEX_BATCH_SIZE: usize = 32;
const MAX_PENDING_TEXT_BYTES: usize = 8 * 1024 * 1024;
const CLEAN_REBUILD_RETRY_DELAY: Duration = Duration::from_millis(50);
const DIRECTORY_IO_RETRY_DELAYS: [Duration; 4] = [
    Duration::from_millis(15),
    Duration::from_millis(40),
    Duration::from_millis(80),
    Duration::from_millis(150),
];
#[cfg(not(test))]
const INCREMENTAL_COMMIT_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(50),
    Duration::from_millis(150),
    Duration::from_millis(300),
];
#[cfg(test)]
const INCREMENTAL_COMMIT_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(2),
    Duration::from_millis(5),
    Duration::from_millis(10),
];
// 超长短语会构造数百个单字 positions 交集导致秒级卡顿；超过阈值时改用分段短锚点 PhraseQuery + SQLite 精确复核。
const MAX_PHRASE_QUERY_CHARS: usize = 32;

lazy_static! {
    static ref ENGINE_LOCK: Mutex<()> = Mutex::new(());
    static ref REBUILD_LOCK: Mutex<()> = Mutex::new(());
    static ref RUNTIME: Mutex<Option<IndexRuntime>> = Mutex::new(None);
    static ref TEXT_OPTIONS: TextOptions = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer("chars")
            .set_index_option(IndexRecordOption::WithFreqsAndPositions)
            .set_fieldnorms(true)
    );
    pub static ref SCHEMA: Schema = {
        let mut schema_builder = Schema::builder();
        schema_builder.add_text_field("search_content", TEXT_OPTIONS.clone());
        schema_builder.add_u64_field("id", INDEXED | FAST);
        schema_builder.add_u64_field("time", FAST);
        schema_builder.add_u64_field("pinned", FAST);
        schema_builder.add_u64_field("pinned_at", FAST);
        schema_builder.add_text_field("hash", STRING | STORED);
        schema_builder.build()
    };
    static ref SEARCH_CONTENT_FIELD: Field = SCHEMA.get_field("search_content").unwrap();
    static ref ID_FIELD: Field = SCHEMA.get_field("id").unwrap();
    static ref TIME_FIELD: Field = SCHEMA.get_field("time").unwrap();
    static ref PINNED_FIELD: Field = SCHEMA.get_field("pinned").unwrap();
    static ref PINNED_AT_FIELD: Field = SCHEMA.get_field("pinned_at").unwrap();
    static ref HASH_FIELD: Field = SCHEMA.get_field("hash").unwrap();
}

pub type SearchSortKey = (u64, u64, u64, u64);

#[derive(Clone)]
pub struct RebuildDocument {
    pub id: u64,
    pub time: u64,
    pub pinned: bool,
    pub pinned_at: u64,
    pub content: String,
    pub hash: String,
}

pub struct SearchPage {
    pub hashes: Vec<String>,
    pub has_more: bool,
}

pub struct SearchSession {
    searcher: Searcher,
    query: Box<dyn Query>,
    pending_matches: Vec<(SearchSortKey, String)>,
    pending_hashes: HashSet<String>,
    exact_needle: Option<String>,
    history_path: PathBuf,
}

struct SearchDocument {
    content: String,
    hash: String,
    id: u64,
    time: u64,
    pinned: u64,
    pinned_at: u64,
}

#[derive(Clone)]
struct PendingUpdate {
    revision: u64,
    deleted: bool,
    document: Option<Arc<SearchDocument>>,
}

#[derive(Default)]
struct PendingUpdates {
    entries: Mutex<HashMap<String, PendingUpdate>>,
    revision: AtomicU64,
    wake_queued: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnsureReadyOutcome {
    AlreadyReady,
    Rebuilt,
    Cancelled,
}

enum IndexCommand {
    Update,
}

struct IndexRuntime {
    root_path: PathBuf,
    active_path: PathBuf,
    history_path: PathBuf,
    reader: IndexReader,
    pending: Arc<PendingUpdates>,
    sender: Option<mpsc::Sender<IndexCommand>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for IndexRuntime {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// 包装 Tantivy MmapDirectory，对 Windows 杀软/过滤驱动引发的瞬时 PermissionDenied (code 5)
/// 与 SharingViolation (code 32) 执行短指数退避重试，防止单次文件创建/替换抖动杀死 IndexWriter。
#[derive(Clone, Debug)]
struct RetryingMmapDirectory {
    inner: MmapDirectory,
}

impl RetryingMmapDirectory {
    fn open(path: &Path) -> Result<Self, String> {
        let inner = MmapDirectory::open(path).map_err(|err| err.to_string())?;
        Ok(Self { inner })
    }
}

fn is_retryable_io_error(err: &io::Error) -> bool {
    matches!(err.kind(), io::ErrorKind::PermissionDenied)
        || matches!(err.raw_os_error(), Some(5 | 32))
}

fn is_retryable_commit_error_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("permissiondenied")
        || lower.contains("permission denied")
        || lower.contains("os error 5")
        || lower.contains("code: 5")
        || lower.contains("os error 32")
        || lower.contains("code: 32")
        || lower.contains("access is denied")
        || lower.contains("sharing violation")
        || message.contains("拒绝访问")
        || lower.contains("writer was killed")
}

impl Directory for RetryingMmapDirectory {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        let mut attempt = 0;
        loop {
            match self.inner.get_file_handle(path) {
                Ok(handle) => return Ok(handle),
                Err(OpenReadError::IoError { io_error, filepath })
                    if attempt < DIRECTORY_IO_RETRY_DELAYS.len()
                        && is_retryable_io_error(&io_error) =>
                {
                    let _ = filepath;
                    thread::sleep(DIRECTORY_IO_RETRY_DELAYS[attempt]);
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        let mut attempt = 0;
        loop {
            match self.inner.delete(path) {
                Ok(()) => return Ok(()),
                Err(DeleteError::IoError { io_error, filepath })
                    if attempt < DIRECTORY_IO_RETRY_DELAYS.len()
                        && is_retryable_io_error(&io_error) =>
                {
                    let _ = filepath;
                    thread::sleep(DIRECTORY_IO_RETRY_DELAYS[attempt]);
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        self.inner.exists(path)
    }

    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        let mut attempt = 0;
        loop {
            match self.inner.open_write(path) {
                Ok(writer) => return Ok(writer),
                Err(OpenWriteError::IoError { io_error, filepath })
                    if attempt < DIRECTORY_IO_RETRY_DELAYS.len()
                        && is_retryable_io_error(&io_error) =>
                {
                    let _ = filepath;
                    thread::sleep(DIRECTORY_IO_RETRY_DELAYS[attempt]);
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        let mut attempt = 0;
        loop {
            match self.inner.atomic_read(path) {
                Ok(bytes) => return Ok(bytes),
                Err(OpenReadError::IoError { io_error, filepath })
                    if attempt < DIRECTORY_IO_RETRY_DELAYS.len()
                        && is_retryable_io_error(&io_error) =>
                {
                    let _ = filepath;
                    thread::sleep(DIRECTORY_IO_RETRY_DELAYS[attempt]);
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        let mut attempt = 0;
        loop {
            match self.inner.atomic_write(path, data) {
                Ok(()) => return Ok(()),
                Err(err)
                    if attempt < DIRECTORY_IO_RETRY_DELAYS.len() && is_retryable_io_error(&err) =>
                {
                    thread::sleep(DIRECTORY_IO_RETRY_DELAYS[attempt]);
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn sync_directory(&self) -> io::Result<()> {
        self.inner.sync_directory()
    }

    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        let mut attempt = 0;
        loop {
            match self.inner.acquire_lock(lock) {
                Ok(guard) => return Ok(guard),
                Err(LockError::IoError(io_error))
                    if attempt < DIRECTORY_IO_RETRY_DELAYS.len()
                        && is_retryable_io_error(&io_error) =>
                {
                    thread::sleep(DIRECTORY_IO_RETRY_DELAYS[attempt]);
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn watch(&self, watch_callback: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.inner.watch(watch_callback)
    }
}

fn index_dir() -> PathBuf {
    PathBuf::from(app_runtime_dir(&["search"]))
}

fn is_valid_generation_name(name: &str) -> bool {
    name.starts_with(GENERATION_DIR_PREFIX)
        && name.len() > GENERATION_DIR_PREFIX.len()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn read_active_generation(root: &Path) -> Option<String> {
    let pointer = root.join(ACTIVE_GENERATION_FILE);
    let mut attempt = 0;
    let raw = loop {
        match fs::read_to_string(&pointer) {
            Ok(content) => break content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
            Err(err)
                if attempt < DIRECTORY_IO_RETRY_DELAYS.len() && is_retryable_io_error(&err) =>
            {
                thread::sleep(DIRECTORY_IO_RETRY_DELAYS[attempt]);
                attempt += 1;
            }
            Err(_) => return None,
        }
    };
    let name = raw.trim();
    is_valid_generation_name(name).then(|| name.to_string())
}

fn active_index_dir_in(root: &Path) -> Option<PathBuf> {
    let pointer = root.join(ACTIVE_GENERATION_FILE);
    if pointer.exists() {
        let gen_name = read_active_generation(root)?;
        let candidate = root.join(gen_name);
        return candidate.is_dir().then_some(candidate);
    }
    // 向后兼容旧版平铺在 search/ 根目录的 v3 索引，绝不触发多余重建。
    if root.join(INDEX_READY_MARKER).is_file() {
        return Some(root.to_path_buf());
    }
    None
}

pub fn current_active_dir() -> Option<PathBuf> {
    active_index_dir_in(&index_dir())
}

fn next_generation_name() -> String {
    static GENERATION_SEQ: AtomicU64 = AtomicU64::new(1);
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = GENERATION_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{GENERATION_DIR_PREFIX}{ts_ms}-{seq}")
}

fn atomic_replace_file(tmp_path: &Path, target_path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let mut from: Vec<u16> = tmp_path.as_os_str().encode_wide().collect();
        from.push(0);
        let mut to: Vec<u16> = target_path.as_os_str().encode_wide().collect();
        to.push(0);
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
            .map_err(|err| io::Error::from_raw_os_error(err.code().0 & 0xFFFF))
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(tmp_path, target_path)
    }
}

fn write_active_generation(root: &Path, gen_name: &str) -> Result<(), String> {
    static POINTER_TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    fs::create_dir_all(root).map_err(|err| err.to_string())?;
    let seq = POINTER_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = root.join(format!(
        ".{ACTIVE_GENERATION_FILE}.tmp.{}.{seq}",
        std::process::id()
    ));
    let target_path = root.join(ACTIVE_GENERATION_FILE);
    {
        use io::Write;
        let mut file = fs::File::create(&tmp_path).map_err(|err| err.to_string())?;
        file.write_all(gen_name.as_bytes())
            .map_err(|err| err.to_string())?;
        let _ = file.sync_all();
    }
    let mut attempt = 0;
    loop {
        match atomic_replace_file(&tmp_path, &target_path) {
            Ok(()) => return Ok(()),
            Err(err)
                if attempt < DIRECTORY_IO_RETRY_DELAYS.len() && is_retryable_io_error(&err) =>
            {
                thread::sleep(DIRECTORY_IO_RETRY_DELAYS[attempt]);
                attempt += 1;
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(err.to_string());
            }
        }
    }
}

fn cleanup_failed_generation_dir(gen_dir: &Path) {
    if !gen_dir.exists() {
        return;
    }
    if let Err(err) = fs::remove_dir_all(gen_dir) {
        warn!(
            "failed to clean aborted search generation {:?}: {err}",
            gen_dir.file_name()
        );
    }
}

fn cleanup_inactive_generations(root: &Path, active_gen: &str) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) => {
            warn!("failed to scan search index directory for stale generations: {err}");
            return;
        }
    };
    let tmp_prefix = format!(".{ACTIVE_GENERATION_FILE}.tmp.");
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ACTIVE_GENERATION_FILE
            || name_str == active_gen
            || name_str.starts_with(&tmp_prefix)
        {
            continue;
        }
        let entry_path = entry.path();
        let result = if entry_path.is_dir() {
            fs::remove_dir_all(&entry_path)
        } else {
            fs::remove_file(&entry_path)
        };
        if let Err(err) = result {
            // Windows 上旧 SearchSession mmap 句柄或实时扫描可能暂时占用旧世代文件；
            // 仅记一次 warn 并跳过，下次启动或后续重建时自动扫除，绝不阻塞新世代就绪。
            warn!("deferring cleanup of inactive search index entry {name_str}: {err}");
        }
    }
}

pub fn is_ready() -> bool {
    let root = index_dir();
    let history_path = PathBuf::from(crate::history_storage_dir()).join("vpaste.db");
    let active_path = active_index_dir_in(&root);
    let stale_runtime = {
        let mut runtime = RUNTIME.lock().unwrap_or_else(|err| err.into_inner());
        if runtime.as_ref().is_some_and(|runtime| {
            runtime.root_path != root
                || runtime.history_path != history_path
                || active_path.as_deref() != Some(runtime.active_path.as_path())
        }) {
            runtime.take()
        } else {
            None
        }
    };
    // 在锁外释放旧 runtime，避免 worker.join() 阻塞全局 RUNTIME 锁。
    drop(stale_runtime);
    active_path.is_some_and(|dir| dir.join(INDEX_READY_MARKER).is_file())
}

pub fn invalidate() {
    let root = index_dir();
    if let Some(active_dir) = active_index_dir_in(&root) {
        let _ = fs::remove_file(active_dir.join(INDEX_READY_MARKER));
    }
    let _ = fs::remove_file(root.join(INDEX_READY_MARKER));
}

pub fn invalidate_if_active_dir(expected: &Path) {
    let root = index_dir();
    if active_index_dir_in(&root).as_deref() == Some(expected) {
        let _ = fs::remove_file(expected.join(INDEX_READY_MARKER));
    }
}

#[cfg(test)]
pub(crate) fn shutdown_runtime_for_tests() {
    RUNTIME.lock().unwrap().take();
}

#[cfg(test)]
static TEST_REBUILD_EXECUTIONS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
static TEST_INJECT_COMMIT_FAILURES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
pub(crate) fn reset_rebuild_executions_for_tests() {
    TEST_REBUILD_EXECUTIONS.store(0, Ordering::SeqCst);
}

#[cfg(test)]
pub(crate) fn rebuild_executions_for_tests() -> usize {
    TEST_REBUILD_EXECUTIONS.load(Ordering::SeqCst)
}

fn get_or_create_index(path: &Path) -> Result<Index, String> {
    fs::create_dir_all(path).map_err(|err| err.to_string())?;
    let directory = RetryingMmapDirectory::open(path)?;
    let index = Index::open_or_create(directory, SCHEMA.clone()).map_err(|err| err.to_string())?;
    index.tokenizers().register("chars", CharTokenizer {});
    Ok(index)
}

fn spawn_runtime_for_dir(
    root_path: PathBuf,
    active_path: PathBuf,
    history_path: PathBuf,
    writer: IndexWriter<TantivyDocument>,
    reader: IndexReader,
) -> IndexRuntime {
    let pending = Arc::new(PendingUpdates::default());
    let (sender, receiver) = mpsc::channel();
    let worker_pending = pending.clone();
    let worker_reader = reader.clone();
    let worker_path = active_path.clone();
    let worker_history = history_path.clone();
    let worker = thread::spawn(move || {
        index_worker(
            writer,
            receiver,
            worker_pending,
            worker_reader,
            worker_path,
            worker_history,
        );
    });
    IndexRuntime {
        root_path,
        active_path,
        history_path,
        reader,
        pending,
        sender: Some(sender),
        worker: Some(worker),
    }
}

fn with_runtime<T>(
    operation: impl FnOnce(&IndexRuntime) -> Result<T, String>,
) -> Result<T, String> {
    let root = index_dir();
    let history_path = PathBuf::from(crate::history_storage_dir()).join("vpaste.db");
    let active_path = active_index_dir_in(&root).unwrap_or_else(|| root.clone());
    let stale_runtime = {
        let mut runtime = RUNTIME
            .lock()
            .map_err(|_| "search runtime lock is poisoned".to_string())?;
        if runtime.as_ref().is_some_and(|runtime| {
            runtime.root_path != root
                || runtime.active_path != active_path
                || runtime.history_path != history_path
                || runtime.sender.is_none()
        }) {
            runtime.take()
        } else {
            None
        }
    };
    drop(stale_runtime);

    let mut cleaned_active_gen = None;
    let result = {
        let mut runtime = RUNTIME
            .lock()
            .map_err(|_| "search runtime lock is poisoned".to_string())?;
        if runtime.is_none() {
            let index = get_or_create_index(&active_path)?;
            let writer = index
                .writer_with_num_threads(INDEX_WRITER_NUM_THREADS, INDEX_WRITER_HEAP_BYTES)
                .map_err(|err| err.to_string())?;
            let reader = index.reader().map_err(|err| err.to_string())?;
            if active_path != root {
                if let Some(name) = active_path.file_name().and_then(|n| n.to_str()) {
                    cleaned_active_gen = Some(name.to_string());
                }
            }
            *runtime = Some(spawn_runtime_for_dir(
                root.clone(),
                active_path,
                history_path,
                writer,
                reader,
            ));
        }
        operation(runtime.as_ref().unwrap())
    };
    if let Some(active_gen) = cleaned_active_gen {
        cleanup_inactive_generations(&root, &active_gen);
    }
    result
}

fn queue_update(
    runtime: &IndexRuntime,
    hash: &str,
    deleted: bool,
    document: Option<SearchDocument>,
) -> Result<(), String> {
    let mut entries = runtime.pending.entries.lock().unwrap();
    let retained_bytes: usize = entries
        .values()
        .filter_map(|update| update.document.as_ref())
        .map(|document| document.content.len())
        .sum();
    let document = document
        .filter(|document| {
            retained_bytes.saturating_add(document.content.len()) <= MAX_PENDING_TEXT_BYTES
        })
        .map(Arc::new);
    let revision = runtime.pending.revision.fetch_add(1, Ordering::SeqCst) + 1;
    entries.insert(
        hash.to_string(),
        PendingUpdate {
            revision,
            deleted,
            document,
        },
    );
    drop(entries);
    if !runtime.pending.wake_queued.swap(true, Ordering::SeqCst) {
        runtime
            .sender
            .as_ref()
            .ok_or_else(|| "search worker channel closed".to_string())?
            .send(IndexCommand::Update)
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

pub fn insert(search_content: &str, hash: &str, id: &u64, time: u64) {
    insert_with_pin(search_content, hash, id, time, false, 0);
}

pub fn insert_with_pin(
    search_content: &str,
    hash: &str,
    id: &u64,
    time: u64,
    pinned: bool,
    pinned_at: u64,
) {
    if !is_ready() {
        return;
    }
    let result = with_runtime(|runtime| {
        let pinned_flag = u64::from(pinned);
        let normalized_pinned_at = if pinned { pinned_at } else { 0 };
        let document = (search_content.len() <= MAX_PENDING_TEXT_BYTES).then(|| SearchDocument {
            content: search_content.to_string(),
            hash: hash.to_string(),
            id: *id,
            time,
            pinned: pinned_flag,
            pinned_at: normalized_pinned_at,
        });
        queue_update(runtime, hash, false, document)
    });
    if let Err(err) = result {
        invalidate();
        error!("failed to queue clipboard search index update: {err}");
    }
}

pub(crate) fn refresh_stored(hash: &str) {
    if is_ready() {
        if let Err(err) = with_runtime(|runtime| queue_update(runtime, hash, false, None)) {
            invalidate();
            error!("failed to queue history removal/restore for indexing: {err}");
        }
    }
}

pub fn delete(hash: &str) {
    delete_many(&[hash]);
}

pub fn delete_many(hashes: &[&str]) {
    if hashes.is_empty() || !is_ready() {
        return;
    }
    if let Err(err) = with_runtime(|runtime| {
        for hash in hashes {
            queue_update(runtime, hash, true, None)?;
        }
        Ok(())
    }) {
        invalidate();
        error!("failed to queue clipboard search index deletion: {err}");
    }
}

pub fn resume_pending_updates() -> Result<(), String> {
    use rusqlite::OpenFlags;
    with_runtime(|runtime| {
        let connection = rusqlite::Connection::open_with_flags(
            &runtime.history_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|err| err.to_string())?;
        let mut statement = connection
            .prepare("SELECT hash FROM clipboard WHERE search_index = 0")
            .map_err(|err| err.to_string())?;
        let hashes = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|err| err.to_string())?;
        for hash in hashes {
            let hash = hash.map_err(|err| err.to_string())?;
            if !runtime.pending.entries.lock().unwrap().contains_key(&hash) {
                queue_update(runtime, &hash, false, None)?;
            }
        }
        Ok(())
    })
}

#[allow(dead_code)]
pub fn rebuild(documents: Vec<(u64, u64, String, String)>) -> Result<(), String> {
    let entries = documents
        .into_iter()
        .map(|(id, time, content, hash)| RebuildDocument {
            id,
            time,
            pinned: false,
            pinned_at: 0,
            content,
            hash,
        })
        .collect();
    rebuild_entries(entries)
}

fn build_and_activate_generation(
    root: &Path,
    history_path: &Path,
    documents: &[RebuildDocument],
) -> Result<(), String> {
    let gen_name = next_generation_name();
    let gen_dir = root.join(&gen_name);

    let built = (|| -> Result<(IndexWriter<TantivyDocument>, IndexReader), String> {
        let index = get_or_create_index(&gen_dir)?;
        let mut writer = index
            .writer_with_num_threads(INDEX_WRITER_NUM_THREADS, INDEX_WRITER_HEAP_BYTES)
            .map_err(|err| err.to_string())?;
        let reader = index.reader().map_err(|err| err.to_string())?;

        // 仅在写盘阶段持有 ENGINE_LOCK，全程绝不持有 RUNTIME 锁，避免重建期间阻塞 is_ready() 或剪贴板捕获。
        let _engine_guard = ENGINE_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        for entry in documents {
            add_document(
                &writer,
                &SearchDocument {
                    content: entry.content.clone(),
                    hash: entry.hash.clone(),
                    id: entry.id,
                    time: entry.time,
                    pinned: u64::from(entry.pinned),
                    pinned_at: if entry.pinned { entry.pinned_at } else { 0 },
                },
            )?;
        }
        writer.commit().map_err(|err| err.to_string())?;
        reader.reload().map_err(|err| err.to_string())?;
        fs::write(gen_dir.join(INDEX_READY_MARKER), b"1").map_err(|err| err.to_string())?;
        Ok((writer, reader))
    })();

    let (writer, reader) = match built {
        Ok(pair) => pair,
        Err(err) => {
            cleanup_failed_generation_dir(&gen_dir);
            return Err(err);
        }
    };

    if let Err(err) = write_active_generation(root, &gen_name) {
        drop(writer);
        drop(reader);
        cleanup_failed_generation_dir(&gen_dir);
        return Err(err);
    }

    let new_runtime = spawn_runtime_for_dir(
        root.to_path_buf(),
        gen_dir,
        history_path.to_path_buf(),
        writer,
        reader,
    );
    let old_runtime = {
        let mut runtime = RUNTIME.lock().unwrap_or_else(|err| err.into_inner());
        runtime.replace(new_runtime)
    };
    // 在锁外关闭旧 runtime 并释放旧世代 mmap/writer 句柄，再尽力清理非活跃世代目录。
    drop(old_runtime);
    cleanup_inactive_generations(root, &gen_name);
    Ok(())
}

fn rebuild_entries_locked(
    documents: Vec<RebuildDocument>,
    invalidate_on_failure: bool,
) -> Result<(), String> {
    #[cfg(test)]
    TEST_REBUILD_EXECUTIONS.fetch_add(1, Ordering::SeqCst);
    let root = index_dir();
    let history_path = PathBuf::from(crate::history_storage_dir()).join("vpaste.db");

    match build_and_activate_generation(&root, &history_path, &documents) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            error!(
                "clipboard search index rebuild failed ({first_err}); retrying clean generation rebuild"
            );
            thread::sleep(CLEAN_REBUILD_RETRY_DELAY);
            match build_and_activate_generation(&root, &history_path, &documents) {
                Ok(()) => Ok(()),
                Err(second_err) => {
                    if invalidate_on_failure {
                        invalidate();
                    }
                    error!("clipboard search index clean retry rebuild failed: {second_err}");
                    Err(second_err)
                }
            }
        }
    }
}

/// 按需自愈重建（Double-Checked Locking + 取消检查）：
/// 用于搜索路径发现 `!is_ready()` 时并发自愈，避免多个防抖查询排队重复推翻刚建好的索引。
pub fn ensure_rebuilt_if_needed<F, C>(
    load_documents: F,
    is_current: C,
) -> Result<EnsureReadyOutcome, String>
where
    F: FnOnce() -> Result<Vec<RebuildDocument>, String>,
    C: Fn() -> bool,
{
    if !is_current() {
        return Ok(EnsureReadyOutcome::Cancelled);
    }
    if is_ready() {
        return Ok(EnsureReadyOutcome::AlreadyReady);
    }

    let _rebuild_guard = REBUILD_LOCK.lock().unwrap_or_else(|err| err.into_inner());

    // 拿到 REBUILD_LOCK 后第一时间复查取消状态与就绪状态。
    if !is_current() {
        return Ok(EnsureReadyOutcome::Cancelled);
    }
    if is_ready() {
        return Ok(EnsureReadyOutcome::AlreadyReady);
    }

    let documents = load_documents()?;
    if !is_current() {
        return Ok(EnsureReadyOutcome::Cancelled);
    }

    rebuild_entries_locked(documents, false)?;
    Ok(EnsureReadyOutcome::Rebuilt)
}

/// 显式强制全量重建（用于切换存储目录、备份导入、清库等场景，不受按需跳过影响）。
pub fn rebuild_entries(documents: Vec<RebuildDocument>) -> Result<(), String> {
    let _rebuild_guard = REBUILD_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    rebuild_entries_locked(documents, true)
}

fn add_document(
    writer: &IndexWriter<TantivyDocument>,
    document: &SearchDocument,
) -> Result<(), String> {
    writer.delete_term(Term::from_field_text(*HASH_FIELD, &document.hash));
    writer
        .add_document(doc!(
            *SEARCH_CONTENT_FIELD => document.content.to_lowercase(),
            *ID_FIELD => document.id,
            *TIME_FIELD => document.time,
            *PINNED_FIELD => document.pinned,
            *PINNED_AT_FIELD => document.pinned_at,
            *HASH_FIELD => document.hash.clone()
        ))
        .map_err(|err| err.to_string())?;
    Ok(())
}

fn open_readonly_history_connection(
    history_path: &PathBuf,
) -> Result<rusqlite::Connection, String> {
    let connection = rusqlite::Connection::open_with_flags(
        history_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|err| err.to_string())?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|err| err.to_string())?;
    Ok(connection)
}

fn stored_document(
    history_path: &PathBuf,
    hash: &str,
) -> Result<Option<crate::clipboard::StoredItem>, String> {
    use rusqlite::OptionalExtension;
    let connection = open_readonly_history_connection(history_path)?;
    connection
        .query_row(
            "SELECT * FROM clipboard WHERE hash = ?1",
            [hash],
            crate::clipboard::read_stored_item,
        )
        .optional()
        .map_err(|err| err.to_string())
}

fn filter_hashes_by_needle(
    history_path: &PathBuf,
    hashes: &[String],
    needle: &str,
) -> Result<HashSet<String>, String> {
    let mut matched = HashSet::new();
    if hashes.is_empty() {
        return Ok(matched);
    }
    let connection = open_readonly_history_connection(history_path)?;
    for chunk in hashes.chunks(200) {
        let placeholders = (1..=chunk.len())
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("SELECT * FROM clipboard WHERE hash IN ({placeholders})");
        let mut statement = connection.prepare(&sql).map_err(|err| err.to_string())?;
        let rows = statement
            .query_map(
                rusqlite::params_from_iter(chunk.iter()),
                crate::clipboard::read_stored_item,
            )
            .map_err(|err| err.to_string())?;
        for row in rows {
            let stored = row.map_err(|err| err.to_string())?;
            if document_from_stored(&stored)
                .content
                .to_lowercase()
                .contains(needle)
            {
                matched.insert(stored.hash);
            }
        }
    }
    Ok(matched)
}

fn document_from_stored(stored: &crate::clipboard::StoredItem) -> SearchDocument {
    SearchDocument {
        content: crate::clipboard::stored_item_search_content(stored),
        hash: stored.hash.clone(),
        id: stored.id as u64,
        time: stored.time,
        pinned: u64::from(stored.pinned),
        pinned_at: if stored.pinned { stored.pinned_at } else { 0 },
    }
}

fn publish_incremental_batch(
    writer: &mut IndexWriter<TantivyDocument>,
    reader: &IndexReader,
    history_path: &PathBuf,
    pending: &Arc<PendingUpdates>,
    batch: &[(String, PendingUpdate)],
) -> Result<(), String> {
    let _guard = ENGINE_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let mut prepared = Vec::with_capacity(batch.len());
    let mut retained = Vec::new();
    for (hash, update) in batch {
        if update.deleted {
            prepared.push((hash.clone(), None));
        } else if let Some(stored) = stored_document(history_path, hash)? {
            let doc = document_from_stored(&stored);
            prepared.push((hash.clone(), Some(doc)));
            retained.push(stored);
        } else {
            prepared.push((hash.clone(), None));
        }
    }

    // 增量提交遇瞬时 Windows PermissionDenied (Os code 5) 等可重试 I/O 错误时执行短指数退避重试，
    // 并在每次重试前通过 rollback() 重置 writer 状态，仅全部重试耗尽时才向上报错失效标记。
    let max_retries = INCREMENTAL_COMMIT_RETRY_DELAYS.len();
    let mut attempt = 0;
    loop {
        let commit_result = (|| -> Result<(), String> {
            for (hash, doc) in &prepared {
                writer.delete_term(Term::from_field_text(*HASH_FIELD, hash));
                if let Some(doc) = doc {
                    add_document(writer, doc)?;
                }
            }
            #[cfg(test)]
            if TEST_INJECT_COMMIT_FAILURES
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected PermissionDenied (os error 5)",
                )
                .to_string());
            }
            writer.commit().map_err(|err| err.to_string())?;
            Ok(())
        })();

        match commit_result {
            Ok(()) => break,
            Err(err) if attempt < max_retries && is_retryable_commit_error_message(&err) => {
                warn!(
                    "clipboard search index incremental commit hit retryable error (attempt {}/{}): {err}",
                    attempt + 1,
                    max_retries + 1
                );
                thread::sleep(INCREMENTAL_COMMIT_RETRY_DELAYS[attempt]);
                if let Err(rollback_err) = writer.rollback() {
                    error!("failed to rollback search index writer before retry: {rollback_err}");
                    return Err(err);
                }
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }

    reader.reload().map_err(|err| err.to_string())?;
    if !retained.is_empty() {
        let connection = rusqlite::Connection::open_with_flags(
            history_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .map_err(|err| err.to_string())?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(|err| err.to_string())?;
        for stored in retained {
            if !batch
                .iter()
                .find(|(hash, _)| hash == &stored.hash)
                .is_some_and(|(hash, update)| {
                    pending
                        .entries
                        .lock()
                        .unwrap()
                        .get(hash)
                        .is_some_and(|current| current.revision == update.revision)
                })
            {
                continue;
            }
            // A capture may replace the row during commit; only acknowledge
            // the durable version that was actually indexed, without holding
            // the pending lock across a potentially busy SQLite write.
            connection
                .execute(
                    "UPDATE clipboard SET search_index = 1 WHERE hash = ?1 AND time = ?2 AND content = ?3 AND preview_content = ?4 AND source = ?5 AND app_source = ?6 AND coalesce(pinned, 0) = ?7 AND coalesce(pinned_at, 0) = ?8",
                    rusqlite::params![
                        stored.hash,
                        stored.time,
                        stored.content,
                        stored.preview_content,
                        stored.source,
                        stored.app_source,
                        i64::from(stored.pinned),
                        if stored.pinned { stored.pinned_at } else { 0 }
                    ],
                )
                .map_err(|err| err.to_string())?;
        }
    }
    Ok(())
}

fn index_worker(
    mut writer: IndexWriter<TantivyDocument>,
    receiver: mpsc::Receiver<IndexCommand>,
    pending: Arc<PendingUpdates>,
    reader: IndexReader,
    path: PathBuf,
    history_path: PathBuf,
) {
    while let Ok(IndexCommand::Update) = receiver.recv() {
        thread::sleep(INDEX_BATCH_DELAY);
        pending.wake_queued.store(false, Ordering::SeqCst);
        loop {
            let batch = pending
                .entries
                .lock()
                .unwrap()
                .iter()
                .take(INDEX_BATCH_SIZE)
                .map(|(hash, update)| (hash.clone(), update.clone()))
                .collect::<Vec<_>>();
            if batch.is_empty() {
                break;
            }
            let started = Instant::now();
            let result =
                publish_incremental_batch(&mut writer, &reader, &history_path, &pending, &batch);
            if let Err(err) = result {
                let _ = fs::remove_file(path.join(INDEX_READY_MARKER));
                error!("failed to publish clipboard search index batch: {err}");
                // 重置内存中损坏的 runtime/writer，避免坏 writer 残留；先 detach 自身线程句柄防止自 join 死锁。
                let detached = {
                    let mut runtime = RUNTIME.lock().unwrap_or_else(|err| err.into_inner());
                    if runtime
                        .as_ref()
                        .is_some_and(|r| r.active_path == path && r.history_path == history_path)
                    {
                        runtime.take().map(|mut r| {
                            r.worker.take();
                            r
                        })
                    } else {
                        None
                    }
                };
                drop(detached);
                return;
            }
            let mut entries = pending.entries.lock().unwrap();
            for (hash, update) in &batch {
                if entries
                    .get(hash)
                    .is_some_and(|current| current.revision == update.revision)
                {
                    entries.remove(hash);
                }
            }
            log::info!(
                "clipboard index batch items={} elapsed_ms={}",
                batch.len(),
                started.elapsed().as_millis()
            );
        }
    }
}

#[cfg(test)]
pub fn search_page(keywords: &str, offset: usize, limit: usize) -> Result<SearchPage, String> {
    let normalized = keywords.trim().to_lowercase();
    if normalized.is_empty() || limit == 0 {
        return Ok(SearchPage {
            hashes: Vec::new(),
            has_more: false,
        });
    }
    start_search(&normalized)?.search_page(offset, limit)
}

fn build_search_query(terms: Vec<Term>) -> (Box<dyn Query>, bool) {
    if terms.len() == 1 {
        return (
            Box::new(TermQuery::new(terms[0].clone(), IndexRecordOption::Basic)),
            false,
        );
    }
    if terms.len() <= MAX_PHRASE_QUERY_CHARS {
        return (Box::new(PhraseQuery::new(terms)), false);
    }
    let window = MAX_PHRASE_QUERY_CHARS;
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::with_capacity(3);
    clauses.push((
        Occur::Must,
        Box::new(PhraseQuery::new(terms[..window].to_vec())),
    ));
    if terms.len() >= window * 3 {
        let mid_start = (terms.len() - window) / 2;
        clauses.push((
            Occur::Must,
            Box::new(PhraseQuery::new(
                terms[mid_start..mid_start + window].to_vec(),
            )),
        ));
    }
    clauses.push((
        Occur::Must,
        Box::new(PhraseQuery::new(terms[terms.len() - window..].to_vec())),
    ));
    (Box::new(BooleanQuery::new(clauses)), true)
}

pub fn start_search(keywords: &str) -> Result<SearchSession, String> {
    let normalized = keywords.trim().to_lowercase();
    if normalized.is_empty() {
        return Err("clipboard search query is empty".to_string());
    }
    if !is_ready() {
        return Err("clipboard search index is not ready".to_string());
    }
    let (searcher, pending, history_path) = with_runtime(|runtime| {
        // Pair the reader with its overlay before the worker can retire updates.
        let entries = runtime.pending.entries.lock().unwrap();
        Ok((
            runtime.reader.searcher(),
            entries.clone(),
            runtime.history_path.clone(),
        ))
    })?;
    let pending_hashes = pending.keys().cloned().collect();
    let mut pending_matches = Vec::new();
    for (hash, update) in pending {
        if update.deleted {
            continue;
        }
        let document = match update.document {
            Some(document) => Some(document),
            None => stored_document(&history_path, &hash)?
                .map(|stored| Arc::new(document_from_stored(&stored))),
        };
        if let Some(document) = document {
            if document.content.to_lowercase().contains(&normalized) {
                pending_matches.push((
                    (
                        document.pinned,
                        document.pinned_at,
                        document.time,
                        document.id,
                    ),
                    hash,
                ));
            }
        }
    }
    let terms = normalized
        .chars()
        .map(|character| Term::from_field_text(*SEARCH_CONTENT_FIELD, &character.to_string()))
        .collect::<Vec<_>>();
    let (query, exact_needed) = build_search_query(terms);
    Ok(SearchSession {
        searcher,
        query,
        pending_matches,
        pending_hashes,
        exact_needle: exact_needed.then_some(normalized),
        history_path,
    })
}

impl SearchSession {
    fn extract_hash(&self, address: tantivy::DocAddress) -> Result<String, String> {
        let document = self
            .searcher
            .doc::<TantivyDocument>(address)
            .map_err(|err| err.to_string())?;
        document
            .get_first(*HASH_FIELD)
            .and_then(|value| value.as_str())
            .map(str::to_string)
            .ok_or_else(|| "search index document is missing its hash".to_string())
    }

    fn verify_exact_candidates<T>(
        &self,
        mut candidates: Vec<(T, String)>,
    ) -> Result<Vec<(T, String)>, String> {
        let Some(needle) = self.exact_needle.as_deref() else {
            return Ok(candidates);
        };
        if candidates.is_empty() {
            return Ok(candidates);
        }
        let unique_hashes = candidates
            .iter()
            .map(|(_, hash)| hash.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let confirmed = filter_hashes_by_needle(&self.history_path, &unique_hashes, needle)?;
        candidates.retain(|(_, hash)| confirmed.contains(hash));
        Ok(candidates)
    }

    // Native viewport seeking counts matches without collecting a TopDocs
    // prefix proportional to the retained scroll position.
    #[cfg(any(test, target_os = "macos"))]
    pub(crate) fn visit_hashes(
        &self,
        batch_size: usize,
        is_current: impl Fn() -> bool,
        mut visit: impl FnMut(&[String]) -> Result<(), String>,
    ) -> Result<(), String> {
        use tantivy::{DocAddress, DocSet, TERMINATED};
        let size = batch_size.clamp(1, 400);
        let mut batch = Vec::with_capacity(size);
        let flush_batch = |batch: &mut Vec<String>,
                           visit: &mut dyn FnMut(&[String]) -> Result<(), String>|
         -> Result<(), String> {
            if let Some(needle) = self.exact_needle.as_deref() {
                let confirmed = filter_hashes_by_needle(&self.history_path, batch, needle)?;
                batch.retain(|hash| confirmed.contains(hash));
            }
            if !batch.is_empty() {
                visit(batch)?;
                batch.clear();
            }
            Ok(())
        };
        let weight = self
            .query
            .weight(tantivy::query::EnableScoring::disabled_from_searcher(
                &self.searcher,
            ))
            .map_err(|err| err.to_string())?;
        for (segment_ord, segment) in self.searcher.segment_readers().iter().enumerate() {
            let mut scorer = weight.scorer(segment, 1.0).map_err(|err| err.to_string())?;
            let mut doc = scorer.doc();
            while doc != TERMINATED {
                if !is_current() {
                    return Err("history view expired".into());
                }
                if !segment.is_deleted(doc) {
                    let hash = self.extract_hash(DocAddress::new(segment_ord as u32, doc))?;
                    if !self.pending_hashes.contains(&hash) {
                        batch.push(hash);
                    }
                    if batch.len() == size {
                        flush_batch(&mut batch, &mut visit)?;
                    }
                }
                doc = scorer.advance();
            }
        }
        for (_, hash) in &self.pending_matches {
            if !is_current() {
                return Err("history view expired".into());
            }
            batch.push(hash.clone());
            if batch.len() == size {
                if !batch.is_empty() {
                    visit(&batch)?;
                    batch.clear();
                }
            }
        }
        if !batch.is_empty() {
            visit(&batch)?;
        }
        Ok(())
    }

    // A fixed TopDocs heap with a sort-key cursor: skipped pending documents
    // advance the cursor instead of growing the heap with the browse depth.
    #[cfg(any(test, target_os = "macos"))]
    pub(crate) fn search_after(
        &self,
        before: SearchSortKey,
        limit: usize,
        is_current: impl Fn() -> bool,
    ) -> Result<(SearchPage, SearchSortKey), String> {
        let limit = limit.clamp(1, 400);
        let target = limit + 1;
        let mut cursor = before;
        let mut found = Vec::with_capacity(target);
        while found.len() < target {
            if !is_current() {
                return Err("history view expired".into());
            }
            let cutoff = cursor;
            let collector =
                TopDocs::with_limit(target).custom_score(move |segment: &SegmentReader| {
                    let pinned = segment
                        .fast_fields()
                        .u64("pinned")
                        .expect("pinned fast field")
                        .first_or_default_col(0);
                    let pinned_at = segment
                        .fast_fields()
                        .u64("pinned_at")
                        .expect("pinned_at fast field")
                        .first_or_default_col(0);
                    let time = segment
                        .fast_fields()
                        .u64("time")
                        .expect("time fast field")
                        .first_or_default_col(0);
                    let id = segment
                        .fast_fields()
                        .u64("id")
                        .expect("id fast field")
                        .first_or_default_col(0);
                    move |doc: DocId| {
                        let key = (
                            pinned.get_val(doc),
                            pinned_at.get_val(doc),
                            time.get_val(doc),
                            id.get_val(doc),
                        );
                        (key < cutoff).then_some(key)
                    }
                });
            let matches = self
                .searcher
                .search(self.query.as_ref(), &collector)
                .map_err(|err| err.to_string())?;
            let mut scanned = 0;
            let mut batch = Vec::new();
            for (key, address) in matches {
                let Some(key) = key else {
                    continue;
                };
                cursor = key;
                scanned += 1;
                let hash = self.extract_hash(address)?;
                if !self.pending_hashes.contains(&hash) {
                    batch.push((key, hash));
                }
            }
            for item in self.verify_exact_candidates(batch)? {
                found.push(item);
                if found.len() == target {
                    break;
                }
            }
            if scanned < target {
                break;
            }
        }
        for (key, hash) in &self.pending_matches {
            if *key < before {
                found.push((*key, hash.clone()));
                found.sort_by(|a, b| b.0.cmp(&a.0));
                found.truncate(target);
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0));
        let has_more = found.len() > limit;
        found.truncate(limit);
        let cursor = found.last().map(|item| item.0).unwrap_or(before);
        Ok((
            SearchPage {
                hashes: found.into_iter().map(|item| item.1).collect(),
                has_more,
            },
            cursor,
        ))
    }

    pub fn search_page(&self, offset: usize, limit: usize) -> Result<SearchPage, String> {
        if limit == 0 {
            return Ok(SearchPage {
                hashes: Vec::new(),
                has_more: false,
            });
        }
        let custom_sort_key = |segment_reader: &SegmentReader| {
            let pinned_reader = segment_reader
                .fast_fields()
                .u64("pinned")
                .expect("pinned fast field should exist")
                .first_or_default_col(0);
            let pinned_at_reader = segment_reader
                .fast_fields()
                .u64("pinned_at")
                .expect("pinned_at fast field should exist")
                .first_or_default_col(0);
            let time_reader = segment_reader
                .fast_fields()
                .u64("time")
                .expect("time fast field should exist")
                .first_or_default_col(0);
            let id_reader = segment_reader
                .fast_fields()
                .u64("id")
                .expect("id fast field should exist")
                .first_or_default_col(0);
            move |doc: DocId| {
                (
                    pinned_reader.get_val(doc),
                    pinned_at_reader.get_val(doc),
                    time_reader.get_val(doc),
                    id_reader.get_val(doc),
                )
            }
        };
        if self.exact_needle.is_some() {
            let target = offset.saturating_add(limit).saturating_add(1);
            let batch_size = target.clamp(64, 256);
            let mut raw_offset = 0;
            let mut matches = Vec::new();
            while matches.len() < target {
                let top_docs = TopDocs::with_limit(batch_size)
                    .and_offset(raw_offset)
                    .custom_score(custom_sort_key);
                let chunk = self
                    .searcher
                    .search(self.query.as_ref(), &top_docs)
                    .map_err(|err| err.to_string())?;
                let raw_count = chunk.len();
                if raw_count == 0 {
                    break;
                }
                raw_offset += raw_count;
                let mut candidates = Vec::with_capacity(raw_count);
                for (score, address) in chunk {
                    let hash = self.extract_hash(address)?;
                    if !self.pending_hashes.contains(&hash) {
                        candidates.push((score, hash));
                    }
                }
                matches.extend(self.verify_exact_candidates(candidates)?);
                if raw_count < batch_size {
                    break;
                }
            }
            matches.extend(self.pending_matches.iter().cloned());
            matches.sort_by(|left, right| right.0.cmp(&left.0));
            let has_more = matches.len() > offset.saturating_add(limit);
            let hashes = matches
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|(_, hash)| hash)
                .collect();
            return Ok(SearchPage { hashes, has_more });
        }
        let index_offset = if self.pending_hashes.is_empty() {
            offset
        } else {
            0
        };
        let page_offset = offset - index_offset;
        let top_docs = TopDocs::with_limit(
            page_offset
                .saturating_add(limit)
                .saturating_add(self.pending_hashes.len())
                .saturating_add(1),
        )
        .and_offset(index_offset)
        .custom_score(custom_sort_key);
        let matches = self
            .searcher
            .search(self.query.as_ref(), &top_docs)
            .map_err(|err| err.to_string())?;
        let mut matches = matches
            .into_iter()
            .map(|(score, address)| Ok((score, self.extract_hash(address)?)))
            .collect::<Result<Vec<_>, String>>()?;
        matches.retain(|(_, hash)| !self.pending_hashes.contains(hash));
        matches.extend(self.pending_matches.iter().cloned());
        matches.sort_by(|left, right| right.0.cmp(&left.0));
        let has_more = matches.len() > page_offset.saturating_add(limit);
        let hashes = matches
            .into_iter()
            .skip(page_offset)
            .take(limit)
            .map(|(_, hash)| hash)
            .collect();
        Ok(SearchPage { hashes, has_more })
    }
}

#[test]
fn clipboard_capture_does_not_wait_for_search_index_work() {
    use std::sync::mpsc;
    use std::time::Duration;

    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().to_string());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();
    crate::paste_queue::set_active(true);
    rebuild(Vec::new()).unwrap();

    let index_work = ENGINE_LOCK.lock().unwrap();
    let (sender, receiver) = mpsc::channel();
    let capture = std::thread::spawn(move || {
        let hashes = (0..12)
            .map(|index| {
                crate::clipboard::capture_text_from_app(
                    format!("queued capture {index}"),
                    "Browser",
                    "",
                    true,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        sender.send(hashes).unwrap();
    });
    let captured_while_index_busy = receiver.recv_timeout(Duration::from_millis(500));
    drop(index_work);
    capture.join().unwrap();
    let queued = crate::paste_queue::ordered_hashes().unwrap();
    crate::paste_queue::set_active(false);
    RUNTIME.lock().unwrap().take();

    let expected = captured_while_index_busy
        .expect("clipboard capture must not wait for the search index writer");
    assert_eq!(queued, expected);
}

#[test]
fn rebuild_recovers_a_corrupted_index() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().to_string());
    RUNTIME.lock().unwrap().take();
    let path = index_dir();
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("meta.json"), b"corrupted index metadata").unwrap();

    rebuild(vec![(
        1,
        1,
        "recovered needle".to_string(),
        "recovered".to_string(),
    )])
    .unwrap();
    assert_eq!(
        search_page("needle", 0, 10).unwrap().hashes,
        vec!["recovered"]
    );
    RUNTIME.lock().unwrap().take();
}

#[test]
fn background_indexing_uses_the_current_durable_record() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().to_string());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();
    rebuild(Vec::new()).unwrap();
    let index_work = ENGINE_LOCK.lock().unwrap();
    let hash =
        crate::clipboard::capture_text_from_app("old needle".to_string(), "Browser", "", false)
            .unwrap();
    crate::clipboard::db::db().execute("UPDATE clipboard SET content = 'current needle', preview_content = 'current needle' WHERE hash = ?1", [&hash]).unwrap();
    drop(index_work);
    RUNTIME.lock().unwrap().take();

    assert_eq!(
        search_page("current needle", 0, 10).unwrap().hashes,
        vec![hash]
    );
    assert!(search_page("old needle", 0, 10).unwrap().hashes.is_empty());
    RUNTIME.lock().unwrap().take();
}

#[cfg(all(test, debug_assertions))]
#[test]
fn native_anchor_stream_keeps_batches_bounded_and_merges_pending_updates_and_deletes() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().into());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();
    rebuild(vec![
        (1, 10, "needle old".into(), "moved".into()),
        (2, 20, "needle deleted".into(), "deleted".into()),
        (3, 30, "needle stable".into(), "stable".into()),
    ])
    .unwrap();
    let index_work = ENGINE_LOCK.lock().unwrap();
    insert_with_pin("needle current", "moved", &1, 10, true, 100);
    delete("deleted");
    let session = start_search("needle").unwrap();
    let mut hashes = Vec::new();
    session
        .visit_hashes(
            1,
            || true,
            |batch| {
                assert_eq!(batch.len(), 1);
                hashes.extend_from_slice(batch);
                Ok(())
            },
        )
        .unwrap();
    hashes.sort();
    assert_eq!(hashes, ["moved", "stable"]);
    let (head, cursor) = session
        .search_after((1, u64::MAX, u64::MAX, u64::MAX), 1, || true)
        .unwrap();
    assert_eq!(head.hashes, ["moved"]);
    assert!(head.has_more);
    let (tail, _) = session.search_after(cursor, 1, || true).unwrap();
    assert_eq!(tail.hashes, ["stable"]);
    assert!(!tail.has_more);
    assert!(session
        .visit_hashes(
            1,
            || false,
            |_| panic!("cancelled visits must not reach the caller")
        )
        .is_err());
    drop(index_work);
    RUNTIME.lock().unwrap().take();
}

#[test]
fn pending_captures_are_searchable_without_waiting_for_the_writer() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().to_string());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();
    rebuild(Vec::new()).unwrap();

    let index_work = ENGINE_LOCK.lock().unwrap();
    let hashes = (0..5)
        .map(|index| {
            crate::clipboard::capture_text_from_app(
                format!("即时 searchable {index}"),
                "Browser",
                "",
                false,
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let session = start_search("即时 searchable").unwrap();
    let first = session.search_page(0, 2).unwrap();
    let second = session.search_page(2, 2).unwrap();
    let last = session.search_page(4, 2).unwrap();
    let expected = hashes.into_iter().rev().collect::<Vec<_>>();
    assert_eq!(first.hashes, expected[..2]);
    assert_eq!(second.hashes, expected[2..4]);
    assert_eq!(last.hashes, expected[4..]);
    assert!(first.has_more && second.has_more && !last.has_more);
    drop(index_work);
    RUNTIME.lock().unwrap().take();
}

#[test]
fn pending_updates_resume_from_history_after_runtime_restart() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().to_string());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();
    rebuild(Vec::new()).unwrap();
    RUNTIME.lock().unwrap().take();
    let connection = crate::clipboard::db::db();
    connection.execute("INSERT INTO clipboard(hash,time,content,preview_content,item_type,source,app_source,app_icon_path,title_color,search_index,label) VALUES('pending',1,'crash recovery needle','crash recovery needle','Text','','Browser','','',0,0)", []).unwrap();

    resume_pending_updates().unwrap();
    assert_eq!(
        search_page("recovery needle", 0, 10).unwrap().hashes,
        vec!["pending"]
    );
    RUNTIME.lock().unwrap().take();
    let indexed: u8 = connection
        .query_row(
            "SELECT search_index FROM clipboard WHERE hash = 'pending'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 1);
    assert_eq!(
        search_page("recovery needle", 0, 10).unwrap().hashes,
        vec!["pending"]
    );
    RUNTIME.lock().unwrap().take();
}

#[test]
fn pending_deletion_and_recopy_do_not_resurrect_stale_index_entries() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().to_string());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();
    rebuild(Vec::new()).unwrap();
    let hash =
        crate::clipboard::capture_text_from_app("copy needle".to_string(), "Browser", "", false)
            .unwrap();
    RUNTIME.lock().unwrap().take();
    let index_work = ENGINE_LOCK.lock().unwrap();
    delete(&hash);
    assert!(search_page("needle", 0, 10).unwrap().hashes.is_empty());
    assert_eq!(
        crate::clipboard::capture_text_from_app("copy needle".to_string(), "Browser", "", false),
        Some(hash.clone())
    );
    assert_eq!(search_page("needle", 0, 10).unwrap().hashes, vec![hash]);
    drop(index_work);
    RUNTIME.lock().unwrap().take();
}

#[test]
fn rebuilt_index_returns_unicode_phrase_matches() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    rebuild(vec![
        (1, 1, "普通内容".to_string(), "other".to_string()),
        (2, 2, "需要迁移的中文内容".to_string(), "match".to_string()),
    ])
    .unwrap();

    assert_eq!(
        search_page("迁移的中文", 0, 10).unwrap().hashes,
        vec!["match"]
    );
    shutdown_runtime_for_tests();
}

#[test]
fn bulk_delete_removes_selected_documents_and_keeps_other_search_results() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    rebuild(vec![
        (1, 1, "cleanup needle".to_string(), "remove-a".to_string()),
        (2, 2, "cleanup needle".to_string(), "remove-b".to_string()),
        (3, 3, "cleanup needle".to_string(), "keep".to_string()),
    ])
    .unwrap();

    delete_many(&["remove-a", "remove-b"]);

    assert_eq!(search_page("needle", 0, 10).unwrap().hashes, vec!["keep"]);
    shutdown_runtime_for_tests();
}

#[test]
fn paged_search_preserves_time_and_id_order() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    rebuild(vec![
        (
            1,
            30,
            "needle".to_string(),
            "same-time-older-id".to_string(),
        ),
        (3, 20, "needle".to_string(), "older-time".to_string()),
        (
            2,
            30,
            "needle".to_string(),
            "same-time-newer-id".to_string(),
        ),
    ])
    .unwrap();

    let first = search_page("needle", 0, 2).unwrap();
    let second = search_page("needle", 2, 2).unwrap();

    assert_eq!(
        first.hashes,
        vec!["same-time-newer-id", "same-time-older-id"]
    );
    assert!(first.has_more);
    assert_eq!(second.hashes, vec!["older-time"]);
    assert!(!second.has_more);
    shutdown_runtime_for_tests();
}

#[test]
fn paged_search_bounds_broad_match_candidates() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    rebuild(
        (0..5_000)
            .map(|index| {
                (
                    index as u64,
                    index as u64,
                    "common needle".to_string(),
                    format!("match-{index}"),
                )
            })
            .collect(),
    )
    .unwrap();

    let started = std::time::Instant::now();
    let page = search_page("needle", 0, 400).unwrap();
    println!(
        "bounded broad search returned {} candidates in {}ms",
        page.hashes.len(),
        started.elapsed().as_millis()
    );

    assert_eq!(page.hashes.len(), 400);
    assert!(page.has_more);
    shutdown_runtime_for_tests();
}

#[test]
fn winui_regression_long_phrase_query_stays_fast_and_exact() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();

    let vocab = "const longSearchHeader = \"shared prefix\", (0123456789); abcdef-return finalizeSearchResult checksumValue_EXACT UNIQUE MIDDLE TOKEN alpha beta gamma ";
    let filler = vocab.repeat(10);
    let head = "const longSearchHeader = \"shared-prefix-0123456789-abcdef\"; ";
    let target_mid = "alpha-beta-gamma ".repeat(20) + "EXACT_UNIQUE_MIDDLE_TOKEN_9876543210 ";
    let decoy_mid = "alpha-beta-gamma ".repeat(20) + "DIFFERENT_MIDDLE_TOKEN_0000000000 ";
    let tail = "return finalizeSearchResult(longSearchHeader, checksumValue);";
    let needle = format!("{head}{target_mid}{tail}");
    assert!(needle.chars().count() > 400);

    let insert_doc = |id: u64, time: u64, hash: &str, text: String| {
        let conn = crate::clipboard::db::db();
        conn.execute(
            "INSERT INTO clipboard (item_type, content, preview_content, source, app_source, app_icon_path, title_color, icon, hash, time, label, search_index) VALUES (?1, ?2, '', '', '', '', '', '', ?3, ?4, 0, 1)",
            rusqlite::params!["Text", text, hash, time as i64],
        )
        .unwrap();
        (id, time, text, hash.to_string())
    };

    let mut docs = Vec::with_capacity(2_004);
    for idx in 1..=2_000_u64 {
        let padding = format!("common text block #{idx}: {head} gamma-beta-alpha {filler}");
        docs.push(insert_doc(idx, idx, &format!("noise-{idx}"), padding));
    }
    docs.push(insert_doc(
        2_001,
        2_001,
        "head-only-decoy",
        format!("{head}{filler}"),
    ));
    docs.push(insert_doc(
        2_002,
        2_002,
        "match-older",
        format!("prefix {needle} suffix"),
    ));
    docs.push(insert_doc(
        2_003,
        2_003,
        "head-tail-decoy",
        format!("{head}{decoy_mid}{tail}"),
    ));
    docs.push(insert_doc(2_004, 2_004, "match-newer", needle.clone()));
    rebuild(docs).unwrap();

    let started = std::time::Instant::now();
    let page0 = search_page(&needle, 0, 1).unwrap();
    let elapsed = started.elapsed();
    eprintln!(
        "LONG_PHRASE_SEARCH_BENCH chars={} ms={}",
        needle.chars().count(),
        elapsed.as_millis()
    );
    assert_eq!(page0.hashes, vec!["match-newer"]);
    assert!(page0.has_more);
    let page1 = search_page(&needle, 1, 2).unwrap();
    assert_eq!(page1.hashes, vec!["match-older"]);
    assert!(!page1.has_more);
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "long phrase query took {}ms (expected < 500ms)",
        elapsed.as_millis()
    );

    shutdown_runtime_for_tests();
}

#[test]
fn legacy_v2_search_index_rebuilds_to_v3_and_ranks_pinned_items_first() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();
    let dir = index_dir();
    fs::create_dir_all(&dir).unwrap();
    let mut legacy = Schema::builder();
    legacy.add_text_field("search_content", TEXT_OPTIONS.clone());
    legacy.add_u64_field("id", INDEXED | FAST);
    legacy.add_u64_field("time", FAST);
    legacy.add_text_field("hash", STRING | STORED);
    drop(Index::create_in_dir(&dir, legacy.build()).unwrap());
    fs::write(dir.join(LEGACY_INDEX_READY_MARKER), b"1").unwrap();
    assert!(!is_ready());

    crate::clipboard::db::db().execute_batch(
        "INSERT INTO clipboard(id,hash,time,content,item_type,search_index,title_color,pinned,pinned_at)
         VALUES (1,'pinned-older-pin',100,'pin needle target','Text',1,'',1,5000),
                (2,'pinned-newer-pin',200,'pin needle target','Text',1,'',1,8000),
                (3,'unpinned-newest',9000,'pin needle target','Text',1,'',0,0);",
    ).unwrap();
    let matches = crate::clipboard::search("pin needle", 0, 0, 10, "__all").unwrap();
    assert_eq!(matches.list[0].hash, "pinned-newer-pin");
    assert!(is_ready());
    assert!(current_active_dir()
        .expect("v3 active generation directory should exist")
        .join(INDEX_READY_MARKER)
        .is_file());
    assert!(!dir.join(LEGACY_INDEX_READY_MARKER).exists());

    let page = search_page("pin needle", 0, 10).unwrap();
    assert_eq!(
        page.hashes,
        vec!["pinned-newer-pin", "pinned-older-pin", "unpinned-newest"]
    );

    crate::clipboard::set_pin("unpinned-newest", true).unwrap();
    let updated = search_page("pin needle", 0, 10).unwrap();
    assert_eq!(
        updated.hashes,
        vec!["unpinned-newest", "pinned-newer-pin", "pinned-older-pin"]
    );
    shutdown_runtime_for_tests();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
}

#[test]
fn rebuild_does_not_hold_runtime_lock_and_block_is_ready() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    rebuild(vec![(1, 1, "seed doc".to_string(), "seed".to_string())]).unwrap();

    // 占住 ENGINE_LOCK 模拟 index_worker 正在耗时执行 Rebuild，使 rebuild_entries 停在 receiver.recv()。
    let engine_lock = ENGINE_LOCK.lock().unwrap();
    let rebuild_handle = thread::spawn(|| {
        rebuild(vec![(
            2,
            2,
            "rebuilt doc".to_string(),
            "rebuilt".to_string(),
        )])
    });

    // 给重建线程足够时间发送 IndexCommand::Rebuild 并进入等待状态。
    thread::sleep(Duration::from_millis(80));

    let (tx, rx) = mpsc::channel();
    let probe = thread::spawn(move || {
        let ready = is_ready();
        let _ = tx.send(ready);
    });

    let is_ready_result = rx.recv_timeout(Duration::from_millis(300));
    drop(engine_lock);
    let _ = probe.join();
    rebuild_handle
        .join()
        .expect("rebuild thread joined")
        .expect("rebuild succeeded");

    assert!(
        is_ready_result.is_ok(),
        "索引重建期间 is_ready() 不应被全局 RUNTIME 锁阻塞导致超时"
    );
    assert_eq!(
        search_page("rebuilt doc", 0, 10).unwrap().hashes,
        vec!["rebuilt"]
    );
    shutdown_runtime_for_tests();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
}

#[test]
fn rebuild_self_heals_when_ready_marker_lost_or_worker_channel_corrupted() {
    let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());

    rebuild(vec![(
        1,
        1,
        "before failure".to_string(),
        "old".to_string(),
    )])
    .unwrap();
    assert!(is_ready());

    // 模拟运行期故障：ready marker 丢失且同路径 IndexRuntime 仍在内存中，但后台 worker channel 已退出/断开。
    invalidate();
    assert!(!is_ready());
    {
        let mut runtime = RUNTIME.lock().unwrap();
        let active = runtime
            .as_mut()
            .expect("runtime still cached for same path");
        active.sender.take();
        if let Some(worker) = active.worker.take() {
            let _ = worker.join();
        }
    }
    // 破坏当前活跃世代目录的 meta.json 模拟索引磁盘损坏。
    let active_dir = current_active_dir().expect("active generation dir should exist");
    fs::write(active_dir.join("meta.json"), b"{corrupted tantivy metadata").unwrap();

    // 再次触发重建应自动释放旧 runtime、清理损坏目录并自愈成功。
    rebuild(vec![(
        2,
        2,
        "healed needle".to_string(),
        "healed".to_string(),
    )])
    .expect("rebuild should self-heal corrupted runtime and index directory");
    assert!(is_ready());
    assert_eq!(
        search_page("healed needle", 0, 10).unwrap().hashes,
        vec!["healed"]
    );
    shutdown_runtime_for_tests();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
}

#[test]
fn generation_swap_rebuilds_while_old_files_are_locked_and_cleans_up_later() {
    let _guard = crate::TEST_APP_DATA_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    shutdown_runtime_for_tests();

    rebuild(vec![(
        1,
        10,
        "alpha generation needle".to_string(),
        "alpha".to_string(),
    )])
    .unwrap();
    let root = index_dir();
    let active_pointer = root.join("active-generation");
    assert!(
        active_pointer.is_file(),
        "重建后应在根目录写入 active-generation 活跃世代指针"
    );
    let first_gen = fs::read_to_string(&active_pointer)
        .unwrap()
        .trim()
        .to_string();
    let first_gen_dir = root.join(&first_gen);
    assert!(first_gen.starts_with("gen-"));
    assert!(first_gen_dir.is_dir());

    // 持有一个正在进行的只读 SearchSession，并额外独占锁住旧世代目录里的 meta.json，模拟 Windows 句柄占用。
    let old_session = start_search("alpha").unwrap();
    let locked_meta = {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(first_gen_dir.join("meta.json"))
                .unwrap()
        }
        #[cfg(not(windows))]
        {
            fs::File::open(first_gen_dir.join("meta.json")).unwrap()
        }
    };

    invalidate();
    assert!(!is_ready());
    rebuild(vec![(
        2,
        20,
        "beta generation needle".to_string(),
        "beta".to_string(),
    )])
    .expect("旧世代文件句柄占用时，蓝绿新世代重建仍必须成功");

    let second_gen = fs::read_to_string(&active_pointer)
        .unwrap()
        .trim()
        .to_string();
    assert_ne!(first_gen, second_gen, "重建应切到全新世代目录");
    assert!(is_ready());
    assert_eq!(
        search_page("beta generation", 0, 10).unwrap().hashes,
        vec!["beta"]
    );
    assert_eq!(
        old_session.search_page(0, 10).unwrap().hashes,
        vec!["alpha"]
    );

    // 释放旧会话与文件句柄后，重启 runtime 打开活跃世代时应自动扫除遗留旧世代目录。
    drop(locked_meta);
    drop(old_session);
    shutdown_runtime_for_tests();
    assert_eq!(
        search_page("beta generation", 0, 10).unwrap().hashes,
        vec!["beta"]
    );
    assert!(
        !first_gen_dir.exists(),
        "释放旧句柄后下次启动打开索引应自动扫除历史非活跃世代目录"
    );

    // 后续重建继续切换到全新世代并清理上一个非活跃世代。
    let second_gen_dir = root.join(&second_gen);
    rebuild(vec![(
        3,
        30,
        "gamma generation needle".to_string(),
        "gamma".to_string(),
    )])
    .unwrap();
    assert!(
        !second_gen_dir.exists(),
        "后续重建应清理上一个非活跃世代目录"
    );
    assert_eq!(
        search_page("gamma generation", 0, 10).unwrap().hashes,
        vec!["gamma"]
    );

    shutdown_runtime_for_tests();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
}

#[test]
fn ensure_rebuilt_if_needed_skips_loader_when_already_ready_or_cancelled() {
    use std::sync::atomic::AtomicUsize;

    let _guard = crate::TEST_APP_DATA_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    shutdown_runtime_for_tests();
    invalidate();

    let loads = AtomicUsize::new(0);
    let cancelled = ensure_rebuilt_if_needed(
        || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        },
        || false,
    )
    .unwrap();
    assert_eq!(cancelled, EnsureReadyOutcome::Cancelled);
    assert_eq!(loads.load(Ordering::SeqCst), 0);

    let rebuilt = ensure_rebuilt_if_needed(
        || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(vec![RebuildDocument {
                id: 1,
                time: 10,
                pinned: false,
                pinned_at: 0,
                content: "dcl single load needle".to_string(),
                hash: "dcl-1".to_string(),
            }])
        },
        || true,
    )
    .unwrap();
    assert_eq!(rebuilt, EnsureReadyOutcome::Rebuilt);
    assert_eq!(loads.load(Ordering::SeqCst), 1);

    let already = ensure_rebuilt_if_needed(
        || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        },
        || true,
    )
    .unwrap();
    assert_eq!(already, EnsureReadyOutcome::AlreadyReady);
    assert_eq!(
        loads.load(Ordering::SeqCst),
        1,
        "索引已就绪时不应再次调用 load_documents"
    );
    assert_eq!(
        search_page("dcl single load", 0, 10).unwrap().hashes,
        vec!["dcl-1"]
    );

    shutdown_runtime_for_tests();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
}

#[test]
fn legacy_flat_v3_index_is_readable_without_rebuild_and_migrates_on_rebuild() {
    let _guard = crate::TEST_APP_DATA_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    shutdown_runtime_for_tests();
    reset_rebuild_executions_for_tests();

    // 构造旧版平铺在 search/ 根目录的 v3 索引（无 active-generation 文件）。
    let root = index_dir();
    fs::create_dir_all(&root).unwrap();
    {
        let index = get_or_create_index(&root).unwrap();
        let mut writer = index.writer_with_num_threads(1, 50_000_000).unwrap();
        add_document(
            &writer,
            &SearchDocument {
                content: "legacy flat index needle".to_string(),
                hash: "legacy-flat".to_string(),
                id: 1,
                time: 100,
                pinned: 0,
                pinned_at: 0,
            },
        )
        .unwrap();
        writer.commit().unwrap();
    }
    fs::write(root.join(INDEX_READY_MARKER), b"1").unwrap();

    assert!(is_ready(), "旧版平铺 v3 索引应直接判为就绪");
    assert_eq!(
        search_page("legacy flat", 0, 10).unwrap().hashes,
        vec!["legacy-flat"]
    );
    assert_eq!(
        rebuild_executions_for_tests(),
        0,
        "读取旧版平铺索引不应触发重建"
    );

    // 显式重建后应自动切换到世代目录结构，并清理根目录旧平铺标记。
    rebuild(vec![(
        2,
        200,
        "migrated generation needle".to_string(),
        "migrated".to_string(),
    )])
    .unwrap();
    let active_pointer = root.join("active-generation");
    assert!(active_pointer.is_file());
    let active_gen = fs::read_to_string(&active_pointer)
        .unwrap()
        .trim()
        .to_string();
    assert!(active_gen.starts_with("gen-"));
    assert!(root.join(&active_gen).join(INDEX_READY_MARKER).is_file());
    assert!(!root.join(INDEX_READY_MARKER).exists());
    assert_eq!(
        search_page("migrated generation", 0, 10).unwrap().hashes,
        vec!["migrated"]
    );

    shutdown_runtime_for_tests();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
}

#[test]
fn incremental_commit_retries_transient_permission_denied_and_fails_cleanly_after_exhaustion() {
    let _guard = crate::TEST_APP_DATA_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let temp_dir = tempfile::tempdir().unwrap();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
        Some(temp_dir.path().to_string_lossy().to_string());
    crate::config::save(crate::config::Config::default());
    crate::clipboard::db::init();
    shutdown_runtime_for_tests();
    rebuild(Vec::new()).unwrap();

    // 场景 1：注入 2 次瞬时 PermissionDenied，重试后应成功提交、不删除就绪标记且数据可搜。
    TEST_INJECT_COMMIT_FAILURES.store(2, Ordering::SeqCst);
    let hash_ok = crate::clipboard::capture_text_from_app(
        "transient retry needle".to_string(),
        "Browser",
        "",
        false,
    )
    .unwrap();
    // 优雅关闭 runtime 以等待后台 worker 刷完本批提交。
    shutdown_runtime_for_tests();
    assert_eq!(TEST_INJECT_COMMIT_FAILURES.load(Ordering::SeqCst), 0);
    assert!(
        is_ready(),
        "瞬时 PermissionDenied 退避重试成功后不应删除就绪标记"
    );
    assert_eq!(
        search_page("transient retry", 0, 10).unwrap().hashes,
        vec![hash_ok.clone()]
    );
    let indexed: u8 = crate::clipboard::db::db()
        .query_row(
            "SELECT search_index FROM clipboard WHERE hash = ?1",
            [&hash_ok],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 1);

    // 场景 2：注入连续 10 次 PermissionDenied（超过重试上限），应失效标记并重置损坏的 runtime。
    TEST_INJECT_COMMIT_FAILURES.store(10, Ordering::SeqCst);
    let _hash_fail = crate::clipboard::capture_text_from_app(
        "exhausted retry needle".to_string(),
        "Browser",
        "",
        false,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while is_ready() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    TEST_INJECT_COMMIT_FAILURES.store(0, Ordering::SeqCst);
    assert!(!is_ready(), "重试全部耗尽后应删除就绪标记触发后续自愈");
    assert!(
        RUNTIME.lock().unwrap().is_none(),
        "连续失败后应从内存重置损坏的 IndexRuntime/writer"
    );

    shutdown_runtime_for_tests();
    *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = None;
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CharTokenizer;

pub struct CharTokenStream<'a> {
    char_indices: Chars<'a>,
    token: Token,
    offset: usize,
}

impl Tokenizer for CharTokenizer {
    type TokenStream<'a> = CharTokenStream<'a>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> CharTokenStream<'a> {
        CharTokenStream {
            char_indices: text.chars(),
            token: Token {
                offset_from: 0,
                offset_to: 0,
                position: 0,
                text: "".to_string(),
                position_length: 1,
            },
            offset: 0,
        }
    }
}

impl<'a> TokenStream for CharTokenStream<'a> {
    fn advance(&mut self) -> bool {
        if let Some(ch) = self.char_indices.next() {
            self.token.offset_from = self.offset;
            self.token.offset_to = self.offset + 1;
            self.token.position = self.offset;
            self.token.text = ch.to_string();
            self.offset += 1;
            true
        } else {
            false
        }
    }

    fn token(&self) -> &Token {
        &self.token
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.token
    }
}
