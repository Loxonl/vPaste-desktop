use std::collections::HashMap;
use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use clipboard_win::formats;
use clipboard_win::formats::{CF_DIB, CF_DIBV5};
use clipboard_win::get;
use clipboard_win::is_format_avail;
use log::{error, info, warn};
use tauri::{AppHandle, Emitter};

use super::capture_monitor::{self, CaptureMonitor};
use super::diagnostics::{self, ReadTrace};
use crate::clipboard;
use crate::clipboard::windows::image_convert;
use crate::clipboard::windows_app_source::{
    ignores_app, is_vpaste_app_source, source_name_for_exe,
};
use crate::config;
use crate::{
    CLIPBOARD_IGNORE_CHANGES_UNTIL, CLIPBOARD_IGNORE_NEXT_CHANGE, CLIPBOARD_INTERNAL_MARKER,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

const INTERNAL_CLIPBOARD_MARKER_BYTES: usize = 16;

const READ_ATTEMPTS: usize = 10;
const INITIAL_RETRY_DELAY_MS: u64 = 8;
const MAX_RETRY_DELAY_MS: u64 = 40;
// QQ can publish Unicode text first, then HTML for the same copy 10–22ms later.
// Keep both raw captures; only delay finalizing a plain-text candidate briefly.
const TEXT_FORMAT_COMPLETION_GRACE: Duration = Duration::from_millis(50);
// Linked Chrome selections have been observed to publish HTML as late as 86 ms
// after the plain update. Keep the existing shorter deadline for other apps.
const CHROME_TEXT_FORMAT_COMPLETION_GRACE: Duration = Duration::from_millis(100);
const MAX_BUFFERED_CAPTURE_BYTES: usize = crate::clipboard_budget::BUFFERED_BYTES;
const MAX_BUFFERED_CAPTURES: usize = 128;
pub(crate) const VPASTE_INTERNAL_CLIPBOARD_FORMAT: &str = "vPaste Internal Clipboard";

static APP_SOURCE_CACHE: OnceLock<Mutex<HashMap<String, AppSource>>> = OnceLock::new();
static CAPTURE_COMPLETION: Mutex<Option<CaptureCompletion>> = Mutex::new(None);
static LATEST_CAPTURE_SEQUENCE: AtomicU32 = AtomicU32::new(0);

struct CaptureCompletion {
    sequence: u32,
    result: Result<Option<String>, String>,
}

impl CaptureCompletion {
    fn result_for(&self, sequence: u32) -> Option<Result<Option<String>, String>> {
        (sequence != 0 && self.sequence == sequence).then(|| self.result.clone())
    }
}

fn complete_capture(sequence: u32, result: Result<Option<String>, String>) {
    let mut completion = CAPTURE_COMPLETION
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    if LATEST_CAPTURE_SEQUENCE.load(Ordering::SeqCst) != sequence {
        drop(completion);
        ReadTrace::new(sequence, 0).event("capture_completion_superseded", false, None);
        return;
    }
    *completion = Some(CaptureCompletion { sequence, result });
    drop(completion);
    ReadTrace::new(sequence, 0).event("capture_completed", false, None);
}

fn retained_capture_result(
    result: Result<Option<String>, String>,
    history: &rusqlite::Connection,
) -> Result<Option<String>, String> {
    let Some(hash) = result? else {
        return Ok(None);
    };
    // Capture completion outlives history deletion/cleanup while the OS clipboard
    // sequence stays unchanged. Only require records that are still retained.
    let retained: bool = history
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM clipboard WHERE hash = ?1)",
            [&hash],
            |row| row.get(0),
        )
        .map_err(|err| err.to_string())?;
    Ok(retained.then_some(hash))
}

pub(crate) fn wait_for_capture() -> Result<Option<String>, String> {
    let started = Instant::now();
    let mut requested_sequence = None;
    loop {
        let sequence = clipboard_sequence_number();
        if sequence == 0 {
            return Err("Could not verify the current clipboard sequence".into());
        }
        let completed = CAPTURE_COMPLETION
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .and_then(|completion| completion.result_for(sequence));
        if let Some(result) = completed {
            if matches!(&result, Ok(Some(_))) {
                let conn = clipboard::db::try_db()
                    .map_err(|err| format!("Failed to open history database: {err}"))?;
                return retained_capture_result(result, &conn);
            }
            return result;
        }
        if started.elapsed() >= Duration::from_secs(3) {
            diagnostics::capture_wait_timeout(
                sequence,
                LATEST_CAPTURE_SEQUENCE.load(Ordering::SeqCst),
                CAPTURE_COMPLETION
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .as_ref()
                    .map(|completion| completion.sequence),
            );
            return Err(
                "Clipboard capture timed out; select an item explicitly to paste history".into(),
            );
        }
        // Delayed rendering can advance the sequence without another monitor
        // notification. Request one fresh capture on the existing reader thread;
        // do not duplicate an already-pending capture or read on the UI thread.
        if LATEST_CAPTURE_SEQUENCE.load(Ordering::SeqCst) != sequence
            && requested_sequence != Some(sequence)
            && capture_monitor::request_capture()
        {
            requested_sequence = Some(sequence);
            ReadTrace::new(sequence, 0).event("capture_requested", false, None);
        }
        thread::sleep(Duration::from_millis(16));
    }
}

#[derive(Clone, Debug, Default)]
struct AppSource {
    name: String,
    icon_path: String,
    exe_path: PathBuf,
}

#[derive(Default)]
struct ClipboardSnapshot {
    sequence: u32,
    /// 记录采集启动时的暂停代次，用于 worker 入库前复核跨暂停/恢复切换。
    pause_generation: u64,
    context: Option<clipboard::CaptureContext>,
    app_source: AppSource,
    ownerless_foreground_exe: Option<PathBuf>,
    text: Option<String>,
    html: Option<Vec<u8>>,
    rtf: Option<Vec<u8>>,
    png: Option<Vec<u8>>,
    gif: Option<Vec<u8>>,
    dib_v5: Option<Vec<u8>>,
    dib: Option<Vec<u8>>,
    files: Option<Vec<String>>,
    degraded_formats: Vec<&'static str>,
}

impl ClipboardSnapshot {
    fn text_completion_grace(&self) -> Duration {
        if is_chrome_source(&self.app_source.exe_path)
            || self
                .ownerless_foreground_exe
                .as_deref()
                .is_some_and(is_chrome_source)
        {
            CHROME_TEXT_FORMAT_COMPLETION_GRACE
        } else {
            TEXT_FORMAT_COMPLETION_GRACE
        }
    }

    fn is_plain_text_candidate(&self) -> bool {
        self.text.as_ref().is_some_and(|text| !text.is_empty())
            && self.html.is_none()
            && self.rtf.is_none()
            && self.png.is_none()
            && self.gif.is_none()
            && self.dib_v5.is_none()
            && self.dib.is_none()
            && self.files.is_none()
    }

    fn is_rich_completion_of(&self, earlier: &Self) -> bool {
        let (Some(current), Some(previous)) = (self.context, earlier.context) else {
            return false;
        };
        let same_source = self.app_source.name == earlier.app_source.name
            && self.app_source.exe_path == earlier.app_source.exe_path;
        // If the plain phase had no clipboard owner, only a later, actual
        // clipboard owner from the same executable may confirm the hint.
        let owner_confirms_hint = earlier.app_source.name.is_empty()
            && earlier.ownerless_foreground_exe.as_deref()
                == Some(self.app_source.exe_path.as_path());
        earlier.is_plain_text_candidate()
            && self.pause_generation == earlier.pause_generation
            && (self.html.is_some() || self.rtf.is_some())
            && self.gif.is_none()
            && self.files.is_none()
            && !self.app_source.name.is_empty()
            && (same_source || owner_confirms_hint)
            && current.queue_epoch == previous.queue_epoch
            && current
                .time
                .checked_sub(previous.time)
                .is_some_and(|gap| gap <= earlier.text_completion_grace().as_millis() as u64)
            && (self.text == earlier.text
                || (is_chrome_source(&self.app_source.exe_path)
                    && earlier
                        .text
                        .as_deref()
                        .zip(self.html.as_deref())
                        .is_some_and(|(plain, html)| chrome_html_selection_matches(plain, html))))
    }

    fn byte_size(&self) -> usize {
        [
            self.html.as_ref(),
            self.rtf.as_ref(),
            self.png.as_ref(),
            self.gif.as_ref(),
            self.dib_v5.as_ref(),
            self.dib.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(Vec::len)
        .sum::<usize>()
        .saturating_add(self.text.as_ref().map(String::len).unwrap_or(0))
        .saturating_add(
            self.files
                .as_ref()
                .map(|files| files.iter().map(String::len).sum())
                .unwrap_or(0),
        )
    }
}

fn is_chrome_source(executable: &Path) -> bool {
    executable
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("chrome.exe"))
}

fn chrome_html_selection_matches(plain: &str, html: &[u8]) -> bool {
    // Chrome may serialize the plain and HTML representations differently
    // (e.g. block separators or added text in CF_UNICODETEXT). Require the
    // entire first update to match the HTML fragment without erasing word
    // boundaries inside a text node. Inline formatting can split one word.
    if clipboard::is_semantically_blank_text(plain) {
        return false;
    }
    let selection = scraper::Html::parse_fragment(&cf_html_fragment(html));
    let root = selection.root_element();
    root.text()
        .flat_map(str::split_whitespace)
        .eq(plain.split_whitespace())
        || root
            .text()
            .collect::<String>()
            .split_whitespace()
            .eq(plain.split_whitespace())
}

struct BufferedSnapshot {
    snapshot: ClipboardSnapshot,
    captured_at: Instant,
    byte_size: usize,
    buffered_bytes: Arc<Mutex<usize>>,
}

impl Drop for BufferedSnapshot {
    fn drop(&mut self) {
        *self.buffered_bytes.lock().unwrap() -= self.byte_size;
    }
}

fn buffer_snapshot(
    snapshot: ClipboardSnapshot,
    sender: &mpsc::SyncSender<BufferedSnapshot>,
    buffered_bytes: &Arc<Mutex<usize>>,
) -> Result<(), String> {
    let byte_size = snapshot.byte_size();
    let mut bytes = buffered_bytes.lock().unwrap();
    if bytes.saturating_add(byte_size) > MAX_BUFFERED_CAPTURE_BYTES {
        return Err(crate::language::translate_current(
            "Clipboard processing buffer is full. Try copying again shortly.",
        ));
    }
    *bytes += byte_size;
    drop(bytes);
    sender
        .try_send(BufferedSnapshot {
            snapshot,
            captured_at: Instant::now(),
            byte_size,
            buffered_bytes: buffered_bytes.clone(),
        })
        .map_err(|_| {
            crate::language::translate_current(
                "Clipboard processing buffer is full. Try copying again shortly.",
            )
        })
}

fn next_buffered_snapshot(
    receiver: &mpsc::Receiver<BufferedSnapshot>,
    pending: &mut Option<BufferedSnapshot>,
) -> Option<BufferedSnapshot> {
    let first = pending.take().or_else(|| receiver.recv().ok())?;
    if !first.snapshot.is_plain_text_candidate() {
        return Some(first);
    }
    // An already-buffered follow-up must still be inspected after a slow earlier
    // item. The deadline only limits waiting for an event that has not arrived.
    let remaining = first
        .snapshot
        .text_completion_grace()
        .saturating_sub(first.captured_at.elapsed());
    let Ok(mut next) = receiver.recv_timeout(remaining) else {
        return Some(first);
    };
    if next.snapshot.is_rich_completion_of(&first.snapshot) {
        info!(
            "coalesced clipboard text format phases: sequence {} -> {}",
            first.snapshot.sequence, next.snapshot.sequence
        );
        next.snapshot.context.as_mut().unwrap().time = first.snapshot.context.unwrap().time;
        Some(next)
    } else {
        // Never discard a different copy, even if it arrived inside the grace period.
        *pending = Some(next);
        Some(first)
    }
}

#[derive(Default)]
struct ClipboardSequenceDeduper {
    last_processed: Option<u32>,
}

impl ClipboardSequenceDeduper {
    fn should_process(&mut self, sequence: u32) -> bool {
        if sequence == 0 {
            return true;
        }
        if self.last_processed == Some(sequence) {
            return false;
        }
        self.last_processed = Some(sequence);
        true
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn should_skip_internal_clipboard_change() -> bool {
    CLIPBOARD_IGNORE_NEXT_CHANGE.swap(false, Ordering::SeqCst)
}

fn is_internal_clipboard_window_active() -> bool {
    now_millis() < CLIPBOARD_IGNORE_CHANGES_UNTIL.load(Ordering::SeqCst)
}

fn is_ignored_app_source(app_source: &str) -> bool {
    ignores_app(&config::get().ignored_app_sources, app_source)
}

/// 统一校验快照在 worker 入库前是否仍处于同一未暂停代次；若已失效则跳过图标解析与写库。
fn should_commit_windows_snapshot(snapshot: &ClipboardSnapshot) -> bool {
    crate::history_pause::is_windows_capture_valid(snapshot.sequence, snapshot.pause_generation)
}

pub fn start(app: AppHandle) {
    thread::spawn(move || {
        if diagnostics::enabled() {
            info!("clipboard_diag detailed Windows capture diagnostics enabled; payload content is not logged");
        }
        let mut monitor = match CaptureMonitor::new() {
            Ok(monitor) => monitor,
            Err(err) => {
                error!("failed to start clipboard monitor: {:?}", err);
                return;
            }
        };
        let (sender, receiver) = mpsc::sync_channel::<BufferedSnapshot>(MAX_BUFFERED_CAPTURES);
        let buffered_bytes = Arc::new(Mutex::new(0));
        let worker_app = app.clone();
        thread::spawn(move || {
            let mut pending = None;
            while let Some(mut buffered) = next_buffered_snapshot(&receiver, &mut pending) {
                let snapshot = &mut buffered.snapshot;
                let sequence = snapshot.sequence;
                let epoch = snapshot.context.unwrap().queue_epoch;
                // 入库与图标提取前最终核验暂停代次与恢复基准，避免跨暂停边界补采落盘。
                if !should_commit_windows_snapshot(snapshot) {
                    complete_capture(sequence, Ok(None));
                    info!(
                        "skip clipboard snapshot superseded by pause transition sequence={}",
                        sequence
                    );
                    continue;
                }
                let started = Instant::now();
                if diagnostics::enabled() {
                    info!(
                        "clipboard_diag stage=parse_snapshot sequence={} text_bytes={} html_bytes={} rtf_bytes={} png_bytes={} gif_bytes={} dib_v5_bytes={} dib_bytes={} file_count={}",
                        sequence,
                        snapshot.text.as_ref().map(String::len).unwrap_or(0),
                        snapshot.html.as_ref().map(Vec::len).unwrap_or(0),
                        snapshot.rtf.as_ref().map(Vec::len).unwrap_or(0),
                        snapshot.png.as_ref().map(Vec::len).unwrap_or(0),
                        snapshot.gif.as_ref().map(Vec::len).unwrap_or(0),
                        snapshot.dib_v5.as_ref().map(Vec::len).unwrap_or(0),
                        snapshot.dib.as_ref().map(Vec::len).unwrap_or(0),
                        snapshot.files.as_ref().map(Vec::len).unwrap_or(0),
                    );
                }
                resolve_app_source_icon(&mut snapshot.app_source);
                let result = parse_snapshot(snapshot);
                complete_capture(sequence, result.clone());
                info!(
                    "clipboard snapshot processed in {}ms sequence={} outcome={}",
                    started.elapsed().as_millis(),
                    sequence,
                    match &result {
                        Ok(Some(_)) => "captured",
                        Ok(None) => "ignored",
                        Err(_) => "failed",
                    }
                );
                if let Err(err) = &result {
                    error!("failed to process clipboard snapshot: {err}");
                    if crate::clipboard_budget::is_limit_error(err) {
                        let _ = worker_app.emit("clipboard-capture-rejected", ());
                    }
                }
                if epoch.is_some_and(|epoch| {
                    crate::paste_queue::is_active()
                        && crate::paste_queue::activation_epoch() == epoch
                }) {
                    if let Err(err) = &result {
                        crate::paste_queue::set_error(None, err.clone());
                    }
                    crate::paste_queue::emit_state(&worker_app);
                }
                if let Ok(Some(hash)) = result {
                    info!("captured clipboard hash: {hash}");
                    if let Err(err) = worker_app.emit("listen_new_clipboard", "") {
                        error!("failed to emit clipboard refresh event: {err}");
                    }
                }
            }
        });
        let mut sequence_deduper = ClipboardSequenceDeduper::default();
        LATEST_CAPTURE_SEQUENCE.store(clipboard_sequence_number(), Ordering::SeqCst);
        complete_capture(clipboard_sequence_number(), Ok(None));

        while matches!(monitor.recv(), Ok(true)) {
            let mut sequence = clipboard_sequence_number();
            if !sequence_deduper.should_process(sequence) {
                info!("skip duplicate clipboard sequence {}", sequence);
                continue;
            }
            LATEST_CAPTURE_SEQUENCE.store(sequence, Ordering::SeqCst);
            let Some(pause_generation) = crate::history_pause::begin_windows_capture(sequence)
            else {
                complete_capture(sequence, Ok(None));
                continue;
            };
            let start = Instant::now();
            let mut context = clipboard::CaptureContext::from(crate::paste_queue::is_active());
            let snapshot_result =
                read_snapshot_with_retry(&monitor, &mut sequence, &mut context, pause_generation);
            sequence_deduper.last_processed = Some(sequence);
            let result = match snapshot_result {
                Ok(Some(snapshot)) => {
                    let sequence = snapshot.sequence;
                    sequence_deduper.last_processed = Some(sequence);
                    LATEST_CAPTURE_SEQUENCE.store(sequence, Ordering::SeqCst);
                    if !should_commit_windows_snapshot(&snapshot) {
                        complete_capture(sequence, Ok(None));
                        Ok(())
                    } else {
                        info!(
                            "clipboard snapshot read in {}ms",
                            start.elapsed().as_millis()
                        );
                        buffer_snapshot(snapshot, &sender, &buffered_bytes)
                    }
                }
                Ok(None) => {
                    // 确保换序后因暂停/基准提前中止时同步推进最新序列号并完结等待方。
                    LATEST_CAPTURE_SEQUENCE.store(sequence, Ordering::SeqCst);
                    complete_capture(sequence, Ok(None));
                    Ok(())
                }
                Err(err) => Err(err),
            };
            if let Err(err) = result {
                complete_capture(
                    LATEST_CAPTURE_SEQUENCE.load(Ordering::SeqCst),
                    Err(err.clone()),
                );
                error!("failed to capture clipboard snapshot: {err}");
                if crate::clipboard_budget::is_limit_error(&err) {
                    let _ = app.emit("clipboard-capture-rejected", ());
                }
                if context.queue_epoch.is_some_and(|epoch| {
                    crate::paste_queue::is_active()
                        && crate::paste_queue::activation_epoch() == epoch
                }) {
                    crate::paste_queue::set_error(None, err);
                    let app = app.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        crate::paste_queue::emit_state(&app)
                    });
                }
            }
        }
    });
}

const ZERO_FORMAT_DEGRADE_AFTER_FAILURES: usize = 3;
const MAX_TOTAL_READ_ATTEMPTS: usize = 12;

#[derive(Default)]
struct ZeroFailureTracker {
    counts: std::collections::HashMap<&'static str, usize>,
    is_final_attempt: bool,
}

impl ZeroFailureTracker {
    fn reset(&mut self) {
        self.counts.clear();
    }

    fn record_success(&mut self, name: &'static str) {
        self.counts.remove(name);
    }

    fn should_degrade_zero(&mut self, name: &'static str) -> bool {
        let prior = self.counts.get(name).copied().unwrap_or(0);
        // 严禁任何格式在同代首次遇 Native(0) 时降级（即使已到达最终硬上限）。
        if prior == 0 {
            self.counts.insert(name, 1);
            return false;
        }
        if prior >= ZERO_FORMAT_DEGRADE_AFTER_FAILURES || (self.is_final_attempt && prior >= 2) {
            return true;
        }
        self.counts.insert(name, prior + 1);
        false
    }
}

fn read_snapshot_with_retry(
    monitor: &CaptureMonitor,
    sequence: &mut u32,
    context: &mut clipboard::CaptureContext,
    pause_generation: u64,
) -> Result<Option<ClipboardSnapshot>, String> {
    retry_snapshot_read_with_pause_guard(
        sequence,
        context,
        || {
            (
                clipboard_sequence_number(),
                clipboard::CaptureContext::from(crate::paste_queue::is_active()),
            )
        },
        |seq| crate::history_pause::is_windows_capture_valid(seq, pause_generation),
        |sequence, attempt, zero_tracker, context, trace| {
            LATEST_CAPTURE_SEQUENCE.store(sequence, Ordering::SeqCst);
            read_snapshot(
                monitor,
                sequence,
                pause_generation,
                !zero_tracker.is_final_attempt && attempt < READ_ATTEMPTS,
                zero_tracker,
                context,
                trace,
            )
        },
        thread::sleep,
    )
}

#[cfg(test)]
fn retry_snapshot_read(
    sequence: &mut u32,
    context: &mut clipboard::CaptureContext,
    current_copy: impl FnMut() -> (u32, clipboard::CaptureContext),
    read: impl FnMut(
        u32,
        usize,
        &mut ZeroFailureTracker,
        clipboard::CaptureContext,
        &ReadTrace,
    ) -> Result<Option<ClipboardSnapshot>, String>,
    wait: impl FnMut(Duration),
) -> Result<Option<ClipboardSnapshot>, String> {
    retry_snapshot_read_with_pause_guard(sequence, context, current_copy, |_| true, read, wait)
}

fn retry_snapshot_read_with_pause_guard(
    sequence: &mut u32,
    context: &mut clipboard::CaptureContext,
    mut current_copy: impl FnMut() -> (u32, clipboard::CaptureContext),
    mut can_capture: impl FnMut(u32) -> bool,
    mut read: impl FnMut(
        u32,
        usize,
        &mut ZeroFailureTracker,
        clipboard::CaptureContext,
        &ReadTrace,
    ) -> Result<Option<ClipboardSnapshot>, String>,
    mut wait: impl FnMut(Duration),
) -> Result<Option<ClipboardSnapshot>, String> {
    // 同代按格式独立统计 Native(0) 失败次数，换代立即清零；仅临界换代允许最多续命至硬上限 12。
    let mut same_sequence_attempt = 0usize;
    let mut max_attempts = READ_ATTEMPTS;
    let mut zero_tracker = ZeroFailureTracker::default();
    let mut attempt = 0usize;
    while attempt < max_attempts {
        let (current_sequence, current_context) = current_copy();
        if current_sequence != *sequence {
            // A failed attempt owns no snapshot. Start a fresh read of the
            // latest copy instead of mistaking delayed rendering for a reason
            // to abandon capture. Never combine fields across attempts or
            // carry an old copy's timestamp/queue session into its successor.
            ReadTrace::new(*sequence, attempt + 1).event("sequence_catch_up", false, None);
            *sequence = current_sequence;
            *context = current_context;
            same_sequence_attempt = 0;
            zero_tracker.reset();
        }
        // 每次重试及换序追赶前均复核暂停状态、代次与恢复基准，防止暂停期间的新复制被顺带补采。
        if !can_capture(*sequence) {
            ReadTrace::new(*sequence, attempt + 1).event("skip_pause_transition", false, None);
            return Ok(None);
        }
        same_sequence_attempt += 1;
        if attempt + 1 == max_attempts
            && same_sequence_attempt == 1
            && max_attempts < MAX_TOTAL_READ_ATTEMPTS
        {
            max_attempts += 1;
        }
        zero_tracker.is_final_attempt = attempt + 1 == max_attempts;
        let trace = ReadTrace::new(*sequence, attempt + 1);
        trace.event("attempt_begin", false, None);
        match read(*sequence, attempt + 1, &mut zero_tracker, *context, &trace) {
            Ok(snapshot) => return Ok(snapshot),
            Err(err) => {
                if crate::clipboard_budget::is_limit_error(&err) {
                    trace.event("size_limit", true, None);
                    return Err(err);
                }
                if !can_capture(*sequence) {
                    trace.event("skip_pause_transition", false, None);
                    return Ok(None);
                }
                if attempt + 1 == max_attempts {
                    break;
                }
                let delay = (INITIAL_RETRY_DELAY_MS * (attempt as u64 + 1)).min(MAX_RETRY_DELAY_MS);
                info!(
                    "clipboard read failed on attempt {}/{}: {}; retrying in {}ms",
                    attempt + 1,
                    max_attempts,
                    err,
                    delay
                );
                wait(Duration::from_millis(delay));
            }
        }
        attempt += 1;
    }

    Err(crate::language::translate_current(
        "Clipboard is temporarily unreadable. Try copying again.",
    ))
}

fn read_snapshot(
    monitor: &CaptureMonitor,
    sequence: u32,
    pause_generation: u64,
    should_retry_file_hint: bool,
    zero_tracker: &mut ZeroFailureTracker,
    context: clipboard::CaptureContext,
    trace: &ReadTrace,
) -> Result<Option<ClipboardSnapshot>, String> {
    if !crate::history_pause::is_windows_capture_valid(sequence, pause_generation) {
        trace.event("skip_pause_transition", false, None);
        return Ok(None);
    }
    let _access = super::lock_clipboard_access();
    trace.event("access_lock_acquired", false, None);
    let _clipboard = trace
        .native("OpenClipboard", "none", 0, || monitor.open())
        .map_err(|err| err.to_string())?;
    // A new copy may arrive while waiting for our process lock or OpenClipboard.
    // Check under the open clipboard, before consuming markers or any payload.
    if clipboard_sequence_number() != sequence {
        trace.event("sequence_changed_before_read", false, None);
        return Err(crate::language::translate_current(
            "Clipboard changed; reading the latest content again.",
        ));
    }
    if !crate::history_pause::is_windows_capture_valid(sequence, pause_generation) {
        trace.event("skip_pause_transition", false, None);
        return Ok(None);
    }
    let (app_source, ownerless_foreground_exe) = clipboard_app_source();
    let internal_requested = should_skip_internal_clipboard_change();
    if has_internal_clipboard_marker() {
        trace.event("skip_internal_marker", false, None);
        info!("skip vPaste internal clipboard payload");
        return Ok(None);
    }
    if (internal_requested || is_internal_clipboard_window_active())
        && is_vpaste_app_source(&app_source.name)
    {
        trace.event("skip_internal_window", false, None);
        info!("skip vPaste foreground clipboard payload during internal window");
        return Ok(None);
    }

    if is_ignored_app_source(&app_source.name) {
        trace.event("skip_ignored_source", false, None);
        return Ok(None);
    }
    if config::get().sensitive_content_protection && has_sensitive_clipboard_marker() {
        trace.event("skip_sensitive_marker", false, None);
        info!("skip clipboard history item marked as sensitive by system clipboard formats");
        return Ok(None);
    }

    let text: Option<String> = if is_format_avail(formats::Unicode.into()) {
        check_snapshot_format_size(
            formats::Unicode.into(),
            crate::clipboard_budget::TEXT_CAPTURE_BYTES * 2 + 2,
            trace,
            "CF_UNICODETEXT",
        )?;
        Some(
            trace
                .native("read", "CF_UNICODETEXT", formats::Unicode.into(), || {
                    get::<String, _>(formats::Unicode)
                })
                .map_err(|err| err.to_string())?,
        )
    } else {
        None
    }
    .filter(|text| !looks_like_cf_html_header_text(text));
    let mut remaining_bytes = crate::clipboard_budget::SNAPSHOT_BYTES;
    if text
        .as_ref()
        .is_some_and(|text| text.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES)
    {
        return Err(crate::language::translate_current(
            "Copied content exceeds the safe size limit and was not saved",
        ));
    }
    reserve_snapshot_bytes(
        text.as_ref().map(String::len).unwrap_or(0),
        &mut remaining_bytes,
    )?;
    let mut degraded_formats = Vec::new();
    // 严格 6 步 128 MiB 预算协同顺序：
    // 1. Text(8) -> 2. HTML/RTF(32) -> 3. PNG(32，立即校验封装；超限硬拒、普通损坏即退预算)
    // -> 4. GIF/image/gif(32，保底余量 >= 88 MiB，锁内仅 O(1) 魔数+逻辑宽高预检，坏首别名退预算续读次别名)
    // -> 5. CF_DIBV5/CF_DIB(64，坏 V5 退预算续读 DIB) -> 6. CF_HDROP 与总大小终检。
    let mut rich_remaining = crate::clipboard_budget::RICH_CAPTURE_BYTES
        .saturating_sub(text.as_ref().map(String::len).unwrap_or(0));
    let html = read_snapshot_registered_format(
        "HTML Format",
        &mut rich_remaining,
        zero_tracker,
        sequence,
        trace,
        &mut degraded_formats,
    )?;
    let rtf = read_snapshot_registered_format(
        "Rich Text Format",
        &mut rich_remaining,
        zero_tracker,
        sequence,
        trace,
        &mut degraded_formats,
    )?;
    reserve_snapshot_bytes(
        html.as_ref().map(Vec::len).unwrap_or(0) + rtf.as_ref().map(Vec::len).unwrap_or(0),
        &mut remaining_bytes,
    )?;
    let has_rich_markup = html.is_some() || rtf.is_some();
    let mut png = if has_rich_markup {
        let png = read_snapshot_registered_format(
            "PNG",
            &mut rich_remaining,
            zero_tracker,
            sequence,
            trace,
            &mut degraded_formats,
        )?;
        reserve_snapshot_bytes(
            png.as_ref().map(Vec::len).unwrap_or(0),
            &mut remaining_bytes,
        )?;
        png
    } else {
        read_snapshot_registered_format(
            "PNG",
            &mut remaining_bytes,
            zero_tracker,
            sequence,
            trace,
            &mut degraded_formats,
        )?
    };
    // 绝不压平 PNG 预算超限错误；若为普通损坏 PNG 则当场丢弃并归还占用预算，
    // 既防止损坏 PNG 原样写入富附件，也防止其挤掉后续合法 CF_DIBV5 备胎预算。
    let has_valid_png_envelope = filter_snapshot_png_and_reclaim(
        &mut png,
        &mut remaining_bytes,
        has_rich_markup.then_some(&mut rich_remaining),
    )?;
    let gif = read_snapshot_gif_with(&mut remaining_bytes, |alias, remaining| {
        read_snapshot_registered_format(
            alias,
            remaining,
            zero_tracker,
            sequence,
            trace,
            &mut degraded_formats,
        )
    })?;
    let (dib_v5, dib) = read_snapshot_backup_bitmaps_with(
        has_valid_png_envelope,
        &mut remaining_bytes,
        |format, name, remaining| {
            read_backup_bitmap_format(
                format,
                remaining,
                trace,
                name,
                has_valid_png_envelope,
                zero_tracker,
                sequence,
                &mut degraded_formats,
            )
        },
    )?;
    let files = if is_format_avail(formats::FileList.into()) {
        check_snapshot_format_size(formats::FileList.into(), remaining_bytes, trace, "CF_HDROP")?;
        Some(
            trace
                .native("read", "CF_HDROP", formats::FileList.into(), || {
                    get(formats::FileList)
                })
                .map_err(|err| format!("read file list failed: {err}"))?,
        )
    } else {
        None
    };
    if should_retry_file_hint
        && files.is_none()
        && text
            .as_deref()
            .is_some_and(is_probable_file_clipboard_placeholder)
    {
        trace.event("file_list_not_ready", true, None);
        return Err("file list format is not ready yet".to_string());
    }
    let final_sequence = clipboard_sequence_number();
    // 读尾再次校验暂停代次与最终序列号，确保读取过程中若进入暂停或切代立即丢弃快照。
    if !crate::history_pause::is_windows_capture_valid(sequence, pause_generation)
        || !crate::history_pause::is_windows_capture_valid(final_sequence, pause_generation)
    {
        trace.event("skip_pause_transition_tail", false, None);
        return Ok(None);
    }
    let snapshot = ClipboardSnapshot {
        sequence: final_sequence,
        pause_generation,
        context: Some(context),
        app_source,
        ownerless_foreground_exe,
        text,
        html,
        rtf,
        png,
        gif,
        dib_v5,
        dib,
        files,
        degraded_formats,
    };
    validate_degraded_snapshot_payload(&snapshot, &snapshot.degraded_formats)?;
    let snapshot_size = snapshot.byte_size();
    if snapshot_size > MAX_BUFFERED_CAPTURE_BYTES {
        return Err(crate::language::translate_current(
            "Copied content exceeds the safe size limit and was not saved",
        ));
    }
    trace.event("snapshot_ready", false, Some(snapshot_size));
    Ok(Some(snapshot))
}

fn reserve_snapshot_bytes(size: usize, remaining_bytes: &mut usize) -> Result<(), String> {
    *remaining_bytes = remaining_bytes.checked_sub(size).ok_or_else(|| {
        crate::language::translate_current(
            "Copied content exceeds the safe size limit and was not saved",
        )
    })?;
    Ok(())
}

fn check_snapshot_format_size(
    format: u32,
    remaining_bytes: usize,
    trace: &ReadTrace,
    name: &'static str,
) -> Result<(), String> {
    if trace
        .size(name, format, || clipboard_win::size(format))
        .is_some_and(|size| size.get() > remaining_bytes)
    {
        return Err(crate::language::translate_current(
            "Copied content exceeds the safe size limit and was not saved",
        ));
    }
    Ok(())
}

#[derive(Debug)]
enum SnapshotFormatError {
    Native(clipboard_win::ErrorCode),
    SizeLimit,
}

impl From<SnapshotFormatError> for String {
    fn from(error: SnapshotFormatError) -> Self {
        match error {
            SnapshotFormatError::Native(error) => error.to_string(),
            SnapshotFormatError::SizeLimit => crate::language::translate_current(
                "Copied content exceeds the safe size limit and was not saved",
            ),
        }
    }
}

fn filter_snapshot_png_and_reclaim(
    png: &mut Option<Vec<u8>>,
    remaining_bytes: &mut usize,
    rich_remaining: Option<&mut usize>,
) -> Result<bool, String> {
    let valid = check_snapshot_png_envelope(png.as_deref())?;
    if !valid {
        if let Some(corrupt_png) = png.take() {
            let reclaimed = corrupt_png.len();
            *remaining_bytes = remaining_bytes.saturating_add(reclaimed);
            if let Some(rich) = rich_remaining {
                *rich = rich.saturating_add(reclaimed);
            }
        }
    }
    Ok(valid)
}

/// 读取剪贴板 GIF 别名（优先 `"GIF"`，损坏非空头退预算续读 `"image/gif"`），锁内仅做 O(1) 头与尺寸预算预检。
fn read_snapshot_gif_with<FRead>(
    remaining_bytes: &mut usize,
    mut read_alias: FRead,
) -> Result<Option<Vec<u8>>, String>
where
    FRead: FnMut(&'static str, &mut usize) -> Result<Option<Vec<u8>>, String>,
{
    for alias in ["GIF", "image/gif"] {
        let Some(bytes) = read_alias(alias, remaining_bytes)? else {
            continue;
        };
        match crate::gif_inspect::validate_gif_header_budget(
            &bytes,
            crate::clipboard_budget::ImageOperation::Automatic,
        ) {
            Ok(Some(_)) => return Ok(Some(bytes)),
            Ok(None) => {
                // 首别名返回非空损坏字节时归还剩余字节预算并继续尝试次别名，绝不遮蔽合法 image/gif。
                *remaining_bytes = remaining_bytes.saturating_add(bytes.len());
            }
            Err(_) => return Err(crate::clipboard_budget::capture_limit_error()),
        }
    }
    Ok(None)
}

/// 按预算顺序读取备胎位图 `CF_DIBV5` → `CF_DIB`；坏 V5（非超限）当场丢弃并归还预算后再读 `CF_DIB`。
fn read_snapshot_backup_bitmaps_with<FRead>(
    has_valid_png_envelope: bool,
    remaining_bytes: &mut usize,
    mut read_format: FRead,
) -> Result<(Option<Vec<u8>>, Option<Vec<u8>>), String>
where
    FRead: FnMut(u32, &'static str, &mut usize) -> Result<Option<Vec<u8>>, String>,
{
    let _ = has_valid_png_envelope;
    let mut dib_v5 = read_format(CF_DIBV5, "CF_DIBV5", remaining_bytes)?;
    let should_read_dib = match dib_v5.as_deref() {
        None => true,
        Some(v5) => match image_convert::validate_capture_bitmap(v5) {
            Ok(()) => false,
            Err(err) if crate::clipboard_budget::is_limit_error(&err) => {
                return Err(crate::clipboard_budget::capture_limit_error());
            }
            Err(_) => {
                if let Some(bad_v5) = dib_v5.take() {
                    *remaining_bytes = remaining_bytes.saturating_add(bad_v5.len());
                }
                true
            }
        },
    };
    let dib = if should_read_dib {
        read_format(CF_DIB, "CF_DIB", remaining_bytes)?
    } else {
        None
    };
    Ok((dib_v5, dib))
}

fn should_skip_backup_bitmap_for_snapshot_budget(
    has_valid_png_envelope: bool,
    backup_size: Option<usize>,
    remaining_bytes: usize,
) -> bool {
    // 当主 PNG 已具备合法封装且未超限时，如果备胎 DIB/DIBV5 自身未超单格式预算但会撑爆总快照剩余预算，
    // 直接跳过读取备胎，避免合法大 PNG 与备胎并存误触发总预算拒绝。
    has_valid_png_envelope
        && backup_size.is_some_and(|size| {
            size > remaining_bytes && size <= crate::clipboard_budget::BITMAP_CAPTURE_BYTES
        })
}

fn read_backup_bitmap_with(
    has_valid_png_envelope: bool,
    remaining_bytes: &mut usize,
    is_available: impl FnOnce() -> bool,
    query_size: impl FnOnce() -> Option<usize>,
    read_raw: impl FnOnce(&mut usize) -> Result<Option<Vec<u8>>, SnapshotFormatError>,
) -> Result<Option<Vec<u8>>, String> {
    if !is_available() {
        return Ok(None);
    }
    let backup_size = query_size();
    if should_skip_backup_bitmap_for_snapshot_budget(
        has_valid_png_envelope,
        backup_size,
        *remaining_bytes,
    ) {
        return Ok(None);
    }
    read_raw(remaining_bytes).map_err(String::from)
}

fn read_backup_bitmap_format(
    format: u32,
    remaining_bytes: &mut usize,
    trace: &ReadTrace,
    name: &'static str,
    has_valid_png_envelope: bool,
    zero_tracker: &mut ZeroFailureTracker,
    sequence: u32,
    degraded_formats: &mut Vec<&'static str>,
) -> Result<Option<Vec<u8>>, String> {
    read_backup_bitmap_with(
        has_valid_png_envelope,
        remaining_bytes,
        || is_format_avail(format),
        || {
            trace
                .size(name, format, || clipboard_win::size(format))
                .map(|size| size.get())
        },
        |remaining| {
            optional_snapshot_format_result(
                name,
                read_snapshot_raw_format(format, remaining, trace, name),
                zero_tracker,
                sequence,
                trace,
                degraded_formats,
            )
        },
    )
}

fn validate_degraded_snapshot_payload(
    snapshot: &ClipboardSnapshot,
    degraded_formats: &[&'static str],
) -> Result<(), String> {
    let has_any_payload = snapshot.text.is_some()
        || snapshot.html.is_some()
        || snapshot.rtf.is_some()
        || snapshot.png.is_some()
        || snapshot.gif.is_some()
        || snapshot.dib_v5.is_some()
        || snapshot.dib.is_some()
        || snapshot
            .files
            .as_ref()
            .is_some_and(|files| !files.is_empty());
    // 若跳过持续 Native(0) 的可选格式后其余载荷全空（例如纯 PNG/纯 GIF 是唯一格式），
    // 绝不静默返回 Ok(None)，必须明确返回读取失败错误。
    if !degraded_formats.is_empty() && !has_any_payload {
        return Err(crate::language::translate_current(
            "Clipboard is temporarily unreadable. Try copying again.",
        ));
    }
    Ok(())
}

fn read_snapshot_raw_format(
    format: u32,
    remaining_bytes: &mut usize,
    trace: &ReadTrace,
    name: &'static str,
) -> Result<Option<Vec<u8>>, SnapshotFormatError> {
    if !is_format_avail(format) {
        return Ok(None);
    }
    let format_limit = match name {
        "PNG" | "GIF" | "image/gif" => crate::clipboard_budget::IMAGE_SOURCE_BYTES,
        "CF_DIB" | "CF_DIBV5" => crate::clipboard_budget::BITMAP_CAPTURE_BYTES,
        "HTML Format" | "Rich Text Format" => crate::clipboard_budget::RICH_CAPTURE_BYTES,
        _ => crate::clipboard_budget::SNAPSHOT_BYTES,
    };
    check_snapshot_format_size(format, (*remaining_bytes).min(format_limit), trace, name)
        .map_err(|_| SnapshotFormatError::SizeLimit)?;
    let bytes: Vec<u8> = trace
        .native("read", name, format, || get(formats::RawData(format)))
        .map_err(SnapshotFormatError::Native)?;
    if bytes.len() > format_limit {
        return Err(SnapshotFormatError::SizeLimit);
    }
    reserve_snapshot_bytes(bytes.len(), remaining_bytes)
        .map_err(|_| SnapshotFormatError::SizeLimit)?;
    Ok(Some(bytes))
}

fn read_snapshot_registered_format(
    name: &'static str,
    remaining_bytes: &mut usize,
    zero_tracker: &mut ZeroFailureTracker,
    sequence: u32,
    trace: &ReadTrace,
    degraded_formats: &mut Vec<&'static str>,
) -> Result<Option<Vec<u8>>, String> {
    match registered_format_code(name) {
        Some(format) => optional_snapshot_format_result(
            name,
            read_snapshot_raw_format(format, remaining_bytes, trace, name),
            zero_tracker,
            sequence,
            trace,
            degraded_formats,
        )
        .map_err(String::from),
        None => Ok(None),
    }
}

fn optional_snapshot_format_result(
    name: &'static str,
    result: Result<Option<Vec<u8>>, SnapshotFormatError>,
    zero_tracker: &mut ZeroFailureTracker,
    sequence: u32,
    trace: &ReadTrace,
    degraded_formats: &mut Vec<&'static str>,
) -> Result<Option<Vec<u8>>, SnapshotFormatError> {
    match result {
        Ok(bytes) => {
            let non_empty = bytes.filter(|bytes| !bytes.is_empty());
            if non_empty.is_some() {
                zero_tracker.record_success(name);
            }
            Ok(non_empty)
        }
        // 预算超限与系统瞬时访问锁（5 / 1418）永不降级。
        Err(SnapshotFormatError::SizeLimit) => Err(SnapshotFormatError::SizeLimit),
        Err(SnapshotFormatError::Native(error)) if matches!(error.raw_code(), 5 | 1418) => {
            Err(SnapshotFormatError::Native(error))
        }
        Err(SnapshotFormatError::Native(error)) if error.raw_code() == 0 => {
            if !zero_tracker.should_degrade_zero(name) {
                Err(SnapshotFormatError::Native(error))
            } else {
                warn!(
                    "clipboard_diag stage=optional_format_zero_degraded format={name} sequence={sequence}"
                );
                trace.event("optional_zero_degraded", false, None);
                degraded_formats.push(name);
                Ok(None)
            }
        }
        Err(error) => {
            info!(
                "skip unreadable optional clipboard format {name}: {}",
                String::from(error)
            );
            Ok(None)
        }
    }
}

fn parse_snapshot(snapshot: &mut ClipboardSnapshot) -> Result<Option<String>, String> {
    let degraded_formats = std::mem::take(&mut snapshot.degraded_formats);
    let parsed = parse_snapshot_inner(snapshot)?;
    // 若读取层降级跳过了持续 Native(0) 格式，且最终未能产出任何有效落库/入队记录
    //（例如仅剩单空格文本、空壳 HTML、无效 GIF 或 Excel 空白相），必须返回 Err 杜绝静默丢单。
    if parsed.is_none() && !degraded_formats.is_empty() {
        return Err(crate::language::translate_current(
            "Clipboard is temporarily unreadable. Try copying again.",
        ));
    }
    Ok(parsed)
}

fn parse_snapshot_inner(snapshot: &mut ClipboardSnapshot) -> Result<Option<String>, String> {
    let app_source = snapshot.app_source.clone();
    let app_source = &app_source;
    let context = snapshot.context.unwrap();
    let text_content = snapshot.text.take();
    let html = snapshot.html.take();
    let rtf = snapshot.rtf.take();
    let mut png = snapshot.png.take();
    let gif = snapshot.gif.take();

    // 关板后（decode_lock 保护下）对剪贴板 GIF 执行单次有界探测，并将结果透传给预热避免多轮重复 LZW 扫描。
    let (mut animated_gif, mut single_frame_gif) = match gif {
        Some(bytes) => {
            let inspection = {
                let _decode_guard = crate::image_preview::decode_lock()?;
                crate::gif_inspect::inspect_gif(
                    &bytes,
                    crate::clipboard_budget::ImageOperation::Automatic,
                )
                .map_err(|err| {
                    if crate::clipboard_budget::is_limit_error(&err) {
                        crate::clipboard_budget::capture_limit_error()
                    } else {
                        err
                    }
                })?
            };
            match inspection.kind {
                crate::gif_inspect::GifKind::ValidAnimated => (Some((bytes, inspection)), None),
                crate::gif_inspect::GifKind::ValidSingleFrame => (None, Some((bytes, inspection))),
                crate::gif_inspect::GifKind::Invalid => (None, None),
            }
        }
        None => (None, None),
    };

    if html.is_none() && rtf.is_none() {
        if let Some((gif, inspection)) = animated_gif.take() {
            return Ok(
                clipboard::capture_image_with_text_and_app_with_gif_inspection(
                    &gif,
                    text_content.as_deref().unwrap_or(""),
                    &app_source.name,
                    &app_source.icon_path,
                    context,
                    Some(inspection),
                ),
            );
        }
    }

    if animated_gif.is_none()
        && should_ignore_excel_blank_bitmap_phase(
            &app_source.name,
            text_content.as_deref(),
            html.is_some(),
            rtf.is_some(),
            png.is_some(),
            single_frame_gif.is_some(),
        )
    {
        info!("ignore transient blank Excel bitmap payload");
        return Ok(None);
    }

    if html.is_some() || rtf.is_some() {
        let clipboard_text = text_content
            .clone()
            .filter(|text| !clipboard::is_semantically_blank_text(text));
        let html_text = if clipboard_text.is_none() {
            html.as_deref().and_then(|bytes| {
                if app_source.name.eq_ignore_ascii_case("EXCEL") {
                    if let Some(tsv) = clipboard::excel::table_text(&cf_html_fragment(bytes)) {
                        return Some(tsv);
                    }
                }
                html_body_text(bytes)
            })
        } else {
            rich_preview_text(html.as_deref(), None)
        };
        let rtf_text = if clipboard_text.is_none() && !has_visible_text(html_text.as_deref()) {
            rtf.as_deref()
                .map(|bytes| extract_rtf_text(bytes, false))
                .transpose()?
                .flatten()
        } else {
            rich_preview_text(None, rtf.as_deref())
        };
        let plain_text =
            preferred_rich_plain_text(clipboard_text.clone(), html_text.clone(), rtf_text.clone());
        let rich_bytes = plain_text
            .len()
            .saturating_add(html.as_ref().map_or(0, Vec::len))
            .saturating_add(rtf.as_ref().map_or(0, Vec::len))
            .saturating_add(png.as_ref().map_or(0, Vec::len));
        if plain_text.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES
            || rich_bytes > crate::clipboard_budget::RICH_CAPTURE_BYTES
        {
            return Err(crate::clipboard_budget::capture_limit_error());
        }
        let local_images = html
            .as_deref()
            .map(local_images_from_html)
            .unwrap_or_default();
        let remote_gif_images = html
            .as_deref()
            .map(remote_gif_images_from_html)
            .unwrap_or_default();
        let has_meaningful_text = has_visible_text(html_text.as_deref())
            || has_visible_text(rtf_text.as_deref())
            || (!local_images.is_empty() && has_visible_text(clipboard_text.as_deref()));

        // 真多帧动图优先（但当富文本含真实正文/表格时绝不吞掉富文本）。
        if !has_meaningful_text {
            if let Some((gif, inspection)) = animated_gif.take() {
                return Ok(
                    clipboard::capture_image_with_text_and_app_with_gif_inspection(
                        &gif,
                        text_content.as_deref().unwrap_or(""),
                        &app_source.name,
                        &app_source.icon_path,
                        context,
                        Some(inspection),
                    ),
                );
            }
        }

        enum LocalGifState {
            None,
            Animated(Vec<u8>, crate::gif_inspect::GifInspection),
            SingleFrame(Vec<u8>, crate::gif_inspect::GifInspection),
            Invalid,
        }

        // 对唯一本地图片且无正文场景，除 `.gif` 后缀外，还通过 O(1) 13 字节轻读头识别伪后缀 GIF
        // （如 `img src="file:///.../a.png"` 但真实字节为 GIF），统一走单次 `inspect_gif` 分类并透传。
        let is_local_gif_candidate = local_images.len() == 1
            && !has_meaningful_text
            && (local_images[0]
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"))
                || matches!(
                    crate::gif_inspect::peek_gif_header_from_file(&local_images[0]),
                    Ok(Some(_))
                ));

        let local_gif_state = if is_local_gif_candidate {
            match crate::clipboard_budget::read_file_limited(
                &local_images[0],
                crate::clipboard_budget::IMAGE_SOURCE_BYTES,
            ) {
                Ok(bytes) => {
                    let inspection = {
                        let _decode_guard = crate::image_preview::decode_lock()?;
                        crate::gif_inspect::inspect_gif(
                            &bytes,
                            crate::clipboard_budget::ImageOperation::Automatic,
                        )
                        .map_err(|err| {
                            if crate::clipboard_budget::is_limit_error(&err) {
                                crate::clipboard_budget::capture_limit_error()
                            } else {
                                err
                            }
                        })?
                    };
                    match inspection.kind {
                        crate::gif_inspect::GifKind::ValidAnimated => {
                            LocalGifState::Animated(bytes, inspection)
                        }
                        crate::gif_inspect::GifKind::ValidSingleFrame => {
                            LocalGifState::SingleFrame(bytes, inspection)
                        }
                        crate::gif_inspect::GifKind::Invalid => {
                            info!("discard invalid local HTML GIF candidate before fallback");
                            LocalGifState::Invalid
                        }
                    }
                }
                Err(err) if crate::clipboard_budget::is_limit_error(&err) => {
                    return Err(crate::clipboard_budget::capture_limit_error());
                }
                Err(_) => LocalGifState::Invalid,
            }
        } else {
            LocalGifState::None
        };
        let has_animated_local_gif = matches!(local_gif_state, LocalGifState::Animated(_, _));
        let has_valid_local_images =
            !local_images.is_empty() && !matches!(local_gif_state, LocalGifState::Invalid);

        let has_bitmap_fallback = png.is_some()
            || single_frame_gif.is_some()
            || snapshot.dib_v5.is_some()
            || snapshot.dib.is_some();

        if should_ignore_empty_rich_content(
            text_content.as_deref(),
            html_text.as_deref(),
            rtf_text.as_deref(),
            if has_valid_local_images {
                local_images.len()
            } else {
                0
            },
            remote_gif_images.len(),
            has_bitmap_fallback,
        ) {
            info!("ignore empty rich clipboard payload");
            return Ok(None);
        }

        // 若 HTML 仅指向本地静态图或远程 GIF URL（绝不自动发外网请求），且剪贴板有本地无损位图时优先采本地位图；
        // 当 HTML/RTF 含真实正文（即使无 CF_UNICODETEXT）时绝不退化为纯位图而丢失正文。
        let prefer_local_bitmap = should_prefer_bitmap_for_rich_content(
            text_content.as_deref(),
            has_meaningful_text,
            local_images.len(),
            has_animated_local_gif,
        ) || (remote_gif_images.len() == 1
            && !has_meaningful_text
            && (snapshot.dib_v5.is_some() || snapshot.dib.is_some() || png.is_some()));

        if prefer_local_bitmap {
            if snapshot.dib_v5.is_some() || snapshot.dib.is_some() || png.is_some() {
                match capture_bitmap(snapshot, png.take(), None, app_source, context) {
                    Ok(captured) => return Ok(captured),
                    Err(err) if crate::clipboard_budget::is_limit_error(&err) => return Err(err),
                    Err(err) => {
                        info!(
                            "preferred rich bitmap capture failed (non-limit), continuing fallback: {}",
                            err
                        );
                    }
                }
            }
        }

        if local_images.len() == 1 && !has_meaningful_text {
            match local_gif_state {
                LocalGifState::Invalid => {
                    // 损坏的本地 .gif 已在三态分类中被排除，不再原样采入，继续回落至有效剪贴板位图/单帧图兜底。
                }
                LocalGifState::Animated(image_bytes, inspection)
                | LocalGifState::SingleFrame(image_bytes, inspection) => {
                    // 复用单次 inspect_gif 探测结果，直接透传给入库预热，消除采集期重复逐帧 LZW 扫描。
                    crate::image_preview::metadata_from_bytes_with_gif_inspection(
                        &local_images[0].to_string_lossy(),
                        &image_bytes,
                        Some(Ok(inspection)),
                    )?;
                    if has_animated_local_gif {
                        info!("preserve local animated GIF clipboard image before bitmap fallback");
                    }
                    return Ok(
                        clipboard::capture_image_with_text_and_app_with_gif_inspection(
                            &image_bytes,
                            "",
                            &app_source.name,
                            &app_source.icon_path,
                            context,
                            Some(inspection),
                        ),
                    );
                }
                LocalGifState::None => {
                    let image_bytes = crate::clipboard_budget::read_file_limited(
                        &local_images[0],
                        crate::clipboard_budget::IMAGE_SOURCE_BYTES,
                    )
                    .map_err(|err| format!("read local html image failed: {}", err))?;
                    // 防御性兜底：若文件在嗅探后被替换为真 GIF 字节（或头字节不足 13 字节的损坏 GIF），
                    // 同样按真实字节魔数走单次 inspect_gif 分类并透传，绝不传 None 触发二次扫描。
                    if crate::gif_inspect::is_gif_header(&image_bytes) {
                        let inspection = {
                            let _decode_guard = crate::image_preview::decode_lock()?;
                            crate::gif_inspect::inspect_gif(
                                &image_bytes,
                                crate::clipboard_budget::ImageOperation::Automatic,
                            )
                            .map_err(|err| {
                                if crate::clipboard_budget::is_limit_error(&err) {
                                    crate::clipboard_budget::capture_limit_error()
                                } else {
                                    err
                                }
                            })?
                        };
                        if inspection.kind == crate::gif_inspect::GifKind::Invalid {
                            info!("discard invalid local HTML GIF payload before capture");
                        } else {
                            crate::image_preview::metadata_from_bytes_with_gif_inspection(
                                &local_images[0].to_string_lossy(),
                                &image_bytes,
                                Some(Ok(inspection)),
                            )?;
                            return Ok(
                                clipboard::capture_image_with_text_and_app_with_gif_inspection(
                                    &image_bytes,
                                    "",
                                    &app_source.name,
                                    &app_source.icon_path,
                                    context,
                                    Some(inspection),
                                ),
                            );
                        }
                    } else {
                        crate::image_preview::metadata_from_bytes(
                            &local_images[0].to_string_lossy(),
                            &image_bytes,
                        )?;
                        return Ok(clipboard::capture_image_with_text_and_app(
                            &image_bytes,
                            "",
                            &app_source.name,
                            &app_source.icon_path,
                            context,
                        ));
                    }
                }
            }
        }

        // P0 安全：彻底禁止采集期同步发起外网 HTTP 请求下载远程 GIF；
        // 若剪贴板无本地位图但存在单帧 GIF，交给后续单帧 GIF 兜底；否则保留富文本 HTML 卡片。
        if has_meaningful_text
            || has_valid_local_images
            || (!remote_gif_images.is_empty() && single_frame_gif.is_none())
        {
            // 关板后对富文本 PNG 附件执行预算内完整像素流解码校验：
            // 超限直接向上报错；保留合法 IHDR/IEND 但 IDAT 像素流损坏的 PNG 必须丢弃，绝不原样落盘。
            let valid_png = match png {
                Some(bytes) => {
                    let validated = {
                        let _decode_guard = crate::image_preview::decode_lock()?;
                        validate_and_trim_capture_png(&bytes)
                    };
                    match validated {
                        Ok(trimmed) => Some(trimmed),
                        Err(err) if crate::clipboard_budget::is_limit_error(&err) => {
                            return Err(crate::clipboard_budget::capture_limit_error());
                        }
                        Err(err) => {
                            info!(
                                "discard corrupt rich PNG attachment after decode check: {}",
                                err
                            );
                            None
                        }
                    }
                }
                None => None,
            };
            return Ok(clipboard::capture_rich_text_from_app(
                if has_meaningful_text {
                    plain_text
                } else {
                    "Rich text".to_string()
                },
                html,
                rtf,
                valid_png,
                &app_source.name,
                &app_source.icon_path,
                context,
            ));
        }
    }

    if snapshot.dib_v5.is_some() || snapshot.dib.is_some() || png.is_some() {
        match capture_bitmap(snapshot, png, text_content.as_deref(), app_source, context) {
            Ok(captured) => return Ok(captured),
            Err(err) if crate::clipboard_budget::is_limit_error(&err) => return Err(err),
            Err(err) => {
                if let Some((gif, inspection)) = single_frame_gif.take() {
                    info!(
                        "bitmap capture failed (non-limit: {}), falling back to single-frame GIF original",
                        err
                    );
                    return Ok(
                        clipboard::capture_image_with_text_and_app_with_gif_inspection(
                            &gif,
                            text_content.as_deref().unwrap_or(""),
                            &app_source.name,
                            &app_source.icon_path,
                            context,
                            Some(inspection),
                        ),
                    );
                }
                return Err(err);
            }
        }
    }

    // 单帧独有 GIF：采集层原样保留 .gif 原件（不做无增益转码、保留外拖契约），由 B-2 写回层按需派生静态格式。
    if let Some((gif, inspection)) = single_frame_gif.take() {
        return Ok(
            clipboard::capture_image_with_text_and_app_with_gif_inspection(
                &gif,
                text_content.as_deref().unwrap_or(""),
                &app_source.name,
                &app_source.icon_path,
                context,
                Some(inspection),
            ),
        );
    }

    if let Some(files) = snapshot.files.take() {
        return Ok(clipboard::capture_file_from_app(
            &files,
            &app_source.name,
            &app_source.icon_path,
            context,
        ));
    }

    if let Some(text) = text_content {
        if !has_visible_text(Some(&text)) {
            return Ok(None);
        }
        return Ok(clipboard::capture_text_from_app(
            text,
            &app_source.name,
            &app_source.icon_path,
            context,
        ));
    }

    info!("clipboard format is not supported yet");
    Ok(None)
}

fn registered_format_code(name: &str) -> Option<u32> {
    clipboard_win::raw::register_format(name).map(|code| code.get())
}

fn read_registered_raw_format(name: &str) -> Option<Vec<u8>> {
    let format = registered_format_code(name)?;
    if !is_format_avail(format) {
        return None;
    }
    get(formats::RawData(format))
        .ok()
        .filter(|bytes: &Vec<u8>| !bytes.is_empty())
}

fn has_registered_format(name: &str) -> bool {
    registered_format_code(name)
        .map(|format| is_format_avail(format))
        .unwrap_or(false)
}

pub(crate) fn matches_internal_clipboard_marker(expected: &[u8; 16]) -> bool {
    // 拒绝全零无效 marker，避免未初始化状态误判为匹配。
    if *expected == [0; INTERNAL_CLIPBOARD_MARKER_BYTES] {
        return false;
    }
    let Some(bytes) = read_registered_raw_format(VPASTE_INTERNAL_CLIPBOARD_FORMAT) else {
        return false;
    };
    bytes.len() == INTERNAL_CLIPBOARD_MARKER_BYTES && bytes.as_slice() == expected.as_slice()
}

fn has_internal_clipboard_marker() -> bool {
    let expected = CLIPBOARD_INTERNAL_MARKER
        .lock()
        .map(|marker| *marker)
        .unwrap_or([0; INTERNAL_CLIPBOARD_MARKER_BYTES]);
    matches_internal_clipboard_marker(&expected)
}

fn has_sensitive_clipboard_marker() -> bool {
    if has_registered_format("Clipboard Viewer Ignore") {
        return true;
    }

    if has_registered_format("ExcludeClipboardContentFromMonitorProcessing") {
        return true;
    }

    if !has_registered_format("CanIncludeInClipboardHistory") {
        return false;
    }

    match read_registered_raw_format("CanIncludeInClipboardHistory") {
        Some(bytes) => serialized_dword_is_zero(&bytes),
        None => {
            info!("CanIncludeInClipboardHistory is present but unreadable; skipping for privacy");
            true
        }
    }
}

fn serialized_dword_is_zero(bytes: &[u8]) -> bool {
    if bytes.len() >= 4 {
        return u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == 0;
    }

    !bytes.is_empty() && bytes.iter().all(|byte| *byte == 0)
}

fn html_body_text(bytes: &[u8]) -> Option<String> {
    let document = scraper::Html::parse_fragment(&cf_html_fragment(bytes));
    let mut output = String::new();
    let mut seen_row = false;
    let mut pending_break = false;
    // Visit closing tags too. A following paragraph must not fill an empty last cell.
    let mut stack = vec![(document.root_element().children(), "", false)];
    while let Some((children, tag, seen_cell)) = stack.last_mut() {
        let Some(node) = children.next() else {
            match *tag {
                "td" | "th" => {
                    pending_break = false;
                }
                "table" => pending_break = seen_row,
                "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote"
                    if !output.is_empty() =>
                {
                    // 移除 cell_depth > 0 限制，保留非表格段落换行且避免末尾多余空行。
                    pending_break = true;
                }
                _ => {}
            }
            stack.pop();
            continue;
        };
        if let Some(element) = node.value().as_element() {
            let name = element.name();
            match name {
                name if clipboard::excel::non_body(name) => continue,
                "tr" => {
                    if seen_row || !output.is_empty() {
                        output.push_str("\r\n");
                    }
                    seen_row = true;
                    pending_break = false;
                }
                "th" | "td" => {
                    if *seen_cell {
                        output.push('\t');
                    }
                    *seen_cell = true;
                    pending_break = false;
                }
                "br" => {
                    output.push_str("\r\n");
                    pending_break = false;
                }
                _ => {}
            }
            stack.push((node.children(), name, false));
        } else if let Some(text) = node.value().as_text() {
            for word in text.split_whitespace() {
                if pending_break {
                    output.push_str("\r\n");
                    pending_break = false;
                } else if !output.is_empty() && !output.ends_with(['\t', '\n']) {
                    output.push(' ');
                }
                output.push_str(word);
            }
        }
    }
    (!output.is_empty()).then_some(output)
}

fn rich_preview_text(html: Option<&[u8]>, rtf: Option<&[u8]>) -> Option<String> {
    if let Some(html) = html {
        let fragment = cf_html_fragment(html);
        let document = scraper::Html::parse_fragment(&fragment);
        let text = clipboard::excel::body_text(document.root_element())
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !text.is_empty() {
            return Some(text);
        }
    }

    rtf.and_then(rtf_plain_text)
}

fn preferred_rich_plain_text(
    clipboard_text: Option<String>,
    html_text: Option<String>,
    rtf_text: Option<String>,
) -> String {
    clipboard_text
        .filter(|text| !clipboard::is_semantically_blank_text(text))
        .or_else(|| html_text.filter(|text| !clipboard::is_semantically_blank_text(text)))
        .or_else(|| rtf_text.filter(|text| !clipboard::is_semantically_blank_text(text)))
        .unwrap_or_default()
}

fn has_visible_text(text: Option<&str>) -> bool {
    text.is_some_and(|text| !clipboard::is_semantically_blank_text(text))
}

fn should_ignore_excel_blank_bitmap_phase(
    app_source: &str,
    clipboard_text: Option<&str>,
    has_html: bool,
    has_rtf: bool,
    has_png: bool,
    has_single_frame_gif: bool,
) -> bool {
    app_source.eq_ignore_ascii_case("EXCEL")
        && clipboard_text.is_none_or(clipboard::is_semantically_blank_text)
        && !has_html
        && !has_rtf
        && !has_png
        && !has_single_frame_gif
}

fn should_ignore_empty_rich_content(
    clipboard_text: Option<&str>,
    html_text: Option<&str>,
    rtf_text: Option<&str>,
    local_image_count: usize,
    remote_gif_count: usize,
    has_fallback_image: bool,
) -> bool {
    !has_visible_text(clipboard_text)
        && !has_visible_text(html_text)
        && !has_visible_text(rtf_text)
        && local_image_count == 0
        && remote_gif_count == 0
        && !has_fallback_image
}

fn should_prefer_bitmap_for_rich_content(
    clipboard_text: Option<&str>,
    has_meaningful_text: bool,
    local_image_count: usize,
    has_animated_local_gif: bool,
) -> bool {
    !has_meaningful_text
        && !has_animated_local_gif
        && local_image_count > 0
        && clipboard_text.is_none_or(clipboard::is_semantically_blank_text)
}

fn rtf_plain_text(bytes: &[u8]) -> Option<String> {
    extract_rtf_text(bytes, true).ok().flatten()
}

fn decode_rtf_codepage_bytes(code_page: u32, raw: &[u8]) -> String {
    if raw.is_empty() {
        return String::new();
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            multi_byte_str: *const u8,
            multi_byte_len: i32,
            wide_char_str: *mut u16,
            wide_char_len: i32,
        ) -> i32;
    }

    let Ok(input_len) = i32::try_from(raw.len()) else {
        return raw.iter().map(|&byte| byte as char).collect();
    };
    // SAFETY: 传入只读字节切片及精确长度，先查询目标 UTF-16 缓冲区长度再执行解码。
    let required = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            raw.as_ptr(),
            input_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if required > 0 {
        let mut wide = vec![0u16; required as usize];
        let written = unsafe {
            MultiByteToWideChar(
                code_page,
                0,
                raw.as_ptr(),
                input_len,
                wide.as_mut_ptr(),
                required,
            )
        };
        if written > 0 {
            wide.truncate(written as usize);
            return String::from_utf16_lossy(&wide);
        }
    }
    raw.iter().map(|&byte| byte as char).collect()
}

fn flush_rtf_codepage_bytes(pending: &mut Vec<u8>, code_page: u32, output: &mut String) {
    if pending.is_empty() {
        return;
    }
    output.push_str(&decode_rtf_codepage_bytes(code_page, pending));
    pending.clear();
}

fn extract_rtf_text(bytes: &[u8], preview: bool) -> Result<Option<String>, String> {
    let bytes = if preview {
        bytes
    } else {
        &bytes[..bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1)]
    };
    #[derive(Clone, Copy)]
    struct State {
        skip_destination: bool,
        unicode_fallback_len: usize,
    }

    fn is_destination(word: &str) -> bool {
        matches!(
            word,
            "fonttbl"
                | "colortbl"
                | "stylesheet"
                | "info"
                | "pict"
                | "object"
                | "header"
                | "footer"
                | "footnote"
                | "annotation"
                | "xmlnstbl"
                | "generator"
                | "datastore"
                | "themedata"
                | "colorschememapping"
                | "listtable"
                | "listoverridetable"
        )
    }

    let mut states = vec![State {
        skip_destination: false,
        unicode_fallback_len: 1,
    }];
    let mut output = String::new();
    let mut code_page: u32 = 1252;
    let mut pending_codepage_bytes: Vec<u8> = Vec::new();
    let mut pending_high_surrogate: Option<u16> = None;
    let mut index = 0;
    let mut unicode_fallback_remaining = 0;
    let mut row_end = None;

    while index < bytes.len() {
        // A final cell and row can temporarily add a separator before normalization.
        if output.len() + pending_codepage_bytes.len()
            > crate::clipboard_budget::TEXT_CAPTURE_BYTES + 2
            || (!preview && states.len() > 4096)
        {
            return Err(crate::clipboard_budget::capture_limit_error());
        }
        if preview && output.len() + pending_codepage_bytes.len() >= 8 * 1024 {
            break;
        }
        match bytes[index] {
            b'{' => {
                flush_rtf_codepage_bytes(&mut pending_codepage_bytes, code_page, &mut output);
                pending_high_surrogate = None;
                states.push(*states.last().unwrap());
                index += 1;
            }
            b'}' => {
                flush_rtf_codepage_bytes(&mut pending_codepage_bytes, code_page, &mut output);
                pending_high_surrogate = None;
                if states.len() > 1 {
                    states.pop();
                }
                index += 1;
            }
            b'\\' => {
                index += 1;
                if index >= bytes.len() {
                    break;
                }
                let state = states.last_mut().unwrap();
                match bytes[index] {
                    b'\\' | b'{' | b'}' => {
                        if !state.skip_destination {
                            if unicode_fallback_remaining > 0 {
                                unicode_fallback_remaining -= 1;
                            } else {
                                flush_rtf_codepage_bytes(
                                    &mut pending_codepage_bytes,
                                    code_page,
                                    &mut output,
                                );
                                pending_high_surrogate = None;
                                output.push(bytes[index] as char);
                            }
                        }
                        index += 1;
                    }
                    b'\'' if index + 2 < bytes.len() => {
                        if !state.skip_destination {
                            if unicode_fallback_remaining > 0 {
                                unicode_fallback_remaining -= 1;
                            } else if let Ok(hex) =
                                std::str::from_utf8(&bytes[index + 1..index + 3])
                            {
                                if let Ok(value) = u8::from_str_radix(hex, 16) {
                                    pending_high_surrogate = None;
                                    pending_codepage_bytes.push(value);
                                }
                            }
                        }
                        index += 3;
                    }
                    b'*' => {
                        flush_rtf_codepage_bytes(
                            &mut pending_codepage_bytes,
                            code_page,
                            &mut output,
                        );
                        pending_high_surrogate = None;
                        state.skip_destination = true;
                        index += 1;
                    }
                    symbol if !symbol.is_ascii_alphabetic() => {
                        if !state.skip_destination && unicode_fallback_remaining == 0 {
                            flush_rtf_codepage_bytes(
                                &mut pending_codepage_bytes,
                                code_page,
                                &mut output,
                            );
                            pending_high_surrogate = None;
                            match symbol {
                                b'~' => output.push(' '),
                                b'_' => output.push('-'),
                                _ => {}
                            }
                        }
                        index += 1;
                    }
                    _ => {
                        let word_start = index;
                        while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
                            index += 1;
                        }
                        let word = std::str::from_utf8(&bytes[word_start..index]).unwrap_or("");
                        let negative = index < bytes.len() && bytes[index] == b'-';
                        if negative {
                            index += 1;
                        }
                        let number_start = index;
                        while index < bytes.len() && bytes[index].is_ascii_digit() {
                            index += 1;
                        }
                        let number = std::str::from_utf8(&bytes[number_start..index])
                            .ok()
                            .and_then(|value| value.parse::<i32>().ok())
                            .map(|value| if negative { -value } else { value });
                        if index < bytes.len() && bytes[index] == b' ' {
                            index += 1;
                        }

                        if word == "ansicpg" {
                            flush_rtf_codepage_bytes(
                                &mut pending_codepage_bytes,
                                code_page,
                                &mut output,
                            );
                            if let Some(cp) = number.filter(|cp| *cp > 0) {
                                code_page = cp as u32;
                            }
                            continue;
                        }
                        if is_destination(word) {
                            flush_rtf_codepage_bytes(
                                &mut pending_codepage_bytes,
                                code_page,
                                &mut output,
                            );
                            pending_high_surrogate = None;
                            state.skip_destination = true;
                            continue;
                        }
                        if state.skip_destination {
                            continue;
                        }
                        flush_rtf_codepage_bytes(
                            &mut pending_codepage_bytes,
                            code_page,
                            &mut output,
                        );
                        match word {
                            "uc" => {
                                state.unicode_fallback_len = number.unwrap_or(1).max(0) as usize;
                            }
                            "u" => {
                                if let Some(value) = number {
                                    let unit = value as i16 as u16;
                                    if (0xD800..=0xDBFF).contains(&unit) {
                                        // 暂存 UTF-16 高代理，等待紧随其后的低代理合成完整标量值（如 emoji）。
                                        pending_high_surrogate = Some(unit);
                                    } else if (0xDC00..=0xDFFF).contains(&unit) {
                                        if let Some(high) = pending_high_surrogate.take() {
                                            if let Some(Ok(ch)) =
                                                char::decode_utf16([high, unit]).next()
                                            {
                                                output.push(ch);
                                            }
                                        }
                                    } else {
                                        pending_high_surrogate = None;
                                        if let Some(character) = char::from_u32(u32::from(unit)) {
                                            output.push(character);
                                        }
                                    }
                                    unicode_fallback_remaining = state.unicode_fallback_len;
                                }
                            }
                            "par" | "line" => {
                                pending_high_surrogate = None;
                                output.push_str("\r\n");
                            }
                            "row" if !preview => {
                                pending_high_surrogate = None;
                                // The last cell terminator ends the row, not another column.
                                if output.ends_with('\t') {
                                    output.pop();
                                }
                                output.push_str("\r\n");
                                row_end = Some(output.len());
                            }
                            "tab" | "cell" => {
                                pending_high_surrogate = None;
                                output.push('\t');
                            }
                            "emdash" => {
                                pending_high_surrogate = None;
                                output.push('—');
                            }
                            "endash" => {
                                pending_high_surrogate = None;
                                output.push('–');
                            }
                            "bullet" => {
                                pending_high_surrogate = None;
                                output.push('•');
                            }
                            _ => {}
                        }
                    }
                }
            }
            b'\r' | b'\n' => index += 1,
            byte => {
                let state = states.last().unwrap();
                if !state.skip_destination {
                    if unicode_fallback_remaining > 0 {
                        unicode_fallback_remaining -= 1;
                    } else {
                        flush_rtf_codepage_bytes(
                            &mut pending_codepage_bytes,
                            code_page,
                            &mut output,
                        );
                        pending_high_surrogate = None;
                        output.push(byte as char);
                    }
                }
                index += 1;
            }
        }
    }
    flush_rtf_codepage_bytes(&mut pending_codepage_bytes, code_page, &mut output);

    if !preview {
        if row_end == Some(output.len()) {
            output.truncate(output.len() - 2);
        }
        if output.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES {
            return Err(crate::clipboard_budget::capture_limit_error());
        }
        return Ok((!output.is_empty()).then_some(output));
    }
    let normalized = output
        .split_whitespace()
        .take(80)
        .collect::<Vec<_>>()
        .join(" ");
    Ok((!normalized.is_empty()).then_some(normalized))
}

fn local_images_from_html(html: &[u8]) -> Vec<PathBuf> {
    let fragment = cf_html_fragment(html);
    let document = scraper::Html::parse_fragment(&fragment);
    let Ok(selector) = scraper::Selector::parse("img") else {
        return Vec::new();
    };
    let mut images: Vec<PathBuf> = document
        .select(&selector)
        .filter_map(|element| element.value().attr("src"))
        .filter_map(file_url_to_path)
        .collect();
    for src in clipboard::word_vml_local_image_urls(&fragment) {
        if let Some(path) = file_url_to_path(&src) {
            if !images.contains(&path) {
                images.push(path);
            }
        }
    }
    images
}

fn remote_gif_images_from_html(html: &[u8]) -> Vec<String> {
    let fragment = cf_html_fragment(html);
    let document = scraper::Html::parse_fragment(&fragment);
    let Ok(selector) = scraper::Selector::parse("img") else {
        return Vec::new();
    };
    document
        .select(&selector)
        .filter_map(|element| element.value().attr("src"))
        .map(str::trim)
        .filter(|src| is_likely_remote_gif_url(src))
        .map(ToString::to_string)
        .collect()
}

fn is_likely_remote_gif_url(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return false;
    }
    lower.contains(".gif")
}

fn cf_html_fragment(html: &[u8]) -> String {
    let raw = String::from_utf8_lossy(html).trim_matches('\0').to_string();
    match (
        cf_html_offset(&raw, "StartFragment:"),
        cf_html_offset(&raw, "EndFragment:"),
    ) {
        (Some(start), Some(end)) if start < end && end <= html.len() => {
            String::from_utf8_lossy(&html[start..end])
                .replace("<!--StartFragment-->", "")
                .replace("<!--EndFragment-->", "")
                .trim()
                .to_string()
        }
        _ => raw,
    }
}

fn cf_html_offset(raw: &str, key: &str) -> Option<usize> {
    raw.lines().find_map(|line| {
        line.strip_prefix(key)
            .and_then(|value| value.trim().parse::<usize>().ok())
    })
}

fn looks_like_cf_html_header_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("Version:")
        && trimmed.contains("StartHTML:")
        && trimmed.contains("StartFragment:")
}

fn file_url_to_path(src: &str) -> Option<PathBuf> {
    let src = src.trim();
    let lower = src.to_ascii_lowercase();
    if !lower.starts_with("file:") {
        return None;
    }

    let mut path = if lower.starts_with("file:///") {
        src[8..].to_string()
    } else if lower.starts_with("file://") {
        src[7..].to_string()
    } else {
        src[5..].to_string()
    };

    path = clipboard::percent_decode(&path);
    if path.len() >= 3
        && path.as_bytes()[0] == b'/'
        && path.as_bytes()[2] == b':'
        && path.as_bytes()[1].is_ascii_alphabetic()
    {
        path.remove(0);
    }
    Some(PathBuf::from(path.replace('/', "\\")))
}

fn is_probable_file_clipboard_placeholder(text: &str) -> bool {
    matches!(text.trim(), "文件" | "File" | "Files" | "Folder" | "文件夹")
}

fn png_has_valid_capture_envelope(bytes: &[u8]) -> Result<usize, String> {
    // 1. 先剥离 Windows 全局内存块末尾可能附带的 0x00 填充字节并校验字节预算，
    //    确保任何超过 IMAGE_SOURCE_BYTES 的 PNG 载荷立即按超限拒收，绝不降级到 DIB。
    let end = bytes
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |index| index + 1);
    let trimmed = &bytes[..end];
    if trimmed.len() > crate::clipboard_budget::IMAGE_SOURCE_BYTES {
        return Err(crate::clipboard_budget::limit_error());
    }
    // 2. 在原始切片 bytes 上校验 8 字节 PNG 魔数 + 固定 24 字节 IHDR（防止如 4096x4096 高度低位为 0x00
    //    在第 24 字节截断时被去尾零误裁成 23 字节而绕过尺寸预算），并优先执行像素尺寸预算检查。
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || &bytes[12..16] != b"IHDR" {
        return Err("Invalid clipboard PNG".into());
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    crate::clipboard_budget::validate_dimensions(
        width,
        height,
        crate::clipboard_budget::ImageOperation::Automatic,
    )?;
    // 3. 尺寸与字节预算均合法后，再校验完整 IEND 尾部。
    if trimmed.len() < 33 || !trimmed.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82") {
        return Err("Invalid clipboard PNG".into());
    }
    Ok(end)
}

fn check_snapshot_png_envelope(png: Option<&[u8]>) -> Result<bool, String> {
    match png.map(png_has_valid_capture_envelope) {
        Some(Ok(_)) => Ok(true),
        Some(Err(err)) if crate::clipboard_budget::is_limit_error(&err) => {
            Err(crate::clipboard_budget::capture_limit_error())
        }
        Some(Err(_)) | None => Ok(false),
    }
}

fn validate_and_trim_capture_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let end = png_has_valid_capture_envelope(bytes)?;
    let trimmed = &bytes[..end];
    // 在预算约束内校验完整像素流无损坏；超预算错误向上直传绝不降级。
    crate::clipboard_budget::decode_image(
        trimmed,
        crate::clipboard_budget::ImageOperation::Automatic,
    )?;
    Ok(trimmed.to_vec())
}

fn select_capture_bitmap_png(
    png: Option<Vec<u8>>,
    dib_v5: Option<Vec<u8>>,
    dib: Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let mut first_error: Option<String> = None;

    // 1. 最高优先级：合法可解码原生 PNG（完整保留无损像素与真透明/全透明通道）。
    if let Some(bytes) = png {
        match validate_and_trim_capture_png(&bytes) {
            Ok(valid_png) => return Ok(valid_png),
            Err(err) if crate::clipboard_budget::is_limit_error(&err) => return Err(err),
            Err(err) => {
                info!(
                    "clipboard native PNG invalid or truncated, falling back to DIBV5/DIB: {}",
                    err
                );
                first_error = Some(err);
            }
        }
    }

    // 2. 次级回退：CF_DIBV5 → CF_DIB（遇预算超限立即中止，绝不降级绕过）。
    for bytes in [dib_v5, dib].into_iter().flatten() {
        match image_convert::convert_bitmap_to_png(&bytes) {
            Ok(converted) => return Ok(converted),
            Err(err) if crate::clipboard_budget::is_limit_error(&err) => return Err(err),
            Err(err) => {
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }
    }

    Err(first_error.unwrap_or_else(|| "Missing bitmap".to_string()))
}

fn capture_bitmap(
    snapshot: &mut ClipboardSnapshot,
    png: Option<Vec<u8>>,
    text_content: Option<&str>,
    app_source: &AppSource,
    context: clipboard::CaptureContext,
) -> Result<Option<String>, String> {
    let png = {
        let _decode_guard = crate::image_preview::decode_lock()?;
        select_capture_bitmap_png(png, snapshot.dib_v5.take(), snapshot.dib.take())?
    };

    // Capture prepares a thumbnail, which acquires the same decode lock.
    Ok(clipboard::capture_image_with_text_and_app(
        &png,
        text_content.unwrap_or(""),
        &app_source.name,
        &app_source.icon_path,
        context,
    ))
}

#[cfg(target_os = "windows")]
pub(crate) fn clipboard_sequence_number() -> u32 {
    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardSequenceNumber() -> u32;
    }

    unsafe { GetClipboardSequenceNumber() }
}

#[cfg(not(target_os = "windows"))]
fn clipboard_sequence_number() -> u32 {
    0
}

/// The executable of a running process, as Windows reports it.
#[cfg(target_os = "windows")]
pub(super) fn process_exe_path(pid: u32) -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;

    type Handle = *mut c_void;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }

    let mut buffer = [0_u16; 1024];
    let mut size = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size) } != 0;
    unsafe {
        CloseHandle(process);
    }
    (ok && size > 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buffer[..size as usize])))
}

/// The icon that a copy from this executable would record.
#[cfg(target_os = "windows")]
pub(super) fn icon_for_exe(name: &str, exe_path: PathBuf) -> String {
    let mut source = AppSource {
        name: name.to_string(),
        icon_path: String::new(),
        exe_path,
    };
    resolve_app_source_icon(&mut source);
    source.icon_path
}

#[cfg(target_os = "windows")]
fn clipboard_app_source() -> (AppSource, Option<PathBuf>) {
    use std::ffi::c_void;

    type Hwnd = *mut c_void;

    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardOwner() -> Hwnd;
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
    }

    let owner = unsafe { GetClipboardOwner() };
    let hwnd = if owner.is_null() {
        unsafe { GetForegroundWindow() }
    } else {
        owner
    };
    if hwnd.is_null() {
        return Default::default();
    }

    let mut pid = 0_u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid as *mut u32);
    }
    if pid == 0 {
        return Default::default();
    }

    let Some(exe_path) = process_exe_path(pid) else {
        return Default::default();
    };
    if owner.is_null() {
        // Foreground identity is not source attribution. Keep it separate so
        // it never becomes a history source, icon, or privacy-filter identity.
        return (AppSource::default(), Some(exe_path));
    }
    let exe_key = exe_path.to_string_lossy().to_string();
    if let Some(cached) = APP_SOURCE_CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .ok()
        .and_then(|cache| {
            cache
                .get(&exe_key)
                .filter(|source| {
                    source.icon_path.is_empty() || PathBuf::from(&source.icon_path).is_file()
                })
                .cloned()
        })
    {
        return (cached, None);
    }

    (
        source_name_for_exe(&exe_path)
            .map(|name| AppSource {
                icon_path: String::new(),
                exe_path,
                name,
            })
            .unwrap_or_default(),
        None,
    )
}

fn resolve_app_source_icon(source: &mut AppSource) {
    if source.exe_path.as_os_str().is_empty() || !source.icon_path.is_empty() {
        return;
    }
    let exe_key = source.exe_path.to_string_lossy().to_string();
    if let Some(cached) = APP_SOURCE_CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .ok()
        .and_then(|cache| cache.get(&exe_key).cloned())
    {
        if cached.icon_path.is_empty() || PathBuf::from(&cached.icon_path).is_file() {
            *source = cached;
            return;
        }
    }
    source.icon_path = super::source_icons::for_executable(&source.exe_path, &source.name);
    if let Ok(mut cache) = APP_SOURCE_CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
    {
        cache.insert(exe_key, source.clone());
    }
}

#[cfg(not(target_os = "windows"))]
fn clipboard_app_source() -> (AppSource, Option<PathBuf>) {
    (AppSource::default(), None)
}

#[cfg(target_os = "windows")]
mod com_sta {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const S_OK: i32 = 0;
    const S_FALSE: i32 = 1;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32 as i32;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
    }

    /// Windows 后台线程调用 Shell COM 接口前的轻量 RAII STA 守卫。
    /// 仅在返回 S_OK / S_FALSE 时于 Drop 配对调用 CoUninitialize；
    /// 若线程已以其他公寓模式初始化（RPC_E_CHANGED_MODE），不配对卸载并安全继续。
    pub(crate) struct ComStaGuard {
        should_uninitialize: bool,
        #[cfg(test)]
        hresult: i32,
    }

    impl ComStaGuard {
        pub(crate) fn acquire() -> Result<Self, i32> {
            let hr = unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED) };
            match hr {
                S_OK | S_FALSE => Ok(Self {
                    should_uninitialize: true,
                    #[cfg(test)]
                    hresult: hr,
                }),
                RPC_E_CHANGED_MODE => {
                    log::debug!(
                        "COM already initialized with a different apartment mode (0x{:08X}); skipping paired CoUninitialize",
                        hr as u32
                    );
                    Ok(Self {
                        should_uninitialize: false,
                        #[cfg(test)]
                        hresult: hr,
                    })
                }
                other => {
                    log::warn!(
                        "CoInitializeEx(COINIT_APARTMENTTHREADED) failed with HRESULT 0x{:08X}",
                        other as u32
                    );
                    Err(other)
                }
            }
        }

        #[cfg(test)]
        pub(crate) fn should_uninitialize(&self) -> bool {
            self.should_uninitialize
        }

        #[cfg(test)]
        pub(crate) fn hresult(&self) -> i32 {
            self.hresult
        }
    }

    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.should_uninitialize {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) fn write_icon_cache_bytes_atomically(
    target: &Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("icon.png");
    let seq = TMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    let write_result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(bytes)?;
        file.flush()?;
        let _ = file.sync_all();
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }

    let mut last_error = None;
    for attempt in 0..3 {
        match fs::rename(&temp_path, target) {
            Ok(()) => return Ok(()),
            Err(err) => {
                // 多线程并发缓存同一路径时，若另一线程已原子完成落盘则直接复用目标文件。
                if fs::metadata(target).is_ok_and(|meta| meta.is_file() && meta.len() > 0) {
                    let _ = fs::remove_file(&temp_path);
                    return Ok(());
                }
                last_error = Some(err);
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    let _ = fs::remove_file(&temp_path);
    if fs::metadata(target).is_ok_and(|meta| meta.is_file() && meta.len() > 0) {
        return Ok(());
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::other("atomic icon cache rename failed")))
}

#[cfg(target_os = "windows")]
pub(super) fn save_rgba_png_atomically(
    image: &image::RgbaImage,
    target: &Path,
) -> std::io::Result<()> {
    let mut encoded = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut encoded),
            image::ImageFormat::Png,
        )
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    write_icon_cache_bytes_atomically(target, &encoded)
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct WinIconInfo {
    f_icon: i32,
    x_hotspot: u32,
    y_hotspot: u32,
    hbm_mask: *mut std::ffi::c_void,
    hbm_color: *mut std::ffi::c_void,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct WinBitmap {
    bm_type: i32,
    bm_width: i32,
    bm_height: i32,
    bm_width_bytes: i32,
    bm_planes: u16,
    bm_bits_pixel: u16,
    bm_bits: *mut std::ffi::c_void,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct WinBitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct WinRgbQuad {
    rgb_blue: u8,
    rgb_green: u8,
    rgb_red: u8,
    rgb_reserved: u8,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct WinBitmapInfo {
    bmi_header: WinBitmapInfoHeader,
    bmi_colors: [WinRgbQuad; 1],
}

#[cfg(target_os = "windows")]
unsafe fn save_hicon_to_png_with_fns(
    icon: *mut std::ffi::c_void,
    icon_path: &Path,
    create_compatible_dc: unsafe extern "system" fn(*mut std::ffi::c_void) -> *mut std::ffi::c_void,
    delete_dc: unsafe extern "system" fn(*mut std::ffi::c_void) -> i32,
    delete_object: unsafe extern "system" fn(*mut std::ffi::c_void) -> i32,
    get_object_w: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        i32,
        *mut std::ffi::c_void,
    ) -> i32,
    get_dibits: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut std::ffi::c_void,
        u32,
        u32,
        *mut std::ffi::c_void,
        *mut WinBitmapInfo,
        u32,
    ) -> i32,
    get_icon_info: unsafe extern "system" fn(*mut std::ffi::c_void, *mut WinIconInfo) -> i32,
) -> Option<String> {
    use image::{imageops, ImageBuffer, Rgba};
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;

    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;

    let mut icon_info: WinIconInfo = zeroed();
    let extraction_result = if get_icon_info(icon, &mut icon_info as *mut WinIconInfo) == 0
        || icon_info.hbm_color.is_null()
    {
        None
    } else {
        let mut bitmap: WinBitmap = zeroed();
        if get_object_w(
            icon_info.hbm_color,
            size_of::<WinBitmap>() as i32,
            &mut bitmap as *mut WinBitmap as *mut c_void,
        ) == 0
        {
            None
        } else {
            let width = bitmap.bm_width.max(1) as u32;
            let height = bitmap.bm_height.max(1) as u32;
            let mut bitmap_info = WinBitmapInfo {
                bmi_header: WinBitmapInfoHeader {
                    bi_size: size_of::<WinBitmapInfoHeader>() as u32,
                    bi_width: width as i32,
                    bi_height: -(height as i32),
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: width.saturating_mul(height).saturating_mul(4),
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [WinRgbQuad {
                    rgb_blue: 0,
                    rgb_green: 0,
                    rgb_red: 0,
                    rgb_reserved: 0,
                }],
            };
            let mut bgra = vec![
                0_u8;
                (width as usize)
                    .saturating_mul(height as usize)
                    .saturating_mul(4)
            ];
            let hdc = create_compatible_dc(null_mut());
            // 严格判空：CreateCompatibleDC 失败时严禁将空句柄传入 GetDIBits。
            if hdc.is_null() {
                None
            } else {
                let lines = get_dibits(
                    hdc,
                    icon_info.hbm_color,
                    0,
                    height,
                    bgra.as_mut_ptr() as *mut c_void,
                    &mut bitmap_info as *mut WinBitmapInfo,
                    DIB_RGB_COLORS,
                );
                delete_dc(hdc);
                if lines == 0 {
                    None
                } else {
                    for pixel in bgra.chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                    }
                    ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(width, height, bgra)
                        .and_then(|image| {
                            let mut bounds: Option<(u32, u32, u32, u32)> = None;
                            for (x, y, pixel) in image.enumerate_pixels() {
                                if pixel[3] > 8 {
                                    bounds = Some(match bounds {
                                        Some((min_x, min_y, max_x, max_y)) => {
                                            (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y))
                                        }
                                        None => (x, y, x, y),
                                    });
                                }
                            }

                            let image_to_save = if let Some((min_x, min_y, max_x, max_y)) = bounds {
                                imageops::crop_imm(
                                    &image,
                                    min_x,
                                    min_y,
                                    max_x - min_x + 1,
                                    max_y - min_y + 1,
                                )
                                .to_image()
                            } else {
                                image
                            };

                            save_rgba_png_atomically(&image_to_save, icon_path).ok()
                        })
                        .map(|_| icon_path.to_string_lossy().to_string())
                }
            }
        }
    };

    if !icon_info.hbm_color.is_null() {
        delete_object(icon_info.hbm_color);
    }
    if !icon_info.hbm_mask.is_null() {
        delete_object(icon_info.hbm_mask);
    }
    extraction_result
}

#[cfg(target_os = "windows")]
pub(super) fn extract_process_icon_png_at(
    exe_path: &Path,
    cache_dir: &Path,
    generic: bool,
) -> Option<String> {
    use std::ffi::{c_void, OsStr};
    use std::fs;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;

    type Handle = *mut c_void;
    type Hicon = *mut c_void;
    type Hbitmap = *mut c_void;
    type Hdc = *mut c_void;
    type Hresult = i32;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct ShFileInfoW {
        h_icon: Hicon,
        i_icon: i32,
        dw_attributes: u32,
        sz_display_name: [u16; 260],
        sz_type_name: [u16; 80],
    }

    #[repr(C)]
    struct IImageList {
        vtbl: *const IImageListVtbl,
    }

    #[repr(C)]
    struct IImageListVtbl {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(this: *mut IImageList) -> u32,
        add: usize,
        replace_icon: usize,
        set_overlay_image: usize,
        replace: usize,
        add_masked: usize,
        draw: usize,
        remove: usize,
        get_icon: unsafe extern "system" fn(
            this: *mut IImageList,
            index: i32,
            flags: u32,
            icon: *mut Hicon,
        ) -> Hresult,
    }

    const SHGFI_SYSICONINDEX: u32 = 0x000004000;
    const SHGFI_USEFILEATTRIBUTES: u32 = 0x000000010;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const SHIL_EXTRALARGE: i32 = 0x2;
    const SHIL_JUMBO: i32 = 0x4;
    const ILD_TRANSPARENT: u32 = 0x00000001;
    const IID_IIMAGELIST: Guid = Guid {
        data1: 0x46EB5926,
        data2: 0x582E,
        data3: 0x4017,
        data4: [0x9F, 0xDF, 0xE8, 0x99, 0x8D, 0xAA, 0x09, 0x50],
    };

    #[link(name = "shell32")]
    extern "system" {
        fn ExtractIconExW(
            file: *const u16,
            icon_index: i32,
            large_icon: *mut Hicon,
            small_icon: *mut Hicon,
            icons: u32,
        ) -> u32;
        fn SHGetFileInfoW(
            path: *const u16,
            file_attributes: u32,
            file_info: *mut ShFileInfoW,
            file_info_size: u32,
            flags: u32,
        ) -> usize;
        fn SHGetImageList(image_list: i32, riid: *const Guid, ppv: *mut *mut c_void) -> Hresult;
    }

    #[link(name = "user32")]
    extern "system" {
        fn DestroyIcon(icon: Hicon) -> i32;
        fn GetIconInfo(icon: Hicon, icon_info: *mut WinIconInfo) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
        fn DeleteDC(hdc: Hdc) -> i32;
        fn DeleteObject(object: Handle) -> i32;
        fn GetObjectW(object: Handle, count: i32, object_data: *mut c_void) -> i32;
        fn GetDIBits(
            hdc: Hdc,
            bitmap: Hbitmap,
            start: u32,
            lines: u32,
            bits: *mut c_void,
            bitmap_info: *mut WinBitmapInfo,
            usage: u32,
        ) -> i32;
    }

    let _ = fs::create_dir_all(cache_dir);

    if !generic && is_vpaste_exe(exe_path) {
        let icon_path = cache_dir.join("vpaste-source-icon-v5.png");
        if !icon_path.exists() {
            write_icon_cache_bytes_atomically(
                &icon_path,
                include_bytes!("../../../icons/source/vpaste-app-icon-1024.png"),
            )
            .ok()?;
        }
        return Some(icon_path.to_string_lossy().to_string());
    }

    let icon_path = if generic {
        cache_dir.join("system-generic-executable-v1-jumbo.png")
    } else {
        cache_dir.join(format!(
            "{}-jumbo.png",
            super::source_icons::process_icon_cache_key(exe_path)
        ))
    };
    if icon_path.exists() {
        return Some(icon_path.to_string_lossy().to_string());
    }

    let mut wide_path = OsStr::new(exe_path.as_os_str())
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();

    // 调用 SHGetFileInfoW / SHGetImageList / IImageList::GetIcon 前初始化 COM STA 公寓。
    let shell_icon = match com_sta::ComStaGuard::acquire() {
        Ok(_com_guard) => unsafe {
            let mut file_info: ShFileInfoW = zeroed();
            let file_result = SHGetFileInfoW(
                wide_path.as_ptr(),
                if generic { FILE_ATTRIBUTE_NORMAL } else { 0 },
                &mut file_info as *mut ShFileInfoW,
                size_of::<ShFileInfoW>() as u32,
                SHGFI_SYSICONINDEX | if generic { SHGFI_USEFILEATTRIBUTES } else { 0 },
            );
            if file_result == 0 {
                None
            } else {
                let mut result = None;
                for image_list_size in [SHIL_JUMBO, SHIL_EXTRALARGE] {
                    let mut image_list_ptr: *mut c_void = null_mut();
                    if SHGetImageList(
                        image_list_size,
                        &IID_IIMAGELIST as *const Guid,
                        &mut image_list_ptr as *mut *mut c_void,
                    ) < 0
                        || image_list_ptr.is_null()
                    {
                        continue;
                    }
                    let image_list = image_list_ptr as *mut IImageList;
                    let mut icon: Hicon = null_mut();
                    let get_icon_result = ((*(*image_list).vtbl).get_icon)(
                        image_list,
                        file_info.i_icon,
                        ILD_TRANSPARENT,
                        &mut icon as *mut Hicon,
                    );
                    ((*(*image_list).vtbl).release)(image_list);
                    if get_icon_result >= 0 && !icon.is_null() {
                        result = save_hicon_to_png_with_fns(
                            icon,
                            &icon_path,
                            CreateCompatibleDC,
                            DeleteDC,
                            DeleteObject,
                            GetObjectW,
                            GetDIBits,
                            GetIconInfo,
                        );
                        DestroyIcon(icon);
                        if result.is_some() {
                            break;
                        }
                    }
                }
                result
            }
        },
        Err(_) => None,
    };
    if shell_icon.is_some() {
        return shell_icon;
    }
    if generic {
        return None;
    }

    let mut small_icon: Hicon = null_mut();
    let mut large_icon: Hicon = null_mut();
    let extracted = unsafe {
        ExtractIconExW(
            wide_path.as_mut_ptr(),
            0,
            &mut large_icon as *mut Hicon,
            &mut small_icon as *mut Hicon,
            1,
        )
    };
    if extracted == 0 {
        return None;
    }
    let icon = if !large_icon.is_null() {
        large_icon
    } else {
        small_icon
    };
    if icon.is_null() {
        if !large_icon.is_null() {
            unsafe {
                DestroyIcon(large_icon);
            }
        }
        return None;
    }

    let result = unsafe {
        save_hicon_to_png_with_fns(
            icon,
            &icon_path,
            CreateCompatibleDC,
            DeleteDC,
            DeleteObject,
            GetObjectW,
            GetDIBits,
            GetIconInfo,
        )
    };

    unsafe {
        if !small_icon.is_null() {
            DestroyIcon(small_icon);
        }
        if !large_icon.is_null() && large_icon != small_icon {
            DestroyIcon(large_icon);
        }
    }
    result
}

#[cfg(target_os = "windows")]
fn is_vpaste_exe(exe_path: &Path) -> bool {
    if std::env::current_exe()
        .ok()
        .and_then(|path| path.canonicalize().ok())
        == exe_path.canonicalize().ok()
    {
        return true;
    }

    exe_path
        .file_stem()
        .and_then(|name| name.to_str())
        .map(|name| name.to_ascii_lowercase().contains("vpaste"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_symbol_table_keeps_its_rtf_identity() {
        let bold = br"{\rtf1\ansi\b !}";
        let table = b"{\\rtf1\\ansi\\trowd\\cellx1200\\cellx2400\\intbl\\i !\\cell\\cell\\row}\0";
        let key = |rtf: &[u8]| {
            let body = extract_rtf_text(rtf, false).unwrap().unwrap();
            clipboard::rich_text_history_hash(&body, None, Some(rtf), None)
        };
        assert_ne!(key(bold), key(table));
        assert_ne!(
            clipboard::rich_text_history_hash("!", Some(b"<b>!</b>"), None, None),
            clipboard::rich_text_history_hash(
                "!\t",
                Some(b"<table><tr><td>!</td><td></td></tr></table>"),
                None,
                None
            )
        );
    }

    #[test]
    fn rich_body_keeps_text_outside_the_final_empty_cell() {
        let html = b"<table><tr><td><p>K</p><p>L</p></td><td>R<br>S</td></tr><tr><td>T</td><td></td></tr></table><p>after</p>";
        assert_eq!(
            html_body_text(html).as_deref(),
            Some("K\r\nL\tR\r\nS\r\nT\t\r\nafter")
        );
        let nested = b"<table><tr><td>A<table><tr><td>B</td><td>C</td></tr></table>D</td><td>E</td></tr></table>";
        assert_eq!(html_body_text(nested).as_deref(), Some("A\r\nB\tC\r\nD\tE"));
        assert_eq!(
            html_body_text(
                b"<table><tr><td></td><td></td></tr><tr><td>X</td><td></td></tr></table>"
            )
            .as_deref(),
            Some("\t\r\nX\t")
        );
        assert_eq!(
            html_body_text(b"<p>front</p><p>back</p>").as_deref(),
            Some("front\r\nback")
        );
    }

    #[test]
    fn rich_body_rejection_reports_unsaved_without_content() {
        let expected = crate::language::translate_current(
            "Copied content exceeds the safe size limit and was not saved",
        );
        let mut html = b"<b>A</b><br>B".to_vec();
        html.resize(crate::clipboard_budget::RICH_CAPTURE_BYTES - 3, 0);
        let mut snapshot = ClipboardSnapshot {
            context: Some(false.into()),
            html: Some(html),
            ..Default::default()
        };
        let err = parse_snapshot(&mut snapshot).unwrap_err();
        assert!(crate::clipboard_budget::is_limit_error(&err));
        assert_eq!(err, expected);
    }

    #[test]
    fn rich_body_accepts_exact_limit_before_final_row_marker() {
        let expected = crate::language::translate_current(
            "Copied content exceeds the safe size limit and was not saved",
        );
        let limit = crate::clipboard_budget::TEXT_CAPTURE_BYTES;
        let mut rtf = br"{\rtf1 ".to_vec();
        rtf.resize(rtf.len() + limit, b'x');
        rtf.extend_from_slice(br"\cell\row}");
        assert_eq!(extract_rtf_text(&rtf, false).unwrap().unwrap().len(), limit);
        rtf.insert(7, b'y');
        assert_eq!(extract_rtf_text(&rtf, false).unwrap_err(), expected);
    }

    #[test]
    fn rich_body_keeps_preview_separate_and_enforces_budget() {
        for count in [79, 80, 81] {
            let body = "word ".repeat(count) + "tail";
            assert_eq!(
                rtf_plain_text(body.as_bytes())
                    .unwrap()
                    .split_whitespace()
                    .count(),
                80
            );
            assert_eq!(
                extract_rtf_text(body.as_bytes(), false).unwrap(),
                Some(body)
            );
        }
        let limit = crate::clipboard_budget::TEXT_CAPTURE_BYTES;
        let data = vec![b'x'; limit + 1];
        assert_eq!(
            extract_rtf_text(&data[..limit], false)
                .unwrap()
                .unwrap()
                .len(),
            limit
        );
        assert!(extract_rtf_text(&data, false).is_err());
        assert!(extract_rtf_text(&[b'{'; 4097], false).is_err());
        assert_eq!(extract_rtf_text(b"\0\0", false).unwrap(), None);
        assert_eq!(
            extract_rtf_text(br"{\rtf1 A\par B\line C\", false)
                .unwrap()
                .as_deref(),
            Some("A\r\nB\r\nC")
        );
        assert_eq!(
            html_body_text("<p>普通 <b>text</b><br>行</p>".as_bytes()).as_deref(),
            Some("普通 text\r\n行")
        );
        assert_eq!(
            html_body_text(b"<table><tr><td>A<td><td>B").as_deref(),
            Some("A\t\tB")
        );
    }

    #[test]
    fn rich_body_persists_table_boundaries_and_tail() {
        const CHILD: &str = "VPASTE_TEST_RICH_BODY_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "clipboard::windows::listen::tests::rich_body_persists_table_boundaries_and_tail"])
                .env(CHILD, "1")
                .output().unwrap();
            assert!(result.status.success(), "{result:?}");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let mut cfg = config::Config::default();
        cfg.storage_dir = root.path().to_string_lossy().into_owned();
        cfg.image_ocr_enabled = false;
        config::save(cfg);
        clipboard::db::try_init().unwrap();
        let html = "<table><tr><th>中</th><th></th><th>B</th></tr><tr><td></td><td>7<br>行</td><td></td></tr></table>";
        let rtf = b"{\\rtf1\\trowd\\u20013?\\cell\\cell B\\cell\\row\\trowd\\cell 7\\line\\u34892?\\cell\\cell\\row}\0\0";
        let tail = format!("{}tail", "word ".repeat(85));
        let long = format!("{{\\rtf1 {tail}}}");
        let capture = |html: Option<&str>, rtf: Option<&[u8]>, text: Option<&str>| {
            let hash = parse_snapshot(&mut ClipboardSnapshot {
                context: Some(false.into()),
                html: html.map(|s| s.as_bytes().to_vec()),
                rtf: rtf.map(Vec::from),
                text: text.map(String::from),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
            clipboard::plain_text_content(&hash).unwrap()
        };
        let excel = r#"<table><tr><td rowspan="2">001</td><td colspan="2"><a href="https://example.org">Link</a></td></tr><tr><td>A<br>B</td><td>007</td></tr></table>"#;
        let header = |start: usize, end: usize| {
            format!(
            "Version:1.0\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\n<html>前<!--StartFragment-->"
        )
        };
        let start = header(0, 0).len();
        let excel = format!(
            "{}{excel}<!--EndFragment-->后</html>\0",
            header(start, start + excel.len())
        );
        let tsv = "001\tLink\t\r\n\t\"A\r\nB\"\t007";
        let native = "001\tLink\t\r\n\t\"A\nB\"\t007\r\n";
        for supplied in [Some(native), None] {
            let hash = parse_snapshot(&mut ClipboardSnapshot {
                context: Some(false.into()),
                app_source: AppSource {
                    name: "EXCEL".into(),
                    ..Default::default()
                },
                html: Some(excel.as_bytes().to_vec()),
                rtf: Some(rtf.to_vec()),
                text: supplied.map(str::to_owned),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
            let expected = supplied.unwrap_or(tsv);
            assert_eq!(clipboard::plain_text_content(&hash).unwrap(), expected);
            let meta = clipboard::rich_clipboard_meta(&hash).unwrap();
            let formats = crate::prepare_rich_formats(expected, &meta).unwrap();
            assert_eq!(formats[0].1, excel.as_bytes());
            assert_eq!(formats[1].1, rtf);
            std::fs::remove_file(&meta.html_path).unwrap();
            assert!(crate::prepare_rich_formats(expected, &meta).is_err());
            assert_eq!(clipboard::plain_text_content(&hash).unwrap(), expected);
        }
        let styled = concat!(
            "<html><head><style>td{color:red}</style></head><body>",
            "<table><tr><td> </td><td>02</td></tr></table></body></html>"
        );
        for (supplied, expected) in [
            (None, "\t02"),
            (Some(" \r\n"), "\t02"),
            (Some(" \t007\r\n"), " \t007\r\n"),
        ] {
            let hash = parse_snapshot(&mut ClipboardSnapshot {
                context: Some(false.into()),
                app_source: AppSource {
                    name: "EXCEL".into(),
                    ..Default::default()
                },
                html: Some(styled.as_bytes().to_vec()),
                text: supplied.map(str::to_owned),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
            assert_eq!(clipboard::plain_text_content(&hash).unwrap(), expected);
            assert_eq!(
                crate::prepare_rich_formats(
                    expected,
                    &clipboard::rich_clipboard_meta(&hash).unwrap()
                )
                .unwrap()[0]
                    .1,
                styled.as_bytes()
            );
        }
        let table = "中\t\tB\r\n\t7\r\n行\t";
        let original = "来源\tA\r\nB";
        assert_eq!(
            [
                capture(Some(html), None, None),
                capture(None, Some(rtf), None),
                capture(None, Some(long.as_bytes()), None),
                capture(Some(html), Some(rtf), Some(original)),
            ],
            [table, table, &tail, original]
        );
    }

    fn source_icon_legacy_cache_fixture(exe: &Path, root: &Path) -> String {
        use sha2::{Digest, Sha256};
        let metadata = fs::metadata(exe).unwrap();
        let mut hash = Sha256::new();
        hash.update(exe.to_string_lossy().as_bytes());
        hash.update(b":hq-icon-v2:");
        hash.update(
            metadata
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
                .to_string()
                .as_bytes(),
        );
        hash.update(metadata.len().to_string().as_bytes());
        let directory = root.join("app_icons");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{:x}-jumbo.png", hash.finalize()));
        let mut generic = image::RgbaImage::from_pixel(32, 32, image::Rgba([120, 140, 180, 255]));
        generic.put_pixel(0, 0, image::Rgba([120, 140, 180, 175]));
        generic.save(&path).unwrap();
        generic.get_pixel_mut(0, 0).0[0] -= 1;
        generic
            .save(directory.join("system-generic-executable-v1-jumbo.png"))
            .unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn source_icon_uses_the_installed_product_for_a_doubao_service() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let product = root.path().join("DoubaoIME");
        let service = product.join("versions/v1.0.0.23/ImeService.exe");
        fs::create_dir_all(service.parent().unwrap()).unwrap();
        // A valid local PE with no app icon, copied only as an inert fixture; never executed.
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        fs::copy(system.join("System32/kernel32.dll"), &service).unwrap();
        let logo = image::RgbaImage::from_pixel(32, 32, image::Rgba([210, 30, 70, 255]));
        logo.save_with_format(product.join("doubao_logo.ico"), image::ImageFormat::Ico)
            .unwrap();
        let old_icon = source_icon_legacy_cache_fixture(&service, root.path());
        let mut source = AppSource {
            name: "ImeService".into(),
            exe_path: service,
            ..Default::default()
        };
        resolve_app_source_icon(&mut source);
        assert_eq!(
            source.name, "ImeService",
            "keep source-filter identity unchanged"
        );
        assert!(
            image::open(&source.icon_path).unwrap().to_rgba8() == logo,
            "a service without its own icon should use its verified product's logo"
        );
        let restored = clipboard::resolve_app_icon_path("ImeService", old_icon);
        assert!(
            image::open(restored).unwrap().to_rgba8() == logo,
            "existing history must upgrade without copying the content again"
        );
    }

    #[test]
    fn source_icon_does_not_brand_an_unrelated_ime_service() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let service = root.path().join("OtherInputMethod/ImeService.exe");
        fs::create_dir_all(service.parent().unwrap()).unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        fs::copy(system.join("System32/kernel32.dll"), &service).unwrap();
        source_icon_legacy_cache_fixture(&service, root.path());
        let mut source = AppSource {
            name: "ImeService".into(),
            exe_path: service,
            ..Default::default()
        };
        resolve_app_source_icon(&mut source);
        assert_eq!(
            Path::new(&source.icon_path).file_name().unwrap(),
            "neutral-source-v1.png",
            "an unidentified product should use the neutral icon, not Windows' generic app icon"
        );
        assert_eq!(source.name, "ImeService");
    }

    #[test]
    fn source_icon_preserves_a_real_program_icon() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let exe = root.path().join("OtherApp.exe");
        fs::write(&exe, b"inert source-icon fixture").unwrap();
        let path = source_icon_legacy_cache_fixture(&exe, root.path());
        let genuine = image::RgbaImage::from_pixel(32, 32, image::Rgba([40, 180, 75, 255]));
        genuine.save(&path).unwrap();
        let mut source = AppSource {
            name: "OtherApp".into(),
            exe_path: exe,
            ..Default::default()
        };
        resolve_app_source_icon(&mut source);
        assert_eq!(source.icon_path, path);
        assert_eq!(
            clipboard::resolve_app_icon_path("OtherApp", path.clone()),
            path
        );
    }

    #[test]
    fn bitmap_capture_prepares_cold_thumbnails_and_continues_with_text() {
        const ROOT_ENV: &str = "VPASTE_TEST_BITMAP_CAPTURE_ROOT";
        let Some(root) = std::env::var_os(ROOT_ENV) else {
            use std::os::windows::io::AsRawHandle;
            use std::process::{Command, Stdio};
            use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
            use windows::Win32::System::Threading::WaitForSingleObject;

            // A regressed non-reentrant lock must fail this test, not hang the
            // suite or leave a blocked worker holding the shared test-data lock.
            let root = tempfile::tempdir().unwrap();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "clipboard::windows::listen::tests::bitmap_capture_prepares_cold_thumbnails_and_continues_with_text",
                    "--nocapture",
                ])
                .env(ROOT_ENV, root.path())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let finished =
                unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle() as isize), 10_000) }
                    == WAIT_OBJECT_0;
            if !finished {
                child.kill().unwrap();
            }
            let output = child.wait_with_output().unwrap();
            assert!(
                finished && output.status.success(),
                "bitmap capture child finished={finished}, status={}\n{}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        };

        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.to_string_lossy().into_owned());
        config::save(config::Config::default());
        clipboard::db::init();
        crate::media_resources::set_capture_scale_factor(1.0);
        let mut captured = Vec::new();
        for (index, (v5, queue)) in [(false, false), (true, false), (false, true), (true, true)]
            .into_iter()
            .enumerate()
        {
            crate::paste_queue::set_active(queue);
            let mut header = vec![0; 40];
            header[..4].copy_from_slice(&40_u32.to_le_bytes());
            header[4..8].copy_from_slice(&5000_i32.to_le_bytes());
            header[8..12].copy_from_slice(&5000_i32.to_le_bytes());
            header[12..14].copy_from_slice(&1_u16.to_le_bytes());
            header[14..16].copy_from_slice(&32_u16.to_le_bytes());
            for invalid in [vec![0], header] {
                assert!(capture_bitmap(
                    &mut ClipboardSnapshot {
                        dib: Some(invalid),
                        ..Default::default()
                    },
                    None,
                    None,
                    &AppSource::default(),
                    clipboard::CaptureContext::from(queue),
                )
                .is_err());
            }

            let pixels =
                image::RgbaImage::from_pixel(16, 12, image::Rgba([index as u8 * 40, 90, 180, 255]));
            let mut png = std::io::Cursor::new(Vec::new());
            pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
            let dib = image_convert::convert_image_bytes_to_dib(png.get_ref()).unwrap();
            let mut snapshot = ClipboardSnapshot {
                context: Some(clipboard::CaptureContext::from(queue)),
                png: Some(png.into_inner()),
                ..Default::default()
            };
            if v5 {
                snapshot.dib_v5 = Some(image_convert::convert_bitmap_to_dibv5(&dib).unwrap());
            } else {
                snapshot.dib = Some(dib);
            }
            println!("capture cold bitmap: v5={v5}, queue={queue}");
            let hash = parse_snapshot(&mut snapshot).unwrap().unwrap();
            let item = clipboard::try_get_by_hash(&hash).unwrap();
            assert_eq!(item.item_type, clipboard::item::ItemType::Image);
            let stored = crate::history_store::read_file(&item.content).unwrap();
            assert_eq!(image::load_from_memory(&stored).unwrap().to_rgba8(), pixels);
            let thumbnail =
                crate::media_resources::card_cache_path_for_bytes(&stored, 240).unwrap();
            assert!(crate::valid_png_cache_file(&thumbnail));
            assert_eq!(image::image_dimensions(&thumbnail).unwrap(), (240, 180));

            assert_eq!(
                capture_bitmap(
                    &mut ClipboardSnapshot {
                        dib: Some(image_convert::convert_image_bytes_to_dib(&stored).unwrap()),
                        ..Default::default()
                    },
                    None,
                    None,
                    &AppSource::default(),
                    clipboard::CaptureContext::from(queue),
                )
                .unwrap(),
                Some(hash.clone())
            );
            assert_eq!(clipboard::count_by_hash(&hash), 1);
            let text = format!("text after bitmap {index}");
            let text_hash = parse_snapshot(&mut ClipboardSnapshot {
                context: Some(clipboard::CaptureContext::from(queue)),
                text: Some(text.clone()),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
            assert_eq!(
                clipboard::try_get_by_hash(&text_hash).unwrap().content,
                text
            );
            assert_eq!(
                crate::paste_queue::ordered_hashes().unwrap(),
                if queue {
                    vec![hash.clone(), text_hash.clone()]
                } else {
                    Vec::new()
                }
            );
            captured.extend([hash, text_hash]);
            crate::paste_queue::set_active(false);
        }
        assert_eq!(
            clipboard::db::db()
                .query_row("SELECT count(*) FROM clipboard", [], |row| row
                    .get::<_, usize>(0))
                .unwrap(),
            captured.len()
        );

        let pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([21, 85, 170, 128]));
        let mut png = std::io::Cursor::new(Vec::new());
        pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let dib = image_convert::convert_image_bytes_to_dib(&png).unwrap();
        let v5 = image_convert::convert_bitmap_to_dibv5(&dib).unwrap();
        let mut other = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut other, image::ImageFormat::Png)
            .unwrap();
        let mut large = v5.clone();
        large[4..8].copy_from_slice(&5000_i32.to_le_bytes());
        large[8..12].copy_from_slice(&5000_i32.to_le_bytes());
        // 无合法原生 PNG 时，超预算 CF_DIBV5 仍立即拒绝、绝不降级到 CF_DIB。
        assert!(crate::clipboard_budget::is_limit_error(
            &parse_snapshot(&mut ClipboardSnapshot {
                context: Some(false.into()),
                dib_v5: Some(large),
                dib: Some(dib.clone()),
                png: None,
                ..Default::default()
            })
            .unwrap_err()
        ));
        assert!(image_convert::validate_capture_bitmap(&v5).is_ok());
        assert!(image_convert::validate_capture_bitmap(&[0]).is_err());
        let alternate = image_convert::convert_image_bytes_to_dib(other.get_ref()).unwrap();
        for (primary, secondary, candidate) in [
            (v5.clone(), alternate, Some(vec![0])),
            (vec![0], dib.clone(), None),
            (vec![0], dib.clone(), Some(vec![0])),
        ] {
            let hash = parse_snapshot(&mut ClipboardSnapshot {
                context: Some(false.into()),
                dib_v5: Some(primary),
                dib: Some(secondary),
                png: candidate,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
            let item = clipboard::try_get_by_hash(&hash).unwrap();
            let stored = crate::history_store::read_file(&item.content).unwrap();
            assert_eq!(image::load_from_memory(&stored).unwrap().to_rgba8(), pixels);
        }
        let other_png = other.into_inner();
        let other_pixels = image::load_from_memory(&other_png).unwrap().to_rgba8();
        for (bitmap, candidate, expected_pixels) in [
            (vec![0], png.clone(), &pixels),
            (vec![0], [png.as_slice(), &[0; 4]].concat(), &pixels),
            (v5.clone(), vec![0], &pixels),
            // 合法原生 PNG 优先于 CF_DIBV5。
            (v5.clone(), other_png, &other_pixels),
        ] {
            let hash = parse_snapshot(&mut ClipboardSnapshot {
                context: Some(false.into()),
                dib_v5: Some(bitmap),
                png: Some(candidate),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
            let item = clipboard::try_get_by_hash(&hash).unwrap();
            let stored = crate::history_store::read_file(&item.content).unwrap();
            assert_eq!(
                image::load_from_memory(&stored).unwrap().to_rgba8(),
                *expected_pixels
            );
        }
        assert!(parse_snapshot(&mut ClipboardSnapshot {
            context: Some(false.into()),
            dib: Some(vec![0]),
            png: Some(png[..png.len() - 12].to_vec()),
            ..Default::default()
        })
        .is_err());
    }

    #[test]
    fn capture_bitmap_prefers_valid_native_png_over_gdi_zero_alpha_dibv5() {
        // 构造真实全透明原生 PNG（末尾带 4 字节 Win32 内存零填充）与 GDI 全 0 Alpha CF_DIBV5。
        let transparent = image::RgbaImage::from_pixel(2, 2, image::Rgba([250, 10, 5, 0]));
        let mut native_png = std::io::Cursor::new(Vec::new());
        transparent
            .write_to(&mut native_png, image::ImageFormat::Png)
            .unwrap();
        let expected_png = native_png.into_inner();
        let padded_png = [expected_png.as_slice(), &[0; 4]].concat();

        let mut gdi_zero_alpha_v5 = vec![0u8; 124];
        gdi_zero_alpha_v5[..4].copy_from_slice(&124u32.to_le_bytes());
        gdi_zero_alpha_v5[4..8].copy_from_slice(&2i32.to_le_bytes());
        gdi_zero_alpha_v5[8..12].copy_from_slice(&2i32.to_le_bytes());
        gdi_zero_alpha_v5[12..14].copy_from_slice(&1u16.to_le_bytes());
        gdi_zero_alpha_v5[14..16].copy_from_slice(&32u16.to_le_bytes());
        gdi_zero_alpha_v5[16..20].copy_from_slice(&3u32.to_le_bytes());
        gdi_zero_alpha_v5[40..44].copy_from_slice(&0x00ff_0000u32.to_le_bytes());
        gdi_zero_alpha_v5[44..48].copy_from_slice(&0x0000_ff00u32.to_le_bytes());
        gdi_zero_alpha_v5[48..52].copy_from_slice(&0x0000_00ffu32.to_le_bytes());
        gdi_zero_alpha_v5[52..56].copy_from_slice(&0xff00_0000u32.to_le_bytes());
        for _ in 0..4 {
            gdi_zero_alpha_v5.extend_from_slice(&[5, 10, 250, 0]);
        }

        let selected =
            select_capture_bitmap_png(Some(padded_png), Some(gdi_zero_alpha_v5), None).unwrap();
        assert_eq!(selected, expected_png);
        assert_eq!(
            image::load_from_memory(&selected).unwrap().to_rgba8(),
            transparent
        );
    }

    #[test]
    fn capture_bitmap_falls_back_to_dibv5_and_dib_when_native_png_is_corrupted() {
        let pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([30, 120, 210, 255]));
        let mut valid_png = std::io::Cursor::new(Vec::new());
        pixels
            .write_to(&mut valid_png, image::ImageFormat::Png)
            .unwrap();
        let valid_png = valid_png.into_inner();
        let dib = image_convert::convert_image_bytes_to_dib(&valid_png).unwrap();
        let v5 = image_convert::convert_bitmap_to_dibv5(&dib).unwrap();

        // 截断损坏的 PNG 必须安全回退到 CF_DIBV5。
        let truncated_png = valid_png[..valid_png.len() - 10].to_vec();
        let from_v5 =
            select_capture_bitmap_png(Some(truncated_png.clone()), Some(v5), None).unwrap();
        assert_eq!(
            image::load_from_memory(&from_v5).unwrap().to_rgba8(),
            pixels
        );

        // PNG 与 CF_DIBV5 同时损坏时安全回退到 CF_DIB。
        let from_dib =
            select_capture_bitmap_png(Some(truncated_png), Some(vec![0; 8]), Some(dib)).unwrap();
        assert_eq!(
            image::load_from_memory(&from_dib).unwrap().to_rgba8(),
            pixels
        );
    }

    #[test]
    fn capture_bitmap_rejects_oversized_png_without_falling_back_to_dib() {
        let small_pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        let mut small_png = std::io::Cursor::new(Vec::new());
        small_pixels
            .write_to(&mut small_png, image::ImageFormat::Png)
            .unwrap();
        let small_png = small_png.into_inner();
        let small_dib = image_convert::convert_image_bytes_to_dib(&small_png).unwrap();

        // 构造 IHDR 尺寸超 16M 像素预算（5000x5000）但首尾魔数完整的 PNG，绝不可降级到小 CF_DIB。
        let mut oversized_png = small_png.clone();
        oversized_png[16..20].copy_from_slice(&5000u32.to_be_bytes());
        oversized_png[20..24].copy_from_slice(&5000u32.to_be_bytes());
        let err = select_capture_bitmap_png(Some(oversized_png), None, Some(small_dib.clone()))
            .unwrap_err();
        assert!(crate::clipboard_budget::is_limit_error(&err));

        // 字节体积超 IMAGE_SOURCE_BYTES 时同样立即返回超限错误，绝不降级。
        let mut huge_bytes_png = vec![0xAA; crate::clipboard_budget::IMAGE_SOURCE_BYTES + 1];
        huge_bytes_png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        let err =
            select_capture_bitmap_png(Some(huge_bytes_png), None, Some(small_dib)).unwrap_err();
        assert!(crate::clipboard_budget::is_limit_error(&err));
    }

    #[test]
    fn read_snapshot_does_not_fail_snapshot_budget_when_valid_png_and_large_backup_dibv5_coexist() {
        // 模拟已有大合法 PNG 占用后，剩余总预算 20 MiB 小于 48 MiB 备胎 CF_DIBV5（但备胎自身未超 64 MiB）。
        let mut remaining_bytes = 20 * crate::clipboard_budget::MIB;
        let backup_size = 48 * crate::clipboard_budget::MIB;
        let mut read_called = false;
        let backup = read_backup_bitmap_with(
            true,
            &mut remaining_bytes,
            || true,
            || Some(backup_size),
            |_| {
                read_called = true;
                Err(SnapshotFormatError::SizeLimit)
            },
        )
        .unwrap();
        assert!(backup.is_none());
        assert!(
            !read_called,
            "合法 PNG 存在时应直接跳过会撑爆总预算的备胎 DIBV5"
        );
        assert_eq!(remaining_bytes, 20 * crate::clipboard_budget::MIB);

        // 对照：若不存在合法 PNG，则大 CF_DIBV5 超过剩余预算必须严格返回超限错误。
        let err = read_backup_bitmap_with(
            false,
            &mut remaining_bytes,
            || true,
            || Some(backup_size),
            |_| Err(SnapshotFormatError::SizeLimit),
        )
        .unwrap_err();
        assert!(crate::clipboard_budget::is_limit_error(&err));
    }

    #[test]
    fn word_optional_formats_retry_access_errors_instead_of_losing_images() {
        let trace = ReadTrace::new(1, 1);
        for name in ["HTML Format", "Rich Text Format", "PNG"] {
            for code in [0, 5, 1418] {
                let mut tracker = ZeroFailureTracker::default();
                let mut degraded = Vec::new();
                let result = optional_snapshot_format_result(
                    name,
                    Err(SnapshotFormatError::Native(
                        clipboard_win::ErrorCode::new_system(code),
                    )),
                    &mut tracker,
                    1,
                    &trace,
                    &mut degraded,
                );
                assert!(
                    matches!(result, Err(SnapshotFormatError::Native(error)) if error.raw_code() == code),
                    "a transient {name} read failure must retry the snapshot, not become absent data"
                );
                assert!(degraded.is_empty());
            }
            // 即使达到最终尝试与多次失败，5 与 1418 仍绝不降级。
            for code in [5, 1418] {
                let mut tracker = ZeroFailureTracker {
                    is_final_attempt: true,
                    ..Default::default()
                };
                tracker
                    .counts
                    .insert(name, ZERO_FORMAT_DEGRADE_AFTER_FAILURES);
                let mut degraded = Vec::new();
                let result = optional_snapshot_format_result(
                    name,
                    Err(SnapshotFormatError::Native(
                        clipboard_win::ErrorCode::new_system(code),
                    )),
                    &mut tracker,
                    1,
                    &trace,
                    &mut degraded,
                );
                assert!(
                    matches!(result, Err(SnapshotFormatError::Native(error)) if error.raw_code() == code)
                );
            }
        }
        let mut tracker = ZeroFailureTracker::default();
        let mut degraded = Vec::new();
        assert!(optional_snapshot_format_result(
            "HTML Format",
            Ok(None),
            &mut tracker,
            1,
            &trace,
            &mut degraded
        )
        .unwrap()
        .is_none());
        assert!(optional_snapshot_format_result(
            "HTML Format",
            Ok(Some(Vec::new())),
            &mut tracker,
            1,
            &trace,
            &mut degraded
        )
        .unwrap()
        .is_none());
        assert!(
            optional_snapshot_format_result(
                "HTML Format",
                Err(SnapshotFormatError::Native(
                    clipboard_win::ErrorCode::new_system(13)
                )),
                &mut tracker,
                1,
                &trace,
                &mut degraded,
            )
            .unwrap()
            .is_none(),
            "a genuinely invalid optional format keeps its existing fallback"
        );
        tracker.is_final_attempt = true;
        tracker
            .counts
            .insert("HTML Format", ZERO_FORMAT_DEGRADE_AFTER_FAILURES);
        assert!(matches!(
            optional_snapshot_format_result(
                "HTML Format",
                Err(SnapshotFormatError::SizeLimit),
                &mut tracker,
                1,
                &trace,
                &mut degraded
            ),
            Err(SnapshotFormatError::SizeLimit)
        ));
    }

    #[test]
    fn capture_bitmap_rejects_truncated_oversized_png_without_falling_back_to_dib() {
        let small_pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        let mut small_png = std::io::Cursor::new(Vec::new());
        small_pixels
            .write_to(&mut small_png, image::ImageFormat::Png)
            .unwrap();
        let small_png = small_png.into_inner();
        let small_dib = image_convert::convert_image_bytes_to_dib(&small_png).unwrap();

        // 构造缺失 IEND 尾部但 IHDR 宽高超 16M 像素的截断 PNG，必须优先返回 limit_error 绝不降级到小 DIB。
        let mut truncated_oversized = small_png[..28].to_vec();
        truncated_oversized[16..20].copy_from_slice(&5000u32.to_be_bytes());
        truncated_oversized[20..24].copy_from_slice(&5000u32.to_be_bytes());
        let err =
            select_capture_bitmap_png(Some(truncated_oversized), None, Some(small_dib.clone()))
                .unwrap_err();
        assert!(crate::clipboard_budget::is_limit_error(&err));

        // 构造恰好在 24 字节截断且高度低位为 0x00（4096x4096 = 16,777,216 > 16M 像素）的超像素 PNG，
        // 必须先读原始 24B 切片返回 limit_error，不能因去尾零缩成 23B 而误降级到小 DIB。
        let mut exact_24b_4096 = small_png[..24].to_vec();
        exact_24b_4096[16..20].copy_from_slice(&4096u32.to_be_bytes());
        exact_24b_4096[20..24].copy_from_slice(&4096u32.to_be_bytes());
        assert_eq!(exact_24b_4096[23], 0x00);
        let err_24b =
            select_capture_bitmap_png(Some(exact_24b_4096), None, Some(small_dib)).unwrap_err();
        assert!(crate::clipboard_budget::is_limit_error(&err_24b));
    }

    #[test]
    fn rich_snapshot_rejects_oversized_png_in_envelope_and_parse_layer() {
        let small_pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        let mut small_png = std::io::Cursor::new(Vec::new());
        small_pixels
            .write_to(&mut small_png, image::ImageFormat::Png)
            .unwrap();
        let mut oversized_png = small_png.into_inner();
        oversized_png[16..20].copy_from_slice(&5000u32.to_be_bytes());
        oversized_png[20..24].copy_from_slice(&5000u32.to_be_bytes());

        // 读取层 check_snapshot_png_envelope 必须直接传播超限错误而非压平成 false。
        let env_err = check_snapshot_png_envelope(Some(&oversized_png)).unwrap_err();
        assert!(crate::clipboard_budget::is_limit_error(&env_err));

        // 即使伴随合法 HTML + 正文进入 parse_snapshot，也必须直接拒绝绝不落盘富文本附件。
        let mut snapshot = ClipboardSnapshot {
            context: Some(false.into()),
            text: Some("Rich with huge png".into()),
            html: Some(b"<b>Rich with huge png</b>".to_vec()),
            png: Some(oversized_png),
            ..Default::default()
        };
        let parse_err = parse_snapshot(&mut snapshot).unwrap_err();
        assert!(crate::clipboard_budget::is_limit_error(&parse_err));
    }

    #[test]
    fn same_sequence_png_first_native_zero_still_retries_after_other_format_or_lock_retries() {
        // 同代前 3 次因错误 5 / HTML Native(0) 触发重试，第 4 次 PNG 首次遇 Native(0) 必须先重试而绝不跨格式误降级。
        let mut sequence = 950;
        let mut context = clipboard::CaptureContext {
            time: 8_000,
            queue_epoch: None,
        };
        let mut reads = 0usize;
        let snapshot = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    950,
                    clipboard::CaptureContext {
                        time: 8_000,
                        queue_epoch: None,
                    },
                )
            },
            |seq, _, zero_tracker, ctx, trace| {
                reads += 1;
                let mut degraded = Vec::new();
                if reads == 1 {
                    return Err("OSError(5): access denied".into());
                }
                let html = if reads <= 3 {
                    optional_snapshot_format_result(
                        "HTML Format",
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        seq,
                        trace,
                        &mut degraded,
                    )?
                } else {
                    optional_snapshot_format_result(
                        "HTML Format",
                        Ok(Some(b"<b>ok</b>".to_vec())),
                        zero_tracker,
                        seq,
                        trace,
                        &mut degraded,
                    )?
                };
                let png = if reads == 4 {
                    // 第 4 次 PNG 首次遇 Native(0)：同代 PNG 失败计数为 0，绝不可降级！
                    optional_snapshot_format_result(
                        "PNG",
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        seq,
                        trace,
                        &mut degraded,
                    )?
                } else {
                    optional_snapshot_format_result(
                        "PNG",
                        Ok(Some(b"valid-png-bytes".to_vec())),
                        zero_tracker,
                        seq,
                        trace,
                        &mut degraded,
                    )?
                };
                Ok(Some(ClipboardSnapshot {
                    sequence: seq,
                    context: Some(ctx),
                    text: Some("ok".into()),
                    html,
                    png,
                    degraded_formats: degraded,
                    ..Default::default()
                }))
            },
            |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(reads, 5);
        assert_eq!(snapshot.png.as_deref(), Some(&b"valid-png-bytes"[..]));
        assert!(snapshot.degraded_formats.is_empty());
    }

    #[test]
    fn critical_attempt_ten_sequence_change_gets_bounded_grace_retries() {
        // 前 9 次在旧 sequence 300 失败，第 10 次切换到新 sequence 301 且首试遇 Native(0)：
        // 触发临界续命至第 11 次并在第 11 次恢复成功，绝不首试即跳也不直接放弃。
        let mut sequence = 300;
        let mut context = clipboard::CaptureContext {
            time: 1_000,
            queue_epoch: Some(1),
        };
        let mut call = 0usize;
        let mut reads = 0usize;
        let snapshot = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                call += 1;
                if call < READ_ATTEMPTS {
                    (
                        300,
                        clipboard::CaptureContext {
                            time: 1_000,
                            queue_epoch: Some(1),
                        },
                    )
                } else {
                    (
                        301,
                        clipboard::CaptureContext {
                            time: 2_000,
                            queue_epoch: Some(2),
                        },
                    )
                }
            },
            |seq, attempt, zero_tracker, ctx, trace| {
                reads += 1;
                let mut degraded = Vec::new();
                if seq == 300 {
                    return Err("OSError(5): old copy locked".into());
                }
                if attempt == READ_ATTEMPTS {
                    optional_snapshot_format_result(
                        "HTML Format",
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        seq,
                        trace,
                        &mut degraded,
                    )?;
                }
                Ok(Some(ClipboardSnapshot {
                    sequence: seq,
                    context: Some(ctx),
                    text: Some("grace-recovered".into()),
                    html: Some(b"<b>grace-recovered</b>".to_vec()),
                    degraded_formats: degraded,
                    ..Default::default()
                }))
            },
            |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(reads, READ_ATTEMPTS + 1);
        assert_eq!(snapshot.sequence, 301);
        assert_eq!(snapshot.text.as_deref(), Some("grace-recovered"));
        assert!(snapshot.degraded_formats.is_empty());
    }

    #[test]
    fn parse_snapshot_returns_error_when_degraded_png_is_masked_by_blank_text_empty_html_or_invalid_gif(
    ) {
        for queue_epoch in [None, Some(4u64)] {
            let ctx = clipboard::CaptureContext {
                time: 9_000,
                queue_epoch,
            };
            // 1. 单空格文本 + 降级 PNG
            let mut blank_text = ClipboardSnapshot {
                context: Some(ctx),
                text: Some("   ".into()),
                degraded_formats: vec!["PNG"],
                ..Default::default()
            };
            assert!(parse_snapshot(&mut blank_text).is_err());

            // 2. 空壳 HTML + 降级 PNG
            let mut empty_html = ClipboardSnapshot {
                context: Some(ctx),
                html: Some(
                    b"<html><body><!--StartFragment-->   <!--EndFragment--></body></html>".to_vec(),
                ),
                degraded_formats: vec!["PNG"],
                ..Default::default()
            };
            assert!(parse_snapshot(&mut empty_html).is_err());

            // 3. 无效头 GIF + 降级 PNG
            let mut invalid_gif = ClipboardSnapshot {
                context: Some(ctx),
                gif: Some(b"NOT_A_GIF".to_vec()),
                degraded_formats: vec!["PNG"],
                ..Default::default()
            };
            assert!(parse_snapshot(&mut invalid_gif).is_err());
        }
    }

    #[test]
    fn excel_table_with_two_blank_rows_retries_error_success_and_keeps_formats() {
        const CHILD: &str = "VPASTE_TEST_EXCEL_GAP_TAIL_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "clipboard::windows::listen::tests::excel_table_with_two_blank_rows_retries_error_success_and_keeps_formats",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "child status: {}\n{}\n{}",
                result.status,
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }

        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let mut config = config::Config::default();
        config.storage_dir = root.path().to_string_lossy().into_owned();
        config.image_ocr_enabled = false;
        config::save(config);
        clipboard::db::try_init().unwrap();

        let fragment = concat!(
            "<table><tr><td style='font-weight:bold;background-color:#fff2cc'>Header</td><td></td></tr>",
            "<tr><td></td><td style='color:#c00000'>Value</td></tr>",
            "<tr><td></td><td></td></tr><tr><td></td><td></td></tr>",
            "<tr><td style='color:#0070c0'>Tail</td><td></td></tr></table>"
        );
        let header = |start: usize, end: usize| {
            format!(
                "Version:1.0\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\n<html><body><!--StartFragment-->"
            )
        };
        let start = header(0, 0).len();
        let html = format!(
            "{}{fragment}<!--EndFragment--></body></html>\0",
            header(start, start + fragment.len())
        )
        .into_bytes();
        let rtf = br"{\rtf1\ansi\trowd\b Header\b0\cell\cell\row\trowd\cell\cf1 Value\cell\row\trowd\cell\cell\row\trowd\cell\cell\row\trowd Tail\cell\cell\row}\0".to_vec();
        let plain = "Header\t\r\n\tValue\r\n\t\r\n\t\r\nTail\t";
        let mut sequence = 770;
        let mut context = clipboard::CaptureContext {
            time: 1_000,
            queue_epoch: None,
        };
        let mut reads = 0;
        let mut waits = Vec::new();
        let mut snapshot = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    770,
                    clipboard::CaptureContext {
                        time: 1_000,
                        queue_epoch: None,
                    },
                )
            },
            |sequence, _, zero_tracker, context, trace| {
                reads += 1;
                let mut degraded = Vec::new();
                let html = if reads == 1 {
                    optional_snapshot_format_result(
                        "HTML Format",
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        sequence,
                        trace,
                        &mut degraded,
                    )?
                } else {
                    Some(html.clone())
                };
                Ok(Some(ClipboardSnapshot {
                    sequence,
                    context: Some(context),
                    app_source: AppSource {
                        name: "EXCEL".into(),
                        ..Default::default()
                    },
                    text: Some(plain.into()),
                    html,
                    rtf: (reads > 1).then(|| rtf.clone()),
                    ..Default::default()
                }))
            },
            |delay| waits.push(delay),
        )
        .unwrap()
        .unwrap();

        assert_eq!(
            reads, 2,
            "ERROR_SUCCESS 首次失败必须触发整包重读并在第 2 次恢复"
        );
        assert_eq!(waits, [Duration::from_millis(8)]);
        let hash = parse_snapshot(&mut snapshot).unwrap().unwrap();
        let item = clipboard::try_get_by_hash(&hash).unwrap();
        assert_eq!(item.item_type, clipboard::item::ItemType::Text);
        assert_eq!(item.content, plain);
        let meta = clipboard::rich_clipboard_meta(&hash).unwrap();
        assert_eq!(
            crate::history_store::read_file(&meta.html_path).unwrap(),
            html
        );
        assert_eq!(
            crate::history_store::read_file(&meta.rtf_path).unwrap(),
            rtf
        );
    }

    #[test]
    fn continuous_native_zero_on_optional_png_degrades_and_saves_unicode_html_rtf() {
        let html = b"Version:1.0\r\nStartFragment:0000000060\r\nEndFragment:0000000072\r\n<html><body><!--StartFragment--><b>Hello</b><!--EndFragment--></body></html>".to_vec();
        let rtf = br"{\rtf1\ansi {\b Hello}}".to_vec();

        for queue_epoch in [None, Some(9u64)] {
            let mut sequence = 900;
            let mut context = clipboard::CaptureContext {
                time: 5_000,
                queue_epoch,
            };
            let mut reads = 0usize;
            let snapshot = retry_snapshot_read(
                &mut sequence,
                &mut context,
                || {
                    (
                        900,
                        clipboard::CaptureContext {
                            time: 5_000,
                            queue_epoch,
                        },
                    )
                },
                |sequence, _, zero_tracker, context, trace| {
                    reads += 1;
                    let mut degraded = Vec::new();
                    let png = optional_snapshot_format_result(
                        "PNG",
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        sequence,
                        trace,
                        &mut degraded,
                    )?;
                    let snapshot = ClipboardSnapshot {
                        sequence,
                        context: Some(context),
                        app_source: AppSource {
                            name: "WINWORD".into(),
                            ..Default::default()
                        },
                        text: Some("Hello".into()),
                        html: Some(html.clone()),
                        rtf: Some(rtf.clone()),
                        png,
                        degraded_formats: degraded,
                        ..Default::default()
                    };
                    validate_degraded_snapshot_payload(&snapshot, &snapshot.degraded_formats)?;
                    Ok(Some(snapshot))
                },
                |_| {},
            )
            .unwrap()
            .unwrap();

            // 同 sequence 前 3 次重试，第 4 次降级跳过持续 Native(0) 的 PNG 并完整保留文本+HTML+RTF。
            assert_eq!(reads, ZERO_FORMAT_DEGRADE_AFTER_FAILURES + 1);
            assert_eq!(snapshot.text.as_deref(), Some("Hello"));
            assert_eq!(snapshot.html.as_deref(), Some(html.as_slice()));
            assert_eq!(snapshot.rtf.as_deref(), Some(rtf.as_slice()));
            assert!(snapshot.png.is_none());
            assert_eq!(snapshot.context.unwrap().queue_epoch, queue_epoch);
        }
    }

    #[test]
    fn continuous_native_zero_on_sole_png_or_gif_payload_returns_error() {
        for sole_format in ["PNG", "GIF"] {
            let mut sequence = 901;
            let mut context = clipboard::CaptureContext {
                time: 6_000,
                queue_epoch: Some(3),
            };
            let result = retry_snapshot_read(
                &mut sequence,
                &mut context,
                || {
                    (
                        901,
                        clipboard::CaptureContext {
                            time: 6_000,
                            queue_epoch: Some(3),
                        },
                    )
                },
                |sequence, _, zero_tracker, context, trace| {
                    let mut degraded = Vec::new();
                    let bytes = optional_snapshot_format_result(
                        sole_format,
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        sequence,
                        trace,
                        &mut degraded,
                    )?;
                    let snapshot = ClipboardSnapshot {
                        sequence,
                        context: Some(context),
                        png: (sole_format == "PNG").then_some(bytes.clone()).flatten(),
                        gif: (sole_format == "GIF").then_some(bytes).flatten(),
                        degraded_formats: degraded,
                        ..Default::default()
                    };
                    validate_degraded_snapshot_payload(&snapshot, &snapshot.degraded_formats)?;
                    Ok(Some(snapshot))
                },
                |_| {},
            );
            assert!(
                result.is_err(),
                "唯一载荷 {sole_format} 持续 Native(0) 时绝不能静默返回 Ok(None)"
            );
        }
    }

    #[test]
    fn transient_native_zero_recovers_on_second_attempt_without_degrading() {
        let mut sequence = 902;
        let mut context = clipboard::CaptureContext {
            time: 7_000,
            queue_epoch: None,
        };
        let mut reads = 0usize;
        let mut saw_degraded = false;
        let snapshot = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    902,
                    clipboard::CaptureContext {
                        time: 7_000,
                        queue_epoch: None,
                    },
                )
            },
            |sequence, _, zero_tracker, context, trace| {
                reads += 1;
                let mut degraded = Vec::new();
                let html = if reads == 1 {
                    optional_snapshot_format_result(
                        "HTML Format",
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        sequence,
                        trace,
                        &mut degraded,
                    )?
                } else {
                    Some(b"<b>Recovered</b>".to_vec())
                };
                saw_degraded |= !degraded.is_empty();
                Ok(Some(ClipboardSnapshot {
                    sequence,
                    context: Some(context),
                    text: Some("Recovered".into()),
                    html,
                    ..Default::default()
                }))
            },
            |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(reads, 2);
        assert!(!saw_degraded);
        assert_eq!(snapshot.html.as_deref(), Some(&b"<b>Recovered</b>"[..]));
    }

    #[test]
    fn sequence_change_mid_retry_resets_zero_fallback_counter() {
        let mut sequence = 100;
        let mut context = clipboard::CaptureContext {
            time: 1_000,
            queue_epoch: Some(1),
        };
        // 前 3 次在旧 sequence 100 均遇 Native(0)，第 4 次切换到新 sequence 200。
        let mut phases = [100, 100, 100, 200, 200].into_iter();
        let mut observed = Vec::new();
        let snapshot = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                let seq = phases.next().unwrap_or(200);
                (
                    seq,
                    clipboard::CaptureContext {
                        time: if seq == 100 { 1_000 } else { 2_000 },
                        queue_epoch: Some(if seq == 100 { 1 } else { 2 }),
                    },
                )
            },
            |seq, attempt, zero_tracker, ctx, trace| {
                let prior = zero_tracker.counts.get("HTML Format").copied().unwrap_or(0);
                observed.push((seq, attempt, prior));
                let mut degraded = Vec::new();
                if seq == 100 {
                    optional_snapshot_format_result(
                        "HTML Format",
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        seq,
                        trace,
                        &mut degraded,
                    )?;
                }
                // 新 sequence 200 首次（第 4 轮总循环）必须 prior == 0，先重试而不立刻跳过！
                if seq == 200 && attempt == 4 {
                    assert_eq!(prior, 0, "换代后首试计数必须已归零，绝不可降级跳过");
                    optional_snapshot_format_result(
                        "HTML Format",
                        Err(SnapshotFormatError::Native(
                            clipboard_win::ErrorCode::new_system(0),
                        )),
                        zero_tracker,
                        seq,
                        trace,
                        &mut degraded,
                    )?;
                }
                Ok(Some(ClipboardSnapshot {
                    sequence: seq,
                    context: Some(ctx),
                    text: Some("fresh-200".into()),
                    html: Some(b"<i>fresh-200</i>".to_vec()),
                    ..Default::default()
                }))
            },
            |_| {},
        )
        .unwrap()
        .unwrap();

        assert_eq!(
            observed,
            vec![
                (100, 1, 0),
                (100, 2, 1),
                (100, 3, 2),
                (200, 4, 0),
                (200, 5, 1),
            ]
        );
        assert_eq!(snapshot.sequence, 200);
        assert_eq!(snapshot.text.as_deref(), Some("fresh-200"));
        assert_eq!(snapshot.html.as_deref(), Some(&b"<i>fresh-200</i>"[..]));
        assert_eq!(snapshot.context.unwrap().time, 2_000);
        assert_eq!(snapshot.context.unwrap().queue_epoch, Some(2));
    }

    #[test]
    fn html_body_text_preserves_paragraph_breaks_outside_tables() {
        let html = "<html><body><!--StartFragment--><p>第一段</p><p>第二段</p><!--EndFragment--></body></html>";
        assert_eq!(
            html_body_text(html.as_bytes()).as_deref(),
            Some("第一段\r\n第二段")
        );
        // 表格内仍按列 tab、行 \r\n 输出，不被非表格段落逻辑破坏。
        let table = "<html><body><!--StartFragment--><table><tr><td>A</td><td>B</td></tr><tr><td>C</td><td>D</td></tr></table><!--EndFragment--></body></html>";
        assert_eq!(
            html_body_text(table.as_bytes()).as_deref(),
            Some("A\tB\r\nC\tD")
        );
    }

    #[test]
    fn extract_rtf_text_decodes_ansicpg936_chinese_and_utf16_surrogate_pairs() {
        // GBK/CP936: "中文" = D6 D0 CE C4
        let gbk_rtf = br"{\rtf1\ansi\ansicpg936 \'d6\'d0\'ce\'c4}";
        assert_eq!(
            extract_rtf_text(gbk_rtf, false).unwrap().as_deref(),
            Some("中文")
        );
        assert_eq!(
            extract_rtf_text(gbk_rtf, true).unwrap().as_deref(),
            Some("中文")
        );

        // UTF-16 代理对：U+1F600 (😀) = 0xD83D (-10179 as i16) + 0xDE00 (-8704 as i16)；
        // 裁决书示例 \u-10179?\u-8696? = 0xD83D + 0xDE08 = U+1F608 (😈)。
        let emoji_rtf = br"{\rtf1\ansi\uc1 Hi \u-10179?\u-8696?!}";
        assert_eq!(
            extract_rtf_text(emoji_rtf, false).unwrap().as_deref(),
            Some("Hi \u{1F608}!")
        );
    }

    #[test]
    fn size_limit_never_retries_or_degrades_even_on_final_attempt() {
        let trace = ReadTrace::new(500, READ_ATTEMPTS);
        let mut tracker = ZeroFailureTracker {
            is_final_attempt: true,
            ..Default::default()
        };
        tracker
            .counts
            .insert("PNG", ZERO_FORMAT_DEGRADE_AFTER_FAILURES);
        let mut degraded = Vec::new();
        assert!(matches!(
            optional_snapshot_format_result(
                "PNG",
                Err(SnapshotFormatError::SizeLimit),
                &mut tracker,
                500,
                &trace,
                &mut degraded,
            ),
            Err(SnapshotFormatError::SizeLimit)
        ));
        assert!(degraded.is_empty());

        let mut sequence = 500;
        let mut context = clipboard::CaptureContext {
            time: 1_000,
            queue_epoch: None,
        };
        let mut reads = 0;
        let err = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    500,
                    clipboard::CaptureContext {
                        time: 1_000,
                        queue_epoch: None,
                    },
                )
            },
            |_, _, _, _, _| {
                reads += 1;
                Err(crate::clipboard_budget::limit_error())
            },
            |_| panic!("超预算绝不可重试等待"),
        )
        .err()
        .unwrap();
        assert_eq!(reads, 1);
        assert!(crate::clipboard_budget::is_limit_error(&err));
    }

    #[test]
    fn native_office_catalog_payloads_are_visible() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};

        if !isolated_clipboard_test("native_office_catalog_payloads_are_visible") {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let monitor = CaptureMonitor::new().unwrap();
        for case in crate::office_test_fixtures::catalog().unwrap().cases {
            for payload in crate::office_test_fixtures::payloads(&case).unwrap() {
                let mut html = payload.html.clone();
                for key in &payload.image_keys {
                    let path = root.path().join(format!("{key}.png"));
                    fs::write(&path, crate::office_test_fixtures::image(key)).unwrap();
                    let encoded = format!(
                        "data:image/png;base64,{}",
                        STANDARD.encode(crate::office_test_fixtures::image(key))
                    );
                    html = html.replace(
                        &encoded,
                        reqwest::Url::from_file_path(path).unwrap().as_str(),
                    );
                }
                {
                    let _access = super::super::lock_clipboard_access();
                    let _clipboard = monitor.open().unwrap();
                    clipboard_win::empty().unwrap();
                    clipboard_win::raw::set_string_with(
                        &payload.text,
                        clipboard_win::options::NoClear,
                    )
                    .unwrap();
                    clipboard_win::raw::set_without_clear(
                        registered_format_code("HTML Format").unwrap(),
                        html.as_bytes(),
                    )
                    .unwrap();
                }
                let mut sequence = clipboard_sequence_number();
                let mut context = clipboard::CaptureContext {
                    time: 1000,
                    queue_epoch: None,
                };
                let mut snapshot = read_snapshot_with_retry(
                    &monitor,
                    &mut sequence,
                    &mut context,
                    crate::history_pause::pause_generation(),
                )
                .unwrap()
                .unwrap();
                snapshot.app_source.name = if case.group == "word" {
                    "WINWORD"
                } else {
                    "EXCEL"
                }
                .into();
                let hash = parse_snapshot(&mut snapshot)
                    .unwrap()
                    .expect("Office copy must enter history");
                let item = clipboard::try_get_by_hash(&hash).unwrap();
                if item.item_type == clipboard::item::ItemType::Image {
                    assert_eq!(payload.image_keys.len(), 1);
                    let bytes = crate::history_store::read_file(&item.content).unwrap();
                    assert_eq!(
                        image::load_from_memory(&bytes).unwrap().to_rgb8(),
                        image::load_from_memory(crate::office_test_fixtures::image(
                            &payload.image_keys[0]
                        ))
                        .unwrap()
                        .to_rgb8()
                    );
                } else {
                    crate::office_test_fixtures::validate_preview(&payload, &item.rich_html)
                        .unwrap();
                }
                assert!(clipboard::search("", 0, 0, 100, "")
                    .unwrap()
                    .list
                    .iter()
                    .any(|item| item.hash == hash));
            }
        }
    }

    #[test]
    fn native_capture_session_survives_an_uncoordinated_null_window_reader() {
        if !isolated_clipboard_test(
            "native_capture_session_survives_an_uncoordinated_null_window_reader",
        ) {
            return;
        }
        crate::copy_text_to_windows_clipboard("native read must stay open").unwrap();
        let monitor = CaptureMonitor::new().unwrap();
        let _access = super::super::lock_clipboard_access();
        let _clipboard = monitor.open().unwrap();
        let intruder_opened = thread::spawn(|| {
            // Simulate a clipboard reader that does not use vPaste's mutex.
            // Never write, and only close a clipboard we successfully opened.
            clipboard_win::Clipboard::new().is_ok()
        })
        .join()
        .unwrap();
        let result = get::<String, _>(formats::Unicode);
        assert!(
            result.is_ok(),
            "the native session was closed by another NULL-window reader: {result:?}"
        );
        assert!(
            !intruder_opened,
            "the reader's real HWND must exclude NULL-window opens"
        );
        assert_eq!(result.unwrap(), "native read must stay open");
    }

    #[test]
    fn native_word_rows_keep_standalone_and_mixed_pictures_in_history() {
        if !isolated_clipboard_test(
            "native_word_rows_keep_standalone_and_mixed_pictures_in_history",
        ) {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let image_path = root.path().join("word-inline-picture.png");
        fs::write(&image_path, include_bytes!("../../../icons/32x32.png")).unwrap();
        let image_url = reqwest::Url::from_file_path(&image_path).unwrap();
        let monitor = CaptureMonitor::new().unwrap();
        for text in ["\r\n", "Word line with picture\r\n"] {
            let html = format!(
                "<html><body><!--StartFragment--><p>{text}</p><!--[if gte vml 1]><v:shape><v:imagedata src=\"{image_url}\"/></v:shape><![endif]--><!--EndFragment--></body></html>"
            );
            {
                let _access = super::super::lock_clipboard_access();
                let _clipboard = monitor.open().unwrap();
                clipboard_win::empty().unwrap();
                clipboard_win::raw::set_string_with(text, clipboard_win::options::NoClear).unwrap();
                clipboard_win::raw::set_without_clear(
                    registered_format_code("HTML Format").unwrap(),
                    html.as_bytes(),
                )
                .unwrap();
            }
            let mut sequence = clipboard_sequence_number();
            let mut context = clipboard::CaptureContext {
                time: 1000,
                queue_epoch: None,
            };
            let mut snapshot = read_snapshot_with_retry(
                &monitor,
                &mut sequence,
                &mut context,
                crate::history_pause::pause_generation(),
            )
            .unwrap()
            .expect("published Word row must not be skipped");
            assert!(
                snapshot.html.is_some(),
                "capture must retain the native HTML format"
            );
            snapshot.app_source = AppSource {
                name: "WINWORD".into(),
                ..Default::default()
            };
            let hash = parse_snapshot(&mut snapshot)
                .unwrap()
                .expect("row must enter history");
            complete_capture(sequence, Ok(Some(hash.clone())));
            assert_eq!(wait_for_capture().unwrap(), Some(hash.clone()));
            let item = clipboard::try_get_by_hash(&hash).unwrap();
            if text.trim().is_empty() {
                assert_eq!(item.item_type, clipboard::item::ItemType::Image);
                assert!(Path::new(&item.content).is_file());
            } else {
                assert_eq!(item.item_type, clipboard::item::ItemType::Text);
                assert!(item.content.contains("Word line with picture"));
                assert!(item.rich_html.contains("data:image/png;base64,"));
                let meta = clipboard::rich_clipboard_meta(&hash).unwrap();
                assert!(
                    Path::new(&meta.html_path).is_file(),
                    "rich formats must be available for paste"
                );
            }
        }
    }

    #[test]
    fn native_word_margin_row_with_large_vml_fallback_remains_visible() {
        if !isolated_clipboard_test(
            "native_word_margin_row_with_large_vml_fallback_remains_visible",
        ) {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let mut image_urls = Vec::new();
        for name in ["clip_image001.png", "clip_image002.png"] {
            let path = root.path().join(name);
            fs::write(&path, include_bytes!("../../../icons/32x32.png")).unwrap();
            image_urls.push(reqwest::Url::from_file_path(path).unwrap());
        }
        let metadata = "A".repeat(854_000);
        let html = format!(
            "<html><body><table><tr><td>&nbsp;<!--[if gte vml 1]><v:shape o:gfxdata=\"{metadata}\"><v:imagedata src=\"{}\"/></v:shape><![endif]--><![if !vml]><img width=32 height=32 src=\"{}\"><![endif]></td></tr></table></body></html>",
            image_urls[0], image_urls[1]
        );
        let monitor = CaptureMonitor::new().unwrap();
        {
            let _access = super::super::lock_clipboard_access();
            let _clipboard = monitor.open().unwrap();
            clipboard_win::empty().unwrap();
            clipboard_win::raw::set_string_with("\r\n", clipboard_win::options::NoClear).unwrap();
            clipboard_win::raw::set_without_clear(
                registered_format_code("HTML Format").unwrap(),
                html.as_bytes(),
            )
            .unwrap();
        }
        let mut sequence = clipboard_sequence_number();
        let mut context = clipboard::CaptureContext {
            time: 1000,
            queue_epoch: None,
        };
        let mut snapshot = read_snapshot_with_retry(
            &monitor,
            &mut sequence,
            &mut context,
            crate::history_pause::pause_generation(),
        )
        .unwrap()
        .unwrap();
        snapshot.app_source.name = "WINWORD".into();
        let hash = parse_snapshot(&mut snapshot).unwrap().unwrap();
        let item = clipboard::try_get_by_hash(&hash).unwrap();
        assert_eq!(
            item.rich_html.matches("data:image/").count(),
            1,
            "the HTML fallback must render once without its oversized VML metadata"
        );
        assert!(clipboard::search("", 0, 0, 10, "")
            .unwrap()
            .list
            .iter()
            .any(|item| item.hash == hash));
        let meta = clipboard::rich_clipboard_meta(&hash).unwrap();
        assert_eq!(
            crate::history_store::read_file(&meta.html_path).unwrap(),
            html.as_bytes()
        );
    }

    #[test]
    fn native_word_null_placeholder_does_not_reuse_stale_picture() {
        use base64::Engine as _;

        if !isolated_clipboard_test("native_word_null_placeholder_does_not_reuse_stale_picture") {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let monitor = CaptureMonitor::new().unwrap();
        let mut previous_hash = None;
        for copy in [1, 2] {
            let picture: &[u8] = if copy == 1 {
                include_bytes!("../../../icons/32x32.png")
            } else {
                include_bytes!("../../../icons/128x128.png")
            };
            let paths = [
                root.path().join(format!("copy-{copy}-vml.png")),
                root.path().join(format!("copy-{copy}-fallback.png")),
            ];
            for path in &paths {
                fs::write(path, picture).unwrap();
            }
            let vml_url = reqwest::Url::from_file_path(&paths[0]).unwrap();
            let fallback_url = reqwest::Url::from_file_path(&paths[1]).unwrap();
            let html = format!(
                "<html><body><table><tr><td>&nbsp;<!--[if gte vml 1]><v:shape o:gfxdata=\"{}\"><v:imagedata src=\"{vml_url}\"/></v:shape><![endif]--><![if !vml]><img width=32 height=32 src=\"{fallback_url}\"><![endif]></td></tr></table></body></html>",
                "A".repeat(854_000)
            );
            {
                let _access = super::super::lock_clipboard_access();
                let _clipboard = monitor.open().unwrap();
                clipboard_win::empty().unwrap();
                clipboard_win::raw::set_string_with("\0", clipboard_win::options::NoClear).unwrap();
                clipboard_win::raw::set_without_clear(
                    registered_format_code("HTML Format").unwrap(),
                    html.as_bytes(),
                )
                .unwrap();
                clipboard_win::raw::set_without_clear(
                    registered_format_code("Rich Text Format").unwrap(),
                    b"{\\rtf1\\ansi}\0",
                )
                .unwrap();
            }
            let mut sequence = clipboard_sequence_number();
            let mut context = clipboard::CaptureContext {
                time: 1000 + copy,
                queue_epoch: None,
            };
            let mut snapshot = read_snapshot_with_retry(
                &monitor,
                &mut sequence,
                &mut context,
                crate::history_pause::pause_generation(),
            )
            .unwrap()
            .unwrap();
            assert_eq!(snapshot.text.as_deref(), Some(""));
            assert_eq!(
                rich_preview_text(None, snapshot.rtf.as_deref()).as_deref(),
                Some("\0"),
                "Word's NUL-terminated, image-only RTF must exercise the invisible text fallback"
            );
            assert!(snapshot.dib.is_none() && snapshot.dib_v5.is_none() && snapshot.png.is_none());
            snapshot.app_source.name = "WINWORD".into();
            let hash = parse_snapshot(&mut snapshot).unwrap().unwrap();
            if let Some(previous_hash) = &previous_hash {
                assert_ne!(
                    &hash, previous_hash,
                    "different Word pictures must not share a NUL-only history key"
                );
                let item = clipboard::try_get_by_hash(&hash).unwrap();
                assert_eq!(item.rich_html.matches("data:image/").count(), 1);
                assert!(item
                    .rich_html
                    .contains(&base64::engine::general_purpose::STANDARD.encode(picture)));
                assert!(clipboard::search("", 0, 0, 10, "")
                    .unwrap()
                    .list
                    .iter()
                    .any(|item| item.hash == hash));
                let meta = clipboard::rich_clipboard_meta(&hash).unwrap();
                assert_eq!(
                    crate::history_store::read_file(&meta.html_path).unwrap(),
                    html.as_bytes(),
                    "the new copy must retain its own original HTML, not the first copy's"
                );
            }
            previous_hash = Some(hash);
            // Word cleans up its old temporary images. Do not materialize the
            // first row beforehand: a warmed preview cache would mask stale paths.
            for path in paths {
                fs::remove_file(path).unwrap();
            }
        }
    }

    #[test]
    fn missing_word_capture_notification_is_recovered_before_activation_times_out() {
        if !isolated_clipboard_test(
            "missing_word_capture_notification_is_recovered_before_activation_times_out",
        ) {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        // Publish before registering the monitor, so no OS notification is pending.
        crate::copy_text_to_windows_clipboard("internal recovery probe").unwrap();
        let sequence = clipboard_sequence_number();
        let previous = sequence.wrapping_sub(1);
        LATEST_CAPTURE_SEQUENCE.store(previous, Ordering::SeqCst);
        complete_capture(previous, Ok(None));
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader_done = done.clone();
        let (ready, started) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut monitor = CaptureMonitor::new().unwrap();
            while monitor.try_recv() {}
            ready.send(()).unwrap();
            // Test-only polling avoids hanging a failing baseline. Production
            // blocks on the native message queue; coordination uses this channel.
            while !reader_done.load(Ordering::SeqCst) {
                if monitor.try_recv() {
                    let mut current = clipboard_sequence_number();
                    let mut context = clipboard::CaptureContext {
                        time: 1,
                        queue_epoch: None,
                    };
                    let result = read_snapshot_with_retry(
                        &monitor,
                        &mut current,
                        &mut context,
                        crate::history_pause::pause_generation(),
                    )
                    .map(|snapshot| {
                        assert!(
                            snapshot.is_none(),
                            "internal markers still apply to requested captures"
                        );
                        None
                    });
                    complete_capture(current, result);
                    return true;
                }
                thread::yield_now();
            }
            false
        });
        started.recv().unwrap();
        let result = wait_for_capture();
        done.store(true, Ordering::SeqCst);
        let recovered = reader.join().unwrap();
        assert!(
            result.is_ok(),
            "activation waited without asking the reader for the missing sequence: {result:?}"
        );
        assert!(recovered);
        assert_eq!(result.unwrap(), None);
        assert_eq!(LATEST_CAPTURE_SEQUENCE.load(Ordering::SeqCst), sequence);
    }

    #[test]
    fn clipboard_retry_recovers_excel_publication_and_delayed_rendering() {
        let mut sequence = 4691;
        let mut context = clipboard::CaptureContext {
            time: 1000,
            queue_epoch: Some(7),
        };
        let mut phases = [4691, 4722, 4723].into_iter();
        let mut reads = Vec::new();
        let mut waits = Vec::new();
        let snapshot = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    phases.next().expect("unexpected extra attempt"),
                    clipboard::CaptureContext {
                        time: 1010,
                        queue_epoch: Some(7),
                    },
                )
            },
            |sequence, attempt, _, context, _| {
                reads.push(sequence);
                match attempt {
                    1 => Err("OSError(5): access denied".into()),
                    2 => Err("OSError(1418): clipboard not open".into()),
                    _ => Ok(Some(ClipboardSnapshot {
                        sequence,
                        context: Some(context),
                        app_source: AppSource {
                            name: "EXCEL".into(),
                            ..Default::default()
                        },
                        text: Some("cell one\tcell two".into()),
                        html: Some(
                            b"<table><tr><td>cell one</td><td>cell two</td></tr></table>".to_vec(),
                        ),
                        ..Default::default()
                    })),
                }
            },
            |delay| waits.push(delay),
        )
        .expect("one Excel copy must be recovered without another notification")
        .unwrap();
        assert_eq!(reads, [4691, 4722, 4723]);
        assert_eq!(sequence, 4723);
        assert_eq!(snapshot.sequence, 4723);
        assert_eq!(snapshot.app_source.name, "EXCEL");
        assert_eq!(snapshot.text.as_deref(), Some("cell one\tcell two"));
        assert!(snapshot.html.is_some());
        assert_eq!(waits, [Duration::from_millis(8), Duration::from_millis(16)]);
    }

    #[test]
    fn clipboard_retry_new_copy_uses_fresh_snapshot_and_queue_session() {
        let mut sequence = 10;
        let mut context = clipboard::CaptureContext {
            time: 1000,
            queue_epoch: Some(7),
        };
        let mut phases = [10, 20].into_iter();
        let mut reads = Vec::new();
        let snapshot = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    phases.next().unwrap(),
                    clipboard::CaptureContext {
                        time: 2000,
                        queue_epoch: Some(8),
                    },
                )
            },
            |sequence, _, _, context, _| {
                reads.push((sequence, context.time, context.queue_epoch));
                if sequence == 10 {
                    return Err("old incomplete Excel read failed".into());
                }
                Ok(Some(ClipboardSnapshot {
                    sequence,
                    context: Some(context),
                    app_source: AppSource {
                        name: "Chrome".into(),
                        ..Default::default()
                    },
                    text: Some("new copy".into()),
                    ..Default::default()
                }))
            },
            |_| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(reads, [(10, 1000, Some(7)), (20, 2000, Some(8))]);
        assert_eq!(snapshot.app_source.name, "Chrome");
        assert_eq!(snapshot.text.as_deref(), Some("new copy"));
        assert!(snapshot.html.is_none());
        assert_eq!(context.queue_epoch, Some(8));
        assert_eq!(snapshot.context.unwrap().time, 2000);
    }

    #[test]
    fn clipboard_retry_catches_up_before_first_read_and_preserves_ignored_result() {
        let mut sequence = 10;
        let mut context = clipboard::CaptureContext {
            time: 1000,
            queue_epoch: Some(7),
        };
        let ignored = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    11,
                    clipboard::CaptureContext {
                        time: 2000,
                        queue_epoch: None,
                    },
                )
            },
            |sequence, attempt, _, context, _| {
                assert_eq!(sequence, 11);
                assert_eq!(attempt, 1);
                assert_eq!(context.time, 2000);
                assert!(context.queue_epoch.is_none());
                // Internal, sensitive, or ignored sources remain ignored.
                Ok(None)
            },
            |_| panic!("an ignored copy must not be retried"),
        )
        .unwrap();
        assert!(ignored.is_none());
        assert_eq!(sequence, 11);
    }

    #[test]
    fn clipboard_retry_success_is_immediate_and_keeps_original_context() {
        let mut sequence = 10;
        let mut context = clipboard::CaptureContext {
            time: 1000,
            queue_epoch: Some(7),
        };
        let snapshot = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    10,
                    clipboard::CaptureContext {
                        time: 2000,
                        queue_epoch: None,
                    },
                )
            },
            |sequence, attempt, _, context, _| {
                assert_eq!(attempt, 1);
                Ok(Some(ClipboardSnapshot {
                    sequence,
                    context: Some(context),
                    text: Some("fast copy".into()),
                    ..Default::default()
                }))
            },
            |_| panic!("successful copies must not add a retry delay"),
        )
        .unwrap()
        .unwrap();
        let captured_context = snapshot.context.unwrap();
        assert_eq!(captured_context.time, 1000);
        assert_eq!(captured_context.queue_epoch, Some(7));
    }

    #[test]
    fn clipboard_retry_size_limit_is_terminal() {
        let mut sequence = 10;
        let mut context = clipboard::CaptureContext {
            time: 1000,
            queue_epoch: None,
        };
        let error = retry_snapshot_read(
            &mut sequence,
            &mut context,
            || {
                (
                    10,
                    clipboard::CaptureContext {
                        time: 2000,
                        queue_epoch: None,
                    },
                )
            },
            |_, attempt, _, _, _| {
                assert_eq!(attempt, 1);
                Err("复制内容超过安全大小限制，未加入记录".into())
            },
            |_| panic!("oversized copies must not be read repeatedly"),
        )
        .err()
        .unwrap();
        assert!(error.starts_with("复制内容超过"));
    }

    #[test]
    fn clipboard_retry_churn_and_native_failures_keep_a_fixed_retry_budget() {
        for changing_sequence in [false, true] {
            let mut sequence = 10;
            let mut context = clipboard::CaptureContext {
                time: 1000,
                queue_epoch: None,
            };
            let mut current = 10;
            let mut reads = 0;
            let mut waits = Vec::new();
            let result = retry_snapshot_read(
                &mut sequence,
                &mut context,
                || {
                    current += u32::from(changing_sequence);
                    (
                        current,
                        clipboard::CaptureContext {
                            time: 2000,
                            queue_epoch: None,
                        },
                    )
                },
                |_, attempt, _, _, _| {
                    reads += 1;
                    assert_eq!(attempt, reads);
                    Err("clipboard remains unavailable".into())
                },
                |delay| waits.push(delay),
            );
            assert!(result.is_err());
            let expected_budget = if changing_sequence {
                MAX_TOTAL_READ_ATTEMPTS
            } else {
                READ_ATTEMPTS
            };
            assert_eq!(
                reads, expected_budget,
                "sequence changes must remain strictly bounded by the hard retry cap"
            );
            assert_eq!(
                waits.len(),
                expected_budget - 1,
                "do not sleep after the final failure"
            );
            assert!(waits
                .iter()
                .all(|delay| *delay <= Duration::from_millis(MAX_RETRY_DELAY_MS)));
        }
    }

    fn isolated_clipboard_test(test_name: &str) -> bool {
        // A separate process/window station owns a separate clipboard. Never run
        // this writer/reader race against the user's desktop or clipboard history.
        const CHILD_FLAG: &str = "VPASTE_ISOLATED_CLIPBOARD_TEST";
        if std::env::var_os(CHILD_FLAG).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(format!("clipboard::windows::listen::tests::{test_name}"))
                .arg("--nocapture")
                .env(CHILD_FLAG, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "child status: {}\n{}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return false;
        }
        #[link(name = "user32")]
        extern "system" {
            fn CreateWindowStationW(
                name: *const u16,
                flags: u32,
                access: u32,
                security: *const std::ffi::c_void,
            ) -> isize;
            fn SetProcessWindowStation(station: isize) -> i32;
            fn CreateDesktopW(
                name: *const u16,
                device: *const u16,
                mode: *const std::ffi::c_void,
                flags: u32,
                access: u32,
                security: *const std::ffi::c_void,
            ) -> isize;
            fn SetThreadDesktop(desktop: isize) -> i32;
        }
        let name = format!("vPaste-clipboard-test-{}\0", std::process::id())
            .encode_utf16()
            .collect::<Vec<_>>();
        unsafe {
            // CWF_CREATE_ONLY: never attach to an existing station or share its clipboard.
            let station = CreateWindowStationW(name.as_ptr(), 1, 0x37f, std::ptr::null());
            assert_ne!(
                station,
                0,
                "cannot create isolated clipboard station: {}",
                std::io::Error::last_os_error()
            );
            assert_ne!(SetProcessWindowStation(station), 0);
            let desktop_name = "Default\0".encode_utf16().collect::<Vec<_>>();
            let desktop = CreateDesktopW(
                desktop_name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                0x1ff,
                std::ptr::null(),
            );
            assert_ne!(desktop, 0);
            assert_ne!(SetThreadDesktop(desktop), 0);
        }
        // Handles are released when this short-lived child exits; its other tests
        // must never run after switching the process-wide window station.
        true
    }

    #[test]
    fn internal_text_is_never_visible_without_its_marker() {
        if !isolated_clipboard_test("internal_text_is_never_visible_without_its_marker") {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        let monitor = CaptureMonitor::new().unwrap();
        crate::copy_text_to_windows_clipboard("internal catch-up text").unwrap();
        let published_sequence = clipboard_sequence_number();
        let mut sequence = published_sequence.wrapping_sub(1);
        let mut context = clipboard::CaptureContext {
            time: 1,
            queue_epoch: None,
        };
        let mut tracker = ZeroFailureTracker::default();
        let pause_generation = crate::history_pause::pause_generation();
        assert!(read_snapshot(
            &monitor,
            sequence,
            pause_generation,
            false,
            &mut tracker,
            context,
            &ReadTrace::new(sequence, 1)
        )
        .is_err());
        let captured =
            read_snapshot_with_retry(&monitor, &mut sequence, &mut context, pause_generation)
                .unwrap();
        assert_eq!(sequence, published_sequence);
        assert!(context.time > 1);
        assert!(
            captured.is_none(),
            "catch-up must still honor internal markers"
        );
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader_done = done.clone();
        let (ready, started) = mpsc::channel();
        let (request_sample, sample_requests) = mpsc::channel::<()>();
        let (sample_observed, observed_samples) = mpsc::channel::<()>();
        let reader = thread::spawn(move || {
            let monitor = CaptureMonitor::new().unwrap();
            ready.send(()).unwrap();
            let mut unmarked = 0;
            let mut marked = 0;
            let mut sample_pending = false;
            while !reader_done.load(Ordering::SeqCst) {
                // A checkpoint must acknowledge a read started after its request,
                // not a queued observation from before the writer's latest batch.
                sample_pending |= sample_requests.try_recv().is_ok();
                let sequence = clipboard_sequence_number();
                let mut tracker = ZeroFailureTracker::default();
                match read_snapshot(
                    &monitor,
                    sequence,
                    crate::history_pause::pause_generation(),
                    false,
                    &mut tracker,
                    clipboard::CaptureContext {
                        time: 1,
                        queue_epoch: None,
                    },
                    &ReadTrace::new(sequence, 1),
                ) {
                    Ok(Some(snapshot)) if snapshot.text.is_some() => unmarked += 1,
                    Ok(None) => {
                        marked += 1;
                        if sample_pending {
                            sample_observed.send(()).unwrap();
                            sample_pending = false;
                        }
                    }
                    _ => {}
                }
                thread::yield_now();
            }
            (unmarked, marked)
        });
        let observation_timeout = Duration::from_secs(5);
        started
            .recv_timeout(observation_timeout)
            .expect("native reader did not initialize");
        let mut successful_writes = 0;
        let mut observed_batches = 0;
        let mut observation_error = None;
        for attempt in 0..500 {
            if crate::copy_text_to_windows_clipboard("internal queue text").is_ok() {
                successful_writes += 1;
            }
            thread::yield_now();
            // Keep all 500 concurrent write attempts, but give the native reader
            // an acknowledged turn between batches instead of stopping it unseen.
            if (attempt + 1) % 25 == 0 && observation_error.is_none() {
                if let Err(error) = request_sample.send(()) {
                    observation_error = Some(format!("reader request failed: {error}"));
                } else if let Err(error) = observed_samples.recv_timeout(observation_timeout) {
                    observation_error = Some(format!("marked read was not observed: {error}"));
                } else {
                    observed_batches += 1;
                }
            }
        }
        done.store(true, Ordering::SeqCst);
        let (unmarked, marked) = reader.join().unwrap();
        assert!(
            successful_writes > 0 && marked > 0,
            "native reader/writer did not run: writes={successful_writes}, marked={marked}, batches={observed_batches}, observation_error={observation_error:?}"
        );
        assert_eq!(
            unmarked, 0,
            "a capture can re-enqueue vPaste's own text before its marker is written"
        );
        assert!(
            observation_error.is_none(),
            "native interleaving failed: {observation_error:?}; writes={successful_writes}, marked={marked}, batches={observed_batches}"
        );
        assert_eq!(observed_batches, 20, "every write batch needs a fresh read");
    }

    fn qq_text_snapshot(sequence: u32, text: &str, rich: bool) -> ClipboardSnapshot {
        ClipboardSnapshot {
            sequence,
            context: Some(clipboard::CaptureContext {
                time: 1000 + u64::from(sequence) * 10,
                queue_epoch: None,
            }),
            app_source: AppSource {
                name: "QQ".to_string(),
                exe_path: PathBuf::from("QQ.exe"),
                ..Default::default()
            },
            text: Some(text.to_string()),
            html: rich.then(|| format!("<b>{text}</b>").into_bytes()),
            ..Default::default()
        }
    }

    #[test]
    fn qq_plain_then_rich_phases_produce_one_complete_queue_item_per_copy() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        crate::paste_queue::set_active(true);
        let epoch = crate::paste_queue::activation_epoch();
        let (sender, receiver) = mpsc::sync_channel(MAX_BUFFERED_CAPTURES);
        let bytes = Arc::new(Mutex::new(0));
        for number in 1..=5 {
            for rich in [false, true] {
                let mut snapshot =
                    qq_text_snapshot(number * 2 + u32::from(rich), &number.to_string(), rich);
                snapshot.context.as_mut().unwrap().queue_epoch = Some(epoch);
                // Sometimes the first Windows update has no owner, even though
                // the next, rich update is actually owned by the active QQ app.
                if !rich && number % 2 == 0 {
                    snapshot.ownerless_foreground_exe =
                        Some(std::mem::take(&mut snapshot.app_source).exe_path);
                }
                buffer_snapshot(snapshot, &sender, &bytes).unwrap();
            }
        }
        drop(sender);
        let mut pending = None;
        let mut processed = Vec::new();
        while let Some(mut buffered) = next_buffered_snapshot(&receiver, &mut pending) {
            processed.push(parse_snapshot(&mut buffered.snapshot).unwrap().unwrap());
        }
        let queue = crate::paste_queue::ordered_hashes().unwrap();
        crate::paste_queue::set_active(false);
        assert_eq!(
            processed.len(),
            5,
            "one QQ copy must not persist both format phases"
        );
        assert_eq!(queue, processed);
        for (index, hash) in processed.iter().enumerate() {
            let item = clipboard::try_get_by_hash(hash).unwrap();
            assert_eq!(item.content, (index + 1).to_string());
            assert_eq!(item.app_source, "QQ");
            assert_eq!(item.time, 1000 + (index as u64 + 1) * 20);
            assert!(clipboard::rich_clipboard_meta(hash).is_some());
        }
        let count: usize = clipboard::db::db()
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            count, 5,
            "history must not retain the incomplete plain phase either"
        );
        assert_eq!(*bytes.lock().unwrap(), 0);

        let mut unmatched = qq_text_snapshot(12, "separate ownerless copy", false);
        unmatched.ownerless_foreground_exe =
            Some(std::mem::take(&mut unmatched.app_source).exe_path);
        let hash = parse_snapshot(&mut unmatched).unwrap().unwrap();
        let item = clipboard::try_get_by_hash(&hash).unwrap();
        assert!(
            item.app_source.is_empty(),
            "a hint alone must not label a record"
        );
    }

    #[test]
    fn chrome_linked_selection_buffers_one_rich_record_for_history_and_queue() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        crate::paste_queue::set_active(true);
        let epoch = crate::paste_queue::activation_epoch();
        let (sender, receiver) = mpsc::sync_channel(6);
        let bytes = Arc::new(Mutex::new(0));
        for (sequence, gap, selection, fallback, markup) in [
            (
                1,
                28,
                "\nRelease notes\n",
                "Release notes\r\n[Open article]",
                "<div><a href='https://example.com/notes'>Release notes</a><br></div>",
            ),
            (
                3,
                86,
                "Build\ncommands",
                "Build\r\ncommands\r\nReference",
                "<div><strong>Build</strong><br><a href='https://example.com/build'>commands</a></div>",
            ),
            (
                5,
                50,
                "\nRelease notes\n",
                "Release notes\r\n[Open article]",
                "<div><a href='https://example.com/notes'>Release notes</a><br></div>",
            ),
        ] {
            let time = 1000 + 1000 * u64::from(sequence);
            for (offset, text) in [(0, selection), (1, fallback)] {
                let mut snapshot = qq_text_snapshot(sequence + offset, text, false);
                snapshot.app_source.name = "chrome".into();
                snapshot.app_source.exe_path = PathBuf::from("Chrome.exe");
                snapshot.context = Some(clipboard::CaptureContext {
                    time: time + u64::from(offset) * gap,
                    queue_epoch: Some(epoch),
                });
                if offset == 1 {
                    let header = |start, end| {
                        format!("Version:1.0\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\nSourceURL:https://example.com/\r\n")
                    };
                    let start = header(0, 0).len();
                    snapshot.html = Some(format!("{}{markup}", header(start, start + markup.len())).into_bytes());
                }
                buffer_snapshot(snapshot, &sender, &bytes).unwrap();
            }
        }
        drop(sender);
        let mut pending = None;
        let mut processed = Vec::new();
        while let Some(mut buffered) = next_buffered_snapshot(&receiver, &mut pending) {
            processed.push(parse_snapshot(&mut buffered.snapshot).unwrap().unwrap());
        }
        let queue = crate::paste_queue::ordered_hashes().unwrap();
        crate::paste_queue::set_active(false);
        assert_eq!(processed.len(), 3, "one completed capture per gesture");
        assert_eq!(
            processed[0], processed[2],
            "a new copy of the same formatted selection reuses its record"
        );
        assert_eq!(queue, [processed[1].clone(), processed[0].clone()]);
        assert_eq!(*bytes.lock().unwrap(), 0);
        for (hash, time, fallback) in [
            (&processed[0], 6000, "Release notes\r\n[Open article]"),
            (&processed[1], 4000, "Build\r\ncommands\r\nReference"),
        ] {
            let item = clipboard::try_get_by_hash(hash).unwrap();
            assert_eq!((item.time, item.content.as_str()), (time, fallback));
            assert!(clipboard::rich_clipboard_meta(hash).is_some());
        }
        let history: usize = clipboard::db::db()
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        assert_eq!(history, 2);
    }

    #[test]
    fn chrome_format_completion_does_not_merge_a_distinct_selection_or_owner() {
        let mut plain = qq_text_snapshot(1, "Release notes", false);
        let mut rich = qq_text_snapshot(2, "Release notes with links", true);
        rich.html = Some(b"<a href='https://example.com'>Release notes</a>".to_vec());
        assert!(
            !rich.is_rich_completion_of(&plain),
            "the HTML fallback is Chrome-only"
        );
        for snapshot in [&mut plain, &mut rich] {
            snapshot.app_source.name = "chrome".into();
            snapshot.app_source.exe_path = PathBuf::from("chrome.exe");
        }
        assert!(rich.is_rich_completion_of(&plain));
        rich.context.as_mut().unwrap().time += 100;
        assert!(!rich.is_rich_completion_of(&plain));
        rich.context.as_mut().unwrap().time -= 100;
        rich.html = Some(b"<a href='https://example.com'>Release notes for May</a>".to_vec());
        assert!(
            !rich.is_rich_completion_of(&plain),
            "a prefix match is not enough"
        );
        rich.html = Some(b"<a href='https://example.com'>Releasenotes</a>".to_vec());
        assert!(
            !rich.is_rich_completion_of(&plain),
            "a missing word boundary changes the selection"
        );
        rich.html = Some(b"<a href='https://example.com'>Release notes</a>".to_vec());
        plain.app_source = AppSource::default();
        plain.ownerless_foreground_exe = Some(PathBuf::from("other.exe"));
        assert!(!rich.is_rich_completion_of(&plain));
    }

    #[test]
    fn ownerless_text_needs_a_followup_with_a_corroborating_clipboard_owner() {
        let mut plain = qq_text_snapshot(1, "text", false);
        plain.app_source = AppSource::default();
        let rich = qq_text_snapshot(2, "text", true);
        assert!(!rich.is_rich_completion_of(&plain));
        plain.ownerless_foreground_exe = Some(PathBuf::from("Other.exe"));
        assert!(!rich.is_rich_completion_of(&plain));
        plain.ownerless_foreground_exe = Some(rich.app_source.exe_path.clone());
        assert!(rich.is_rich_completion_of(&plain));
        let mut mismatched_owned_plain = qq_text_snapshot(1, "text", false);
        mismatched_owned_plain.app_source.name = "Other".into();
        mismatched_owned_plain.app_source.exe_path = PathBuf::from("Other.exe");
        mismatched_owned_plain.ownerless_foreground_exe = plain.ownerless_foreground_exe.clone();
        assert!(!rich.is_rich_completion_of(&mismatched_owned_plain));
        let mut unowned_rich = rich;
        unowned_rich.ownerless_foreground_exe = plain.ownerless_foreground_exe.clone();
        unowned_rich.app_source = AppSource::default();
        assert!(!unowned_rich.is_rich_completion_of(&plain));
    }

    #[test]
    fn text_phase_coalescing_preserves_distinct_copies_and_formats() {
        let first = qq_text_snapshot(1, "1", false);
        let rich = qq_text_snapshot(2, "1", true);
        assert!(rich.is_rich_completion_of(&first));
        for change in 0..8 {
            let mut next = qq_text_snapshot(2, "1", true);
            match change {
                0 => next.text = Some("2".to_string()),
                1 => next.app_source.name = "Chrome".to_string(),
                2 => next.app_source.exe_path = PathBuf::from("other.exe"),
                3 => next.context.as_mut().unwrap().queue_epoch = Some(2),
                4 => next.context.as_mut().unwrap().time += 100,
                5 => next.context.as_mut().unwrap().time = 0,
                6 => next.html = None,
                _ => next.gif = Some(b"GIF89a".to_vec()),
            }
            let (sender, receiver) = mpsc::sync_channel(2);
            let bytes = Arc::new(Mutex::new(0));
            buffer_snapshot(qq_text_snapshot(1, "1", false), &sender, &bytes).unwrap();
            buffer_snapshot(next, &sender, &bytes).unwrap();
            drop(sender);
            let mut pending = None;
            assert_eq!(
                next_buffered_snapshot(&receiver, &mut pending)
                    .unwrap()
                    .snapshot
                    .sequence,
                1
            );
            assert_eq!(
                next_buffered_snapshot(&receiver, &mut pending)
                    .unwrap()
                    .snapshot
                    .sequence,
                2
            );
            assert!(next_buffered_snapshot(&receiver, &mut pending).is_none());
            assert_eq!(*bytes.lock().unwrap(), 0);
        }
        // Distinct rich formatting remains meaningful; do not deduplicate all text.
        let mut other_rich = qq_text_snapshot(3, "1", true);
        other_rich.html = Some(b"<i>1</i>".to_vec());
        assert!(!other_rich.is_rich_completion_of(&rich));
    }

    #[test]
    fn plain_text_is_finalized_without_a_followup_and_backlogs_do_not_add_waits() {
        let (sender, receiver) = mpsc::sync_channel(2);
        let bytes = Arc::new(Mutex::new(0));
        buffer_snapshot(qq_text_snapshot(1, "1", false), &sender, &bytes).unwrap();
        let mut pending = None;
        let started = Instant::now();
        let first = next_buffered_snapshot(&receiver, &mut pending).unwrap();
        assert_eq!(first.snapshot.sequence, 1);
        assert!(started.elapsed() < Duration::from_millis(500));
        drop(first);

        buffer_snapshot(qq_text_snapshot(3, "2", false), &sender, &bytes).unwrap();
        let mut first = receiver.recv().unwrap();
        first.captured_at -= Duration::from_secs(1);
        pending = Some(first);
        buffer_snapshot(qq_text_snapshot(4, "2", true), &sender, &bytes).unwrap();
        let complete = next_buffered_snapshot(&receiver, &mut pending).unwrap();
        assert_eq!(complete.snapshot.sequence, 4);
        assert!(complete.snapshot.html.is_some());
        drop(complete);
        assert_eq!(*bytes.lock().unwrap(), 0);
    }

    #[test]
    fn buffered_snapshots_preserve_every_copy_while_processing_is_blocked() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        crate::paste_queue::set_active(true);
        let epoch = crate::paste_queue::activation_epoch();
        let (sender, receiver) = mpsc::sync_channel::<BufferedSnapshot>(MAX_BUFFERED_CAPTURES);
        let buffered_bytes = Arc::new(Mutex::new(0));
        let (release, blocked) = mpsc::channel();
        let worker = thread::spawn(move || {
            blocked.recv().unwrap();
            let mut pending = None;
            let mut hashes = Vec::new();
            while let Some(mut buffered) = next_buffered_snapshot(&receiver, &mut pending) {
                hashes.push(parse_snapshot(&mut buffered.snapshot).unwrap().unwrap());
            }
            hashes
        });
        let started = Instant::now();
        for index in 0..20 {
            buffer_snapshot(
                ClipboardSnapshot {
                    sequence: index + 1,
                    context: Some(clipboard::CaptureContext {
                        time: 1000 + index as u64,
                        queue_epoch: Some(epoch),
                    }),
                    text: Some(format!("copied snapshot {index}")),
                    ..Default::default()
                },
                &sender,
                &buffered_bytes,
            )
            .unwrap();
        }
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(*buffered_bytes.lock().unwrap() > 0);
        release.send(()).unwrap();
        drop(sender);
        let hashes = worker.join().unwrap();
        assert_eq!(crate::paste_queue::ordered_hashes().unwrap(), hashes);
        assert_eq!(hashes.len(), 20);
        for (index, hash) in hashes.iter().enumerate() {
            let item = clipboard::try_get_by_hash(hash).unwrap();
            assert_eq!(item.content, format!("copied snapshot {index}"));
            assert_eq!(item.time, 1000 + index as u64);
        }
        crate::paste_queue::set_active(false);
        assert_eq!(*buffered_bytes.lock().unwrap(), 0);
    }

    #[test]
    fn snapshot_buffer_overflow_is_explicit_and_releases_its_byte_budget() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let bytes = Arc::new(Mutex::new(0));
        let make_snapshot = || ClipboardSnapshot {
            text: Some("snapshot".to_string()),
            ..Default::default()
        };
        buffer_snapshot(make_snapshot(), &sender, &bytes).unwrap();
        assert_eq!(
            buffer_snapshot(make_snapshot(), &sender, &bytes).unwrap_err(),
            crate::language::translate_current(
                "Clipboard processing buffer is full. Try copying again shortly."
            )
        );
        assert_eq!(*bytes.lock().unwrap(), 8);
        drop(receiver.recv().unwrap());
        assert_eq!(*bytes.lock().unwrap(), 0);
        *bytes.lock().unwrap() = MAX_BUFFERED_CAPTURE_BYTES;
        assert!(buffer_snapshot(make_snapshot(), &sender, &bytes).is_err());
        assert_eq!(*bytes.lock().unwrap(), MAX_BUFFERED_CAPTURE_BYTES);
        let mut remaining_bytes = 10;
        reserve_snapshot_bytes(6, &mut remaining_bytes).unwrap();
        assert!(reserve_snapshot_bytes(5, &mut remaining_bytes).is_err());
        assert_eq!(remaining_bytes, 4);
    }

    #[test]
    fn an_older_worker_cannot_overwrite_a_newer_ignored_capture_completion() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let previous_sequence = LATEST_CAPTURE_SEQUENCE.swap(42, Ordering::SeqCst);
        let previous_completion = CAPTURE_COMPLETION.lock().unwrap().take();
        complete_capture(42, Ok(None));
        complete_capture(41, Ok(Some("old".to_string())));
        assert_eq!(
            CAPTURE_COMPLETION
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .result_for(42),
            Some(Ok(None))
        );
        *CAPTURE_COMPLETION.lock().unwrap() = previous_completion;
        LATEST_CAPTURE_SEQUENCE.store(previous_sequence, Ordering::SeqCst);
    }

    #[test]
    fn staged_gif_rich_text_and_excel_blank_keep_the_existing_format_rules() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        crate::paste_queue::set_active(true);
        let context = clipboard::CaptureContext::from(true);
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for color in [image::Rgba([255, 0, 0, 255]), image::Rgba([0, 0, 255, 255])] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(2, 2, color)))
                    .unwrap();
            }
        }
        let gif_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            gif: Some(gif.clone()),
            png: Some(include_bytes!("../../../icons/32x32.png").to_vec()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_gif = clipboard::try_get_by_hash(&gif_hash).unwrap();
        assert_eq!(
            crate::history_store::read_file(&stored_gif.content).unwrap(),
            gif
        );
        assert_eq!(stored_gif.item_type, clipboard::item::ItemType::Image);

        let rich_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            text: Some("rich snapshot".to_string()),
            html: Some(b"<b>rich snapshot</b>".to_vec()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        assert!(clipboard::rich_clipboard_meta(&rich_hash).is_some());

        let blank = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            app_source: AppSource {
                name: "EXCEL".to_string(),
                ..Default::default()
            },
            text: Some("\t\r\n".to_string()),
            dib: Some(vec![0]),
            ..Default::default()
        })
        .unwrap();
        assert!(blank.is_none());
        assert_eq!(
            crate::paste_queue::ordered_hashes().unwrap(),
            vec![gif_hash, rich_hash]
        );
        crate::paste_queue::set_active(false);
    }

    use super::{
        preferred_rich_plain_text, rtf_plain_text, should_ignore_empty_rich_content,
        should_ignore_excel_blank_bitmap_phase, should_prefer_bitmap_for_rich_content,
        ClipboardSequenceDeduper,
    };

    #[test]
    fn completed_capture_does_not_require_deleted_history() {
        for delete_sql in [
            "DELETE FROM clipboard WHERE hash = 'latest'",
            "DELETE FROM clipboard",
            "DELETE FROM clipboard WHERE item_type = 'Image'",
        ] {
            let history = rusqlite::Connection::open_in_memory().unwrap();
            history
                .execute_batch(
                    "CREATE TABLE clipboard (hash TEXT PRIMARY KEY, item_type TEXT);
                     INSERT INTO clipboard VALUES ('latest', 'Image'), ('older', 'Text');",
                )
                .unwrap();
            let completed = super::CaptureCompletion {
                sequence: 41,
                result: Ok(Some("latest".into())),
            };
            assert_eq!(
                super::retained_capture_result(completed.result_for(41).unwrap(), &history),
                Ok(Some("latest".into()))
            );
            history.execute_batch(delete_sql).unwrap();
            assert_eq!(
                super::retained_capture_result(completed.result_for(41).unwrap(), &history),
                Ok(None),
                "{delete_sql}"
            );
            // Deletion must not acknowledge a newer clipboard sequence.
            assert_eq!(completed.result_for(42), None);
            // A later capture of the same content must be required again.
            history
                .execute("INSERT INTO clipboard VALUES ('latest', 'Image')", [])
                .unwrap();
            assert_eq!(
                super::retained_capture_result(completed.result_for(41).unwrap(), &history),
                Ok(Some("latest".into()))
            );
        }
    }

    #[test]
    fn retained_capture_preserves_capture_and_database_errors() {
        let history = rusqlite::Connection::open_in_memory().unwrap();
        assert_eq!(
            super::retained_capture_result(Err("capture failed".into()), &history),
            Err("capture failed".into())
        );
        assert_eq!(super::retained_capture_result(Ok(None), &history), Ok(None));
        assert!(super::retained_capture_result(Ok(Some("latest".into())), &history).is_err());
    }

    #[test]
    fn capture_completion_does_not_acknowledge_another_sequence() {
        let completed = super::CaptureCompletion {
            sequence: 41,
            result: Ok(Some("fresh".into())),
        };
        assert_eq!(completed.result_for(41), Some(Ok(Some("fresh".into()))));
        assert_eq!(completed.result_for(42), None);
        assert_eq!(completed.result_for(0), None);
    }

    #[test]
    fn capture_completion_preserves_failure_instead_of_returning_old_history() {
        let completed = super::CaptureCompletion {
            sequence: 42,
            result: Err("read failed".into()),
        };
        assert_eq!(completed.result_for(42), Some(Err("read failed".into())));
    }

    #[test]
    fn repeated_stable_clipboard_sequence_is_processed_once() {
        let mut deduper = ClipboardSequenceDeduper::default();

        assert!(deduper.should_process(41));
        assert!(!deduper.should_process(41));
        assert!(deduper.should_process(42));
        assert!(deduper.should_process(0));
        assert!(deduper.should_process(0));
    }

    #[test]
    fn image_only_excel_rich_content_prefers_bitmap_storage() {
        assert!(should_prefer_bitmap_for_rich_content(None, false, 2, false));
        assert!(should_prefer_bitmap_for_rich_content(
            Some("\r\n"),
            false,
            1,
            false,
        ));
        assert!(!should_prefer_bitmap_for_rich_content(
            Some("cell text"),
            false,
            1,
            false,
        ));
        // 无 CF_UNICODETEXT 但 HTML/RTF 含真实正文时绝不退化为纯位图。
        assert!(!should_prefer_bitmap_for_rich_content(None, true, 1, false));
        assert!(!should_prefer_bitmap_for_rich_content(
            None, false, 0, false
        ));
    }

    #[test]
    fn word_vml_file_image_is_detected_without_an_img_tag() {
        let html = br#"<html><body><!--[if gte vml 1]><v:shape><v:imagedata src="file:///C:/Temp/word-image.png"/></v:shape><![endif]--></body></html>"#;

        assert_eq!(
            local_images_from_html(html),
            vec![PathBuf::from(r"C:\Temp\word-image.png")]
        );
    }

    #[test]
    fn image_only_rich_gif_prefers_original_animation() {
        assert!(!should_prefer_bitmap_for_rich_content(None, false, 1, true));
    }

    #[test]
    fn empty_excel_rich_content_is_ignored_even_when_dib_is_available() {
        assert!(should_ignore_empty_rich_content(
            Some("\r\n"),
            Some("\u{3000}"),
            None,
            0,
            0,
            false,
        ));
        assert!(!should_ignore_empty_rich_content(
            Some("\r\n"),
            Some("\u{3000}"),
            None,
            1,
            0,
            false,
        ));
        assert!(!should_ignore_empty_rich_content(
            Some("cell text"),
            None,
            None,
            0,
            0,
            false,
        ));
        assert!(!should_ignore_empty_rich_content(
            None, None, None, 0, 0, true,
        ));
    }

    #[test]
    fn transient_excel_blank_bitmap_phase_is_ignored() {
        assert!(should_ignore_excel_blank_bitmap_phase(
            "EXCEL",
            Some("\r\n"),
            false,
            false,
            false,
            false,
        ));
        assert!(should_ignore_excel_blank_bitmap_phase(
            "excel", None, false, false, false, false,
        ));
        assert!(!should_ignore_excel_blank_bitmap_phase(
            "EXCEL",
            Some("cell text"),
            false,
            false,
            false,
            false,
        ));
        assert!(!should_ignore_excel_blank_bitmap_phase(
            "EXCEL",
            Some("\r\n"),
            true,
            false,
            false,
            false,
        ));
        assert!(!should_ignore_excel_blank_bitmap_phase(
            "EXCEL",
            Some("\r\n"),
            false,
            false,
            false,
            true,
        ));
        assert!(!should_ignore_excel_blank_bitmap_phase(
            "PixPin",
            Some("\r\n"),
            false,
            false,
            false,
            false,
        ));
    }

    #[test]
    fn blank_clipboard_text_uses_visible_rtf_text() {
        let rtf = br#"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\uc1\u20320?\u22909?\cell} "#;
        let visible_rtf = rtf_plain_text(rtf);

        assert_eq!(visible_rtf.as_deref(), Some("你好"));
        assert_eq!(
            preferred_rich_plain_text(Some("\r\n".to_string()), None, visible_rtf),
            "你好"
        );
    }

    #[test]
    fn invisible_clipboard_placeholder_uses_visible_rich_text() {
        for placeholder in ["\0", "\u{200B}", "\u{FEFF}", " \0\u{200B}\r\n"] {
            assert_eq!(
                preferred_rich_plain_text(
                    Some(placeholder.into()),
                    Some("HTML text".into()),
                    Some("RTF text".into()),
                ),
                "HTML text"
            );
            assert_eq!(
                preferred_rich_plain_text(
                    Some(placeholder.into()),
                    Some(placeholder.into()),
                    Some("RTF text".into()),
                ),
                "RTF text"
            );
            assert!(preferred_rich_plain_text(
                Some(placeholder.into()),
                Some(placeholder.into()),
                Some(placeholder.into()),
            )
            .is_empty());
            assert!(should_prefer_bitmap_for_rich_content(
                Some(placeholder),
                false,
                2,
                false,
            ));
        }
    }

    #[test]
    fn non_blank_clipboard_text_remains_preferred() {
        assert_eq!(
            preferred_rich_plain_text(
                Some("Excel cell".to_string()),
                Some("HTML text".to_string()),
                Some("RTF text".to_string()),
            ),
            "Excel cell"
        );
    }

    #[test]
    fn rtf_metadata_without_document_text_is_ignored() {
        let rtf = br#"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\*\generator Excel;}}"#;

        assert_eq!(rtf_plain_text(rtf), None);
    }

    #[test]
    fn windows_file_url_percent_decode_handles_multibyte_utf8_without_panicking() {
        assert_eq!(
            file_url_to_path("file:///D:/资料/100%测试.png"),
            Some(PathBuf::from(r"D:\资料\100%测试.png"))
        );
        assert_eq!(clipboard::percent_decode("%a中"), "%a中");
        assert_eq!(clipboard::percent_decode("%1😀"), "%1😀");
        assert_eq!(clipboard::percent_decode("末尾%"), "末尾%");
        assert_eq!(clipboard::percent_decode("末尾%a"), "末尾%a");
        assert_eq!(clipboard::percent_decode("hello%20%E4%B8%AD"), "hello 中");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn com_sta_guard_is_reentrant_and_handles_mta_changed_mode_safely() {
        // 1. 全新后台线程上首次初始化返回 S_OK，重入返回 S_FALSE，两者均配对释放且可再次初始化。
        std::thread::spawn(|| {
            {
                let first = com_sta::ComStaGuard::acquire().expect("first STA init");
                assert_eq!(first.hresult(), 0);
                assert!(first.should_uninitialize());
                {
                    let second = com_sta::ComStaGuard::acquire().expect("reentrant STA init");
                    assert_eq!(second.hresult(), 1);
                    assert!(second.should_uninitialize());
                }
            }
            // 配对释放完成后，再次获取应重新返回 S_OK。
            let after_release =
                com_sta::ComStaGuard::acquire().expect("re-init after balanced drop");
            assert_eq!(after_release.hresult(), 0);
            assert!(after_release.should_uninitialize());
        })
        .join()
        .expect("STA reentrancy thread completed");

        // 2. 若后台线程已以 MTA 模式初始化，ComStaGuard 遇到 RPC_E_CHANGED_MODE 时安全降级且不配对 CoUninitialize。
        std::thread::spawn(|| {
            const COINIT_MULTITHREADED: u32 = 0x0;
            const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32 as i32;
            #[link(name = "ole32")]
            extern "system" {
                fn CoInitializeEx(pv_reserved: *mut std::ffi::c_void, dw_co_init: u32) -> i32;
                fn CoUninitialize();
            }
            let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED) };
            assert!(
                hr == 0 || hr == 1,
                "unexpected MTA init hr: 0x{:08X}",
                hr as u32
            );
            {
                let guard =
                    com_sta::ComStaGuard::acquire().expect("RPC_E_CHANGED_MODE degrades safely");
                assert_eq!(guard.hresult(), RPC_E_CHANGED_MODE);
                assert!(!guard.should_uninitialize());
            }
            // MTA 公寓仍由外层持有，未遭到守卫误释放。
            let second_mta = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED) };
            assert_eq!(second_mta, 1, "outer MTA apartment should still be active");
            unsafe {
                CoUninitialize();
                CoUninitialize();
            }
        })
        .join()
        .expect("MTA changed-mode thread completed");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn save_hicon_to_png_skips_get_dibits_when_compatible_dc_is_null() {
        use std::ffi::c_void;
        use std::sync::atomic::{AtomicBool, Ordering};

        static GET_DIBITS_CALLED: AtomicBool = AtomicBool::new(false);
        static DELETE_DC_CALLED: AtomicBool = AtomicBool::new(false);
        GET_DIBITS_CALLED.store(false, Ordering::SeqCst);
        DELETE_DC_CALLED.store(false, Ordering::SeqCst);

        unsafe extern "system" fn mock_create_compatible_dc(_hdc: *mut c_void) -> *mut c_void {
            std::ptr::null_mut()
        }
        unsafe extern "system" fn mock_delete_dc(_hdc: *mut c_void) -> i32 {
            DELETE_DC_CALLED.store(true, Ordering::SeqCst);
            1
        }
        unsafe extern "system" fn mock_delete_object(_object: *mut c_void) -> i32 {
            1
        }
        unsafe extern "system" fn mock_get_object_w(
            _object: *mut c_void,
            _count: i32,
            object_data: *mut c_void,
        ) -> i32 {
            let bmp = &mut *(object_data as *mut WinBitmap);
            bmp.bm_width = 16;
            bmp.bm_height = 16;
            std::mem::size_of::<WinBitmap>() as i32
        }
        unsafe extern "system" fn mock_get_dibits(
            _hdc: *mut c_void,
            _bitmap: *mut c_void,
            _start: u32,
            _lines: u32,
            _bits: *mut c_void,
            _bitmap_info: *mut WinBitmapInfo,
            _usage: u32,
        ) -> i32 {
            GET_DIBITS_CALLED.store(true, Ordering::SeqCst);
            16
        }
        unsafe extern "system" fn mock_get_icon_info(
            _icon: *mut c_void,
            icon_info: *mut WinIconInfo,
        ) -> i32 {
            (*icon_info).hbm_color = 1usize as *mut c_void;
            (*icon_info).hbm_mask = 2usize as *mut c_void;
            1
        }

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("null-dc.png");
        let saved = unsafe {
            save_hicon_to_png_with_fns(
                3usize as *mut c_void,
                &target,
                mock_create_compatible_dc,
                mock_delete_dc,
                mock_delete_object,
                mock_get_object_w,
                mock_get_dibits,
                mock_get_icon_info,
            )
        };
        assert!(saved.is_none());
        assert!(
            !GET_DIBITS_CALLED.load(Ordering::SeqCst),
            "CreateCompatibleDC 返回空句柄时绝不应调用 GetDIBits"
        );
        assert!(!DELETE_DC_CALLED.load(Ordering::SeqCst));
        assert!(!target.exists());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn icon_cache_atomic_write_preserves_valid_png_under_concurrency() {
        use std::sync::{Arc, Barrier};

        let dir = tempfile::tempdir().unwrap();
        let target = Arc::new(dir.path().join("concurrent-icon-jumbo.png"));
        let image = Arc::new(image::RgbaImage::from_pixel(
            32,
            32,
            image::Rgba([24, 128, 220, 255]),
        ));
        let workers = 12;
        let barrier = Arc::new(Barrier::new(workers));
        let mut handles = Vec::with_capacity(workers);

        for _ in 0..workers {
            let target = Arc::clone(&target);
            let image = Arc::clone(&image);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                save_rgba_png_atomically(&image, &target)
            }));
        }

        for handle in handles {
            handle
                .join()
                .expect("worker thread completed")
                .expect("atomic icon write succeeded");
        }

        let decoded = image::open(target.as_ref())
            .expect("concurrently written PNG must remain completely decodable")
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (32, 32));
        assert_eq!(*decoded.get_pixel(0, 0), image::Rgba([24, 128, 220, 255]));

        let leftover_temps = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftover_temps, 0, "原子写结束后不应残留任何临时文件");
    }

    fn test_encode_gif(colors: &[[u8; 4]]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
            for &color in colors {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        2,
                        2,
                        image::Rgba(color),
                    )))
                    .unwrap();
            }
        }
        out
    }

    fn test_valid_dib_2x2() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 120, 220, 255]));
        image_convert::convert_rgba_image_to_dib(&img).unwrap()
    }

    #[test]
    fn bad_non_empty_gif_alias_reclaims_budget_and_falls_back_to_image_gif() {
        let valid_gif = test_encode_gif(&[[255, 0, 0, 255], [0, 255, 0, 255]]);
        let bad_payload = vec![b'X'; 4096];
        let initial_remaining = crate::clipboard_budget::SNAPSHOT_BYTES;
        let mut remaining = initial_remaining;
        let mut seen = Vec::new();

        let result = read_snapshot_gif_with(&mut remaining, |alias, rem| {
            seen.push(alias);
            let bytes = match alias {
                "GIF" => bad_payload.clone(),
                "image/gif" => valid_gif.clone(),
                _ => unreachable!(),
            };
            reserve_snapshot_bytes(bytes.len(), rem)?;
            Ok(Some(bytes))
        })
        .unwrap();

        assert_eq!(seen, vec!["GIF", "image/gif"]);
        assert_eq!(result.as_deref(), Some(valid_gif.as_slice()));
        // 坏首别名占用的 4096 字节必须全额归还，仅扣除合法 image/gif 字节。
        assert_eq!(remaining, initial_remaining - valid_gif.len());

        // 首别名返回错误（如 Native(5)/SizeLimit）必须立即向上传播，绝不静默切换次别名。
        let mut remaining_err = initial_remaining;
        let mut seen_err = Vec::new();
        let err = read_snapshot_gif_with(&mut remaining_err, |alias, _| {
            seen_err.push(alias);
            Err("access denied (5)".to_string())
        })
        .unwrap_err();
        assert_eq!(seen_err, vec!["GIF"]);
        assert!(err.contains("access denied"));

        // 超尺寸 GIF 必须直接返回超限错误，绝不降级到次别名。
        let mut oversized_gif = b"GIF89a".to_vec();
        oversized_gif.extend(4096u16.to_le_bytes());
        oversized_gif.extend(4096u16.to_le_bytes());
        oversized_gif.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255, 0x3b]);
        let mut remaining_limit = initial_remaining;
        let mut seen_limit = Vec::new();
        let limit_err = read_snapshot_gif_with(&mut remaining_limit, |alias, rem| {
            seen_limit.push(alias);
            reserve_snapshot_bytes(oversized_gif.len(), rem)?;
            Ok(Some(oversized_gif.clone()))
        })
        .unwrap_err();
        assert_eq!(seen_limit, vec!["GIF"]);
        assert!(crate::clipboard_budget::is_limit_error(&limit_err));
    }

    #[test]
    fn snapshot_128mib_budget_coordination_preserves_gif_reclaims_corrupt_png_and_rejects_oversized(
    ) {
        const MIB: usize = crate::clipboard_budget::MIB;
        let valid_png = include_bytes!("../../../icons/32x32.png").to_vec();
        let valid_gif = test_encode_gif(&[[255, 0, 0, 255], [0, 0, 255, 255]]);
        let valid_dib = test_valid_dib_2x2();

        // 场景 1：Text(8) + 好 PNG(32) + GIF(32) + 备胎 V5(60)
        // 剩余预算 56 MiB < V5(60 MiB) 且 V5 <= 64 MiB：主 PNG 合法时安全跳过备胎，绝不丢动图且不误超限。
        let mut rem_1 = crate::clipboard_budget::SNAPSHOT_BYTES;
        reserve_snapshot_bytes(8 * MIB, &mut rem_1).unwrap();
        let mut png_1 = Some(valid_png.clone());
        reserve_snapshot_bytes(32 * MIB, &mut rem_1).unwrap();
        let has_valid_png_1 =
            filter_snapshot_png_and_reclaim(&mut png_1, &mut rem_1, None).unwrap();
        assert!(has_valid_png_1);
        let gif_1 = read_snapshot_gif_with(&mut rem_1, |alias, rem| {
            if alias == "GIF" {
                reserve_snapshot_bytes(32 * MIB, rem)?;
                Ok(Some(valid_gif.clone()))
            } else {
                Ok(None)
            }
        })
        .unwrap();
        assert!(gif_1.is_some());
        assert_eq!(rem_1, 56 * MIB);
        let skipped_v5 = read_backup_bitmap_with(
            has_valid_png_1,
            &mut rem_1,
            || true,
            || Some(60 * MIB),
            |_| panic!("主 PNG 合法且备胎未超单限但超总余量时应安全跳过而非读取"),
        )
        .unwrap();
        assert!(skipped_v5.is_none());

        // 场景 2：Text(8) + 坏 PNG(32) + GIF(32) + V5(60)
        // 坏 PNG 当场释放并归还 32 MiB，剩余预算 88 MiB 完整容纳 V5(60 MiB)，绝不挤掉合法备胎。
        let mut rem_2 = crate::clipboard_budget::SNAPSHOT_BYTES;
        reserve_snapshot_bytes(8 * MIB, &mut rem_2).unwrap();
        let corrupt_png = vec![b'Z'; 32 * MIB];
        reserve_snapshot_bytes(corrupt_png.len(), &mut rem_2).unwrap();
        let mut png_2 = Some(corrupt_png);
        let has_valid_png_2 =
            filter_snapshot_png_and_reclaim(&mut png_2, &mut rem_2, None).unwrap();
        assert!(!has_valid_png_2);
        assert!(png_2.is_none());
        assert_eq!(rem_2, 120 * MIB);
        let gif_2 = read_snapshot_gif_with(&mut rem_2, |alias, rem| {
            if alias == "GIF" {
                reserve_snapshot_bytes(32 * MIB, rem)?;
                Ok(Some(valid_gif.clone()))
            } else {
                Ok(None)
            }
        })
        .unwrap();
        assert!(gif_2.is_some());
        assert_eq!(rem_2, 88 * MIB);
        let mut v5_read = false;
        let read_v5_ok = read_backup_bitmap_with(
            has_valid_png_2,
            &mut rem_2,
            || true,
            || Some(60 * MIB),
            |rem| {
                v5_read = true;
                reserve_snapshot_bytes(60 * MIB, rem)
                    .map_err(|_| SnapshotFormatError::SizeLimit)?;
                Ok(Some(valid_dib.clone()))
            },
        )
        .unwrap();
        assert!(v5_read);
        assert!(read_v5_ok.is_some());
        assert_eq!(rem_2, 28 * MIB);

        // 场景 3：坏 V5 当场归还预算，后续 CF_DIB 正常读入。
        let mut rem_3 = 100 * MIB;
        let bad_v5 = vec![0xAA; 16 * MIB];
        let (v5_out, dib_out) =
            read_snapshot_backup_bitmaps_with(false, &mut rem_3, |format, _name, rem| {
                if format == CF_DIBV5 {
                    reserve_snapshot_bytes(bad_v5.len(), rem)?;
                    Ok(Some(bad_v5.clone()))
                } else {
                    reserve_snapshot_bytes(valid_dib.len(), rem)?;
                    Ok(Some(valid_dib.clone()))
                }
            })
            .unwrap();
        assert!(v5_out.is_none());
        assert_eq!(dib_out.as_deref(), Some(valid_dib.as_slice()));
        assert_eq!(rem_3, 100 * MIB - valid_dib.len());

        // 场景 4：CF_HDROP 路径字节计入总快照字节统计。
        let snap_with_files = ClipboardSnapshot {
            files: Some(vec![
                r"C:\test\a.png".to_string(),
                r"C:\test\b.gif".to_string(),
            ]),
            ..Default::default()
        };
        assert_eq!(
            snap_with_files.byte_size(),
            r"C:\test\a.png".len() + r"C:\test\b.gif".len()
        );
    }

    #[test]
    fn parse_snapshot_single_frame_gif_prefers_png_and_sole_single_frame_keeps_original() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let context = clipboard::CaptureContext::from(false);

        let single_gif = test_encode_gif(&[[255, 0, 0, 255]]);
        let valid_png = include_bytes!("../../../icons/32x32.png").to_vec();

        // 1. 单帧静态 GIF 与合法 PNG 并存（典型 Excel 图表场景）必须优先无损 PNG。
        let png_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            app_source: AppSource {
                name: "EXCEL".to_string(),
                ..Default::default()
            },
            gif: Some(single_gif.clone()),
            png: Some(valid_png.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_png = clipboard::try_get_by_hash(&png_hash).unwrap();
        assert_eq!(stored_png.item_type, clipboard::item::ItemType::Image);
        assert_eq!(
            crate::history_store::read_file(&stored_png.content).unwrap(),
            valid_png
        );

        // 2. 独有单帧 GIF（无 PNG/DIB）采集层原样保留 .gif 原件，不转码不丢卡。
        let sole_gif_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            app_source: AppSource {
                name: "EXCEL".to_string(),
                ..Default::default()
            },
            text: Some("\r\n".to_string()),
            gif: Some(single_gif.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_sole = clipboard::try_get_by_hash(&sole_gif_hash).unwrap();
        assert_eq!(
            crate::history_store::read_file(&stored_sole.content).unwrap(),
            single_gif
        );

        // 3. Excel 携带单帧 GIF + 合法 DIB 时不被 Excel 空白过滤误吞，优先转出无损 PNG。
        let excel_gif_dib_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            app_source: AppSource {
                name: "EXCEL".to_string(),
                ..Default::default()
            },
            text: Some("\r\n".to_string()),
            gif: Some(single_gif.clone()),
            dib: Some(test_valid_dib_2x2()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_excel_dib = clipboard::try_get_by_hash(&excel_gif_dib_hash).unwrap();
        let stored_excel_dib_bytes =
            crate::history_store::read_file(&stored_excel_dib.content).unwrap();
        assert!(stored_excel_dib_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        // 4. 空壳 HTML + 合法 DIB / 单帧 GIF 不被 should_ignore_empty_rich_content 误吞。
        let empty_html_dib_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(b"<html><body><div></div></body></html>".to_vec()),
            dib: Some(test_valid_dib_2x2()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_empty_html = clipboard::try_get_by_hash(&empty_html_dib_hash).unwrap();
        assert_eq!(
            stored_empty_html.item_type,
            clipboard::item::ItemType::Image
        );

        let empty_html_gif_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(b"<html><body><span> </span></body></html>".to_vec()),
            gif: Some(single_gif.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_empty_html_gif = clipboard::try_get_by_hash(&empty_html_gif_hash).unwrap();
        assert_eq!(
            crate::history_store::read_file(&stored_empty_html_gif.content).unwrap(),
            single_gif
        );

        // 5. 真多帧动图 + 有正文 HTML 绝不吞掉正文富文本。
        let animated_gif = test_encode_gif(&[[255, 0, 0, 255], [0, 0, 255, 255]]);
        let rich_with_gif_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            text: Some("Important rich text".to_string()),
            html: Some(b"<p><b>Important rich text</b></p>".to_vec()),
            gif: Some(animated_gif),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_rich = clipboard::try_get_by_hash(&rich_with_gif_hash).unwrap();
        assert_eq!(stored_rich.item_type, clipboard::item::ItemType::Text);
        assert!(clipboard::rich_clipboard_meta(&rich_with_gif_hash).is_some());
    }

    #[test]
    fn parse_snapshot_never_fetches_remote_gif_and_rejects_corrupt_rich_png_attachment() {
        use std::net::TcpListener;
        use std::sync::atomic::AtomicBool;

        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let context = clipboard::CaptureContext::from(false);

        // 启动本地监听端口并设为非阻塞，断言解析远程 GIF HTML 期间收到 0 个网络连接。
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let received_connection = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let received_clone = Arc::clone(&received_connection);
        let stop_clone = Arc::clone(&stop_flag);
        let accept_thread = std::thread::spawn(move || {
            while !stop_clone.load(Ordering::SeqCst) {
                if listener.accept().is_ok() {
                    received_clone.store(true, Ordering::SeqCst);
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });

        let remote_html = format!(
            r#"<html><body><img src="http://127.0.0.1:{port}/tracker.gif"/></body></html>"#
        )
        .into_bytes();

        // 1. 仅远程 GIF URL 且无本地位图：保留富文本 HTML 卡片，绝不联网。
        let html_only_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(remote_html.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        assert!(clipboard::rich_clipboard_meta(&html_only_hash).is_some());

        // 2. 远程 GIF URL 且剪贴板已有本地无损 PNG：直接采本地 PNG，绝不联网。
        let valid_png = include_bytes!("../../../icons/32x32.png").to_vec();
        let local_bitmap_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(remote_html),
            png: Some(valid_png.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_local = clipboard::try_get_by_hash(&local_bitmap_hash).unwrap();
        assert_eq!(stored_local.item_type, clipboard::item::ItemType::Image);
        assert_eq!(
            crate::history_store::read_file(&stored_local.content).unwrap(),
            valid_png
        );

        stop_flag.store(true, Ordering::SeqCst);
        accept_thread.join().unwrap();
        assert!(
            !received_connection.load(Ordering::SeqCst),
            "采集期严禁自动向远程 GIF URL 发起任何 HTTP 网络连接"
        );

        // 3. 富文本伴随损坏 PNG（非超限）：绝不将损坏 PNG 原样落盘为富附件。
        let corrupt_png = b"\x89PNG\r\n\x1a\nCORRUPT_NOT_IEND".to_vec();
        let rich_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            text: Some("Formatted paragraph".to_string()),
            html: Some(b"<p><b>Formatted paragraph</b></p>".to_vec()),
            png: Some(corrupt_png),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let meta = clipboard::rich_clipboard_meta(&rich_hash).unwrap();
        assert!(
            meta.png_path.is_empty(),
            "损坏 PNG 绝不能原样写入富文本附件: {}",
            meta.png_path
        );
    }

    #[test]
    fn local_html_gif_uses_classify_gif_to_distinguish_single_frame_from_animated() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let context = clipboard::CaptureContext::from(false);

        let valid_png = include_bytes!("../../../icons/32x32.png").to_vec();
        let single_path = root.path().join("single.gif");
        let anim_path = root.path().join("anim.gif");
        let single_gif = test_encode_gif(&[[10, 20, 30, 255]]);
        let anim_gif = test_encode_gif(&[[10, 20, 30, 255], [200, 100, 50, 255]]);
        fs::write(&single_path, &single_gif).unwrap();
        fs::write(&anim_path, &anim_gif).unwrap();

        let to_file_url = |p: &Path| format!("file:///{}", p.to_string_lossy().replace('\\', "/"));

        // 单帧本地 .gif + 剪贴板合法 PNG -> 优先无损 PNG。
        let single_html = format!(
            r#"<html><body><img src="{}"/></body></html>"#,
            to_file_url(&single_path)
        )
        .into_bytes();
        let single_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(single_html),
            png: Some(valid_png.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_single = clipboard::try_get_by_hash(&single_hash).unwrap();
        assert_eq!(
            crate::history_store::read_file(&stored_single.content).unwrap(),
            valid_png
        );

        // 真多帧本地 .gif + 剪贴板合法 PNG -> 保留原多帧动图 .gif。
        let anim_html = format!(
            r#"<html><body><img src="{}"/></body></html>"#,
            to_file_url(&anim_path)
        )
        .into_bytes();
        let anim_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(anim_html),
            png: Some(valid_png),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_anim = clipboard::try_get_by_hash(&anim_hash).unwrap();
        assert_eq!(
            crate::history_store::read_file(&stored_anim.content).unwrap(),
            anim_gif
        );
    }

    #[test]
    fn local_html_spoofed_extension_gif_without_bitmap_passes_single_inspection_to_capture() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let context = clipboard::CaptureContext::from(false);

        let to_file_url = |p: &Path| format!("file:///{}", p.to_string_lossy().replace('\\', "/"));

        // 1. HTML 仅含 `img src="file:///.../spoofed.png"` 且真实字节为双帧动图 GIF、无剪贴板位图：
        // 必须按真实魔数单次分类并透传，保留完整动图字节且写入 schema_version = 2 / AutoPlayOnFocus 元数据。
        let spoofed_anim_path = root.path().join("spoofed-anim.png");
        let anim_gif = test_encode_gif(&[[12, 34, 56, 255], [200, 120, 40, 255]]);
        fs::write(&spoofed_anim_path, &anim_gif).unwrap();
        let spoofed_anim_html = format!(
            r#"<html><body><img src="{}"/></body></html>"#,
            to_file_url(&spoofed_anim_path)
        )
        .into_bytes();

        let anim_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(spoofed_anim_html),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_anim = clipboard::try_get_by_hash(&anim_hash).unwrap();
        assert_eq!(stored_anim.item_type, clipboard::item::ItemType::Image);
        assert_eq!(
            crate::history_store::read_file(&stored_anim.content).unwrap(),
            anim_gif
        );
        let anim_meta = crate::image_preview::metadata_for_path(&stored_anim.content).unwrap();
        assert_eq!(
            anim_meta.schema_version,
            crate::image_preview::HISTORY_IMAGE_METADATA_SCHEMA_VERSION
        );
        assert!(anim_meta.is_gif);
        assert_eq!(anim_meta.is_animated_gif, Some(true));
        assert_eq!(anim_meta.frame_count, 2);
        assert!(anim_meta.all_frames_verified);
        assert_eq!(
            anim_meta.preview_tier,
            crate::image_preview::GifPreviewTier::AutoPlayOnFocus
        );

        // 2. HTML 仅含 `img src="file:///.../spoofed-single.png"` 且真实字节为单帧 GIF、无位图：
        // 必须走单次分类并归入 StaticImage（is_animated_gif == Some(false)）。
        let spoofed_single_path = root.path().join("spoofed-single.png");
        let single_gif = test_encode_gif(&[[90, 80, 70, 255]]);
        fs::write(&spoofed_single_path, &single_gif).unwrap();
        let spoofed_single_html = format!(
            r#"<html><body><img src="{}"/></body></html>"#,
            to_file_url(&spoofed_single_path)
        )
        .into_bytes();

        let single_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(spoofed_single_html),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_single = clipboard::try_get_by_hash(&single_hash).unwrap();
        assert_eq!(stored_single.item_type, clipboard::item::ItemType::Image);
        assert_eq!(
            crate::history_store::read_file(&stored_single.content).unwrap(),
            single_gif
        );
        let single_meta = crate::image_preview::metadata_for_path(&stored_single.content).unwrap();
        assert!(single_meta.is_gif);
        assert_eq!(single_meta.is_animated_gif, Some(false));
        assert_eq!(single_meta.frame_count, 1);
        assert_eq!(
            single_meta.preview_tier,
            crate::image_preview::GifPreviewTier::StaticImage
        );
    }

    #[test]
    fn r2_regression_trailing_bad_gce_no_unicode_rich_text_invalid_local_gif_and_corrupt_idat_png()
    {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().to_string());
        crate::config::save(crate::config::Config::default());
        clipboard::db::init();
        let context = clipboard::CaptureContext::from(false);
        let valid_png = include_bytes!("../../../icons/32x32.png").to_vec();

        // 1. 双合法帧后在 0x3b 前插入非法空 GCE（21 F9 00）+ 有效 PNG -> 判 Invalid，采集选 PNG 不被抢占。
        let mut trailing_bad_gce_gif = test_encode_gif(&[[255, 0, 0, 255], [0, 0, 255, 255]]);
        assert_eq!(trailing_bad_gce_gif.pop(), Some(0x3b));
        trailing_bad_gce_gif.extend([0x21, 0xf9, 0x00, 0x3b]);
        let gce_fallback_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            gif: Some(trailing_bad_gce_gif),
            png: Some(valid_png.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_gce_fallback = clipboard::try_get_by_hash(&gce_fallback_hash).unwrap();
        assert_eq!(
            crate::history_store::read_file(&stored_gce_fallback.content).unwrap(),
            valid_png
        );

        // 2. 无 CF_UNICODETEXT、HTML 含真实可见正文 + 本地 <img>、同时带真动图与 PNG -> 保留富文本正文不退化为纯 PNG。
        let inline_img = root.path().join("inline.png");
        fs::write(&inline_img, &valid_png).unwrap();
        let inline_url = format!(
            "file:///{}",
            inline_img.to_string_lossy().replace('\\', "/")
        );
        let rich_no_unicode_html = format!(
            r#"<html><body><p>正文标题不能被丢弃</p><img src="{inline_url}"/></body></html>"#
        )
        .into_bytes();
        let animated_gif = test_encode_gif(&[[255, 0, 0, 255], [0, 255, 0, 255]]);
        let rich_no_unicode_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            text: None,
            html: Some(rich_no_unicode_html),
            gif: Some(animated_gif),
            png: Some(valid_png.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_rich_no_unicode = clipboard::try_get_by_hash(&rich_no_unicode_hash).unwrap();
        assert_eq!(
            stored_rich_no_unicode.item_type,
            clipboard::item::ItemType::Text
        );
        assert!(stored_rich_no_unicode
            .content
            .contains("正文标题不能被丢弃"));
        assert!(clipboard::rich_clipboard_meta(&rich_no_unicode_hash).is_some());

        // 3. 无正文、HTML 指向缺 0x3b 坏本地 GIF + 有效剪贴板单帧 GIF -> 排除坏本地 GIF，落入有效剪贴板单帧图兜底。
        let mut corrupt_local_gif = test_encode_gif(&[[255, 0, 0, 255], [0, 255, 0, 255]]);
        assert_eq!(corrupt_local_gif.pop(), Some(0x3b));
        let corrupt_local_path = root.path().join("corrupt-local.gif");
        fs::write(&corrupt_local_path, &corrupt_local_gif).unwrap();
        let corrupt_local_url = format!(
            "file:///{}",
            corrupt_local_path.to_string_lossy().replace('\\', "/")
        );
        let single_fallback_gif = test_encode_gif(&[[12, 34, 56, 255]]);
        let fallback_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            html: Some(
                format!(r#"<html><body><img src="{corrupt_local_url}"/></body></html>"#)
                    .into_bytes(),
            ),
            gif: Some(single_fallback_gif.clone()),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let stored_fallback = clipboard::try_get_by_hash(&fallback_hash).unwrap();
        assert_eq!(stored_fallback.item_type, clipboard::item::ItemType::Image);
        assert_eq!(
            crate::history_store::read_file(&stored_fallback.content).unwrap(),
            single_fallback_gif
        );

        // 4. 有效 HTML + 保留合法 IHDR/IEND 但 IDAT 像素流损坏的 PNG -> 富文本成功落库且绝不写入损坏 .png 附件。
        let mut corrupt_idat_png = valid_png.clone();
        let idat_pos = corrupt_idat_png
            .windows(4)
            .position(|window| window == b"IDAT")
            .expect("valid png must contain IDAT");
        // 篡改 IDAT 压缩载荷字节，同时保持 PNG 魔数、IHDR 与 IEND 完整。
        corrupt_idat_png[idat_pos + 6] ^= 0xff;
        corrupt_idat_png[idat_pos + 7] ^= 0xaa;
        assert!(
            check_snapshot_png_envelope(Some(&corrupt_idat_png)).unwrap(),
            "此反例必须具备完整 IHDR/IEND 封装"
        );
        assert!(
            validate_and_trim_capture_png(&corrupt_idat_png).is_err(),
            "完整像素解码必须检出损坏 IDAT"
        );
        let rich_corrupt_idat_hash = parse_snapshot(&mut ClipboardSnapshot {
            context: Some(context),
            text: Some("Rich with corrupt IDAT".to_string()),
            html: Some(b"<p><b>Rich with corrupt IDAT</b></p>".to_vec()),
            png: Some(corrupt_idat_png),
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        let meta = clipboard::rich_clipboard_meta(&rich_corrupt_idat_hash).unwrap();
        assert!(
            meta.png_path.is_empty(),
            "IDAT 损坏 PNG 绝不能原样写入富文本附件: {}",
            meta.png_path
        );
    }

    #[test]
    fn retry_catch_up_aborts_immediately_when_paused_and_releases_completion_waiter() {
        let mut sequence = 500;
        let mut context = clipboard::CaptureContext::from(false);
        let attempts = std::cell::Cell::new(0usize);
        let paused = std::cell::Cell::new(false);

        let result = retry_snapshot_read_with_pause_guard(
            &mut sequence,
            &mut context,
            || {
                if attempts.get() == 0 {
                    (500, clipboard::CaptureContext::from(false))
                } else {
                    // 第一次读取失败后用户暂停并复制了敏感内容（序列号切至 501）。
                    paused.set(true);
                    (501, clipboard::CaptureContext::from(false))
                }
            },
            |_| !paused.get(),
            |seq, _attempt, _zero_tracker, _ctx, _trace| {
                attempts.set(attempts.get() + 1);
                if seq == 500 {
                    Err("OpenClipboard busy".to_string())
                } else {
                    panic!("进入暂停后换序到 501 绝不可再触发快照读取");
                }
            },
            |_| {},
        );
        assert!(result.unwrap().is_none());
        assert_eq!(sequence, 501);
        assert_eq!(attempts.get(), 1);

        // 模拟主循环 Ok(None) 路径同步推进序列号并调用 complete_capture，验证 wait_for_capture 不悬停。
        LATEST_CAPTURE_SEQUENCE.store(sequence, Ordering::SeqCst);
        complete_capture(sequence, Ok(None));
        let completion = CAPTURE_COMPLETION
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .and_then(|entry| entry.result_for(501));
        assert_eq!(completion, Some(Ok(None)));
    }

    #[test]
    fn rich_completion_does_not_coalesce_across_pause_generations() {
        let ctx1 = clipboard::CaptureContext {
            time: 1_000,
            queue_epoch: None,
        };
        let ctx2 = clipboard::CaptureContext {
            time: 1_020,
            queue_epoch: None,
        };
        let app = AppSource {
            name: "QQ".to_string(),
            icon_path: String::new(),
            exe_path: PathBuf::from(r"C:\QQ\QQ.exe"),
        };
        let plain = ClipboardSnapshot {
            sequence: 10,
            pause_generation: 1,
            context: Some(ctx1),
            app_source: app.clone(),
            text: Some("hello".to_string()),
            ..Default::default()
        };
        let rich_same_gen = ClipboardSnapshot {
            sequence: 11,
            pause_generation: 1,
            context: Some(ctx2),
            app_source: app.clone(),
            text: Some("hello".to_string()),
            html: Some(b"<p>hello</p>".to_vec()),
            ..Default::default()
        };
        let rich_new_gen = ClipboardSnapshot {
            pause_generation: 2,
            ..rich_same_gen
        };
        assert!(!rich_new_gen.is_rich_completion_of(&plain));
        let rich_same_gen = ClipboardSnapshot {
            sequence: 11,
            pause_generation: 1,
            context: Some(ctx2),
            app_source: app,
            text: Some("hello".to_string()),
            html: Some(b"<p>hello</p>".to_vec()),
            ..Default::default()
        };
        assert!(rich_same_gen.is_rich_completion_of(&plain));
    }
}
