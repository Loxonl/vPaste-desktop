use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::thread;
use std::time::{Duration, Instant};

use clipboard_win::formats;
use clipboard_win::formats::{CF_DIB, CF_DIBV5};
use clipboard_win::get;
use clipboard_win::is_format_avail;
use log::{error, info};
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
    CLIPBOARD_HISTORY_PAUSED, CLIPBOARD_IGNORE_CHANGES_UNTIL, CLIPBOARD_IGNORE_NEXT_CHANGE,
    CLIPBOARD_INTERNAL_MARKER,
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

fn is_clipboard_history_paused() -> bool {
    CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst)
}

fn is_ignored_app_source(app_source: &str) -> bool {
    ignores_app(&config::get().ignored_app_sources, app_source)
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
            if is_clipboard_history_paused() {
                complete_capture(sequence, Ok(None));
                continue;
            }
            let start = Instant::now();
            let mut context = clipboard::CaptureContext::from(crate::paste_queue::is_active());
            let snapshot_result = read_snapshot_with_retry(&monitor, &mut sequence, &mut context);
            sequence_deduper.last_processed = Some(sequence);
            let result = match snapshot_result {
                Ok(Some(snapshot)) => {
                    let sequence = snapshot.sequence;
                    sequence_deduper.last_processed = Some(sequence);
                    LATEST_CAPTURE_SEQUENCE.store(sequence, Ordering::SeqCst);
                    info!(
                        "clipboard snapshot read in {}ms",
                        start.elapsed().as_millis()
                    );
                    buffer_snapshot(snapshot, &sender, &buffered_bytes)
                }
                Ok(None) => {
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

fn read_snapshot_with_retry(
    monitor: &CaptureMonitor,
    sequence: &mut u32,
    context: &mut clipboard::CaptureContext,
) -> Result<Option<ClipboardSnapshot>, String> {
    retry_snapshot_read(
        sequence,
        context,
        || {
            (
                clipboard_sequence_number(),
                clipboard::CaptureContext::from(crate::paste_queue::is_active()),
            )
        },
        |sequence, attempt, context, trace| {
            LATEST_CAPTURE_SEQUENCE.store(sequence, Ordering::SeqCst);
            read_snapshot(monitor, sequence, attempt < READ_ATTEMPTS, context, trace)
        },
        thread::sleep,
    )
}

fn retry_snapshot_read(
    sequence: &mut u32,
    context: &mut clipboard::CaptureContext,
    mut current_copy: impl FnMut() -> (u32, clipboard::CaptureContext),
    mut read: impl FnMut(
        u32,
        usize,
        clipboard::CaptureContext,
        &ReadTrace,
    ) -> Result<Option<ClipboardSnapshot>, String>,
    mut wait: impl FnMut(Duration),
) -> Result<Option<ClipboardSnapshot>, String> {
    for attempt in 0..READ_ATTEMPTS {
        let (current_sequence, current_context) = current_copy();
        if current_sequence != *sequence {
            // A failed attempt owns no snapshot. Start a fresh read of the
            // latest copy instead of mistaking delayed rendering for a reason
            // to abandon capture. Never combine fields across attempts or
            // carry an old copy's timestamp/queue session into its successor.
            ReadTrace::new(*sequence, attempt + 1).event("sequence_catch_up", false, None);
            *sequence = current_sequence;
            *context = current_context;
        }
        let trace = ReadTrace::new(*sequence, attempt + 1);
        trace.event("attempt_begin", false, None);
        match read(*sequence, attempt + 1, *context, &trace) {
            Ok(snapshot) => return Ok(snapshot),
            Err(err) => {
                if crate::clipboard_budget::is_limit_error(&err) {
                    trace.event("size_limit", true, None);
                    return Err(err);
                }
                if attempt + 1 == READ_ATTEMPTS {
                    break;
                }
                let delay = (INITIAL_RETRY_DELAY_MS * (attempt as u64 + 1)).min(MAX_RETRY_DELAY_MS);
                info!(
                    "clipboard read failed on attempt {}/{}: {}; retrying in {}ms",
                    attempt + 1,
                    READ_ATTEMPTS,
                    err,
                    delay
                );
                wait(Duration::from_millis(delay));
            }
        }
    }

    Err(crate::language::translate_current(
        "Clipboard is temporarily unreadable. Try copying again.",
    ))
}

fn read_snapshot(
    monitor: &CaptureMonitor,
    sequence: u32,
    should_retry_file_hint: bool,
    context: clipboard::CaptureContext,
    trace: &ReadTrace,
) -> Result<Option<ClipboardSnapshot>, String> {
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
    let gif = match read_snapshot_registered_format("GIF", &mut remaining_bytes, trace)? {
        Some(bytes) => Some(bytes),
        None => read_snapshot_registered_format("image/gif", &mut remaining_bytes, trace)?,
    };
    if gif.as_deref().is_some_and(is_gif_bytes) {
        let snapshot = ClipboardSnapshot {
            sequence: clipboard_sequence_number(),
            context: Some(context),
            app_source,
            text,
            gif,
            ..Default::default()
        };
        let snapshot_size = snapshot.byte_size();
        if snapshot_size > MAX_BUFFERED_CAPTURE_BYTES {
            return Err(crate::language::translate_current(
                "Copied content exceeds the safe size limit and was not saved",
            ));
        }
        trace.event("snapshot_ready", false, Some(snapshot_size));
        return Ok(Some(snapshot));
    }
    let mut rich_remaining = crate::clipboard_budget::RICH_CAPTURE_BYTES
        .saturating_sub(text.as_ref().map(String::len).unwrap_or(0));
    let html = read_snapshot_registered_format("HTML Format", &mut rich_remaining, trace)?;
    let rtf = read_snapshot_registered_format("Rich Text Format", &mut rich_remaining, trace)?;
    reserve_snapshot_bytes(
        html.as_ref().map(Vec::len).unwrap_or(0) + rtf.as_ref().map(Vec::len).unwrap_or(0),
        &mut remaining_bytes,
    )?;
    let png = if html.is_some() || rtf.is_some() {
        let png = read_snapshot_registered_format("PNG", &mut rich_remaining, trace)?;
        reserve_snapshot_bytes(
            png.as_ref().map(Vec::len).unwrap_or(0),
            &mut remaining_bytes,
        )?;
        png
    } else {
        read_snapshot_registered_format("PNG", &mut remaining_bytes, trace)?
    };
    let dib_v5 = read_snapshot_raw_format(CF_DIBV5, &mut remaining_bytes, trace, "CF_DIBV5")?;
    // Only reserve another bitmap when V5 cannot be decoded. Do not decode under the board lock.
    let dib = if dib_v5.as_deref().is_none_or(|v5| {
        image_convert::validate_capture_bitmap(v5)
            .is_err_and(|err| !crate::clipboard_budget::is_limit_error(&err))
    }) {
        read_snapshot_raw_format(CF_DIB, &mut remaining_bytes, trace, "CF_DIB")?
    } else {
        None
    };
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
    let snapshot = ClipboardSnapshot {
        sequence: clipboard_sequence_number(),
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
    };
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
    trace: &ReadTrace,
) -> Result<Option<Vec<u8>>, String> {
    match registered_format_code(name) {
        Some(format) => optional_snapshot_format_result(
            name,
            read_snapshot_raw_format(format, remaining_bytes, trace, name),
        )
        .map_err(String::from),
        None => Ok(None),
    }
}

fn optional_snapshot_format_result(
    name: &'static str,
    result: Result<Option<Vec<u8>>, SnapshotFormatError>,
) -> Result<Option<Vec<u8>>, SnapshotFormatError> {
    match result {
        Ok(bytes) => Ok(bytes.filter(|bytes| !bytes.is_empty())),
        Err(SnapshotFormatError::SizeLimit) => Err(SnapshotFormatError::SizeLimit),
        Err(SnapshotFormatError::Native(error)) if matches!(error.raw_code(), 5 | 1418) => {
            Err(SnapshotFormatError::Native(error))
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
    let app_source = snapshot.app_source.clone();
    let app_source = &app_source;
    let context = snapshot.context.unwrap();
    let text_content = snapshot.text.take();
    let html = snapshot.html.take();
    let rtf = snapshot.rtf.take();
    let png = snapshot.png.take();
    let gif = snapshot.gif.take();

    if let Some(gif) = gif {
        if is_gif_bytes(&gif) {
            return Ok(clipboard::capture_image_with_text_and_app(
                &gif,
                text_content.as_deref().unwrap_or(""),
                &app_source.name,
                &app_source.icon_path,
                context,
            ));
        }
    }

    if should_ignore_excel_blank_bitmap_phase(
        &app_source.name,
        text_content.as_deref(),
        html.is_some(),
        rtf.is_some(),
        png.is_some(),
    ) {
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
        let local_gif_candidate = if local_images.len() == 1
            && !has_meaningful_text
            && local_images[0]
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"))
        {
            Some(crate::clipboard_budget::read_file_limited(
                &local_images[0],
                crate::clipboard_budget::IMAGE_SOURCE_BYTES,
            ))
        } else {
            None
        };
        let has_local_gif = local_gif_candidate
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|bytes| is_gif_bytes(bytes));

        if should_ignore_empty_rich_content(
            text_content.as_deref(),
            html_text.as_deref(),
            rtf_text.as_deref(),
            local_images.len(),
            remote_gif_images.len(),
            png.is_some(),
        ) {
            info!("ignore empty rich clipboard payload");
            return Ok(None);
        }

        if should_prefer_bitmap_for_rich_content(
            text_content.as_deref(),
            local_images.len(),
            has_local_gif,
        ) {
            if snapshot.dib_v5.is_some() || snapshot.dib.is_some() || png.is_some() {
                return capture_bitmap(snapshot, png, None, app_source, context);
            }
        }

        if local_images.len() == 1 && !has_meaningful_text {
            let image_bytes = local_gif_candidate
                .unwrap_or_else(|| {
                    crate::clipboard_budget::read_file_limited(
                        &local_images[0],
                        crate::clipboard_budget::IMAGE_SOURCE_BYTES,
                    )
                })
                .map_err(|err| format!("read local html image failed: {}", err))?;
            crate::image_preview::metadata_from_bytes(
                &local_images[0].to_string_lossy(),
                &image_bytes,
            )?;
            if has_local_gif {
                info!("preserve local GIF clipboard image before bitmap fallback");
            }
            return Ok(clipboard::capture_image_with_text_and_app(
                &image_bytes,
                "",
                &app_source.name,
                &app_source.icon_path,
                context,
            ));
        }

        if remote_gif_images.len() == 1 && !has_meaningful_text {
            if let Some(image_bytes) = fetch_remote_gif_bytes(&remote_gif_images[0]) {
                return Ok(clipboard::capture_image_with_text_and_app(
                    &image_bytes,
                    "",
                    &app_source.name,
                    &app_source.icon_path,
                    context,
                ));
            }
        }

        if has_meaningful_text || !local_images.is_empty() {
            return Ok(clipboard::capture_rich_text_from_app(
                if has_meaningful_text {
                    plain_text
                } else {
                    "Rich text".to_string()
                },
                html,
                rtf,
                png,
                &app_source.name,
                &app_source.icon_path,
                context,
            ));
        }
    }

    if snapshot.dib_v5.is_some() || snapshot.dib.is_some() || png.is_some() {
        return capture_bitmap(snapshot, png, text_content.as_deref(), app_source, context);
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

fn has_internal_clipboard_marker() -> bool {
    let Some(bytes) = read_registered_raw_format(VPASTE_INTERNAL_CLIPBOARD_FORMAT) else {
        return false;
    };
    if bytes.len() != INTERNAL_CLIPBOARD_MARKER_BYTES {
        return false;
    }

    CLIPBOARD_INTERNAL_MARKER
        .lock()
        .map(|marker| bytes.as_slice() == marker.as_slice())
        .unwrap_or(false)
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
    let mut cell_depth = 0;
    let mut pending_break = false;
    // Visit closing tags too. A following paragraph must not fill an empty last cell.
    let mut stack = vec![(document.root_element().children(), "", false)];
    while let Some((children, tag, seen_cell)) = stack.last_mut() {
        let Some(node) = children.next() else {
            match *tag {
                "td" | "th" => {
                    cell_depth -= 1;
                    pending_break = false;
                }
                "table" => pending_break = seen_row,
                "p" | "div" if cell_depth > 0 => pending_break = true,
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
                    cell_depth += 1;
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
) -> bool {
    app_source.eq_ignore_ascii_case("EXCEL")
        && clipboard_text.is_none_or(clipboard::is_semantically_blank_text)
        && !has_html
        && !has_rtf
        && !has_png
}

fn should_ignore_empty_rich_content(
    clipboard_text: Option<&str>,
    html_text: Option<&str>,
    rtf_text: Option<&str>,
    local_image_count: usize,
    remote_gif_count: usize,
    has_png: bool,
) -> bool {
    !has_visible_text(clipboard_text)
        && !has_visible_text(html_text)
        && !has_visible_text(rtf_text)
        && local_image_count == 0
        && remote_gif_count == 0
        && !has_png
}

fn should_prefer_bitmap_for_rich_content(
    clipboard_text: Option<&str>,
    local_image_count: usize,
    has_local_gif: bool,
) -> bool {
    !has_local_gif
        && local_image_count > 0
        && clipboard_text.is_none_or(clipboard::is_semantically_blank_text)
}

fn rtf_plain_text(bytes: &[u8]) -> Option<String> {
    extract_rtf_text(bytes, true).ok().flatten()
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
    let mut index = 0;
    let mut unicode_fallback_remaining = 0;
    let mut row_end = None;

    while index < bytes.len() {
        // A final cell and row can temporarily add a separator before normalization.
        if output.len() > crate::clipboard_budget::TEXT_CAPTURE_BYTES + 2
            || (!preview && states.len() > 4096)
        {
            return Err(crate::clipboard_budget::capture_limit_error());
        }
        if preview && output.len() >= 8 * 1024 {
            break;
        }
        match bytes[index] {
            b'{' => {
                states.push(*states.last().unwrap());
                index += 1;
            }
            b'}' => {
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
                                    output.push(value as char);
                                }
                            }
                        }
                        index += 3;
                    }
                    b'*' => {
                        state.skip_destination = true;
                        index += 1;
                    }
                    symbol if !symbol.is_ascii_alphabetic() => {
                        if !state.skip_destination && unicode_fallback_remaining == 0 {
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

                        if is_destination(word) {
                            state.skip_destination = true;
                            continue;
                        }
                        if state.skip_destination {
                            continue;
                        }
                        match word {
                            "uc" => {
                                state.unicode_fallback_len = number.unwrap_or(1).max(0) as usize;
                            }
                            "u" => {
                                if let Some(value) = number {
                                    let code_point = (value as i16 as u16) as u32;
                                    if let Some(character) = char::from_u32(code_point) {
                                        output.push(character);
                                    }
                                    unicode_fallback_remaining = state.unicode_fallback_len;
                                }
                            }
                            "par" | "line" => output.push_str("\r\n"),
                            "row" if !preview => {
                                // The last cell terminator ends the row, not another column.
                                if output.ends_with('\t') {
                                    output.pop();
                                }
                                output.push_str("\r\n");
                                row_end = Some(output.len());
                            }
                            "tab" | "cell" => output.push('\t'),
                            "emdash" => output.push('—'),
                            "endash" => output.push('–'),
                            "bullet" => output.push('•'),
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
                        output.push(byte as char);
                    }
                }
                index += 1;
            }
        }
    }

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

fn is_gif_bytes(bytes: &[u8]) -> bool {
    infer::get(bytes)
        .map(|kind| kind.mime_type() == "image/gif")
        .unwrap_or_else(|| bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"))
}

fn fetch_remote_gif_bytes(url: &str) -> Option<Vec<u8>> {
    const MAX_GIF_BYTES: u64 = 25 * 1024 * 1024;

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1800))
        .redirect(reqwest::redirect::Policy::limited(4))
        .build()
        .ok()?;
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "image/gif,image/*,*/*;q=0.8")
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
        )
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_GIF_BYTES)
    {
        return None;
    }
    let final_url = response.url().clone();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut bytes = Vec::new();
    response
        .take(MAX_GIF_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_GIF_BYTES {
        return None;
    }
    let final_path = final_url.path().to_ascii_lowercase();
    if is_gif_bytes(&bytes) || content_type.contains("gif") || final_path.contains(".gif") {
        info!("fetched remote gif clipboard image: {} bytes", bytes.len());
        return Some(bytes);
    }
    None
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

fn capture_bitmap(
    snapshot: &mut ClipboardSnapshot,
    png: Option<Vec<u8>>,
    text_content: Option<&str>,
    app_source: &AppSource,
    context: clipboard::CaptureContext,
) -> Result<Option<String>, String> {
    let png = {
        let _decode_guard = crate::image_preview::decode_lock()?;
        let mut bitmap = None;
        for bytes in [snapshot.dib_v5.take(), snapshot.dib.take()]
            .into_iter()
            .flatten()
        {
            let result = image_convert::convert_bitmap_to_png(&bytes);
            match result {
                Err(err) if crate::clipboard_budget::is_limit_error(&err) => return Err(err),
                Ok(_) => {
                    bitmap = Some(result);
                    break;
                }
                Err(_) => bitmap = Some(result),
            }
        }
        match bitmap {
            Some(Ok(bytes)) => bytes,
            // A standalone PNG can be archived even when it exceeds the thumbnail budget.
            None => png.ok_or("Missing bitmap")?,
            Some(Err(err)) => {
                let bytes = png.ok_or(err)?;
                // Windows global memory can include zero padding after the final chunk.
                let end = bytes
                    .iter()
                    .rposition(|byte| *byte != 0)
                    .map_or(0, |n| n + 1);
                if !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                    || !bytes[..end].ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
                {
                    return Err("Invalid clipboard PNG".into());
                }
                crate::image_preview::decode_card_image(&bytes)?;
                bytes
            }
        }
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
            Some("front back")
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
            (None, " \t02"),
            (Some(" \r\n"), " \t02"),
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
            let key = crate::image_preview::source_cache_key(&item.content).unwrap();
            let thumbnail = crate::image_preview::card_preview_cache_path_for_key(&format!(
                "{key}:card-240x180"
            ))
            .unwrap();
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
        assert!(crate::clipboard_budget::is_limit_error(
            &parse_snapshot(&mut ClipboardSnapshot {
                context: Some(false.into()),
                dib_v5: Some(large),
                dib: Some(dib.clone()),
                png: Some(png.clone()),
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
        for (bitmap, candidate) in [
            (vec![0], png.clone()),
            (vec![0], [png.as_slice(), &[0; 4]].concat()),
            (v5.clone(), vec![0]),
            (v5.clone(), other.into_inner()),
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
            assert_eq!(image::load_from_memory(&stored).unwrap().to_rgba8(), pixels);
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
    fn word_optional_formats_retry_access_errors_instead_of_losing_images() {
        for name in ["HTML Format", "Rich Text Format", "PNG"] {
            for code in [5, 1418] {
                let result = optional_snapshot_format_result(
                    name,
                    Err(SnapshotFormatError::Native(
                        clipboard_win::ErrorCode::new_system(code),
                    )),
                );
                assert!(
                    matches!(result, Err(SnapshotFormatError::Native(error)) if error.raw_code() == code),
                    "a transient {name} read failure must retry the snapshot, not become absent data"
                );
            }
        }
        assert!(optional_snapshot_format_result("HTML Format", Ok(None))
            .unwrap()
            .is_none());
        assert!(
            optional_snapshot_format_result("HTML Format", Ok(Some(Vec::new())))
                .unwrap()
                .is_none()
        );
        assert!(
            optional_snapshot_format_result(
                "HTML Format",
                Err(SnapshotFormatError::Native(
                    clipboard_win::ErrorCode::new_system(13)
                )),
            )
            .unwrap()
            .is_none(),
            "a genuinely invalid optional format keeps its existing fallback"
        );
        assert!(matches!(
            optional_snapshot_format_result("HTML Format", Err(SnapshotFormatError::SizeLimit)),
            Err(SnapshotFormatError::SizeLimit)
        ));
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
                let mut snapshot = read_snapshot_with_retry(&monitor, &mut sequence, &mut context)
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
            let mut snapshot = read_snapshot_with_retry(&monitor, &mut sequence, &mut context)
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
        let mut snapshot = read_snapshot_with_retry(&monitor, &mut sequence, &mut context)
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
            let mut snapshot = read_snapshot_with_retry(&monitor, &mut sequence, &mut context)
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
                    let result = read_snapshot_with_retry(&monitor, &mut current, &mut context)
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
            |sequence, attempt, context, _| {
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
            |sequence, _, context, _| {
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
            |sequence, attempt, context, _| {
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
            |sequence, attempt, context, _| {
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
            |_, attempt, _, _| {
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
                |_, attempt, _, _| {
                    reads += 1;
                    assert_eq!(attempt, reads);
                    Err("clipboard remains unavailable".into())
                },
                |delay| waits.push(delay),
            );
            assert!(result.is_err());
            assert_eq!(
                reads, READ_ATTEMPTS,
                "sequence changes must not reset the budget"
            );
            assert_eq!(
                waits.len(),
                READ_ATTEMPTS - 1,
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
        assert!(read_snapshot(
            &monitor,
            sequence,
            false,
            context,
            &ReadTrace::new(sequence, 1)
        )
        .is_err());
        let captured = read_snapshot_with_retry(&monitor, &mut sequence, &mut context).unwrap();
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
                match read_snapshot(
                    &monitor,
                    sequence,
                    false,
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
        assert!(should_prefer_bitmap_for_rich_content(None, 2, false));
        assert!(should_prefer_bitmap_for_rich_content(
            Some("\r\n"),
            1,
            false,
        ));
        assert!(!should_prefer_bitmap_for_rich_content(
            Some("cell text"),
            1,
            false,
        ));
        assert!(!should_prefer_bitmap_for_rich_content(None, 0, false));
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
        assert!(!should_prefer_bitmap_for_rich_content(None, 1, true));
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
        ));
        assert!(should_ignore_excel_blank_bitmap_phase(
            "excel", None, false, false, false,
        ));
        assert!(!should_ignore_excel_blank_bitmap_phase(
            "EXCEL",
            Some("cell text"),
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
        ));
        assert!(!should_ignore_excel_blank_bitmap_phase(
            "PixPin",
            Some("\r\n"),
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
}
