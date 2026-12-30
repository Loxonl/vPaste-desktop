//! macOS DEV AppKit panel. The optional --main-ui=native route uses it without
//! creating a main WebView. Owns one bounded history view, separately from Main.
#[cfg(debug_assertions)]
pub(crate) mod developer;
mod history;
pub(crate) mod onboarding;
pub(crate) mod preview;
pub(crate) mod queue_selection;
pub(crate) mod queue_window;
mod rich_text;
mod tab_editor;

use crate::{
    clipboard::{
        self,
        item::{ItemType, LinkContent},
    },
    history_views::{self, HistoryQuery},
    media_resources::{self, MediaIntent},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex, OnceLock,
};
use tauri::{AppHandle, Emitter, Listener, Manager};

// Reuse the settings validator and parser, and translate the parsed key to AppKit.
fn plain_text_menu_shortcut(keys: &crate::config::Shortcutkey) -> Option<Value> {
    let [_, _, plain] = crate::shortcut_bindings(keys);
    menu_shortcut(plain.ok()??)
}

pub(crate) fn menu_shortcut(shortcut: crate::Shortcut) -> Option<Value> {
    use tauri_plugin_global_shortcut::Code;

    let code = shortcut.key.to_string();
    let key = match shortcut.key {
        Code::Enter => "\r",
        Code::NumpadEnter => "\u{0003}",
        // Match the AppKit key events for the backward and forward Delete keys.
        Code::Backspace => "\u{007f}",
        Code::Delete => "\u{f728}",
        Code::Backquote => "`",
        Code::Backslash => "\\",
        Code::BracketLeft => "[",
        Code::BracketRight => "]",
        Code::Comma => ",",
        Code::Equal | Code::NumpadEqual => "=",
        Code::Minus | Code::NumpadSubtract => "-",
        Code::Period | Code::NumpadDecimal => ".",
        Code::Quote => "'",
        Code::Semicolon => ";",
        Code::Slash | Code::NumpadDivide => "/",
        Code::NumpadAdd => "+",
        Code::NumpadMultiply => "*",
        _ => {
            if let Some(digit) = code
                .strip_prefix("Digit")
                .or_else(|| code.strip_prefix("Numpad"))
                .filter(|digit| digit.len() == 1)
            {
                digit
            } else if let Some(letter) = code.strip_prefix("Key").filter(|letter| letter.len() == 1)
            {
                return Some(menu_shortcut_value(
                    &letter.to_ascii_lowercase(),
                    shortcut.mods,
                ));
            } else {
                let number: u32 = code.strip_prefix('F')?.parse().ok()?;
                let key = char::from_u32(0xf703 + number)?;
                return Some(menu_shortcut_value(&key.to_string(), shortcut.mods));
            }
        }
    };
    Some(menu_shortcut_value(key, shortcut.mods))
}

pub(crate) fn menu_shortcut_value(
    key: &str,
    mods: tauri_plugin_global_shortcut::Modifiers,
) -> Value {
    use tauri_plugin_global_shortcut::Modifiers;
    json!({
        "key": key,
        "command": mods.contains(Modifiers::SUPER),
        "control": mods.contains(Modifiers::CONTROL),
        "option": mods.contains(Modifiers::ALT),
        "shift": mods.contains(Modifiers::SHIFT),
    })
}

#[repr(C)]
struct Callbacks {
    abi_version: u32,
    request: unsafe extern "C" fn(*const u8, usize),
    set_key: extern "C" fn(bool),
}
extern "C" {
    fn vpaste_native_paste_focus(pid: i32, result: *mut usize);
    fn vpaste_native_panel_show(callbacks: *const Callbacks, config: *const u8, length: usize);
    fn vpaste_native_panel_receive(response: *const u8, length: usize);
    fn vpaste_native_panel_close(animated: bool);
    fn vpaste_native_panel_activate(toggle: bool) -> bool;
    fn vpaste_native_panel_order_queue(
        window: *mut std::ffi::c_void,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    );
}
static CALLBACKS: Callbacks = Callbacks {
    abi_version: 1,
    request,
    set_key,
};
static APP: OnceLock<AppHandle> = OnceLock::new();
static SESSION: AtomicU64 = AtomicU64::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static RECONFIGURING: AtomicBool = AtomicBool::new(false);
pub(super) const NATIVE_HISTORY_REMOVAL: &str = "native-history-removal";
static KEY: AtomicBool = AtomicBool::new(false);
static LISTENERS: Mutex<Vec<tauri::EventId>> = Mutex::new(Vec::new());
static ACTION: AtomicBool = AtomicBool::new(false);
static TAG_EDITOR_TARGET: Mutex<Option<(u64, String)>> = Mutex::new(None);
static WORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
static LINK_PREVIEW_SESSION: AtomicU64 = AtomicU64::new(0);
static CLOSED: tokio::sync::Notify = tokio::sync::Notify::const_new();

extern "C" fn set_key(key: bool) {
    KEY.store(key, Ordering::Release);
    if key && preview::active() {
        if let Some(app) = APP.get() {
            crate::ensure_focus_watch(app);
        }
    }
}
pub(crate) fn is_key_window() -> bool {
    KEY.load(Ordering::Acquire)
}
fn current(session: u64) -> bool {
    ACTIVE.load(Ordering::Acquire) && SESSION.load(Ordering::Acquire) == session
}
// dispose advances SESSION once. A reopen (even followed by another close) invalidates the paste.
fn paste_session_closed(request: u64, current: u64, active: bool) -> bool {
    !active && current == request.wrapping_add(1)
}

pub(crate) fn paste_focus(pid: i32) -> [usize; 2] {
    let mut result = [0; 2];
    // SAFETY: Swift writes at most two hashes synchronously and retains no pointer.
    unsafe { vpaste_native_paste_focus(pid, result.as_mut_ptr()) };
    result
}

pub(crate) fn focus_matches(expected: [usize; 2], current: [usize; 2]) -> bool {
    expected
        .into_iter()
        .zip(current)
        .all(|(before, after)| before == 0 || before == after)
}

#[test]
fn paste_requires_the_same_known_window_and_field() {
    assert!(focus_matches([1, 2], [1, 2]));
    assert!(!focus_matches([1, 2], [3, 2]));
    assert!(!focus_matches([1, 2], [1, 3]));
    assert!(!focus_matches([1, 2], [1, 0]));
    assert!(focus_matches([1, 0], [1, 3]));
    assert!(focus_matches([0, 0], [0, 0]));
}

pub(crate) fn require_closed_session(session: u64) -> Result<(), String> {
    if paste_session_closed(
        session,
        SESSION.load(Ordering::Acquire),
        ACTIVE.load(Ordering::Acquire),
    ) {
        Ok(())
    } else {
        Err("Native panel session changed".into())
    }
}

#[test]
fn paste_only_survives_its_own_close() {
    assert!(!paste_session_closed(7, 7, true));
    assert!(paste_session_closed(7, 8, false));
    assert!(!paste_session_closed(7, 9, true));
    assert!(!paste_session_closed(7, 10, false));
}

fn dispose() {
    *TAG_EDITOR_TARGET
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = None;
    ACTIVE.store(false, Ordering::Release);
    LINK_PREVIEW_SESSION.store(0, Ordering::Release);
    KEY.store(false, Ordering::Release);
    preview::dispose(APP.get());
    SESSION.fetch_add(1, Ordering::AcqRel);
    history::suspend();
    CLOSED.notify_waiters();
    if let Some(app) = APP.get() {
        if let Some(queue) = app
            .get_webview_window("pasteQueue")
            .filter(|_| !crate::main_panel_mode::native())
        {
            crate::set_macos_window_level(&queue, 102);
        }
        for id in LISTENERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            app.unlisten(id);
        }
    }
    if cfg!(debug_assertions) && std::env::args().any(|arg| arg == "--native-panel-check") {
        eprintln!(
            "[native-panel] disposed nativeViews={} listeners={}",
            history_views::native_view_count(),
            LISTENERS.lock().unwrap_or_else(|e| e.into_inner()).len()
        );
    }
}

// Called only inside show's AppKit-thread closure. Cocoa coordinates avoid
// monitor-origin / DPI conversion and retain the main panel's horizontal bleed.
fn main_docked_frame(app: &AppHandle) -> Option<Value> {
    use cocoa::{base::id, foundation::NSRect};
    use objc::{msg_send, sel, sel_impl};

    if !crate::CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
        || crate::CLIPBOARD_HIDING.load(Ordering::SeqCst)
    {
        return None;
    }
    let window = app.get_webview_window("clipboard")?;
    let native = window.ns_window().ok()? as id;
    // SAFETY: main thread; Tauri owns the live NSWindow for this scope.
    #[allow(unexpected_cfgs)] // objc 0.2 expands a legacy cargo-clippy feature check here.
    let frame: NSRect = unsafe { msg_send![native, frame] };
    Some(json!({"x":frame.origin.x,"y":frame.origin.y,
        "width":frame.size.width,"height":frame.size.height}))
}

#[cfg(debug_assertions)]
pub(crate) fn show(app: AppHandle, language: String, theme: String) -> Result<(), String> {
    present(app, language, theme, false, false, None)
}

pub(crate) fn show_default(app: AppHandle) -> Result<(), String> {
    let config = crate::config::get();
    present(
        app,
        config.multilingual,
        config.theme_mode,
        false,
        false,
        None,
    )
}

pub(crate) fn refresh_language(app: &AppHandle, config: &crate::config::Config) {
    if ACTIVE.load(Ordering::Acquire) {
        if let Err(err) = present(
            app.clone(),
            config.multilingual.clone(),
            config.theme_mode.clone(),
            false,
            true,
            None,
        ) {
            log::warn!("Failed to refresh panel language: {err}");
        }
    }
}

pub(crate) fn open_onboarding(app: AppHandle) -> Result<(), String> {
    crate::panel_size::cancel(&app);
    let created = onboarding::open(&app)?;
    if !created {
        return show_default(app);
    }
    let config = crate::config::get();
    if let Err(err) = present(
        app,
        config.multilingual,
        config.theme_mode,
        false,
        true,
        None,
    ) {
        let _ = onboarding::close();
        return Err(err);
    }
    Ok(())
}

pub(crate) fn close_onboarding(app: &AppHandle) -> Result<(), String> {
    if onboarding::close() && ACTIVE.load(Ordering::Acquire) {
        let config = crate::config::get();
        return present(
            app.clone(),
            config.multilingual,
            config.theme_mode,
            false,
            true,
            None,
        );
    }
    Ok(())
}

pub(crate) fn show_after_editor(app: AppHandle, hash: Option<String>) -> Result<(), String> {
    let config = crate::config::get();
    present(
        app,
        config.multilingual,
        config.theme_mode,
        false,
        false,
        hash,
    )
}

pub(crate) fn toggle(app: AppHandle) -> Result<(), String> {
    let config = crate::config::get();
    let toggle = !onboarding::blocks_toggle();
    present(
        app,
        config.multilingual,
        config.theme_mode,
        toggle,
        false,
        None,
    )
}

pub(crate) fn history_removal_discarded() {
    let session = SESSION.load(Ordering::Acquire);
    if current(session) {
        deliver(session, json!({"event": "history-removal-discarded"}));
    }
}

pub(crate) fn close_preview(app: &AppHandle) -> Result<(), String> {
    app.run_on_main_thread(|| {
        // SAFETY: AppKit thread; a size preview closes without stealing focus.
        unsafe { vpaste_native_panel_close(false) };
    })
    .map_err(|error| error.to_string())
}

fn present(
    app: AppHandle,
    language: String,
    theme: String,
    toggle: bool,
    reconfigure: bool,
    editor_return_hash: Option<String>,
) -> Result<(), String> {
    if !crate::main_panel_mode::native() && !crate::get_developer_mode() {
        return Err("Native panel preview requires --dev-mode".into());
    }
    #[cfg(debug_assertions)]
    let (language, theme) = if onboarding::is_production() {
        (language, theme)
    } else {
        developer::appearance(language, theme)
    };
    let language = crate::config::resolve_language(&language);
    APP.get_or_init(|| app.clone());
    history::watch(&app);
    app.clone()
        .run_on_main_thread(move || {
            let preview = crate::panel_size::is_previewing();
            // SAFETY: AppKit owns the controller. A normal wake focuses the
            // current surface; a shortcut toggles it. Size changes recreate it.
            if !preview
                && !reconfigure
                && editor_return_hash.is_none()
                && unsafe { vpaste_native_panel_activate(toggle) }
            {
                return;
            }
            let was_active = ACTIVE.load(Ordering::Acquire);
            if reconfigure || editor_return_hash.is_some() {
                RECONFIGURING.store(true, Ordering::Release);
                // Save the old viewport while its bridge session is still valid.
                unsafe { vpaste_native_panel_close(false) };
                RECONFIGURING.store(false, Ordering::Release);
            }
            dispose();
            crate::record_foreground_app_before_clipboard();
            let session = SESSION.fetch_add(1, Ordering::AcqRel) + 1;
            ACTIVE.store(true, Ordering::Release);
            for name in [
                "item-tags-changed",
                "tab-order-changed",
                "paste-queue-state-changed",
                "native-paste-queue-selection-changed",
                "onboarding-permission-status-changed",
                crate::app_updater::UPDATE_EVENT,
            ] {
                let id = app.listen_any(name, move |event| {
                    if name == crate::app_updater::UPDATE_EVENT {
                        deliver(
                            session,
                            update_toolbar_event(&crate::app_updater::snapshot()),
                        );
                        return;
                    }
                    if name == "onboarding-permission-status-changed" {
                        if let Some(state) = onboarding::snapshot() {
                            deliver(session, json!({"event":"onboarding-state", "data":state}));
                        }
                        return;
                    }
                    if name == "native-paste-queue-selection-changed" {
                        if let Ok(mut payload) =
                            serde_json::from_str::<serde_json::Map<String, Value>>(event.payload())
                        {
                            payload.insert("event".into(), json!("paste-queue-state"));
                            deliver(session, Value::Object(payload));
                        }
                        return;
                    }
                    if name == "paste-queue-state-changed" {
                        deliver(session, paste_queue_toolbar_event());
                        return;
                    }
                    if name == "tab-order-changed" {
                        deliver(session, json!({"event":"tab-order-changed"}));
                        return;
                    }
                    if name == "item-tags-changed" {
                        notify_tabs_changed(session, event.payload());
                        return;
                    }
                });
                LISTENERS.lock().unwrap_or_else(|e| e.into_inner()).push(id);
            }
            let config = crate::config::get();
            let monitor = crate::target_main_monitor(&app);
            crate::panel_size::use_configured_size(monitor.as_ref());
            if let Some(monitor) = monitor.as_ref() {
                media_resources::set_capture_scale_factor(monitor.scale_factor());
            }
            let scale = crate::panel_size::scale();
            let bounds = monitor
                .as_ref()
                .map(crate::screen_bounds_from_monitor)
                .unwrap_or_else(crate::default_screen_bounds);
            preview::prepare(bounds, crate::CLIPBOARD_WINDOW_HEIGHT * scale, !preview);
            if crate::paste_queue::is_active() {
                if crate::main_panel_mode::native() {
                    if let Err(error) = queue_window::order(bounds) {
                        log::error!("Failed to position native paste queue: {error}");
                    }
                } else if let Some(queue) = app.get_webview_window("pasteQueue") {
                    if let Err(error) = crate::show_paste_queue_window(&app, &queue) {
                        log::error!("Failed to position paste queue above native panel: {error}");
                    }
                }
            }
            let onboarding = onboarding::snapshot();
            if !preview && onboarding.is_none() {
                LINK_PREVIEW_SESSION.store(session, Ordering::Release);
            }
            #[cfg(debug_assertions)]
            let compatibility_material = developer::compatibility_material();
            #[cfg(not(debug_assertions))]
            let compatibility_material = false;
            let update = crate::app_updater::snapshot();
            let bytes = serde_json::to_vec(&json!({
                "session": session,
                "updateAction": crate::macos_tray::UpdateAction::from_state(&update),
                "updateRevision": update.revision,
                "pasteQueue": queue_selection::snapshot(),
                "sizePreview": preview,
                "developerReconfigure": reconfigure && was_active,
                "developerTools": crate::get_developer_mode(),
                "developerCompatibilityMaterial": compatibility_material,
                "editorReturnHash": editor_return_hash,
                "onboarding": onboarding,
                "language": language,
                "labels": crate::language::labels(&language),
                "theme": theme,
                "scale": scale,
                "mousePasteMode": config.mouse_paste_mode,
                "hoverPreviewEnabled": config.hover_preview_enabled,
                "linkAutoPreview": config.link_auto_preview,
                "tabQuickSelectEnabled": config.tab_quick_select_enabled,
                "quickInputEnabled": config.quick_input_enabled,
                "plainTextShortcut": plain_text_menu_shortcut(&config.shortcut_keys),
                "dockedFrame": main_docked_frame(&app),
                "panelHeight": crate::CLIPBOARD_WINDOW_HEIGHT * scale,
                "horizontalBleed": 0.0,
                "showDuration": crate::panel_animation::model::SHOW_DURATION_MS,
                "hideDuration": crate::panel_animation::model::HIDE_DURATION_MS,
                "showCurve": crate::panel_animation::model::Animation::Show.easing(),
                "hideCurve": crate::panel_animation::model::Animation::Hide.easing(),
            }))
            .unwrap_or_default();
            // SAFETY: AppKit thread; both borrowed buffers are copied by Swift.
            unsafe { vpaste_native_panel_show(&CALLBACKS, bytes.as_ptr(), bytes.len()) };
            if cfg!(debug_assertions) && std::env::args().any(|arg| arg == "--native-panel-check") {
                let mut labels = app.webview_windows().into_keys().collect::<Vec<_>>();
                labels.sort();
                eprintln!(
                    "[native-panel] nativeDefault={} webviews={labels:?}",
                    crate::main_panel_mode::native()
                );
            }
        })
        .map_err(|e| e.to_string())
}

fn paste_queue_toolbar_event() -> Value {
    // Queue events are signals; read live metadata so a delayed full-state
    // payload cannot restore a queue session that has already closed.
    let mut payload = queue_selection::snapshot();
    payload["event"] = json!("paste-queue-state");
    payload
}

// The tab editor saved filter tabs (the record-tag editor reports through the
// item-tags-changed listener instead).
pub(crate) fn tabs_changed(payload: &Value) {
    if ACTIVE.load(Ordering::Acquire) {
        notify_tabs_changed(SESSION.load(Ordering::Acquire), &payload.to_string());
    }
}

// Give focus back to the native panel after an auxiliary window closes.
pub(crate) fn tab_editor_closed(app: &AppHandle) -> bool {
    *TAG_EDITOR_TARGET
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = None;
    if !ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let _ = app.run_on_main_thread(|| {
        // SAFETY: dispatched to AppKit, which owns the controller.
        unsafe { vpaste_native_panel_activate(false) };
    });
    true
}

fn take_created_tag_assignment(
    target: &mut Option<(u64, String)>,
    session: u64,
    event: &Value,
) -> Option<(String, i64)> {
    if target.as_ref()?.0 != session {
        return None;
    }
    let tag_id = event["tag"]["id"].as_i64().filter(|id| *id > 0)?;
    if event["activeId"].as_str()? != format!("record:{tag_id}") {
        return None;
    }
    Some((target.take()?.1, tag_id))
}

fn notify_tabs_changed(session: u64, raw: &str) {
    let mut event = tab_change_event(raw);
    let assignment = {
        let mut target = TAG_EDITOR_TARGET
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        take_created_tag_assignment(&mut target, session, &event)
    };
    if let Some((hash, tag_id)) = assignment {
        match clipboard::assign_tag(&hash, tag_id) {
            Ok(()) => {
                if let Some(app) = APP.get() {
                    let _ = app.emit("listen_new_clipboard", ());
                }
            }
            Err(error) => {
                event["assignmentError"] = json!(error);
            }
        }
    }
    // Like the WebView, a newly created tab goes to the end of the order.
    if let Some(id) = event["activeId"]
        .as_str()
        .filter(|_| event["mode"] != "edit")
    {
        let append = || -> Result<(), String> {
            let custom = crate::get_custom_tabs()?;
            let tags = clipboard::list_tags()?;
            let known_ids = dynamic_tabs(&custom, &tags, &[])
                .into_iter()
                .map(|tab| tab.id)
                .collect::<Vec<_>>();
            clipboard::db::append_tab_order(&clipboard::db::db(), id, &known_ids)
                .map_err(|error| error.to_string())
        };
        if let Err(err) = append() {
            log::error!("Failed to store the new tab's position: {err}");
        }
    }
    deliver(session, event);
}

// Editor payload ({activeId, tag?, tabs?}) to the panel event. Tauri may
// deliver it as a JSON string that itself contains JSON.
fn tab_change_event(raw: &str) -> Value {
    let mut payload = serde_json::from_str::<Value>(raw).unwrap_or(Value::Null);
    if let Value::String(inner) = &payload {
        payload = serde_json::from_str(inner).unwrap_or(Value::Null);
    }
    let mut event = json!({
        "event": "tabs-changed",
        "activeId": payload.get("activeId").cloned().unwrap_or(Value::Null),
        "tag": payload.get("tag").cloned().unwrap_or(Value::Null),
    });
    if let Some(mode) = payload.get("mode") {
        event["mode"] = mode.clone();
    }
    event
}

// Mirrors the WebView screenAnchoredPositionFromClick: right of the anchor by
// the 6px menu gap, bottom-aligned with it, kept inside the screen.
fn tab_editor_origin(
    anchor: [f64; 2],
    size: (f64, f64),
    screen: (f64, f64, f64, f64),
) -> (f64, f64) {
    let clamp = |value: f64, extent: f64, start: f64, length: f64| {
        value.min(start + length - extent).max(start)
    };
    (
        clamp(anchor[0] + 6.0, size.0, screen.0, screen.2),
        clamp(anchor[1] - size.1, size.1, screen.1, screen.3),
    )
}

fn update_toolbar_event(state: &crate::app_updater::UpdateState) -> Value {
    json!({
        "event": "update-state",
        "updateAction": crate::macos_tray::UpdateAction::from_state(state),
        "updateRevision": state.revision,
    })
}

fn deliver(session: u64, mut value: Value) {
    let Some(app) = APP.get() else {
        return;
    };
    value["session"] = json!(session);
    let Ok(bytes) = serde_json::to_vec(&value) else {
        return;
    };
    let _ = app.run_on_main_thread(move || {
        if current(session) {
            // SAFETY: main thread, Swift copies this borrowed slice before return.
            unsafe { vpaste_native_panel_receive(bytes.as_ptr(), bytes.len()) };
        }
    });
}

pub(crate) fn order_queue(
    window: &tauri::WebviewWindow,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let window = window.ns_window().map_err(|error| error.to_string())?;
    if window.is_null() {
        return Err("Paste queue has no AppKit window".into());
    }
    // SAFETY: both callers of show_paste_queue_window run on the AppKit thread.
    unsafe { vpaste_native_panel_order_queue(window, x, y, width, height) };
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    id: u64,
    session: u64,
    op: String,
    update_action: Option<crate::macos_tray::UpdateAction>,
    #[serde(default)]
    language: String,
    #[serde(default)]
    theme: String,
    #[serde(default)]
    preserve_history: bool,
    #[serde(default)]
    onboarding_id: u64,
    #[serde(default)]
    step: u8,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    keywords: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    revalidate_preview: bool,
    #[serde(default)]
    view_id: String,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    page: usize,
    #[serde(default)]
    start: usize,
    #[serde(default)]
    end: usize,
    #[serde(default)]
    hashes: Vec<String>,
    #[serde(default)]
    checkpoint: history::Checkpoint,
    #[serde(default)]
    hash: String,
    #[serde(default)]
    activation_epoch: u64,
    #[serde(default)]
    removal_undo: u64,
    #[serde(default)]
    record_id: Option<i64>,
    #[serde(default)]
    plain: bool,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    tag_id: i64,
    #[serde(default)]
    tag_ids: Vec<i64>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    tab_id: String,
    #[serde(default)]
    draft: Value,
    #[serde(default)]
    target_id: String,
    #[serde(default)]
    before: bool,
    #[serde(default)]
    point: Option<[f64; 2]>,
    #[serde(default)]
    target: String,
    #[serde(default)]
    text: String,
    #[serde(default = "card_width")]
    width: u32,
    #[serde(default)]
    item_type: String,
    #[serde(default)]
    mode: crate::PreviewMode,
    #[serde(default)]
    hover_request: Option<u64>,
    #[serde(default)]
    navigation_direction: i8,
    #[serde(default)]
    frame: Option<[f64; 4]>,
    #[serde(skip)]
    preview_request: Option<u64>,
    #[serde(skip)]
    preview_to_revalidate: Option<(u64, String)>,
}
fn card_width() -> u32 {
    480
}

unsafe extern "C" fn request(bytes: *const u8, length: usize) {
    if bytes.is_null() || length == 0 || length > 64 * 1024 {
        return;
    }
    // SAFETY: caller owns this byte slice until this callback returns.
    let Ok(mut req) =
        serde_json::from_slice::<Request>(unsafe { std::slice::from_raw_parts(bytes, length) })
    else {
        return;
    };
    if !current(req.session) {
        return;
    }
    if req.op == "close" {
        if !RECONFIGURING.load(Ordering::Acquire) {
            onboarding::clear_on_unexpected_close();
        }
        dispose();
        return;
    }
    let Some(app) = APP.get().cloned() else {
        return;
    };
    match req.op.as_str() {
        "history-checkpoint" => {
            history::checkpoint(&req.view_id, req.checkpoint);
            return;
        }
        "update-action" => {
            tauri::async_runtime::spawn(async move {
                if !current(req.session) {
                    return;
                }
                let state = crate::app_updater::snapshot();
                let action = crate::macos_tray::UpdateAction::from_state(&state);
                let result = match action {
                    Some(action)
                        if Some(action) == req.update_action && state.revision == req.revision =>
                    {
                        action
                            .perform(app, state.available_version.as_deref())
                            .await
                    }
                    _ => {
                        deliver(req.session, update_toolbar_event(&state));
                        Ok(())
                    }
                };
                let reply = match result {
                    Ok(()) => json!({"id":req.id,"data":null}),
                    Err(error) => json!({"id":req.id,"error":error}),
                };
                deliver(req.session, reply);
            });
            return;
        }
        "paste-queue-toggle" => {
            let request = crate::PASTE_QUEUE_ACTIVATION
                .lock()
                .unwrap()
                .toggle(crate::paste_queue::is_active());
            tauri::async_runtime::spawn(async move {
                let result = crate::apply_paste_queue_activation(&app, request).await;
                let reply = match result {
                    Ok(()) => json!({"id":req.id,"data":null}),
                    Err(error) => json!({"id":req.id,"error":error}),
                };
                deliver(req.session, reply);
            });
            return;
        }
        "paste-queue-select" => {
            let result = queue_selection::toggle(&req.hash, req.activation_epoch);
            let response = match result {
                Ok(data) => json!({"id":req.id,"data":data}),
                Err(error) => json!({"id":req.id,"error":error}),
            };
            deliver(req.session, response);
            return;
        }
        "surface" => {
            if let Some(frame) = req.frame {
                preview::publish(frame);
            }
            return;
        }
        "blur" => {
            crate::handle_main_panel_focus_lost(app);
            return;
        }
        "hover-dismiss" => {
            let _ = preview::dismiss_hover(&app, req.hover_request);
            return;
        }
        "preview-cancel-pending" => {
            preview::cancel_pending();
            return;
        }
        "preview-close" => {
            let _ = crate::retain_preview_window(&app);
            return;
        }
        "preview-toggle" => {
            let _ = preview::dismiss_hover(&app, None);
            if crate::is_preview_window_visible(app.clone()) {
                let _ = crate::retain_preview_window(&app);
                deliver(req.session, json!({"id":req.id,"data":null}));
                return;
            }
            req.op = "preview".into();
        }
        _ => {}
    }
    if req.op == "preview" {
        if (req.mode == crate::PreviewMode::Hover && !crate::config::get().hover_preview_enabled)
            || !req.mode.allows(
                crate::is_preview_window_visible(app.clone()),
                crate::PREVIEW_HOVER.load(Ordering::SeqCst),
                crate::PREVIEW_PINNED.load(Ordering::SeqCst),
            )
        {
            deliver(req.session, json!({"id":req.id,"data":null}));
            return;
        }
        req.preview_request = Some(preview::reserve(req.mode, &req.hash));
    } else if req.op == "open"
        && req.revalidate_preview
        && req.tab_id == "all"
        && req.label.is_empty()
        && crate::is_preview_window_visible(app.clone())
    {
        req.preview_to_revalidate = preview::current_record();
        if req.preview_to_revalidate.is_none() {
            let _ = crate::retain_preview_window(&app);
        }
    }
    if req.op == "history-resume" && LINK_PREVIEW_SESSION.load(Ordering::Acquire) == req.session {
        history::start_link_previews();
    }
    let open = if matches!(req.op.as_str(), "open" | "history-resume") {
        history_views::reserve_native_open()
    } else {
        0
    };
    let Some(app) = APP.get().cloned() else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let Ok(_permit) = WORK.acquire().await else {
            return;
        };
        if !current(req.session) {
            return;
        }
        let result = dispatch(&app, &req, open).await;
        if result.is_err() && req.preview_request.is_some_and(preview::current) {
            let _ = preview::close_owned(&app);
        }
        match result {
            Ok(data) => deliver(req.session, json!({"id":req.id,"op":req.op,"data":data})),
            Err(error) => deliver(req.session, json!({"id":req.id,"op":req.op,"error":error})),
        }
    });
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}
async fn begin_close(app: &AppHandle, session: u64) -> Result<(), String> {
    crate::auxiliary_windows::on_main_thread(app.clone(), move || {
        if !current(session) {
            return Err("Native panel session changed".into());
        }
        // SAFETY: dispatched to AppKit. Completion disposes the native query.
        unsafe { vpaste_native_panel_close(true) };
        Ok(())
    })
    .await
}

async fn close_for_action(app: &AppHandle, session: u64) -> Result<(), String> {
    // Register before scheduling the close; reduced motion can finish in that
    // same main-thread turn. Auxiliary windows open after the panel is gone.
    let closed = CLOSED.notified();
    tokio::pin!(closed);
    closed.as_mut().enable();
    begin_close(app, session).await?;
    if current(session) {
        tokio::time::timeout(std::time::Duration::from_secs(2), closed)
            .await
            .map_err(|_| "Native panel did not finish closing".to_string())?;
    }
    require_closed_session(session)
}

async fn dispatch(app: &AppHandle, r: &Request, open: u64) -> Result<Value, String> {
    let hash = r.hash.clone();
    match r.op.as_str() {
        "open" => {
            let query = HistoryQuery {
                keywords: r.keywords.clone(),
                label: r.label.clone(),
            };
            let tab = r.tab_id.clone();
            let preview = r.preview_to_revalidate.clone();
            let (page, close_preview) = blocking(move || {
                let page = history::open(&query, tab, open)?;
                let close_preview = preview.and_then(|(request, hash)| {
                    let keep = history::contains_preview(&query, &page, &hash, || {
                        preview::current(request)
                    });
                    (!keep.unwrap_or(false)).then_some(request)
                });
                Ok((page, close_preview))
            })
            .await?;
            if let Some(request) = close_preview {
                let app = app.clone();
                let session = r.session;
                let token = page.token.clone();
                let _ = crate::auxiliary_windows::on_main_thread(app.clone(), move || {
                    if current(session)
                        && preview::current(request)
                        && history_views::validate_native(&token.view_id, token.revision).is_ok()
                    {
                        crate::retain_preview_window(&app)?;
                    }
                    Ok(())
                })
                .await;
            }
            serde_json::to_value(page).map_err(|err| err.to_string())
        }
        "history-resume" => {
            let preserve = r.preserve_history;
            let hash = (!r.hash.is_empty()).then(|| r.hash.clone());
            blocking(move || {
                clipboard::macos::listen::poll_before_panel_resume()?;
                history::resume(panel_tabs()?, open, preserve, hash.as_deref())
            })
            .await
        }
        #[cfg(debug_assertions)]
        "developer" => {
            developer::open(app.clone(), r.session, &r.target, &r.language, &r.theme).await
        }
        "onboarding" => onboarding::handle(app.clone(), r).await,
        "history-sync" => {
            if r.hashes.len() > 216 {
                return Err("too many retained refs".into());
            }
            history::checkpoint(&r.view_id, r.checkpoint.clone());
            let (id, revision, known) = (r.view_id.clone(), r.revision, r.hashes.clone());
            let follow = r.hash.clone();
            blocking(move || history::synchronize_following(&id, revision, &known, &follow)).await
        }
        "page" => {
            let (id, revision, page) = (r.view_id.clone(), r.revision, r.page);
            let page = blocking(move || history_views::read_page(&id, revision, page)).await?;
            history::page_sent(&page);
            serde_json::to_value(page).map_err(|e| e.to_string())
        }
        "cards" => {
            history_views::validate_native(&r.view_id, r.revision)?;
            if r.hashes.len() > 24 {
                return Err("too many cards".into());
            }
            let mut cards = Vec::new();
            let mut links = Vec::new();
            for hash in &r.hashes {
                if !current(r.session) {
                    break;
                }
                history_views::validate_native(&r.view_id, r.revision)?;
                let hash = hash.clone();
                let width = r.width;
                if let Ok((card, link)) = blocking(move || display_card(&hash, width)).await {
                    cards.push(card);
                    links.extend(link);
                }
            }
            history::submit_link_cards(app.clone(), r.session, &r.view_id, r.revision, &links);
            Ok(json!({"cards":cards}))
        }
        "viewport" => {
            let (id, revision, start, end) = (r.view_id.clone(), r.revision, r.start, r.end);
            blocking(move || history_views::set_viewport(&id, revision, start, end)).await?;
            Ok(Value::Null)
        }
        "copy" | "paste" => {
            // A queue shortcut may beat its UI notification. Select before any
            // clipboard side effect; explicit plain-text menu paste is retained.
            if queue_selection::intercepts_paste(&r.op, r.plain, crate::paste_queue::is_active()) {
                let status =
                    queue_selection::toggle(&hash, crate::paste_queue::activation_epoch())?;
                let _ = app.emit("native-paste-queue-selection-changed", &status);
                return Ok(status);
            }
            if ACTION.swap(true, Ordering::AcqRel) {
                return Err("Another clipboard action is running".into());
            }
            struct Reset;
            impl Drop for Reset {
                fn drop(&mut self) {
                    ACTION.store(false, Ordering::Release);
                }
            }
            let _reset = Reset;
            let paste_target = if r.op == "paste" {
                crate::macos_recorded_paste_target()
            } else {
                None
            };
            let focus = paste_target.map(paste_focus).unwrap_or_default();
            let info = crate::history_item_action_info(hash.clone()).await?;
            if !info.missing_paths.is_empty() {
                return Err(format!("Source file missing: {}", info.missing_paths[0]));
            }
            let session = r.session;
            if !current(session) {
                return Err("Native panel session changed".into());
            }
            let allowed = r.op == "paste" && crate::check_paste_accessibility_permission().granted;
            let mut receipt =
                crate::copy_history_record(app.clone(), hash.clone(), r.plain, Some(allowed))
                    .await?;
            if r.op == "paste" {
                // Wait for the non-activating native panel to finish closing and
                // ordering out so WindowServer returns key-window focus to the
                // target app (e.g. sandboxed WeChat) before Cmd+V is posted.
                close_for_action(app, session).await?;
                let handle = app.clone();
                crate::auxiliary_windows::on_main_thread(handle.clone(), move || {
                    require_closed_session(session)?;
                    if let Some(window) = handle.get_webview_window("clipboard") {
                        crate::hide_clipboard_window(&window);
                    }
                    Ok(())
                })
                .await?;
                if allowed {
                    let result = blocking(move || {
                        receipt.target_pid = paste_target;
                        crate::paste_to_target(&hash, None, None, receipt, Some((session, focus)))
                    })
                    .await;
                    if result.is_err() {
                        let _ = crate::show_paste_fallback_notice(app.clone()).await;
                    }
                    result?;
                } else {
                    crate::restore_foreground_app();
                    let _ = crate::show_paste_fallback_notice(app.clone()).await;
                }
            }
            Ok(json!({"copied":true}))
        }
        "favorite" => {
            let favorite = r.favorite;
            blocking(move || crate::set_item_favorite(hash, favorite)).await?;
            app.emit("listen_new_clipboard", ())
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "pin" => {
            let pinned = r.pinned;
            let event_hash = hash.clone();
            let pinned_at = blocking(move || crate::clipboard::set_pin(&hash, pinned)).await?;
            history::invalidate_record_tags();
            let _ = app.emit(
                "clipboard-item-pinned",
                json!({
                    "hash": event_hash,
                    "pinned": pinned,
                    "pinnedAt": pinned_at,
                    "source": "native",
                }),
            );
            Ok(json!({ "pinned": pinned, "pinnedAt": pinned_at }))
        }
        "delete" => {
            let record_id = r.record_id.filter(|&id| id > 0);
            let removed_hash = hash.clone();
            let token = blocking(move || {
                history::mutate_removal(|| {
                    clipboard::native_removal::remove(&hash, record_id).map(|token| (token, true))
                })
            })
            .await?;
            crate::paste_queue::emit_state(app);
            let _ = app.emit("listen_new_clipboard", NATIVE_HISTORY_REMOVAL);
            Ok(json!({ "removalUndo": token, "removedHash": removed_hash }))
        }
        "undo-delete" => {
            let token = r.removal_undo;
            let (restored, pending) = blocking(move || {
                let restored = history::mutate_removal(|| {
                    clipboard::native_removal::restore(token).map(|restored| (restored, restored))
                })?;
                Ok((restored, clipboard::native_removal::pending()))
            })
            .await?;
            if restored {
                crate::paste_queue::emit_state(app);
                let _ = app.emit("listen_new_clipboard", NATIVE_HISTORY_REMOVAL);
            }
            Ok(json!({
                "restored": restored,
                "removalUndo": pending.as_ref().map(|entry| entry.0),
                "removedHash": pending.map(|entry| entry.1),
            }))
        }
        "tabs" => {
            let tabs = blocking(panel_tabs).await?;
            serde_json::to_value(tabs).map_err(|e| e.to_string())
        }
        "tags" => {
            let tags = blocking(clipboard::list_tags).await?;
            serde_json::to_value(tags).map_err(|e| e.to_string())
        }
        "color-options" => {
            let options = blocking(move || {
                let item = clipboard::history_action_item(&hash)?;
                Ok(clipboard::color::native_color_variants(&item.content))
            })
            .await?;
            serde_json::to_value(options).map_err(|e| e.to_string())
        }
        "tag-assign" => {
            let tag_id = r.tag_id;
            blocking(move || clipboard::assign_tag(&hash, tag_id)).await?;
            app.emit("listen_new_clipboard", ())
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "tag-remove" => {
            let tag_ids = r.tag_ids.clone();
            blocking(move || {
                tag_ids
                    .iter()
                    .try_for_each(|tag_id| clipboard::remove_tag(&hash, *tag_id))
            })
            .await?;
            app.emit("listen_new_clipboard", ())
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "tab-editor-data" => {
            let (kind, id) = (r.kind.clone(), r.tab_id.clone());
            blocking(move || tab_editor::load(&kind, &id)).await
        }
        "tab-editor-save" => {
            let (session, kind, id, draft) =
                (r.session, r.kind.clone(), r.tab_id.clone(), r.draft.clone());
            blocking(move || tab_editor::save(session, &kind, &id, draft)).await
        }
        "tab-editor" => {
            // The legacy card-menu create-and-assign flow still uses the WebView.
            let record = r.kind == "record";
            let tab_id = r.tab_id.clone();
            let payload = blocking(move || {
                let custom = crate::get_custom_tabs()?;
                let tags = clipboard::list_tags()?;
                tab_editor_payload(custom, &tags, &tab_id, record)
            })
            .await?;
            let record = payload["kind"] == "record";
            let anchor = r
                .point
                .filter(|point| point.iter().all(|value| value.is_finite()))
                .ok_or("Missing or invalid tab editor anchor")?;
            let source = match app.get_webview_window("clipboard") {
                Some(window) => window,
                // Native-only mode has no clipboard WebView. The shared editor
                // uses the published native surface for its screen bounds.
                None => {
                    crate::auxiliary_windows::ensure(
                        app,
                        crate::auxiliary_windows::WindowKind::TabEditor,
                    )
                    .await?
                }
            };
            let size = (286.0, if record { 178.0 } else { 398.0 });
            let bounds = crate::clipboard_screen_bounds(app, &source);
            let (x, y) = tab_editor_origin(
                anchor,
                size,
                (bounds.x, bounds.y, bounds.width, bounds.height),
            );
            if !current(r.session) {
                return Ok(Value::Null);
            }
            *TAG_EDITOR_TARGET
                .lock()
                .unwrap_or_else(|error| error.into_inner()) =
                (record && payload["mode"] == "add" && !hash.is_empty()).then(|| (r.session, hash));
            let result = crate::open_tab_editor_window(
                app.clone(),
                source,
                x,
                y,
                Some(size.0),
                Some(size.1),
                payload.to_string(),
                None,
                None,
            )
            .await;
            if result.is_err() {
                *TAG_EDITOR_TARGET
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = None;
            }
            result?;
            Ok(Value::Null)
        }
        "tab-reorder" => {
            let app = app.clone();
            let source = r.tab_id.clone();
            let target = r.target_id.clone();
            let before = r.before;
            blocking(move || crate::reorder_tab(app, source, target, before)).await?;
            Ok(Value::Null)
        }
        "tab-delete" => {
            let id = r.tab_id.clone();
            let result = blocking(move || delete_tab(&id)).await;
            // A storage error may follow a completed deletion; refresh either way.
            tabs_changed(&json!({}));
            let (custom, record) = result?;
            if record {
                app.emit("item-tags-changed", json!({}))
                    .map_err(|error| error.to_string())?;
                app.emit("listen_new_clipboard", ())
                    .map_err(|error| error.to_string())?;
            } else if let Some(window) = app.get_webview_window("clipboard") {
                window
                    .emit("custom-tabs-changed", json!({"tabs": custom}))
                    .map_err(|error| error.to_string())?;
            }
            Ok(Value::Null)
        }
        "export-image" => {
            let target = r.target.clone();
            if target.is_empty() {
                return Err("Export target is empty".into());
            }
            let source = blocking(move || {
                let item = clipboard::history_action_item(&hash)?;
                Ok(export_image_source(
                    &item.item_type,
                    &item.content,
                    &item.preview_content,
                ))
            })
            .await?;
            if source.is_empty() {
                return Err("Image cache is missing".into());
            }
            let revealed = target.clone();
            blocking(move || crate::export_image_item(source, target)).await?;
            crate::reveal_file_in_folder(revealed)?;
            begin_close(app, r.session).await?;
            Ok(Value::Null)
        }
        "open-folder" => {
            blocking(move || {
                let item = clipboard::history_action_item(&hash)?;
                crate::open_containing_folder(item.content)
            })
            .await?;
            Ok(Value::Null)
        }
        "copy-folder" => {
            let path = blocking(move || {
                let item = clipboard::history_action_item(&hash)?;
                crate::containing_folder_path(item.content)
            })
            .await?;
            let worker_app = app.clone();
            blocking(move || copy_generated_text(&worker_app, path)).await?;
            app.emit("listen_new_clipboard", ())
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "copy-text" => {
            if r.text.is_empty() {
                return Err("Nothing to copy".into());
            }
            let (worker_app, text) = (app.clone(), r.text.clone());
            blocking(move || copy_generated_text(&worker_app, text)).await?;
            app.emit("listen_new_clipboard", ())
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "paste-queue-status" => Ok(queue_selection::snapshot()),
        "paste-queue-add" => {
            let submission = queue_selection::begin(r.activation_epoch)?;
            let (hashes, epoch) = (submission.hashes.clone(), r.activation_epoch);
            let result = blocking(move || {
                crate::paste_queue::run_user_operation(|| {
                    if crate::paste_queue::activation_epoch() != epoch {
                        return Err("Paste queue selection expired".into());
                    }
                    crate::paste_queue::add_items(&hashes)
                })
            })
            .await;
            // Complete in Rust even when the submitting native controller closed.
            let mut status = queue_selection::complete(&submission, result.is_ok());
            match result {
                Ok(()) => crate::paste_queue::emit_state(app),
                Err(error) if status["activationEpoch"].as_u64() == Some(r.activation_epoch) => {
                    status["error"] = json!(error);
                }
                Err(_) => {}
            }
            // A newly opened controller must receive failure/finished state too.
            let _ = app.emit("native-paste-queue-selection-changed", &status);
            Ok(status)
        }
        "settings" => {
            let source = app.get_webview_window("clipboard");
            close_for_action(app, r.session).await?;
            crate::open_config_window_from_source(app.clone(), source, None).await?;
            Ok(Value::Null)
        }
        "preview" => {
            let request = r.preview_request.ok_or("Native preview request expired")?;
            if !preview::current(request) {
                return Ok(Value::Null);
            }
            if r.item_type == "Image" {
                let image_hash = hash.clone();
                let path = blocking(move || {
                    clipboard::history_action_item(&image_hash).map(|item| item.content)
                })
                .await?;
                if crate::history_image_metadata(path).await?.preview_limited {
                    return Err("This image exceeds the preview resource limit".into());
                }
                if !preview::current(request) {
                    return Ok(Value::Null);
                }
            }
            crate::prepare_preview_window(
                app.clone(),
                r.item_type.clone(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                Some(r.mode),
                r.hover_request,
                Some(r.navigation_direction),
                None,
                Some(hash),
                None,
                Some(request),
            )
            .await?;
            Ok(Value::Null)
        }
        "edit" => {
            let target = hash.clone();
            let document = blocking(move || clipboard::editor::load(&target)).await?;
            if !current(r.session) {
                return Ok(Value::Null);
            }
            close_for_action(app, r.session).await?;
            crate::show_text_editor_window(app.clone(), hash, Some(Ok(document))).await?;
            Ok(Value::Null)
        }
        "ocr" => {
            close_for_action(app, r.session).await?;
            crate::show_image_text_window(app.clone(), hash).await?;
            Ok(Value::Null)
        }
        "drag" => {
            let value = blocking(move || {
                let item = clipboard::history_action_item(&hash)?;
                let paths = if matches!(item.item_type, ItemType::File | ItemType::Image) {
                    crate::history_drag_paths(&hash)?
                } else {
                    Vec::new()
                };
                let text_file_content = if item.item_type == ItemType::TextFile {
                    clipboard::plain_text_content(&hash)?
                } else {
                    String::new()
                };
                let text = drag_plain_text(
                    &item.item_type,
                    &item.text_content,
                    &item.content,
                    &text_file_content,
                );
                let url = if item.item_type == ItemType::Link {
                    text.clone()
                } else {
                    String::new()
                };
                let mut html = clipboard::history_card_payload(&hash, true)?.item.rich_html;
                if item.item_type == ItemType::Link && !url.is_empty() {
                    let escaped = drag_link_html(&url);
                    html = format!("<a href=\"{escaped}\">{escaped}</a>");
                }
                Ok(json!({"paths":paths,"text":text,"html":html,"url":url}))
            })
            .await?;
            Ok(value)
        }
        _ => Err("Unknown native panel action".into()),
    }
}

// Match the WebView's itemPlainText: text_content is empty for plain Text and
// Link records, so fall back to the stored content.
fn drag_plain_text(
    item_type: &ItemType,
    text_content: &str,
    content: &str,
    text_file_content: &str,
) -> String {
    match item_type {
        ItemType::TextFile => text_file_content.to_string(),
        ItemType::Link => LinkContent::parse(content).url.trim().to_string(),
        ItemType::File | ItemType::Image => String::new(),
        _ => {
            if text_content.is_empty() {
                content.to_string()
            } else {
                text_content.to_string()
            }
        }
    }
}

fn drag_link_html(url: &str) -> String {
    url.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Card {
    hash: String,
    item_type: String,
    text: String,
    source: String,
    source_icon: String,
    remote: bool,
    time: u64,
    color: String,
    favorite: bool,
    pinned: bool,
    pinned_at: u64,
    tags: Vec<clipboard::item::ItemTag>,
    asset_path: String,
    animation_path: String,
    dimensions: String,
    media_width: u32,
    media_height: u32,
    display_title: String,
    display_subtitle: String,
    display_symbol: String,
    file_format: String,
    is_gif: bool,
    preview_tier: crate::image_preview::GifPreviewTier,
    degrade_reason: crate::image_preview::GifDegradeReason,
    frame_count: u32,
    preview_limited: bool,
    source_bytes: u64,
    rich: Vec<rich_text::Block>,
    export_image: bool,
}
fn bounded(s: &str) -> String {
    s.chars().take(16_384).collect()
}
fn file_card_path(raw: &str, single_file: bool) -> (std::path::PathBuf, bool) {
    let file_url = raw
        .get(..5)
        .filter(|scheme| scheme.eq_ignore_ascii_case("file:"))
        .and_then(|_| tauri::Url::parse(raw).ok());
    let (path, directory_hint) = file_url
        .and_then(|url| Some((url.to_file_path().ok()?, url.path().ends_with('/'))))
        .unwrap_or_else(|| (std::path::PathBuf::from(raw), raw.ends_with('/')));
    // Finder capture stores plain paths, so resolve unmarked folders on the card worker.
    let directory = single_file && (directory_hint || path.is_dir());
    (path, directory)
}

fn display_card(hash: &str, width: u32) -> Result<(Card, Option<clipboard::item::Item>), String> {
    let payload = clipboard::history_card_payload(hash, false)?;
    let item = payload.item;
    let link_auto_preview = crate::config::get().link_auto_preview;
    let link_item = (item.item_type == ItemType::Link && link_auto_preview).then(|| item.clone());
    let mut asset_path = String::new();
    let mut animation_path = String::new();
    let mut dimensions = String::new();
    let mut is_gif = false;
    let mut media_format = String::new();
    let mut preview_tier = crate::image_preview::GifPreviewTier::StaticImage;
    let mut degrade_reason = crate::image_preview::GifDegradeReason::None;
    let mut frame_count = 0_u32;
    let mut preview_limited = false;
    let mut source_bytes = 0;
    let mut media_width = 0;
    let mut media_height = 0;
    let file_paths = if item.item_type == ItemType::File {
        crate::parse_file_clipboard_content(&item.content).unwrap_or_default()
    } else {
        Vec::new()
    };
    let single_file = file_paths.len() == 1;
    let (file_path, directory) = file_paths
        .first()
        .map(|raw| file_card_path(raw, single_file))
        .unwrap_or_default();
    let file_format = if single_file && !directory {
        file_path
            .to_str()
            .map(crate::file_extension)
            .unwrap_or_default()
    } else {
        String::new()
    };
    let link = (item.item_type == ItemType::Link).then(|| LinkContent::parse(&item.content));
    let path = match item.item_type {
        ItemType::Image => Some(if item.preview_content.is_empty() {
            item.content.clone()
        } else {
            item.preview_content.clone()
        }),
        ItemType::File if crate::is_image_preview_extension(&file_format) => {
            file_path.to_str().map(str::to_owned)
        }
        ItemType::Link => link_auto_preview
            .then(|| {
                link.map(|link| link.image_path)
                    .filter(|path| std::path::Path::new(path).is_absolute())
                    .map(str::to_string)
            })
            .flatten(),
        _ => None,
    };
    if let Some(path) = path.filter(|s| !s.is_empty()) {
        // 统一通过受控媒体通道解析静态卡片缩略图；Image 历史项若 preview_content 失效或缺失则回退校验 item.content。
        let resolve_card = |target: String| {
            tauri::async_runtime::block_on(media_resources::resolve_for_card_width(
                target,
                MediaIntent::Card,
                false,
                width,
            ))
        };
        let (media, resolved_source) = match resolve_card(path.clone()) {
            result
                if item.item_type == ItemType::Image
                    && !item.content.is_empty()
                    && item.content != path
                    && matches!(
                        &result,
                        Err(_)
                            | Ok(media_resources::MediaResource {
                                metadata: crate::image_preview::HistoryImageMetadata {
                                    degrade_reason:
                                        crate::image_preview::GifDegradeReason::SourceMissing,
                                    ..
                                },
                                ..
                            })
                    ) =>
            {
                (resolve_card(item.content.clone()), item.content.clone())
            }
            result => (result, path),
        };
        let apply_metadata = |meta: &crate::image_preview::HistoryImageMetadata,
                              dimensions: &mut String,
                              media_width: &mut u32,
                              media_height: &mut u32,
                              preview_tier: &mut crate::image_preview::GifPreviewTier,
                              degrade_reason: &mut crate::image_preview::GifDegradeReason,
                              frame_count: &mut u32,
                              preview_limited: &mut bool,
                              source_bytes: &mut u64,
                              is_gif: &mut bool,
                              media_format: &mut String| {
            *dimensions = if meta.width > 0 && meta.height > 0 {
                format!("{} × {}", meta.width, meta.height)
            } else {
                String::new()
            };
            *media_width = meta.width;
            *media_height = meta.height;
            *preview_tier = meta.preview_tier;
            *degrade_reason = meta.degrade_reason;
            *frame_count = meta.frame_count;
            *preview_limited = meta.preview_limited;
            *source_bytes = meta.source_bytes;
            // 分离真动图角标状态（is_gif）与真实文件格式（media_format），确保历史超限 GIF 占位仍准确展示 GIF 格式。
            *is_gif = meta.has_gif_animation();
            *media_format = if meta.is_gif {
                "GIF".to_string()
            } else {
                String::new()
            };
        };
        if let Ok(media) = media {
            // 严格仅在 Level 0（AutoPlayOnFocus）执行单次不可变快照复核与海报一致性收敛：
            // 若源摘要变更或降级（如 L0 -> L1 / L2），自动失效旧 Card 缓存并基于同一快照重建新海报或降 L2 清空旧图。
            let (final_media, reconciled_animation) = if media.metadata.allows_gif_autoplay() {
                tauri::async_runtime::block_on(
                    media_resources::reconcile_display_card_with_animation(
                        resolved_source,
                        media,
                        width,
                    ),
                )
            } else {
                (media, String::new())
            };
            apply_metadata(
                &final_media.metadata,
                &mut dimensions,
                &mut media_width,
                &mut media_height,
                &mut preview_tier,
                &mut degrade_reason,
                &mut frame_count,
                &mut preview_limited,
                &mut source_bytes,
                &mut is_gif,
                &mut media_format,
            );
            if preview_tier == crate::image_preview::GifPreviewTier::MetadataPlaceholderOnly
                || preview_limited
            {
                asset_path.clear();
                animation_path.clear();
            } else {
                asset_path = final_media.asset_path;
                animation_path = if final_media.metadata.allows_gif_autoplay() {
                    reconciled_animation
                } else {
                    String::new()
                };
            }
        } else if !std::path::Path::new(&resolved_source).exists()
            && matches!(item.item_type, ItemType::Image | ItemType::File)
        {
            let missing =
                crate::image_preview::HistoryImageMetadata::source_missing(&resolved_source);
            apply_metadata(
                &missing,
                &mut dimensions,
                &mut media_width,
                &mut media_height,
                &mut preview_tier,
                &mut degrade_reason,
                &mut frame_count,
                &mut preview_limited,
                &mut source_bytes,
                &mut is_gif,
                &mut media_format,
            );
            asset_path.clear();
            animation_path.clear();
        }
    }
    let text = match item.item_type {
        ItemType::TextFile => clipboard::plain_text_preview(hash)
            .map(|p| p.text)
            .unwrap_or_default(),
        ItemType::File => file_paths.join("\n"),
        ItemType::Link => item.content.replace(LinkContent::SEPARATOR, "\n"),
        // 图片卡片绝不将内部磁盘缓存路径 item.content 写入正文 text，避免空图/受限占位泄漏内部路径。
        ItemType::Image => item.text_content.clone(),
        _ => {
            if item.text_content.is_empty() {
                item.content.clone()
            } else {
                item.text_content.clone()
            }
        }
    };
    let (display_title, display_subtitle, display_symbol, file_format) =
        if let Some(display_path) = file_paths.first() {
            let name = file_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(display_path);
            (
                name.to_string(),
                display_path.clone(),
                if file_paths.len() > 1 {
                    "doc.on.doc"
                } else if directory {
                    "folder.fill"
                } else {
                    "doc.fill"
                }
                .to_string(),
                file_format.chars().take(8).collect(),
            )
        } else if item.item_type == ItemType::Link {
            let link = link.unwrap_or_default();
            let url = link.url;
            let title = Some(link.title)
                .filter(|title| !title.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    tauri::Url::parse(url)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_string))
                        .unwrap_or_else(|| url.to_string())
                });
            (title, url.to_string(), "link".to_string(), String::new())
        } else if item.item_type == ItemType::Image {
            (String::new(), String::new(), String::new(), media_format)
        } else {
            (String::new(), String::new(), String::new(), String::new())
        };
    let rich = payload
        .rich_render
        .as_ref()
        .map(rich_text::convert)
        .unwrap_or_default();
    let card = Card {
        hash: item.hash,
        item_type: item.item_type.to_string(),
        text: bounded(&text),
        source: item.app_source,
        source_icon: item.app_icon_path,
        remote: item.source_metadata.is_remote,
        time: item.time,
        color: item.title_color,
        favorite: item.label & 1 != 0,
        pinned: item.pinned,
        pinned_at: item.pinned_at,
        tags: item.tags,
        asset_path,
        animation_path,
        dimensions,
        media_width,
        media_height,
        display_title: bounded(&display_title),
        display_subtitle: bounded(&display_subtitle),
        display_symbol,
        file_format,
        is_gif,
        preview_tier,
        degrade_reason,
        frame_count,
        preview_limited,
        source_bytes,
        rich,
        export_image: !export_image_source(&item.item_type, &item.content, &item.preview_content)
            .is_empty(),
    };
    Ok((card, link_item))
}

// One dynamic toolbar tab after the fixed All and Favorites tabs: a filter tab
// (custom tabs file) or a record tag, with the history query label it selects.
#[derive(Clone, Serialize, Debug, PartialEq)]
struct PanelTab {
    id: String,
    name: String,
    label: String,
    record: bool,
}

enum TabTarget<'a> {
    Filter(&'a Value),
    Record(&'a clipboard::item::ItemTag),
}

fn tab_target<'a>(
    id: &str,
    custom: &'a Value,
    tags: &'a [clipboard::item::ItemTag],
) -> Result<TabTarget<'a>, String> {
    if id.is_empty() || matches!(id, "all" | "favorite") {
        return Err("Only dynamic tabs can be edited or deleted".into());
    }
    if id.starts_with("record:") {
        tags.iter()
            .find(|tag| format!("record:{}", tag.id) == id)
            .map(TabTarget::Record)
    } else {
        custom.as_array().and_then(|tabs| {
            tabs.iter()
                .find(|tab| tab["id"].as_str() == Some(id))
                .map(TabTarget::Filter)
        })
    }
    .ok_or_else(|| "Tab no longer exists".into())
}

fn tab_editor_payload(
    custom: Value,
    tags: &[clipboard::item::ItemTag],
    id: &str,
    record: bool,
) -> Result<Value, String> {
    let mut payload = if id.is_empty() {
        json!({"mode": "add", "kind": if record { "record" } else { "filter" }})
    } else {
        match tab_target(id, &custom, tags)? {
            TabTarget::Filter(tab) => json!({"mode": "edit", "kind": "filter", "tab": tab}),
            TabTarget::Record(tag) => json!({"mode": "edit", "kind": "record", "recordTag": tag}),
        }
    };
    payload["tabs"] = custom;
    Ok(payload)
}

fn delete_tab(id: &str) -> Result<(Value, bool), String> {
    let mut custom = crate::get_custom_tabs()?;
    let tags = clipboard::list_tags()?;
    let mut order =
        clipboard::db::read_tab_order(&clipboard::db::db()).map_err(|error| error.to_string())?;
    let record = match tab_target(id, &custom, &tags)? {
        TabTarget::Record(tag) => {
            crate::delete_item_tag(tag.id)?;
            true
        }
        TabTarget::Filter(_) => {
            custom
                .as_array_mut()
                .unwrap()
                .retain(|tab| tab["id"].as_str() != Some(id));
            crate::save_custom_tabs(custom.clone())?;
            false
        }
    };
    order.retain(|tab| tab != id);
    clipboard::db::write_tab_order(&clipboard::db::db(), &order)
        .map_err(|error| error.to_string())?;
    Ok((custom, record))
}

fn panel_tabs() -> Result<Vec<PanelTab>, String> {
    let custom = crate::get_custom_tabs()?;
    let tags = clipboard::list_tags()?;
    let order =
        clipboard::db::read_tab_order(&clipboard::db::db()).map_err(|err| err.to_string())?;
    Ok(dynamic_tabs(&custom, &tags, &order))
}

// Mirrors the WebView orderedDynamicTabs: ids in the stored order first, then
// the remaining filter tabs, then the remaining record tags.
fn dynamic_tabs(
    custom: &Value,
    tags: &[clipboard::item::ItemTag],
    order: &[String],
) -> Vec<PanelTab> {
    let mut tabs: Vec<Option<PanelTab>> = custom
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tab| {
            Some(PanelTab {
                id: tab.get("id")?.as_str()?.to_string(),
                name: tab.get("name")?.as_str()?.to_string(),
                label: custom_tab_label(tab.get("filter").unwrap_or(&Value::Null)),
                record: false,
            })
        })
        .chain(tags.iter().map(|tag| PanelTab {
            id: format!("record:{}", tag.id),
            name: tag.name.clone(),
            label: format!(
                "__filter:{}",
                json!({"mode": "record-tag", "record_tag_ids": [tag.id]})
            ),
            record: true,
        }))
        .map(Some)
        .collect();
    let mut ordered = Vec::with_capacity(tabs.len());
    for id in order {
        let found = tabs
            .iter_mut()
            .find(|tab| tab.as_ref().is_some_and(|tab| &tab.id == id));
        if let Some(tab) = found.and_then(Option::take) {
            ordered.push(tab);
        }
    }
    ordered.extend(tabs.into_iter().flatten());
    ordered
}

// Mirrors the WebView customTabFilterPayload, including its filter defaults.
fn custom_tab_label(filter: &Value) -> String {
    let text = |key: &str| {
        filter
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let mut payload = serde_json::Map::new();
    payload.insert("mode".into(), json!("custom"));
    if let Some(item_type) = text("itemType") {
        payload.insert("item_type".into(), json!(item_type));
    }
    let sources: Vec<&str> = match filter.get("appSources").and_then(Value::as_array) {
        Some(sources) => sources
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|source| !source.is_empty())
            .collect(),
        None => text("appSource").into_iter().collect(),
    };
    if !sources.is_empty() {
        payload.insert("app_sources".into(), json!(sources));
    }
    match text("favorite") {
        Some("yes") => payload.insert("favorite".into(), json!(true)),
        Some("no") => payload.insert("favorite".into(), json!(false)),
        _ => None,
    };
    let amount = match filter.get("relativeAmount") {
        Some(Value::String(amount)) => amount.trim().parse::<f64>().ok(),
        Some(amount) => amount.as_f64(),
        None => None,
    };
    if let Some(amount) = amount.filter(|amount| amount.is_finite() && *amount > 0.0) {
        // The backend reads an integer; keep whole numbers integral as JS does.
        let value = if amount.fract() == 0.0 {
            json!(amount as u64)
        } else {
            json!(amount)
        };
        payload.insert("relative_amount".into(), value);
        payload.insert(
            "relative_unit".into(),
            json!(text("relativeUnit").unwrap_or("day")),
        );
    }
    format!("__filter:{}", Value::Object(payload))
}

// Mirrors the WebView imageExportSourcePath: an Image exports its cached
// preview; a File exports only when it holds exactly one image path.
fn export_image_source(item_type: &ItemType, content: &str, preview_content: &str) -> String {
    match item_type {
        ItemType::Image => preview_content.to_string(),
        ItemType::File => match crate::parse_file_clipboard_content(content) {
            Ok(paths) if paths.len() == 1 && is_image_path(&paths[0]) => paths[0].clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

// Same extensions as the WebView isImagePath.
fn is_image_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" | "svg"
            )
        })
}

// Copy text produced by a menu action and record it as vPaste history, as the
// WebView does for converted colors and containing-folder paths.
fn copy_generated_text(app: &AppHandle, text: String) -> Result<(), String> {
    crate::copy(app.clone(), text.clone(), "Text".into(), None, None)?;
    crate::record_text_history(text);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_file_card_preserves_directory_hints_and_moved_paths() {
        let (folder, directory) = file_card_path("file:///missing/Archive%20Copy.pdf/", true);
        assert_eq!(folder.file_name().unwrap(), "Archive Copy.pdf");
        assert!(directory);
        assert!(file_card_path("/missing/project/", true).1);
        let (moved, directory) = file_card_path("/missing/moved.PDF", true);
        assert_eq!(moved.extension().unwrap(), "PDF");
        assert!(!directory);
        assert!(!file_card_path("/missing/extensionless", true).1);
    }

    #[test]
    fn native_file_card_recognizes_legacy_directory_without_trailing_slash() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("screenshots.png");
        std::fs::create_dir(&directory).unwrap();
        assert!(file_card_path(directory.to_str().unwrap(), true).1);
        assert!(!file_card_path(directory.to_str().unwrap(), false).1);
        let regular_file = root.path().join("screenshot.png");
        std::fs::write(&regular_file, []).unwrap();
        assert!(!file_card_path(regular_file.to_str().unwrap(), true).1);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn native_file_card_falls_back_after_preview_source_moves() {
        use crate::config::{self, Config};

        struct Restore(Option<String>, Option<Config>);
        impl Drop for Restore {
            fn drop(&mut self) {
                *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() = self.0.take();
                config::replace_test_cache(self.1.take());
            }
        }

        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        let storage_dir = root.path().to_string_lossy().into_owned();
        let previous_dir = crate::GLOBAL_APP_DATA_DIR
            .lock()
            .unwrap()
            .replace(storage_dir.clone());
        let previous_config = config::replace_test_cache(Some(Config {
            storage_dir,
            ..Default::default()
        }));
        let _restore = Restore(previous_dir, previous_config);
        clipboard::db::init();
        let source = root.path().join("screenshot.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 40, 80, 255]))
            .save(&source)
            .unwrap();
        clipboard::db::db()
            .execute(
                "insert into clipboard(hash,time,content,preview_content,item_type,search_index,source,app_source,app_icon_path,title_color,icon,label) values('file',1000,?1,'','File',1,'','','','','',0)",
                [json!([source]).to_string()],
            )
            .unwrap();

        let (before, _) = display_card("file", 480).unwrap();
        assert!(!before.asset_path.is_empty());
        assert_eq!(before.file_format, "PNG");
        std::fs::rename(&source, root.path().join("moved.png")).unwrap();
        let (after, _) = display_card("file", 480).unwrap();
        assert!(after.asset_path.is_empty());
        assert_eq!(after.display_title, "screenshot.png");
        assert_eq!(after.display_symbol, "doc.fill");
        assert_eq!(after.file_format, "PNG");
    }

    #[cfg(debug_assertions)]
    #[test]
    fn native_card_renders_vpaste_source_icon_and_dominant_color() {
        use crate::clipboard::source_metadata::SourceMetadata;
        use crate::config::{self, Config};

        struct Restore(Option<String>, Option<Config>);
        impl Drop for Restore {
            fn drop(&mut self) {
                *crate::GLOBAL_APP_DATA_DIR
                    .lock()
                    .unwrap_or_else(|err| err.into_inner()) = self.0.take();
                config::replace_test_cache(self.1.take());
            }
        }

        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let root = tempfile::tempdir().unwrap();
        let storage_dir = root.path().to_string_lossy().into_owned();
        let previous_dir = crate::GLOBAL_APP_DATA_DIR
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .replace(storage_dir.clone());
        let previous_config = config::replace_test_cache(Some(Config {
            storage_dir,
            ..Default::default()
        }));
        let _restore = Restore(previous_dir, previous_config);
        clipboard::db::init();

        let expected_icon = clipboard::vpaste_source_icon_path().unwrap();
        let hash = clipboard::capture_text_from_app(
            "Screenshot or text captured while vPaste is frontmost".to_string(),
            "vPaste",
            &expected_icon,
            clipboard::CaptureContext::from(false).with_source(SourceMetadata {
                is_remote: false,
                bundle_id: "com.loxonl.vpaste".to_string(),
            }),
        )
        .expect("capture should persist item");

        let (card, _) = display_card(&hash, 480).unwrap();
        assert_eq!(card.source, "vPaste");
        assert_eq!(card.source_icon, expected_icon);
        assert!(std::path::Path::new(&card.source_icon).is_file());
        assert!(card
            .source_icon
            .ends_with("bundled-vpaste-source-icon-v5.png"));
        assert!(!card.remote);
        assert!(
            card.color.starts_with("rgb("),
            "expected dominant rgb title_color for vPaste icon, got {:?}",
            card.color
        );
    }

    #[test]
    fn plain_text_menu_shortcut_uses_valid_config_and_skips_global_conflicts() {
        let mut keys = crate::config::Shortcutkey::default();
        assert_eq!(
            plain_text_menu_shortcut(&keys),
            Some(
                json!({"key": "\r", "command": false, "control": false, "option": false, "shift": true})
            )
        );

        keys.paste_into_plain_text = Some("Command+Shift+J".into());
        assert_eq!(
            plain_text_menu_shortcut(&keys),
            Some(
                json!({"key": "j", "command": true, "control": false, "option": false, "shift": true})
            )
        );
        keys.main_window = Some("Cmd+Shift+KeyJ".into());
        assert!(plain_text_menu_shortcut(&keys).is_none());
        for shortcut in ["", "Space", "Shift+Unidentified", "Alt+Shift+V"] {
            keys.paste_into_plain_text = Some(shortcut.into());
            assert!(plain_text_menu_shortcut(&keys).is_none(), "{shortcut}");
        }
    }

    #[test]
    fn queue_toolbar_event_forwards_only_live_metadata_not_queue_content() {
        let event = paste_queue_toolbar_event();
        assert_eq!(event["event"], "paste-queue-state");
        assert!(event["active"].is_boolean());
        assert!(event["activationEpoch"].is_u64());
        assert!(event["selectedHashes"].is_array());
        assert_eq!(event.as_object().unwrap().len(), 7);
        assert!(event.get("items").is_none());
        assert!(event.get("cards").is_none());
    }

    #[test]
    fn drag_text_falls_back_to_content() {
        assert_eq!(drag_plain_text(&ItemType::Text, "", "hello", ""), "hello");
        assert_eq!(
            drag_plain_text(&ItemType::Text, "rich text", "content", ""),
            "rich text"
        );
        assert_eq!(
            drag_plain_text(&ItemType::Color, "", "#ff0000", ""),
            "#ff0000"
        );
    }

    #[test]
    fn drag_text_matches_the_item_type() {
        assert_eq!(
            drag_plain_text(&ItemType::Link, "", "https://example.com|||Title", ""),
            "https://example.com"
        );
        assert_eq!(
            drag_plain_text(&ItemType::TextFile, "", "/tmp/a.txt", "body"),
            "body"
        );
        assert_eq!(drag_plain_text(&ItemType::File, "", "[]", ""), "");
        assert_eq!(drag_plain_text(&ItemType::Image, "", "/tmp/a.png", ""), "");
    }

    #[test]
    fn export_image_source_matches_the_webview() {
        assert_eq!(
            export_image_source(&ItemType::Image, "ignored", "/cache/a.png"),
            "/cache/a.png"
        );
        assert_eq!(
            export_image_source(&ItemType::File, r#"["/tmp/a.JPEG"]"#, ""),
            "/tmp/a.JPEG"
        );
        assert_eq!(
            export_image_source(&ItemType::File, r#"["/tmp/a.svg"]"#, ""),
            "/tmp/a.svg"
        );
        assert_eq!(
            export_image_source(&ItemType::File, r#"["/tmp/a.png","/tmp/b.png"]"#, ""),
            ""
        );
        assert_eq!(
            export_image_source(&ItemType::File, r#"["/tmp/a.txt"]"#, ""),
            ""
        );
        assert_eq!(export_image_source(&ItemType::File, "not json", ""), "");
        assert_eq!(export_image_source(&ItemType::Text, "/tmp/a.png", ""), "");
    }

    fn tag(id: i64, name: &str) -> clipboard::item::ItemTag {
        clipboard::item::ItemTag {
            id,
            name: name.to_string(),
        }
    }

    #[test]
    fn dynamic_tabs_follow_the_stored_order_then_filter_tabs_then_record_tags() {
        let custom = json!([
            {"id": "tab-1", "name": "📝 Text", "filter": {"itemType": "Text"}},
            {"id": "tab-2", "name": "Recent", "filter": {}},
            {"id": 7, "name": "invalid id"},
            {"id": "tab-3"}
        ]);
        let tags = [tag(5, "Work"), tag(9, "Home")];
        let order = ["record:9", "missing", "tab-2", "record:9"].map(String::from);
        let tabs = dynamic_tabs(&custom, &tags, &order);
        assert_eq!(
            tabs.iter().map(|tab| tab.id.as_str()).collect::<Vec<_>>(),
            ["record:9", "tab-2", "tab-1", "record:5"]
        );
        assert_eq!(
            tabs.iter().map(|tab| tab.name.as_str()).collect::<Vec<_>>(),
            ["Home", "Recent", "📝 Text", "Work"]
        );
        assert_eq!(
            tabs.iter().map(|tab| tab.record).collect::<Vec<_>>(),
            [true, false, false, true]
        );
        let record: Value =
            serde_json::from_str(tabs[0].label.strip_prefix("__filter:").unwrap()).unwrap();
        assert_eq!(record, json!({"mode": "record-tag", "record_tag_ids": [9]}));
    }

    #[test]
    fn custom_tab_label_matches_the_webview_filter_payload() {
        let label = |filter: Value| -> Value {
            serde_json::from_str(custom_tab_label(&filter).strip_prefix("__filter:").unwrap())
                .unwrap()
        };
        assert_eq!(label(json!({})), json!({"mode": "custom"}));
        assert_eq!(
            label(json!({
                "itemType": "Image",
                "appSource": "ignored",
                "appSources": [" Safari ", "", 3, "Notes"],
                "favorite": "yes",
                "relativeAmount": "3",
                "relativeUnit": "week"
            })),
            json!({
                "mode": "custom",
                "item_type": "Image",
                "app_sources": ["Safari", "Notes"],
                "favorite": true,
                "relative_amount": 3,
                "relative_unit": "week"
            })
        );
        // Legacy single source, "no" favorite, numeric amount, default unit.
        assert_eq!(
            label(json!({"appSource": " Xcode ", "favorite": "no", "relativeAmount": 2})),
            json!({
                "mode": "custom",
                "app_sources": ["Xcode"],
                "favorite": false,
                "relative_amount": 2,
                "relative_unit": "day"
            })
        );
        // "any" favorite and an empty or non-positive amount add nothing.
        assert_eq!(
            label(json!({"favorite": "any", "relativeAmount": "", "itemType": ""})),
            json!({"mode": "custom"})
        );
        assert_eq!(
            label(json!({"relativeAmount": "0"})),
            json!({"mode": "custom"})
        );
        // The backend reads relative_amount as an integer.
        assert!(
            custom_tab_label(&json!({"relativeAmount": "3"})).contains("\"relative_amount\":3,")
        );
    }

    #[test]
    fn tab_editor_edit_payload_keeps_identity_filters_and_record_tag_data() {
        let custom = json!([
            {"id":"tab-1","name":"Recent", "filter":{"itemType":"Image","appSources":["Safari"],"relativeAmount":"2","relativeUnit":"day"}},
            {"id":"tab-2","name":"Other","filter":{}}
        ]);
        let tags = [clipboard::item::ItemTag {
            id: 9,
            name: "Home".into(),
        }];
        let filter = tab_editor_payload(custom.clone(), &tags, "tab-1", true).unwrap();
        assert_eq!(filter["mode"], "edit");
        assert_eq!(filter["kind"], "filter");
        assert_eq!(filter["tab"], custom[0]);
        assert_eq!(filter["tabs"], custom);
        let record = tab_editor_payload(custom.clone(), &tags, "record:9", false).unwrap();
        assert_eq!(record["kind"], "record");
        assert_eq!(record["mode"], "edit");
        assert_eq!(record["recordTag"], json!({"id":9,"name":"Home"}));
        assert_eq!(record["tabs"], custom);
        for (kind, name) in [(false, "filter"), (true, "record")] {
            let added = tab_editor_payload(custom.clone(), &tags, "", kind).unwrap();
            assert_eq!(added["mode"], "add");
            assert_eq!(added["kind"], name);
            assert!(added.get("tab").is_none());
            assert!(added.get("recordTag").is_none());
        }
    }

    #[test]
    fn tab_target_protects_fixed_tabs_and_rejects_missing_ids_for_edit_and_delete() {
        let custom = json!([
            {"id":"all","name":"Invalid fixed tab"},
            {"id":"tab-2","name":"Other"}
        ]);
        let tags = [clipboard::item::ItemTag {
            id: 9,
            name: "Home".into(),
        }];
        for id in [
            "",
            "all",
            "favorite",
            "tab-removed",
            "record:0",
            "record:8",
            "record:no",
        ] {
            assert!(tab_target(id, &custom, &tags).is_err(), "{id}");
        }
        assert!(matches!(
            tab_target("tab-2", &custom, &tags),
            Ok(TabTarget::Filter(_))
        ));
        assert!(
            matches!(tab_target("record:9", &custom, &tags), Ok(TabTarget::Record(tag)) if tag.id == 9)
        );
    }

    #[test]
    fn tab_editor_opens_beside_the_anchor_and_stays_on_screen() {
        let screen = (0.0, 0.0, 1440.0, 900.0);
        // Right of the anchor by the 6px gap, bottom-aligned with it.
        assert_eq!(
            tab_editor_origin([400.0, 700.0], (286.0, 398.0), screen),
            (406.0, 302.0)
        );
        // Clamped at the right and top edges, and on a secondary screen.
        assert_eq!(
            tab_editor_origin([1400.0, 100.0], (286.0, 398.0), screen),
            (1154.0, 0.0)
        );
        assert_eq!(
            tab_editor_origin(
                [-1000.0, 500.0],
                (286.0, 178.0),
                (-1920.0, 0.0, 1920.0, 1080.0)
            ),
            (-994.0, 322.0)
        );
    }

    #[test]
    fn shared_record_editor_assigns_only_the_created_tag_to_its_original_item_once() {
        let created = json!({"activeId":"record:7", "tag":{"id":7,"name":"Work"}});
        let mut target = Some((4, "original-item".to_string()));
        assert_eq!(take_created_tag_assignment(&mut target, 3, &created), None);
        assert!(
            target.is_some(),
            "A stale panel event must not consume the current target"
        );
        assert_eq!(
            take_created_tag_assignment(&mut target, 4, &json!({"tag":{"id":7,"name":"Renamed"}})),
            None
        );
        assert!(
            target.is_some(),
            "Renaming a tag must not assign it to the item"
        );
        assert_eq!(
            take_created_tag_assignment(&mut target, 4, &created),
            Some(("original-item".to_string(), 7))
        );
        assert_eq!(take_created_tag_assignment(&mut target, 4, &created), None);
        // Toolbar creation and a cancelled editor have no item target.
        assert_eq!(take_created_tag_assignment(&mut None, 4, &created), None);
    }

    #[test]
    fn edited_filter_notification_retains_the_mode_and_selection_without_becoming_a_new_tab() {
        let payload = json!({"mode":"edit", "activeId":"tab-1", "tabs":[]});
        let event = tab_change_event(&payload.to_string());
        assert_eq!(event["mode"], "edit");
        assert_eq!(event["activeId"], "tab-1");
        let wrapped = Value::String(payload.to_string());
        assert_eq!(tab_change_event(&wrapped.to_string()), event);
    }

    #[test]
    fn tab_change_event_carries_the_new_tab_and_unwraps_string_payloads() {
        let direct = json!({"activeId": "record:7", "tag": {"id": 7, "name": "Work"}});
        assert_eq!(
            tab_change_event(&direct.to_string()),
            json!({"event": "tabs-changed", "activeId": "record:7", "tag": {"id": 7, "name": "Work"}})
        );
        // Tauri can deliver the payload as a JSON string containing JSON.
        let wrapped = Value::String(json!({"activeId": "tab-9", "tabs": []}).to_string());
        assert_eq!(
            tab_change_event(&wrapped.to_string()),
            json!({"event": "tabs-changed", "activeId": "tab-9", "tag": null})
        );
        assert_eq!(
            tab_change_event("not json"),
            json!({"event": "tabs-changed", "activeId": null, "tag": null})
        );
    }

    #[test]
    fn drag_link_html_escapes_attribute_characters() {
        assert_eq!(
            drag_link_html("https://example.com/?a=1&b=\"2\"<"),
            "https://example.com/?a=1&amp;b=&quot;2&quot;&lt;"
        );
    }

    #[test]
    fn display_card_enforces_preview_tier_and_controlled_animation_copy_only() {
        use crate::image_preview::{GifDegradeReason, GifPreviewTier};

        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _cleanup = crate::auto_cleanup::pause();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        let make_gif = |width: u16, height: u16, frames: usize| {
            let mut gif = b"GIF89a".to_vec();
            gif.extend(width.to_le_bytes());
            gif.extend(height.to_le_bytes());
            gif.extend([0x80, 0, 0, 0, 0, 0, 255, 0, 0]);
            for _ in 0..frames {
                gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
            }
            gif.push(0x3b);
            gif
        };

        // Level 0：合法真多帧动图 -> animation_path 非空且必为受控副本（不等于原盘文件）。
        let level0_file = root.path().join("level0.gif");
        std::fs::write(&level0_file, make_gif(4, 4, 2)).unwrap();
        let level0_str = level0_file.to_string_lossy().into_owned();
        let level0_hash =
            clipboard::capture_file_from_app(&vec![level0_str.clone()], "Finder", "", false)
                .unwrap();
        let (level0_card, _) = display_card(&level0_hash, 240).unwrap();
        assert_eq!(level0_card.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!(level0_card.degrade_reason, GifDegradeReason::None);
        assert_eq!(level0_card.frame_count, 2);
        assert!(level0_card.is_gif);
        assert!(!level0_card.asset_path.is_empty());
        assert!(!level0_card.animation_path.is_empty());
        assert_ne!(
            level0_card.animation_path, level0_str,
            "Level 0 动图必须交付受控预览副本，严禁直交原盘路径"
        );
        assert!(std::path::Path::new(&level0_card.animation_path).is_file());

        // Level 1（201 帧）：animation_path 强制为空，仅下发静态首帧 asset_path。
        let level1_file = root.path().join("level1-201.gif");
        std::fs::write(&level1_file, make_gif(4, 4, 201)).unwrap();
        let level1_hash = clipboard::capture_file_from_app(
            &vec![level1_file.to_string_lossy().into_owned()],
            "Finder",
            "",
            false,
        )
        .unwrap();
        let (level1_card, _) = display_card(&level1_hash, 240).unwrap();
        assert_eq!(level1_card.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(level1_card.degrade_reason, GifDegradeReason::TooManyFrames);
        assert_eq!(level1_card.frame_count, 201);
        assert!(level1_card.is_gif);
        assert!(!level1_card.asset_path.is_empty());
        assert!(
            level1_card.animation_path.is_empty(),
            "Level 1 静态海报严禁下发 animationPath"
        );

        // Level 2（> 32 MiB 本地 .gif）：13 字节头读出宽高，asset_path 与 animation_path 均为空。
        let level2_file = root.path().join("level2-huge.gif");
        {
            let mut file = std::fs::File::create(&level2_file).unwrap();
            let mut header = b"GIF89a".to_vec();
            header.extend(1920u16.to_le_bytes());
            header.extend(1080u16.to_le_bytes());
            header.extend([0x80, 0, 0]);
            std::io::Write::write_all(&mut file, &header).unwrap();
            file.set_len(crate::image_preview::CARD_PREVIEW_MAX_SOURCE_BYTES + 1)
                .unwrap();
        }
        let level2_hash = clipboard::capture_file_from_app(
            &vec![level2_file.to_string_lossy().into_owned()],
            "Finder",
            "",
            false,
        )
        .unwrap();
        let (level2_card, _) = display_card(&level2_hash, 240).unwrap();
        assert_eq!(
            level2_card.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(level2_card.degrade_reason, GifDegradeReason::FileTooLarge);
        assert!(level2_card.preview_limited);
        assert_eq!(level2_card.dimensions, "1920 × 1080");
        assert!(level2_card.asset_path.is_empty());
        assert!(
            level2_card.animation_path.is_empty(),
            "Level 2 占位严禁下发 animationPath"
        );

        // 4. 先缓存双帧 GIF -> 同长同 mtime 改头为 4096x4096（超限 L2）：
        //    display_card 经 Animated 二次复核降级后必须整份替换元数据并强制清空旧 assetPath 与 animationPath！
        let mut live_gif = make_gif(4, 4, 2);
        let mut oversized_header_gif = make_gif(4096, 4096, 2);
        let same_len = live_gif.len().max(oversized_header_gif.len());
        live_gif.resize(same_len, 0);
        oversized_header_gif.resize(same_len, 0);

        let mutable_file = root.path().join("mutable-to-l2.gif");
        std::fs::write(&mutable_file, &live_gif).unwrap();
        let stamp = std::fs::metadata(&mutable_file)
            .unwrap()
            .modified()
            .unwrap();
        let mutable_hash = clipboard::capture_file_from_app(
            &vec![mutable_file.to_string_lossy().into_owned()],
            "Finder",
            "",
            false,
        )
        .unwrap();
        let (before_swap, _) = display_card(&mutable_hash, 240).unwrap();
        assert_eq!(before_swap.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert!(!before_swap.asset_path.is_empty());
        assert!(!before_swap.animation_path.is_empty());

        std::fs::write(&mutable_file, &oversized_header_gif).unwrap();
        assert_eq!(
            std::fs::metadata(&mutable_file).unwrap().len(),
            same_len as u64
        );
        std::fs::File::options()
            .write(true)
            .open(&mutable_file)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        let (after_swap, _) = display_card(&mutable_hash, 240).unwrap();
        assert_eq!(
            after_swap.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            after_swap.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
        assert!(after_swap.preview_limited);
        assert_eq!(after_swap.dimensions, "4096 × 4096");
        assert!(
            after_swap.asset_path.is_empty(),
            "Animated 二次复核降为 L2 时必须同步清空旧 Card 热命中的 asset_path"
        );
        assert!(after_swap.animation_path.is_empty());

        // 5. 历史 Image（无后缀缓存文件）为 4096x4096 超限 GIF：不亮动图角标但 file_format 仍保留 "GIF"。
        let image_l2_hash = clipboard::capture_image_with_text_and_app(
            &oversized_header_gif,
            "",
            "Safari",
            "",
            false,
        )
        .unwrap();
        let (image_l2_card, _) = display_card(&image_l2_hash, 240).unwrap();
        assert_eq!(
            image_l2_card.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert!(!image_l2_card.is_gif);
        assert_eq!(image_l2_card.file_format, "GIF");
        assert_eq!(image_l2_card.dimensions, "4096 × 4096");
        assert!(image_l2_card.asset_path.is_empty());
        assert!(image_l2_card.animation_path.is_empty());
    }

    #[test]
    fn display_card_rebuilds_green_poster_on_l0_to_l1_and_clears_stale_asset_on_corrupt_swap() {
        use crate::image_preview::{GifDegradeReason, GifPreviewTier};

        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _cleanup = crate::auto_cleanup::pause();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        let encode_solid_gif = |width: u32, height: u32, rgba0: [u8; 4], rgba1: [u8; 4]| {
            let mut out = Vec::new();
            {
                let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
                for rgba in [rgba0, rgba1] {
                    encoder
                        .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                            width,
                            height,
                            image::Rgba(rgba),
                        )))
                        .unwrap();
                }
            }
            out
        };

        let mut red_a = encode_solid_gif(4, 4, [255, 0, 0, 255], [0, 0, 255, 255]);
        let mut green_b_4097 = encode_solid_gif(4097, 2, [0, 255, 0, 255], [0, 220, 40, 255]);
        let mut corrupt_c = b"GIF89a\x04\x00\x04\x00\x80\x00\x00\x00\x00\x00\xff\x00\x00\x2c\x00\x00\x00\x00\x04\x00\x04\x00\x00\x02\x02\xff\xff".to_vec();

        let same_len = red_a.len().max(green_b_4097.len()).max(corrupt_c.len());
        red_a.resize(same_len, 0);
        green_b_4097.resize(same_len, 0);
        corrupt_c.resize(same_len, 0);

        // 1. 4x4 红双帧 A 经 display_card 缓存热 Card A -> 同长同 mtime 换 4097x2 绿双帧 B：
        //    必须同步重建 B 的绿色静态海报 PNG 并清空 animation_path，绝不沿用旧红图。
        let l1_file = root.path().join("appkit-l0-to-l1.gif");
        std::fs::write(&l1_file, &red_a).unwrap();
        let l1_stamp = std::fs::metadata(&l1_file).unwrap().modified().unwrap();
        let l1_hash = clipboard::capture_file_from_app(
            &vec![l1_file.to_string_lossy().into_owned()],
            "Finder",
            "",
            false,
        )
        .unwrap();

        let (before_l1, _) = display_card(&l1_hash, 240).unwrap();
        assert_eq!(before_l1.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert!(!before_l1.asset_path.is_empty());
        assert!(!before_l1.animation_path.is_empty());
        let before_px = image::open(&before_l1.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(before_px[0] >= 240 && before_px[1] <= 15);

        std::fs::write(&l1_file, &green_b_4097).unwrap();
        assert_eq!(std::fs::metadata(&l1_file).unwrap().len(), same_len as u64);
        std::fs::File::options()
            .write(true)
            .open(&l1_file)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(l1_stamp))
            .unwrap();

        let (after_l1, _) = display_card(&l1_hash, 240).unwrap();
        assert_eq!(after_l1.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(
            after_l1.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
        assert_eq!(after_l1.dimensions, "4097 × 2");
        assert!(after_l1.animation_path.is_empty());
        assert!(!after_l1.asset_path.is_empty());
        assert_ne!(after_l1.asset_path, before_l1.asset_path);
        let after_px = image::open(&after_l1.asset_path)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(
            after_px[0] <= 15 && after_px[1] >= 240 && after_px[2] <= 15,
            "AppKit L0->L1 降级后 asset_path 解码像素必须为绿色而非旧红图，实际={after_px:?}"
        );

        // 2. 4x4 红双帧 A 经 display_card 缓存热 Card A -> 同长同 mtime 换损坏 GIF C：
        //    必须降级 L2 并清空 asset_path 与 animation_path，绝不残留旧红图。
        let corrupt_file = root.path().join("appkit-l0-to-corrupt.gif");
        std::fs::write(&corrupt_file, &red_a).unwrap();
        let corrupt_stamp = std::fs::metadata(&corrupt_file)
            .unwrap()
            .modified()
            .unwrap();
        let corrupt_hash = clipboard::capture_file_from_app(
            &vec![corrupt_file.to_string_lossy().into_owned()],
            "Finder",
            "",
            false,
        )
        .unwrap();
        let (before_corrupt, _) = display_card(&corrupt_hash, 240).unwrap();
        assert!(!before_corrupt.asset_path.is_empty());

        std::fs::write(&corrupt_file, &corrupt_c).unwrap();
        assert_eq!(
            std::fs::metadata(&corrupt_file).unwrap().len(),
            same_len as u64
        );
        std::fs::File::options()
            .write(true)
            .open(&corrupt_file)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(corrupt_stamp))
            .unwrap();

        let (after_corrupt, _) = display_card(&corrupt_hash, 240).unwrap();
        assert_eq!(
            after_corrupt.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(after_corrupt.degrade_reason, GifDegradeReason::DecodeFailed);
        assert!(after_corrupt.preview_limited);
        assert!(
            after_corrupt.asset_path.is_empty(),
            "替换为损坏 GIF 降 L2 后必须清空 asset_path，绝不残留旧红 A"
        );
        assert!(after_corrupt.animation_path.is_empty());
    }
}
