// Prevents an extra console window for the Windows desktop app.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

extern crate backtrace;
#[cfg(test)]
#[macro_use]
extern crate ctor;
#[macro_use]
extern crate tantivy;

use std::collections::HashSet;
use std::fs;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use image::{ImageBuffer, Rgba};
use lazy_static::lazy_static;
use log::{error, info, LevelFilter};
#[cfg(any(test, target_os = "windows"))]
use rand::RngCore;
use serde::Serialize;
use tauri::image::Image as TauriImage;
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{Emitter, LogicalPosition, Manager, WebviewUrl, WebviewWindowBuilder};

#[cfg(target_os = "macos")]
use tauri::utils::TitleBarStyle;

use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_log::{RotationStrategy, Target, TargetKind};
use WebviewUrl::App;

#[cfg(target_os = "macos")]
#[link(name = "ServiceManagement", kind = "framework")]
extern "C" {}

// ...

#[cfg(target_os = "macos")]
use crate::clipboard::macos::listen;
#[cfg(target_os = "windows")]
use crate::clipboard::windows::listen;
use crate::config::Config;

mod app_updater;
mod auto_cleanup;
mod auxiliary_windows;
mod background_resources;
mod clipboard;
mod clipboard_budget;
mod config;
#[cfg(debug_assertions)]
mod dev_memory;
mod history_store;
mod history_views;
mod image_ocr;
mod image_preview;
mod language;
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
mod mac_app_store;
#[cfg(target_os = "macos")]
mod macos_tray;
mod main_panel_mode;
mod maintenance;
mod media_resources;
#[cfg(debug_assertions)]
mod memory_profile;
#[cfg(target_os = "macos")]
mod native_drag_preview;
#[cfg(target_os = "macos")]
mod native_drag_snapshot;
#[cfg(target_os = "macos")]
mod native_panel;
#[cfg(any(test, debug_assertions))]
mod office_test_fixtures;
mod panel_animation;
mod panel_size;
mod panel_transparency;
mod paste_queue;
mod preview_behavior;
mod release_changelog;
#[cfg(test)]
mod resource_budget_tests;
#[cfg(all(target_os = "windows", feature = "winui"))]
mod winui_panel;
#[cfg(all(target_os = "windows", feature = "winui"))]
mod winui_queue;
#[cfg(all(target_os = "windows", feature = "winui"))]
mod winui_tags;
use preview_behavior::PreviewMode;
mod preview_motion;
use preview_motion::{PreviewRect, PreviewRequests};
mod browser_preview;
mod paste_queue_activation;
#[cfg(any(target_os = "windows", test))]
mod portable_autostart;
mod preview_focus;
mod preview_http;
#[cfg(test)]
mod preview_proxy_tests;
mod rich_card_assets;
mod runtime_mode;
mod search;
mod startup_panel;
mod test_room;
mod ui_text_scale;
#[cfg(target_os = "windows")]
mod windows_main_shortcut;
#[cfg(target_os = "windows")]
mod windows_paste_focus;
#[cfg(target_os = "windows")]
mod windows_window_icon;

#[cfg(test)]
#[ctor]
fn global_init() {
    env_logger::Builder::new()
        .filter_level(LevelFilter::Info) // 设置全局最小日志级别为 Info
        .init();
}

lazy_static! {
    pub static ref GLOBAL_APP_DATA_DIR: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    static ref PASTE_QUEUE_REQUEST_SENDER: Mutex<Option<std::sync::mpsc::Sender<PasteQueueRequest>>> =
        Mutex::new(None);
}

#[derive(Debug)]
struct PasteQueueRequest {
    hash: Option<String>,
    activation_epoch: u64,
    origin: PasteQueueRequestOrigin,
    #[cfg(target_os = "windows")]
    target: Option<windows_paste_focus::Target>,
    #[cfg(target_os = "macos")]
    target_pid: Option<i32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PasteQueueRequestOrigin {
    Shortcut,
    QueueWindow,
}

static CLIPBOARD_VISIBLE: AtomicBool = AtomicBool::new(false);
static CLIPBOARD_HIDING: AtomicBool = AtomicBool::new(false);
#[cfg(all(target_os = "windows", feature = "winui-acceptance"))]
static LOCAL_ACCEPTANCE_NO_CAPTURE: AtomicBool = AtomicBool::new(false);
static CLIPBOARD_WINDOW_TRANSITION_LOCK: Mutex<()> = Mutex::new(());
static IMAGE_PREVIEW_CACHE_PUBLISH_LOCK: Mutex<()> = Mutex::new(());
static SEARCH_COMMAND_LOCK: Mutex<()> = Mutex::new(());
static SEARCH_COMMAND_GENERATION: AtomicU64 = AtomicU64::new(0);
static IMAGE_PREVIEW_CACHE_TEMP_ID: AtomicU64 = AtomicU64::new(0);
#[cfg(not(target_os = "macos"))]
pub(crate) static CLIPBOARD_IGNORE_NEXT_CHANGE: AtomicBool = AtomicBool::new(false);
pub(crate) static CLIPBOARD_HISTORY_PAUSED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "windows")]
pub(crate) static CLIPBOARD_IGNORE_CHANGES_UNTIL: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
pub(crate) static CLIPBOARD_INTERNAL_MARKER: Mutex<[u8; 16]> = Mutex::new([0; 16]);
static CLIPBOARD_WINDOW_GENERATION: AtomicU64 = AtomicU64::new(0);
static LAST_CLIPBOARD_MONITOR_CENTER: Mutex<Option<(f64, f64)>> = Mutex::new(None);
#[cfg(any(target_os = "windows", target_os = "macos"))]
static CLIPBOARD_RESTORE_FOCUS_GENERATION: AtomicU64 = AtomicU64::new(0);
static PREVIEW_PINNED: AtomicBool = AtomicBool::new(false);
static MACOS_IMAGE_TEXT_DRAFT_PROTECTED: AtomicBool = AtomicBool::new(false);
static WINUI_IMAGE_TEXT_PREVIEW: AtomicBool = AtomicBool::new(false);
static WINUI_PDF_PREVIEW: AtomicBool = AtomicBool::new(false);
static PREVIEW_HOVER: AtomicBool = AtomicBool::new(false);
static PREVIEW_HOVER_REQUEST: AtomicU64 = AtomicU64::new(0);
static PREVIEW_WINDOW_GENERATION: AtomicU64 = AtomicU64::new(0);
static PREVIEW_IGNORE_BLUR_UNTIL: AtomicU64 = AtomicU64::new(0);
static PREVIEW_FOCUS_HANDOFF_UNTIL: AtomicU64 = AtomicU64::new(0);
// Long enough for the 35 ms + 120 ms preview blur checks to see a deliberate
// clipboard <-> preview focus move, including asynchronous macOS activation.
const PREVIEW_FOCUS_HANDOFF_MS: u64 = 400;
// 与共享 WebView 预览一致的开窗失焦保护宽限期，避免首次打开 WinUI 原生 OCR 窗口或右键菜单异步还焦时被误关。
const PREVIEW_OPENING_GRACE_MS: u64 = 1800;
static FOCUS_WATCH_RUNNING: AtomicBool = AtomicBool::new(false);
// Cursor sampling while the clipboard is shown. Each tick reads the cursor and
// window bounds; focus state is read only after the cursor enters a window.
const FOCUS_WATCH_INTERVAL_MS: u64 = 50;
static PREVIEW_REQUESTS: PreviewRequests = PreviewRequests::new();
static PREVIEW_PENDING: Mutex<Option<PreparedPreview>> = Mutex::new(None);
static CLIPBOARD_SUPPRESS_BLUR_HIDE_UNTIL: AtomicU64 = AtomicU64::new(0);
static ONBOARDING_ACTIVE: AtomicBool = AtomicBool::new(false);
static ONBOARDING_SHORTCUT_DEMO_ENABLED: AtomicBool = AtomicBool::new(false);
#[cfg(not(target_os = "macos"))]
static TRAY_MENU_WATCH_GENERATION: AtomicU64 = AtomicU64::new(0);
static TRAY_ICON_VISIBLE: AtomicBool = AtomicBool::new(false);
static PERMISSION_GUIDE_RETURN_TO_CONFIG: AtomicBool = AtomicBool::new(false);
static PERMISSION_GUIDE_RETURN_TO_DEV_TUTORIAL: AtomicBool = AtomicBool::new(false);
static PERMISSION_GUIDE_RETURN_TO_NATIVE_PANEL: AtomicBool = AtomicBool::new(false);
static PASTE_FALLBACK_NOTICE_GENERATION: AtomicU64 = AtomicU64::new(0);
static PASTE_QUEUE_INTERCEPTOR_READY: AtomicBool = AtomicBool::new(false);
static PASTE_QUEUE_ACTIVATION: Mutex<paste_queue_activation::Requests> =
    Mutex::new(paste_queue_activation::Requests::new());
static PASTE_QUEUE_INTERCEPTOR_STARTING: AtomicBool = AtomicBool::new(false);
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
static PASTE_QUEUE_INTERNAL_PASTE: AtomicBool = AtomicBool::new(false);
static PASTE_QUEUE_MENU_OPEN: AtomicBool = AtomicBool::new(false);
static PASTE_QUEUE_MENU_GENERATION: AtomicU64 = AtomicU64::new(0);
static PASTE_QUEUE_POINTER_GENERATION: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "macos")]
static PASTE_QUEUE_MAC_EVENT_TAP: Mutex<Option<(usize, usize)>> = Mutex::new(None);
#[cfg(target_os = "macos")]
static PASTE_QUEUE_TAP_ERROR: Mutex<Option<String>> = Mutex::new(None);
#[cfg(all(target_os = "macos", debug_assertions))]
static DEBUG_BACKGROUND_AGENT_ENABLED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "windows")]
static LAST_FOREGROUND_HWND_BEFORE_CLIPBOARD: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static LAST_FOCUSED_HWND_BEFORE_CLIPBOARD: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "macos")]
static LAST_FOREGROUND_APP_PID: Mutex<Option<i32>> = Mutex::new(None);
#[cfg(test)]
pub static TEST_APP_DATA_LOCK: Mutex<()> = Mutex::new(());
const CLIPBOARD_WINDOW_HEIGHT: f64 = 302.0;
const CLIPBOARD_WINDOW_SHADOW: bool = cfg!(target_os = "windows");
const CLIPBOARD_SHOW_ANIMATION_MS: u64 = panel_animation::model::SHOW_DURATION_MS;
const CLIPBOARD_HIDE_ANIMATION_MS: u64 = panel_animation::model::HIDE_DURATION_MS;
const CLIPBOARD_ANIMATION_FRAME_MS: u64 = 8;
// Trial: keep the bounded main view warm while the native window is parked.
const CLIPBOARD_PARK_WHEN_COLLAPSED: bool = true;
const PASTE_FALLBACK_NOTICE_WIDTH: f64 = 560.0;
const PASTE_FALLBACK_NOTICE_HEIGHT: f64 = 76.0;
const PASTE_QUEUE_WINDOW_WIDTH: f64 = 360.0;
const PASTE_QUEUE_WINDOW_HEIGHT: f64 = 448.0;
#[cfg(target_os = "macos")]
const PASTE_QUEUE_MAC_EVENT_MARKER: i64 = 0x5650_4153_5445_5155;
#[cfg(target_os = "windows")]
const PASTE_QUEUE_WINDOWS_EVENT_MARKER: usize = 0x5650_5155;
const PASTE_FALLBACK_NOTICE_TOP_INSET: f64 = 18.0;
const PASTE_FALLBACK_NOTICE_DURATION_MS: u64 = 4_000;
const AUXILIARY_WINDOW_GUTTER: f64 = 8.0;
#[cfg(not(target_os = "macos"))]
const TRAY_MENU_WIDTH: i32 = 216;
#[cfg(not(target_os = "macos"))]
const TRAY_MENU_HEIGHT: i32 = 184;
const TAB_EDITOR_CONTENT_WIDTH: f64 = 286.0;
const TAB_EDITOR_DEFAULT_CONTENT_HEIGHT: f64 = 400.0;
struct TextEditorTarget {
    hash: String,
    prepared: Option<Result<clipboard::editor::TextDocument, String>>,
}

static TEXT_EDITOR_TARGET: std::sync::Mutex<Option<TextEditorTarget>> = std::sync::Mutex::new(None);
static TEXT_EDITOR_FOCUSED: AtomicBool = AtomicBool::new(false);
const EMOJI_PICKER_CONTENT_WIDTH: f64 = 262.0;
const EMOJI_PICKER_CONTENT_HEIGHT: f64 = 148.0;
#[cfg(not(target_os = "macos"))]
const TRAY_MENU_CURSOR_GAP: i32 = 8;
const TRAY_ICON_ID: &str = "vpaste-tray";
const DEVELOPER_MODE_ARG: &str = "--dev-mode";
const PREVIEW_WINDOW_WIDTH: f64 = 760.0;
const PREVIEW_WINDOW_HEIGHT: f64 = 560.0;
const PREVIEW_IMAGE_MIN_WIDTH: f64 = 420.0;
#[cfg(target_os = "macos")]
const ROUNDED_WINDOW_RADIUS: f64 = 12.0;

fn developer_mode_enabled_for_args<I, S>(args: I, debug_build: bool) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    debug_build
        && args
            .into_iter()
            .any(|arg| arg.as_ref() == DEVELOPER_MODE_ARG)
}

#[tauri::command]
fn get_developer_mode() -> bool {
    developer_mode_enabled_for_args(std::env::args(), cfg!(debug_assertions))
}

#[tauri::command]
async fn get_dev_memory_report(
    app: tauri::AppHandle,
    refresh: bool,
) -> Result<serde_json::Value, String> {
    if !get_developer_mode() {
        return Err("Memory monitor requires Debug + --dev-mode".into());
    }
    #[cfg(debug_assertions)]
    {
        serde_json::to_value(dev_memory::report(&app, refresh).await)
            .map_err(|error| error.to_string())
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (app, refresh);
        Err("Memory monitor is unavailable in release builds".into())
    }
}

#[tauri::command]
async fn set_dev_memory_monitoring(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    if !get_developer_mode() {
        return Err("Memory monitor requires Debug + --dev-mode".into());
    }
    #[cfg(debug_assertions)]
    {
        serde_json::to_value(dev_memory::set_monitoring(app, enabled).await)
            .map_err(|error| error.to_string())
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (app, enabled);
        Err("Memory monitor is unavailable in release builds".into())
    }
}

#[tauri::command]
fn open_native_main_panel(
    app: tauri::AppHandle,
    language_code: String,
    theme: String,
) -> Result<(), String> {
    if !get_developer_mode() {
        return Err("Native main panel requires a Debug build with --dev-mode".into());
    }
    #[cfg(all(debug_assertions, target_os = "macos"))]
    {
        native_panel::show(app, language_code, theme)
    }
    #[cfg(not(all(debug_assertions, target_os = "macos")))]
    {
        let _ = (app, language_code, theme);
        Err("Native main panel is only available on macOS DEV".into())
    }
}

fn native_auxiliary_window_active() -> bool {
    #[cfg(target_os = "macos")]
    {
        native_panel::is_key_window()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

fn test_room_window_open_error(developer_mode: bool) -> Option<&'static str> {
    if !developer_mode {
        Some("测试间只在带 --dev-mode 参数的 Debug 构建中可用")
    } else {
        None
    }
}

#[cfg(test)]
mod developer_mode_tests {
    use super::{developer_mode_enabled_for_args, test_room_window_open_error};

    #[test]
    fn developer_mode_requires_exact_argument_in_debug_build() {
        assert!(developer_mode_enabled_for_args(
            ["vpaste", "--dev-mode"],
            true
        ));
        assert!(!developer_mode_enabled_for_args(["vpaste"], true));
        assert!(!developer_mode_enabled_for_args(
            ["vpaste", "--dev-mode=true"],
            true
        ));
        assert!(!developer_mode_enabled_for_args(
            ["vpaste", "--dev-mode-extra"],
            true
        ));
    }

    #[test]
    fn developer_mode_is_disabled_in_release_builds() {
        assert!(!developer_mode_enabled_for_args(
            ["vpaste", "--dev-mode"],
            false
        ));
    }

    #[test]
    fn test_room_open_requires_developer_mode_but_not_a_prebuilt_window() {
        assert!(test_room_window_open_error(false).is_some());
        assert!(test_room_window_open_error(true).is_none());
    }
}
const PREVIEW_IMAGE_MIN_HEIGHT: f64 = 320.0;
const PREVIEW_IMAGE_PADDING: f64 = 72.0;
const PREVIEW_CLIPBOARD_GAP: f64 = 16.0;
const DEFAULT_SCREEN_HEIGHT: f64 = 1080.0;
const DEFAULT_SCREEN_WIDTH: f64 = 1920.0;
const DAY_MILLIS: u64 = 24 * 60 * 60 * 1000;
const IMAGE_PREVIEW_CACHE_MAX_BYTES: u64 = 1024 * 1024 * 1024;
const IMAGE_CLIPBOARD_CACHE_MAX_BYTES: u64 = 1024 * 1024 * 1024;
#[cfg(target_os = "windows")]
const INTERNAL_CLIPBOARD_IGNORE_WINDOW_MS: u64 = 2_000;

#[derive(Clone, Copy)]
struct ScreenBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale_factor: f64,
}

#[derive(Clone, Copy)]
struct ClipboardWindowLayout {
    x: f64,
    target_y: f64,
    hidden_y: f64,
    width: f64,
    height: f64,
    scale_factor: f64,
    // OS text size only; the main panel's user-selected zoom is independent.
    content_scale: f64,
}

#[derive(Clone, Serialize)]
struct FilePreviewInfo {
    kind: String,
    paths: Vec<String>,
    exists: bool,
    missing_paths: Vec<String>,
    display_path: String,
    secondary_text: String,
    extension: String,
    preview_path: String,
    contains_directories: bool,
    image_width: Option<u32>,
    image_height: Option<u32>,
}

use crate::image_preview::HistoryImageMetadata;

#[derive(Clone, Copy, Serialize)]
struct PasteAccessibilityPermissionStatus {
    granted: bool,
    needs_settings: bool,
}

#[derive(Serialize)]
struct OnboardingPermissionStatus {
    background: OnboardingPermissionItemStatus,
    paste: OnboardingPermissionItemStatus,
}

#[derive(Serialize)]
struct OnboardingPermissionItemStatus {
    done: bool,
    needs_settings: bool,
    error: Option<String>,
}

#[cfg(any(all(target_os = "macos", not(debug_assertions)), test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MacosServiceStatus {
    NotRegistered,
    Enabled,
    RequiresApproval,
    NotFound,
}

#[derive(Clone, Copy, Serialize)]
struct ClipboardHistoryPausePayload {
    paused: bool,
}

#[derive(Clone, Serialize)]
struct PreviewPayload {
    text_truncated: bool,
    request_id: u64,
    navigation_direction: i8,
    hover: bool,
    native_toolbar: bool,
    protect_image_text_draft: bool,
    item_type: String,
    content: String,
    preview_content: String,
    preview_asset_path: String,
    text_content: String,
    rich_html: String,
    has_rich_format: bool,
    rich_resources: Vec<rich_card_assets::RichImageResource>,
    app_source: String,
}

#[derive(Clone, Copy)]
struct PreviewWindowSize {
    width: f64,
    height: f64,
}

#[derive(Clone)]
struct PreparedPreview {
    payload: PreviewPayload,
    #[cfg(target_os = "macos")]
    is_pdf: bool,
    mode: PreviewMode,
    rect: PreviewRect,
    scale_factor: f64,
    started: Instant,
    window_ready_ms: u128,
    prepare_ms: u128,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn should_block_clipboard_hide(onboarding_active: bool) -> bool {
    onboarding_active
}

fn should_block_clipboard_hide_for_shortcut_demo(
    onboarding_active: bool,
    shortcut_demo_enabled: bool,
) -> bool {
    onboarding_active && !shortcut_demo_enabled
}

fn should_commit_clipboard_hide(
    onboarding_active: bool,
    allow_onboarding_shortcut_demo: bool,
) -> bool {
    !should_block_clipboard_hide_for_shortcut_demo(
        onboarding_active,
        allow_onboarding_shortcut_demo,
    )
}

fn is_settings_panel_previewing() -> bool {
    panel_size::is_previewing() || panel_transparency::is_previewing()
}

fn clipboard_hide_blocked() -> bool {
    should_block_clipboard_hide(ONBOARDING_ACTIVE.load(Ordering::SeqCst))
        || is_settings_panel_previewing()
}

fn should_finish_clipboard_hide(
    generation: u64,
    current_generation: u64,
    onboarding_active: bool,
    allow_onboarding_shortcut_demo: bool,
) -> bool {
    generation == current_generation
        && !should_block_clipboard_hide_for_shortcut_demo(
            onboarding_active,
            allow_onboarding_shortcut_demo,
        )
}

fn clipboard_blur_hide_suppressed() -> bool {
    clipboard_hide_blocked()
        || now_millis() < CLIPBOARD_SUPPRESS_BLUR_HIDE_UNTIL.load(Ordering::SeqCst)
}

#[tauri::command]
fn set_clipboard_blur_hide_suppressed(suppressed: bool) {
    let until = if suppressed {
        now_millis().saturating_add(30 * 60 * 1000)
    } else {
        now_millis().saturating_add(800)
    };
    CLIPBOARD_SUPPRESS_BLUR_HIDE_UNTIL.store(until, Ordering::SeqCst);
}

#[derive(Serialize)]
struct StoragePaths {
    app_data_dir: String,
    config_path: String,
    history_storage_dir: String,
    database_path: String,
    internal_data_dir: String,
    search_index_dir: String,
    logs_dir: String,
    file_previews_dir: String,
    image_clipboard_cache_dir: String,
}

#[derive(Serialize)]
struct StorageCleanupInfo {
    bytes: u64,
    items: usize,
}

#[derive(Clone, Copy, Serialize)]
struct ShortcutRegistrationInfo {
    registered: bool,
    conflict: bool,
}

#[derive(Serialize)]
struct SettingsSaveInfo {
    message: String,
    shortcut_conflict: bool,
}

#[derive(Serialize)]
struct LanguagePackFile {
    code: String,
    name: String,
    native_name: String,
    translations: serde_json::Value,
}

#[derive(Serialize)]
struct HistoryArchiveInfo {
    archive_path: String,
    merged_items: usize,
    skipped_items: usize,
    copied_files: usize,
    message: String,
}

#[derive(Clone, Copy, Debug)]
struct HistoryArchiveTotals {
    total_files: usize,
    total_bytes: u64,
}

#[derive(Clone, Serialize)]
struct HistoryArchiveProgressPayload {
    operation: String,
    stage: String,
    processed_files: usize,
    total_files: usize,
    processed_bytes: u64,
    total_bytes: u64,
}

struct HistoryArchiveProgressState {
    app: Option<tauri::AppHandle>,
    operation: &'static str,
    stage: &'static str,
    processed_files: usize,
    total_files: usize,
    processed_bytes: u64,
    total_bytes: u64,
}

#[derive(Serialize)]
struct AppVersionInfo {
    version: String,
}

fn screen_bounds_from_monitor(monitor: &tauri::Monitor) -> ScreenBounds {
    let scale_factor = monitor.scale_factor();
    let position = monitor.position();
    let size = monitor.size();
    ScreenBounds {
        x: position.x as f64 / scale_factor,
        y: position.y as f64 / scale_factor,
        width: size.width as f64 / scale_factor,
        height: size.height as f64 / scale_factor,
        scale_factor,
    }
}

fn default_screen_bounds() -> ScreenBounds {
    ScreenBounds {
        x: 0.0,
        y: 0.0,
        width: DEFAULT_SCREEN_WIDTH,
        height: DEFAULT_SCREEN_HEIGHT,
        scale_factor: 1.0,
    }
}

fn select_clipboard_monitor<T>(
    cursor_is_over_desktop: bool,
    focused_window_monitor: Option<T>,
    cursor_monitor: Option<T>,
    primary_monitor: Option<T>,
) -> Option<T> {
    if cursor_is_over_desktop {
        cursor_monitor
            .or(focused_window_monitor)
            .or(primary_monitor)
    } else {
        focused_window_monitor
            .or(cursor_monitor)
            .or(primary_monitor)
    }
}

fn is_windows_desktop_window_class(class_name: &str) -> bool {
    matches!(class_name, "Progman" | "WorkerW")
}

#[cfg(target_os = "windows")]
fn cursor_is_over_windows_desktop(position: tauri::PhysicalPosition<i32>) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetClassNameW, GetShellWindow, WindowFromPoint, GA_ROOT,
    };

    let hit_window = unsafe {
        WindowFromPoint(POINT {
            x: position.x,
            y: position.y,
        })
    };
    if hit_window.0 == 0 {
        return false;
    }

    let root_window = unsafe { GetAncestor(hit_window, GA_ROOT) };
    let candidate = if root_window.0 == 0 {
        hit_window
    } else {
        root_window
    };
    if candidate == unsafe { GetShellWindow() } {
        return true;
    }

    let mut class_name = [0_u16; 256];
    let length = unsafe { GetClassNameW(candidate, &mut class_name) };
    length > 0
        && is_windows_desktop_window_class(&String::from_utf16_lossy(
            &class_name[..length as usize],
        ))
}

#[cfg(target_os = "windows")]
fn native_window_monitor(
    app: &tauri::AppHandle,
    hwnd: windows::Win32::Foundation::HWND,
) -> Option<tauri::Monitor> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };

    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.0 == 0 {
        return None;
    }

    let mut monitor_info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool() {
        return None;
    }

    let monitor_rect = monitor_info.rcMonitor;
    let center_x = monitor_rect.left as f64 + (monitor_rect.right - monitor_rect.left) as f64 / 2.0;
    let center_y = monitor_rect.top as f64 + (monitor_rect.bottom - monitor_rect.top) as f64 / 2.0;
    app.monitor_from_point(center_x, center_y).ok().flatten()
}

#[cfg(target_os = "windows")]
fn focused_window_monitor(app: &tauri::AppHandle) -> Option<tauri::Monitor> {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0 == 0 {
        return None;
    }
    native_window_monitor(app, foreground)
}

#[cfg(target_os = "windows")]
fn target_clipboard_monitor(window: &tauri::WebviewWindow) -> Option<tauri::Monitor> {
    target_clipboard_monitor_for_app(window.app_handle())
}

#[cfg(target_os = "windows")]
fn target_clipboard_monitor_for_app(app: &tauri::AppHandle) -> Option<tauri::Monitor> {
    let focused = focused_window_monitor(app);
    let cursor_position = cursor_physical_position();
    let cursor_is_over_desktop = cursor_position
        .map(cursor_is_over_windows_desktop)
        .unwrap_or(false);
    let cursor = cursor_position.and_then(|position| {
        app.monitor_from_point(position.x as f64, position.y as f64)
            .ok()
            .flatten()
    });
    let primary = app.primary_monitor().ok().flatten();
    select_clipboard_monitor(cursor_is_over_desktop, focused, cursor, primary)
}

#[cfg(not(target_os = "windows"))]
fn target_clipboard_monitor(window: &tauri::WebviewWindow) -> Option<tauri::Monitor> {
    cursor_physical_position()
        .and_then(|position| {
            window
                .app_handle()
                .monitor_from_point(position.x as f64, position.y as f64)
                .ok()
                .flatten()
        })
        .or_else(|| window.primary_monitor().ok().flatten())
}

fn screen_bounds(window: &tauri::WebviewWindow) -> ScreenBounds {
    window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
        .as_ref()
        .map(screen_bounds_from_monitor)
        .unwrap_or_else(default_screen_bounds)
}

fn target_clipboard_screen_bounds(window: &tauri::WebviewWindow) -> ScreenBounds {
    target_clipboard_monitor(window)
        .as_ref()
        .map(screen_bounds_from_monitor)
        .unwrap_or_else(default_screen_bounds)
}

fn clipboard_window_layout(bounds: ScreenBounds, panel_scale: f64) -> ClipboardWindowLayout {
    let content_scale = ui_text_scale::current();
    #[cfg(target_os = "windows")]
    let height = ui_text_scale::clipboard_height(panel_scale, content_scale, bounds.height);
    #[cfg(not(target_os = "windows"))]
    let height = CLIPBOARD_WINDOW_HEIGHT * panel_scale;
    ClipboardWindowLayout {
        x: bounds.x,
        target_y: bounds.y + bounds.height - height,
        hidden_y: bounds.y + bounds.height,
        width: bounds.width,
        height,
        scale_factor: bounds.scale_factor,
        content_scale,
    }
}

fn clipboard_window_physical_size(layout: ClipboardWindowLayout) -> (u32, u32) {
    (
        (layout.width * layout.scale_factor).round() as u32,
        (layout.height * layout.scale_factor).round() as u32,
    )
}

#[cfg(any(test, target_os = "windows"))]
fn outer_origin_for_client_target(
    target: (i32, i32),
    client_origin: (i32, i32),
    outer_origin: (i32, i32),
) -> (i32, i32) {
    (
        target.0 - (client_origin.0 - outer_origin.0),
        target.1 - (client_origin.1 - outer_origin.1),
    )
}

#[cfg(target_os = "windows")]
fn fit_content_window_to_work_area(window: &tauri::WebviewWindow) -> Result<(), String> {
    let Some(monitor) = window
        .current_monitor()
        .map_err(|error| error.to_string())?
    else {
        return Ok(());
    };
    fit_content_window_to_monitor(window, &monitor)
}

#[cfg(target_os = "windows")]
fn fit_content_window_to_monitor(
    window: &tauri::WebviewWindow,
    monitor: &tauri::Monitor,
) -> Result<(), String> {
    let position = window.outer_position().map_err(|error| error.to_string())?;
    let outer = window.outer_size().map_err(|error| error.to_string())?;
    let inner = window.inner_size().map_err(|error| error.to_string())?;
    let work = monitor.work_area();
    let target = ui_text_scale::fit_rect(
        (position.x, position.y, outer.width, outer.height),
        (
            work.position.x,
            work.position.y,
            work.size.width,
            work.size.height,
        ),
    );
    if matches!(window.label(), "config" | "testRoom" | "devMemory") {
        let dpi = monitor.scale_factor();
        let minimum = if window.label() == "config" {
            ui_text_scale::logical_size(640.0, 520.0)
        } else if window.label() == "testRoom" {
            ui_text_scale::logical_size(860.0, 620.0)
        } else {
            ui_text_scale::logical_size(620.0, 420.0)
        };
        window
            .set_min_size(Some(tauri::PhysicalSize::new(
                (minimum.width * dpi).round().min(
                    work.size
                        .width
                        .saturating_sub(outer.width.saturating_sub(inner.width))
                        as f64,
                ) as u32,
                (minimum.height * dpi).round().min(
                    work.size
                        .height
                        .saturating_sub(outer.height.saturating_sub(inner.height))
                        as f64,
                ) as u32,
            )))
            .map_err(|error| error.to_string())?;
    }
    if (target.2, target.3) != (outer.width, outer.height) {
        window
            .set_size(tauri::PhysicalSize::new(
                target
                    .2
                    .saturating_sub(outer.width.saturating_sub(inner.width)),
                target
                    .3
                    .saturating_sub(outer.height.saturating_sub(inner.height)),
            ))
            .map_err(|error| error.to_string())?;
    }
    if (target.0, target.1) != (position.x, position.y) {
        window
            .set_position(tauri::PhysicalPosition::new(target.0, target.1))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn should_refresh_winui_layout_on_ui_scale_change(is_winui: bool) -> bool {
    is_winui
}

#[cfg(target_os = "windows")]
fn apply_ui_text_scale_change(app: &tauri::AppHandle, scale: f64) {
    if scale != ui_text_scale::current() {
        return;
    }
    for (label, window) in app.webview_windows() {
        // Preview owns its bounded screen-relative geometry and scrollable content.
        // Do not race its pending/animated native rectangle with a second size owner.
        if label == "clipboardPreview" {
            continue;
        }
        let previous = ui_text_scale::applied(&window);
        if previous == scale {
            continue;
        }
        let result = (|| -> Result<(), String> {
            if label == "clipboard" {
                let _transition = CLIPBOARD_WINDOW_TRANSITION_LOCK
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if !CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
                    || CLIPBOARD_HIDING.load(Ordering::SeqCst)
                {
                    return Ok(());
                }
                let layout = clipboard_window_layout(screen_bounds(&window), panel_size::scale());
                CLIPBOARD_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
                set_window_size_for_scale(
                    &window,
                    layout.width,
                    layout.height,
                    layout.scale_factor,
                )?;
                set_window_position_for_scale(
                    &window,
                    layout.x,
                    layout.target_y,
                    layout.scale_factor,
                )?;
                window
                    .emit("window-show-complete", ())
                    .map_err(|error| error.to_string())?;
            } else {
                let inner = window.inner_size().map_err(|error| error.to_string())?;
                if matches!(label.as_str(), "config" | "testRoom" | "devMemory") {
                    window
                        .set_min_size(None::<tauri::Size>)
                        .map_err(|error| error.to_string())?;
                }
                window
                    .set_size(tauri::PhysicalSize::new(
                        (inner.width as f64 * scale / previous).round() as u32,
                        (inner.height as f64 * scale / previous).round() as u32,
                    ))
                    .map_err(|error| error.to_string())?;
                if window.is_visible().unwrap_or(false)
                    || matches!(label.as_str(), "config" | "testRoom" | "devMemory")
                {
                    fit_content_window_to_work_area(&window)?;
                }
            }
            ui_text_scale::remember(&window, scale);
            Ok(())
        })();
        if let Err(error) = result {
            error!("Failed to update text scaling for {label}: {error}");
        }
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if should_refresh_winui_layout_on_ui_scale_change(main_panel_mode::winui()) {
        if let Err(error) = winui_panel::refresh_layout(app) {
            error!("Failed to update WinUI layout after UI text scaling: {error}");
        }
    }
}

fn should_restore_foreground_after_hide(generation: u64, marked_generation: u64) -> bool {
    generation != 0 && generation == marked_generation
}

fn should_reapply_clipboard_size_after_scale_change(label: &str, visible: bool) -> bool {
    label == "clipboard" && visible
}

#[cfg(any(target_os = "windows", test))]
fn needs_cross_dpi_reposition(current_scale: f64, target_scale: f64) -> bool {
    current_scale.is_finite()
        && target_scale.is_finite()
        && current_scale > 0.0
        && target_scale > 0.0
        && (current_scale - target_scale).abs() > 0.001
}

fn centered_rect_in_work_area(
    work_area: (i32, i32, u32, u32),
    logical_window_size: (f64, f64),
    target_scale_factor: f64,
) -> (i32, i32, u32, u32) {
    let (work_x, work_y, work_width, work_height) = work_area;
    let width = (logical_window_size.0 * target_scale_factor)
        .round()
        .clamp(1.0, f64::from(work_width.max(1))) as u32;
    let height = (logical_window_size.1 * target_scale_factor)
        .round()
        .clamp(1.0, f64::from(work_height.max(1))) as u32;
    let x = i64::from(work_x) + (i64::from(work_width) - i64::from(width)).max(0) / 2;
    let y = i64::from(work_y) + (i64::from(work_height) - i64::from(height)).max(0) / 2;
    (x as i32, y as i32, width, height)
}

fn centered_window_position_in_work_area(
    work_area: (i32, i32, u32, u32),
    logical_window_size: (f64, f64),
    target_scale_factor: f64,
) -> (i32, i32) {
    let (x, y, _, _) =
        centered_rect_in_work_area(work_area, logical_window_size, target_scale_factor);
    (x, y)
}

fn physical_window_center(position: (i32, i32), size: (u32, u32)) -> (f64, f64) {
    (
        position.0 as f64 + size.0 as f64 / 2.0,
        position.1 as f64 + size.1 as f64 / 2.0,
    )
}

fn source_window_monitor(window: &tauri::WebviewWindow) -> Option<tauri::Monitor> {
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = window.hwnd() {
        let native_hwnd = windows::Win32::Foundation::HWND(hwnd.0 as isize);
        if let Some(monitor) = native_window_monitor(window.app_handle(), native_hwnd) {
            return Some(monitor);
        }
    }

    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    let (center_x, center_y) =
        physical_window_center((position.x, position.y), (size.width, size.height));
    window.monitor_from_point(center_x, center_y).ok().flatten()
}

fn remember_clipboard_monitor(window: &tauri::WebviewWindow) {
    let monitor = source_window_monitor(window)
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| target_clipboard_monitor(window));
    let Some(monitor) = monitor else {
        return;
    };
    let position = monitor.position();
    let size = monitor.size();
    let center = physical_window_center((position.x, position.y), (size.width, size.height));
    if let Ok(mut stored_center) = LAST_CLIPBOARD_MONITOR_CENTER.lock() {
        *stored_center = Some(center);
    }
}

fn last_clipboard_monitor(window: &tauri::WebviewWindow) -> Option<tauri::Monitor> {
    let center = *LAST_CLIPBOARD_MONITOR_CENTER.lock().ok()?;
    let (x, y) = center?;
    window.monitor_from_point(x, y).ok().flatten()
}

fn select_auxiliary_monitor<T>(
    use_last_clipboard_monitor: bool,
    last_clipboard_monitor: Option<T>,
    source_monitor: Option<T>,
    fallback_monitor: Option<T>,
) -> Option<T> {
    if use_last_clipboard_monitor {
        last_clipboard_monitor
            .or(source_monitor)
            .or(fallback_monitor)
    } else {
        source_monitor.or(fallback_monitor)
    }
}

fn center_window_on_source_monitor(
    window: &tauri::WebviewWindow,
    source_window: &tauri::WebviewWindow,
) -> Result<(), String> {
    let source_monitor = source_window_monitor(source_window)
        .or_else(|| source_window.current_monitor().ok().flatten());
    let use_last_clipboard_monitor =
        source_window.label() == "clipboard" && !CLIPBOARD_VISIBLE.load(Ordering::SeqCst);
    let last_clipboard_monitor = if use_last_clipboard_monitor {
        last_clipboard_monitor(source_window)
    } else {
        None
    };
    center_window_on_monitor(
        window,
        select_auxiliary_monitor(
            use_last_clipboard_monitor,
            last_clipboard_monitor,
            source_monitor,
            target_clipboard_monitor(source_window),
        ),
    )
}

fn target_main_monitor(app: &tauri::AppHandle) -> Option<tauri::Monitor> {
    cursor_physical_position()
        .and_then(|position| {
            app.monitor_from_point(position.x as f64, position.y as f64)
                .ok()
                .flatten()
        })
        .or_else(|| app.primary_monitor().ok().flatten())
}

fn main_panel_monitor(app: &tauri::AppHandle) -> Option<tauri::Monitor> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        if let Some(monitor) = winui_panel::current_monitor(app) {
            return Some(monitor);
        }
    }
    target_main_monitor(app)
}

fn center_window_on_monitor(
    window: &tauri::WebviewWindow,
    monitor: Option<tauri::Monitor>,
) -> Result<(), String> {
    let Some(monitor) = monitor else {
        return window.center().map_err(|err| err.to_string());
    };
    let current_scale_factor = window.scale_factor().map_err(|err| err.to_string())?;
    let outer_size = window.outer_size().map_err(|err| err.to_string())?;
    #[cfg(target_os = "windows")]
    let logical_inner_size = {
        let inner_size = window.inner_size().map_err(|err| err.to_string())?;
        (
            inner_size.width as f64 / current_scale_factor,
            inner_size.height as f64 / current_scale_factor,
        )
    };
    let logical_window_size = (
        outer_size.width as f64 / current_scale_factor,
        outer_size.height as f64 / current_scale_factor,
    );
    let target_scale = monitor.scale_factor();
    let work_area = monitor.work_area();
    let work_rect = (
        work_area.position.x,
        work_area.position.y,
        work_area.size.width,
        work_area.size.height,
    );
    let (x, y) =
        centered_window_position_in_work_area(work_rect, logical_window_size, target_scale);
    window
        .set_position(tauri::Position::Physical(tauri::PhysicalPosition { x, y }))
        .map_err(|err| err.to_string())?;
    #[cfg(target_os = "windows")]
    {
        // Windows 11 下跨不同 DPI 屏幕移动窗口时，Tao 的 WM_DPICHANGED 会用系统 suggested_rect
        // 覆盖刚写入的位置与尺寸；在 DPI 切换落地后按目标屏缩放重设精确尺寸与居中位置。
        if needs_cross_dpi_reposition(current_scale_factor, target_scale) {
            let target_inner = tauri::PhysicalSize::new(
                (logical_inner_size.0 * target_scale).round().max(1.0) as u32,
                (logical_inner_size.1 * target_scale).round().max(1.0) as u32,
            );
            window
                .set_size(tauri::Size::Physical(target_inner))
                .map_err(|err| err.to_string())?;
            let settled_outer = window.outer_size().map_err(|err| err.to_string())?;
            let settled_scale = window.scale_factor().unwrap_or(target_scale);
            let settled_logical = (
                settled_outer.width as f64 / settled_scale,
                settled_outer.height as f64 / settled_scale,
            );
            let (settled_x, settled_y) =
                centered_window_position_in_work_area(work_rect, settled_logical, target_scale);
            window
                .set_position(tauri::Position::Physical(tauri::PhysicalPosition {
                    x: settled_x,
                    y: settled_y,
                }))
                .map_err(|err| err.to_string())?;
        }
        // 无论是否放大系统字体，跨屏或小屏高缩放场景均需确保窗口不超过目标工作区且不被任务栏裁切。
        fit_content_window_to_monitor(window, &monitor)?;
    }
    Ok(())
}

fn clipboard_screen_bounds(
    app: &tauri::AppHandle,
    fallback_window: &tauri::WebviewWindow,
) -> ScreenBounds {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if let Some(surface) = winui_panel::preview::surface() {
        return surface.bounds;
    }
    #[cfg(target_os = "macos")]
    if let Some(surface) = native_panel::preview::surface() {
        return surface.bounds;
    }
    app.get_webview_window("clipboard")
        .as_ref()
        .map(screen_bounds)
        .unwrap_or_else(|| screen_bounds(fallback_window))
}

#[cfg(test)]
mod clipboard_monitor_selection_tests {
    use super::{
        centered_window_position_in_work_area, clipboard_window_layout,
        clipboard_window_physical_size, is_windows_desktop_window_class, physical_window_center,
        select_auxiliary_monitor, select_clipboard_monitor,
        should_reapply_clipboard_size_after_scale_change, should_restore_foreground_after_hide,
        ScreenBounds,
    };

    #[test]
    fn focused_window_monitor_takes_priority() {
        assert_eq!(
            select_clipboard_monitor(false, Some("focused"), Some("cursor"), Some("primary"),),
            Some("focused")
        );
    }

    #[test]
    fn falls_back_to_cursor_then_primary_monitor() {
        assert_eq!(
            select_clipboard_monitor(false, None, Some("cursor"), Some("primary")),
            Some("cursor")
        );
        assert_eq!(
            select_clipboard_monitor(false, None, None, Some("primary")),
            Some("primary")
        );
    }

    #[test]
    fn desktop_under_cursor_takes_priority_over_a_stale_focused_window() {
        assert_eq!(
            select_clipboard_monitor(true, Some("focused"), Some("cursor"), Some("primary"),),
            Some("cursor")
        );
    }

    #[test]
    fn only_shell_desktop_window_classes_count_as_the_desktop() {
        assert!(is_windows_desktop_window_class("Progman"));
        assert!(is_windows_desktop_window_class("WorkerW"));
        assert!(!is_windows_desktop_window_class("CabinetWClass"));
        assert!(!is_windows_desktop_window_class("Chrome_WidgetWin_1"));
    }

    #[test]
    fn clipboard_layout_fills_and_docks_to_a_scaled_target_screen() {
        let bounds = ScreenBounds {
            x: 0.0,
            y: 0.0,
            width: 2048.0,
            height: 1280.0,
            scale_factor: 1.25,
        };

        let layout = clipboard_window_layout(bounds, 1.0);

        assert_eq!(layout.x, 0.0);
        assert_eq!(layout.width, 2048.0);
        assert_eq!(layout.target_y, 978.0);
        assert_eq!(layout.hidden_y, 1280.0);
        assert_eq!(layout.scale_factor, 1.25);
        assert_eq!(clipboard_window_physical_size(layout), (2560, 378));
    }

    #[test]
    fn clipboard_layout_never_bleeds_into_adjacent_monitors() {
        let mut mismatches = Vec::new();
        for (x, y, width, height, scale_factor) in [
            (1600, 216, 3840, 2160, 2.0),
            (0, 0, 1600, 2560, 2.25),
            (-1600, -256, 1600, 2560, 2.25),
            (-3024, 0, 3024, 1964, 2.0),
            (0, -1080, 1920, 1080, 1.0),
        ] {
            let bounds = ScreenBounds {
                x: f64::from(x) / scale_factor,
                y: f64::from(y) / scale_factor,
                width: f64::from(width) / scale_factor,
                height: f64::from(height) / scale_factor,
                scale_factor,
            };
            for panel_scale in [0.8, 0.9, 1.0] {
                let layout = clipboard_window_layout(bounds, panel_scale);
                let actual_x = (layout.x * scale_factor).round() as i32;
                let (actual_width, actual_height) = clipboard_window_physical_size(layout);
                if actual_x != x || actual_width != width as u32 {
                    mismatches.push((x, width, scale_factor, panel_scale, actual_x, actual_width));
                }
                let bottom = (layout.target_y * scale_factor).round() as i32 + actual_height as i32;
                assert!((bottom - (y + height)).abs() <= 1);
            }
        }
        assert!(
            mismatches.is_empty(),
            "visible panel crosses its monitor: {mismatches:?}"
        );
    }

    #[test]
    fn clipboard_client_edges_ignore_native_shadow_frame_offsets() {
        for (target, client, outer, expected) in [
            ((1600, 1772), (1612, 1774), (1600, 1772), (1588, 1770)),
            ((0, 1880), (-14, 1882), (-27, 1880), (-13, 1878)),
            ((-1600, 0), (-1587, 2), (-1600, 0), (-1613, -2)),
            ((0, -1080), (0, -1080), (0, -1080), (0, -1080)),
        ] {
            let actual = super::outer_origin_for_client_target(target, client, outer);
            assert_eq!(actual, expected);
            assert_eq!(actual.0 + client.0 - outer.0, target.0);
            assert_eq!(actual.1 + client.1 - outer.1, target.1);
        }
    }

    #[test]
    fn only_the_matching_hide_generation_restores_the_previous_foreground() {
        assert!(should_restore_foreground_after_hide(7, 7));
        assert!(!should_restore_foreground_after_hide(7, 0));
        assert!(!should_restore_foreground_after_hide(7, 6));
    }

    #[test]
    fn only_a_visible_clipboard_window_reapplies_size_after_a_dpi_change() {
        assert!(should_reapply_clipboard_size_after_scale_change(
            "clipboard",
            true
        ));
        assert!(!should_reapply_clipboard_size_after_scale_change(
            "clipboard",
            false
        ));
        assert!(!should_reapply_clipboard_size_after_scale_change(
            "clipboardPreview",
            true
        ));
    }

    #[test]
    fn centers_auxiliary_windows_in_each_monitors_physical_work_area() {
        assert_eq!(
            centered_window_position_in_work_area((-3840, 0, 3840, 2088), (720.0, 700.0), 1.5,),
            (-2460, 519)
        );
        assert_eq!(
            centered_window_position_in_work_area((0, 0, 2560, 1532), (1080.0, 760.0), 1.25),
            (605, 291)
        );
    }

    #[test]
    fn source_monitor_uses_the_center_of_a_window_that_bleeds_across_a_screen_edge() {
        assert_eq!(
            physical_window_center((-7, 1223), (2592, 380)),
            (1289.0, 1413.0)
        );
    }

    #[test]
    fn hidden_clipboard_uses_its_last_visible_monitor_for_auxiliary_windows() {
        assert_eq!(
            select_auxiliary_monitor(true, Some("last-visible"), Some("hidden"), Some("fallback")),
            Some("last-visible")
        );
        assert_eq!(
            select_auxiliary_monitor(
                false,
                Some("last-visible"),
                Some("source"),
                Some("fallback")
            ),
            Some("source")
        );
    }

    #[test]
    fn text_editor_centers_on_the_active_main_panel_monitor_not_primary_center() {
        let source = include_str!("main.rs");
        let start = source
            .rfind("\nasync fn show_text_editor_window(")
            .expect("show_text_editor_window should exist");
        let body = &source[start..start + 900];
        assert!(
            body.contains("center_window_on_monitor(&window, main_panel_monitor(&app))"),
            "show_text_editor_window 应跟随主面板所在屏居中，而非默认落在主屏"
        );
        assert!(
            !body.contains("window.center()"),
            "show_text_editor_window 不应直接调用 window.center() 导致副屏打开时漂到主屏"
        );
    }

    #[test]
    fn hidden_winui_panel_realigns_target_monitor_before_opening_paste_queue() {
        #[cfg(all(target_os = "windows", feature = "winui"))]
        {
            assert!(crate::winui_panel::should_realign_hidden_panel_before_queue(false));
            assert!(!crate::winui_panel::should_realign_hidden_panel_before_queue(true));
        }
        let source = include_str!("main.rs");
        let fn_start = source
            .rfind("\nasync fn apply_paste_queue_activation_inner(")
            .expect("apply_paste_queue_activation_inner should exist");
        let body = &source[fn_start..fn_start + 3200];
        let branch = body
            .find("if winui_queue_ui_enabled()")
            .expect("winui_queue_ui_enabled branch should exist");
        let branch_body = &body[branch..branch + 1100];
        let realign = branch_body
            .find("winui_panel::prepare_monitor_for_hidden_panel(&app_for_main)")
            .expect("隐藏主面板在副屏快捷键开启粘贴队列前必须先同步目标显示器");
        let open_queue = branch_body
            .find("winui_panel::set_queue_view(true)")
            .expect("set_queue_view(true) should exist");
        assert!(
            realign < open_queue,
            "必须先校准隐藏主面板的目标显示器与 DPI，再打开粘贴队列"
        );
    }

    #[test]
    fn mixed_dpi_detection_and_negative_work_area_centering_stay_clamped() {
        assert!(!super::needs_cross_dpi_reposition(1.5, 1.5));
        assert!(!super::needs_cross_dpi_reposition(1.0, 1.0005));
        assert!(super::needs_cross_dpi_reposition(1.5, 1.0));
        assert!(super::needs_cross_dpi_reposition(1.0, 1.5));
        assert!(super::needs_cross_dpi_reposition(1.25, 2.0));
        assert!(!super::needs_cross_dpi_reposition(0.0, 1.5));
        assert!(!super::needs_cross_dpi_reposition(f64::NAN, 1.5));

        // 左侧负坐标 100% 副屏居中 720x700 设置窗
        assert_eq!(
            super::centered_rect_in_work_area((-1920, 0, 1920, 1040), (720.0, 700.0), 1.0),
            (-1320, 170, 720, 700)
        );
        // 上方负坐标 150% 矮工作区（1080p@150% 扣 40px 任务栏 = 1020px < 700*1.5=1050px）不越界不被裁切
        assert_eq!(
            super::centered_rect_in_work_area((0, -1080, 1920, 1020), (720.0, 700.0), 1.5),
            (420, -1080, 1080, 1020)
        );
    }

    #[test]
    fn winui_queue_window_guards_repositioning_against_synchronous_wm_dpichanged() {
        let source = include_str!("../native-demo/windows/winui/WinUiQueueWindow.cpp");
        let dpi_case = source
            .find("case WM_DPICHANGED:")
            .expect("WM_DPICHANGED handler should exist");
        let dpi_body = &source[dpi_case..dpi_case + 220];
        assert!(
            dpi_body.contains("self->placing"),
            "WinUiQueueWindow::WindowProc 处理 WM_DPICHANGED 时必须检查 placing 守卫，防止 Show() 跨 DPI 屏重定位触发二次缩放"
        );
        let place_fn = source
            .find("void QueueWindow::Place(")
            .expect("QueueWindow::Place should exist");
        let place_body = &source[place_fn..place_fn + 500];
        assert!(
            place_body.contains("std::exchange(placing, true)"),
            "QueueWindow::Place 调用 SetWindowPos 时必须置位 placing 守卫"
        );
        let show_fn = source
            .find("void QueueWindow::Show(")
            .expect("QueueWindow::Show should exist");
        let show_body = &source[show_fn..show_fn + 1100];
        assert!(
            show_body.contains("Place("),
            "QueueWindow::Show 跨屏重定位必须经由带 placing 守卫的 Place()"
        );
    }

    #[test]
    fn cross_dpi_webview_helpers_reapply_geometry_after_dpi_boundary_crossing() {
        let source = include_str!("main.rs");
        let center_start = source
            .rfind("\nfn center_window_on_monitor(")
            .expect("center_window_on_monitor should exist");
        let center_body = &source[center_start..center_start + 2200];
        assert!(
            center_body.contains("needs_cross_dpi_reposition("),
            "center_window_on_monitor 跨不同 DPI 屏幕移动窗口时必须在 WM_DPICHANGED 后重算尺寸与居中坐标"
        );
        let preview_start = source
            .find("\nfn set_preview_rect(")
            .expect("Windows set_preview_rect should exist");
        let preview_body = &source[preview_start..preview_start + 2200];
        assert!(
            preview_body.contains("needs_cross_dpi_reposition("),
            "set_preview_rect 跨不同 DPI 屏幕移动预览窗时必须在 WM_DPICHANGED 后按目标屏真实边框重设矩形"
        );
    }
}

#[cfg(target_os = "windows")]
fn system_reduces_motion() -> bool {
    #[cfg(debug_assertions)]
    if panel_animation::probe::FORCE_REDUCED.load(Ordering::SeqCst) {
        return true;
    }
    use std::ffi::c_void;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    let mut animations_enabled = 1_i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut animations_enabled as *mut i32 as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && animations_enabled == 0
    }
}

#[cfg(target_os = "macos")]
fn system_reduces_motion() -> bool {
    #[cfg(debug_assertions)]
    if panel_animation::probe::FORCE_REDUCED.load(Ordering::SeqCst) {
        return true;
    }
    use cocoa::base::{id, nil};
    use objc::{class, msg_send, sel, sel_impl};

    unsafe {
        let workspace: id = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace == nil {
            return false;
        }
        let reduce_motion: bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
        reduce_motion
    }
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn system_reduces_motion() -> bool {
    #[cfg(debug_assertions)]
    if panel_animation::probe::FORCE_REDUCED.load(Ordering::SeqCst) {
        return true;
    }
    false
}

#[cfg(target_os = "windows")]
fn cursor_physical_position() -> Option<tauri::PhysicalPosition<i32>> {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
    }

    let mut point = Point { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut point as *mut Point) } == 0 {
        None
    } else {
        Some(tauri::PhysicalPosition {
            x: point.x,
            y: point.y,
        })
    }
}

#[cfg(target_os = "macos")]
fn cursor_physical_position() -> Option<tauri::PhysicalPosition<i32>> {
    use cocoa::appkit::{NSEvent, NSScreen};
    use cocoa::base::nil;
    use objc::{msg_send, sel, sel_impl};

    unsafe {
        let location = NSEvent::mouseLocation(nil);
        let screens = NSScreen::screens(nil);
        if screens == nil {
            return None;
        }
        let main_screen = NSScreen::mainScreen(nil);
        if main_screen == nil {
            return None;
        }
        let main_frame = main_screen.frame();
        let screen_count: usize = msg_send![screens, count];
        for index in 0..screen_count {
            let screen: cocoa::base::id = msg_send![screens, objectAtIndex:index];
            if screen == nil {
                continue;
            }
            let frame = screen.frame();
            if location.x >= frame.origin.x
                && location.x <= frame.origin.x + frame.size.width
                && location.y >= frame.origin.y
                && location.y <= frame.origin.y + frame.size.height
            {
                let scale = screen.backingScaleFactor();
                return Some(tauri::PhysicalPosition {
                    x: ((location.x - frame.origin.x) * scale + frame.origin.x * scale).round()
                        as i32,
                    y: ((main_frame.size.height - location.y) * scale).round() as i32,
                });
            }
        }
    }
    None
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn cursor_physical_position() -> Option<tauri::PhysicalPosition<i32>> {
    None
}

#[cfg(target_os = "windows")]
fn record_foreground_app_before_clipboard() {
    use std::ffi::c_void;

    type Hwnd = *mut c_void;

    #[link(name = "user32")]
    extern "system" {
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, attach: i32) -> i32;
        fn GetCurrentThreadId() -> u32;
        fn GetFocus() -> Hwnd;
        fn GetForegroundWindow() -> Hwnd;
        fn IsWindow(hwnd: Hwnd) -> i32;
        fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
    }

    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        LAST_FOCUSED_HWND_BEFORE_CLIPBOARD.store(0, Ordering::SeqCst);
        return;
    }

    let mut process_id = 0_u32;
    let target_thread = unsafe { GetWindowThreadProcessId(hwnd, &mut process_id) };
    if process_id == std::process::id() {
        info!("Skip foreground record: vPaste owns the current window");
        return;
    }
    let current_thread = unsafe { GetCurrentThreadId() };
    let attached = target_thread != 0
        && target_thread != current_thread
        && unsafe { AttachThreadInput(current_thread, target_thread, 1) } != 0;
    let focused_hwnd = unsafe { GetFocus() };
    if attached {
        unsafe {
            let _ = AttachThreadInput(current_thread, target_thread, 0);
        }
    }

    LAST_FOREGROUND_HWND_BEFORE_CLIPBOARD.store(hwnd as u64, Ordering::SeqCst);
    if !focused_hwnd.is_null() && unsafe { IsWindow(focused_hwnd) } != 0 {
        LAST_FOCUSED_HWND_BEFORE_CLIPBOARD.store(focused_hwnd as u64, Ordering::SeqCst);
    } else {
        LAST_FOCUSED_HWND_BEFORE_CLIPBOARD.store(0, Ordering::SeqCst);
    }
    info!(
        "Recorded foreground before clipboard: hwnd={:?}, focus={:?}, attached={}",
        hwnd, focused_hwnd, attached
    );
}

#[cfg(target_os = "macos")]
fn macos_foreground_app_pid() -> Option<i32> {
    use cocoa::base::{id, nil};
    use objc::{class, msg_send, sel, sel_impl};

    objc::rc::autoreleasepool(|| unsafe {
        let workspace: id = msg_send![class!(NSWorkspace), sharedWorkspace];
        let app: id = msg_send![workspace, frontmostApplication];
        if app == nil {
            return None;
        }
        let pid: i32 = msg_send![app, processIdentifier];
        (pid > 0).then_some(pid)
    })
}

#[cfg(target_os = "macos")]
fn record_foreground_app_before_clipboard() {
    if let Some(pid) = macos_foreground_app_pid().filter(|&pid| pid != std::process::id() as i32) {
        if let Ok(mut last_pid) = LAST_FOREGROUND_APP_PID.lock() {
            *last_pid = Some(pid);
        }
    }
}

#[cfg(target_os = "windows")]
fn restore_foreground_app_before_paste() {
    use std::ffi::c_void;
    use std::time::{Duration, Instant};

    type Hwnd = *mut c_void;

    #[link(name = "user32")]
    extern "system" {
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, attach: i32) -> i32;
        fn BringWindowToTop(hwnd: Hwnd) -> i32;
        fn GetCurrentThreadId() -> u32;
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
        fn IsIconic(hwnd: Hwnd) -> i32;
        fn IsWindow(hwnd: Hwnd) -> i32;
        fn SetActiveWindow(hwnd: Hwnd) -> Hwnd;
        fn SetFocus(hwnd: Hwnd) -> Hwnd;
        fn SetForegroundWindow(hwnd: Hwnd) -> i32;
        fn ShowWindow(hwnd: Hwnd, cmd_show: i32) -> i32;
    }

    const SW_RESTORE: i32 = 9;

    let hwnd = LAST_FOREGROUND_HWND_BEFORE_CLIPBOARD.load(Ordering::SeqCst) as Hwnd;
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        info!("Skip foreground restore: no valid previous window");
        return;
    }
    let focused_hwnd = LAST_FOCUSED_HWND_BEFORE_CLIPBOARD.load(Ordering::SeqCst) as Hwnd;

    unsafe {
        if IsIconic(hwnd) != 0 {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }

        let current_thread = GetCurrentThreadId();
        let target_thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        let attached = target_thread != 0
            && target_thread != current_thread
            && AttachThreadInput(current_thread, target_thread, 1) != 0;

        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetActiveWindow(hwnd);
        let focus_restore_attempted = if !focused_hwnd.is_null() && IsWindow(focused_hwnd) != 0 {
            let _ = SetFocus(focused_hwnd);
            true
        } else {
            false
        };
        info!(
            "Restoring foreground before paste: target={:?}, focus={:?}, focus_restore_attempted={}, attached={}",
            hwnd, focused_hwnd, focus_restore_attempted, attached
        );

        if attached {
            let _ = AttachThreadInput(current_thread, target_thread, 0);
        }
    }

    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(350) {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground == hwnd {
            info!("Restored foreground window before paste: {:?}", hwnd);
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }

    let foreground = unsafe { GetForegroundWindow() };
    info!(
        "Foreground restore timed out before paste: target={:?}, foreground={:?}",
        hwnd, foreground
    );
}

#[cfg(target_os = "macos")]
fn macos_recorded_paste_target() -> Option<i32> {
    LAST_FOREGROUND_APP_PID.lock().ok().and_then(|pid| *pid)
}

#[cfg(target_os = "macos")]
fn restore_foreground_app_before_paste() {
    if let Some(pid) = macos_recorded_paste_target() {
        activate_macos_app(pid);
    }
}

#[cfg(target_os = "macos")]
fn activate_macos_app(pid: i32) {
    use cocoa::appkit::{NSApplicationActivateIgnoringOtherApps, NSRunningApplication};
    use cocoa::base::{id, nil};

    unsafe {
        let app = id::runningApplicationWithProcessIdentifier(nil, pid);
        if app != nil {
            let _ = app.activateWithOptions_(NSApplicationActivateIgnoringOtherApps);
        }
    }
}

use panel_animation::model::Animation as ClipboardWindowAnimation;

#[cfg(not(target_os = "macos"))]
#[derive(Clone, Copy)]
struct ClipboardWindowMotion {
    x: f64,
    from_y: f64,
    to_y: f64,
    scale_factor: f64,
}

#[cfg(any(test, not(target_os = "macos")))]
fn clipboard_window_animation_progress(progress: f64, animation: ClipboardWindowAnimation) -> f64 {
    animation.progress(progress)
}

#[cfg(not(target_os = "macos"))]
fn current_window_logical_y(
    window: &tauri::WebviewWindow,
    target_scale_factor: f64,
) -> Option<f64> {
    #[cfg(target_os = "windows")]
    let position = window.inner_position().ok()?;
    #[cfg(not(target_os = "windows"))]
    let position = window.outer_position().ok()?;
    Some(position.y as f64 / target_scale_factor)
}

#[cfg(target_os = "windows")]
fn clipboard_window_outer_position(
    window: &tauri::WebviewWindow,
    target: tauri::PhysicalPosition<i32>,
) -> Result<tauri::PhysicalPosition<i32>, String> {
    let client = window.inner_position().map_err(|err| err.to_string())?;
    let outer = window.outer_position().map_err(|err| err.to_string())?;
    let (x, y) = outer_origin_for_client_target(
        (target.x, target.y),
        (client.x, client.y),
        (outer.x, outer.y),
    );
    Ok(tauri::PhysicalPosition { x, y })
}

#[cfg(target_os = "windows")]
fn set_window_position_for_scale(
    window: &tauri::WebviewWindow,
    x: f64,
    y: f64,
    scale_factor: f64,
) -> Result<(), String> {
    let target = tauri::PhysicalPosition {
        x: (x * scale_factor).round() as i32,
        y: (y * scale_factor).round() as i32,
    };
    // Only the main panel uses client-area coordinates; auxiliary windows keep
    // their existing outer-frame positioning contract.
    let target = if window.label() == "clipboard" {
        clipboard_window_outer_position(window, target)?
    } else {
        target
    };
    window
        .set_position(tauri::Position::Physical(target))
        .map_err(|err| err.to_string())
}

#[cfg(not(target_os = "windows"))]
fn set_window_position_for_scale(
    window: &tauri::WebviewWindow,
    x: f64,
    y: f64,
    _scale_factor: f64,
) -> Result<(), String> {
    window
        .set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }))
        .map_err(|err| err.to_string())
}

#[cfg(target_os = "windows")]
fn set_window_size_for_scale(
    window: &tauri::WebviewWindow,
    width: f64,
    height: f64,
    scale_factor: f64,
) -> Result<(), String> {
    window
        .set_size(tauri::Size::Physical(tauri::PhysicalSize {
            width: (width * scale_factor).round() as u32,
            height: (height * scale_factor).round() as u32,
        }))
        .map_err(|err| err.to_string())
}

#[cfg(not(target_os = "windows"))]
fn set_window_size_for_scale(
    window: &tauri::WebviewWindow,
    width: f64,
    height: f64,
    _scale_factor: f64,
) -> Result<(), String> {
    window
        .set_size(tauri::Size::Logical(tauri::LogicalSize { width, height }))
        .map_err(|err| err.to_string())
}

#[cfg(target_os = "windows")]
fn reapply_clipboard_size_after_scale_change(window: &tauri::WebviewWindow, scale_factor: f64) {
    if is_settings_panel_previewing() || CLIPBOARD_HIDING.load(Ordering::SeqCst) {
        return;
    }
    let monitor = source_window_monitor(window).or_else(|| window.current_monitor().ok().flatten());
    let bounds = monitor
        .as_ref()
        .map(screen_bounds_from_monitor)
        .unwrap_or_else(|| screen_bounds(window));
    // The DPI event can precede the monitor metadata update. Preserve the
    // physical monitor rectangle while using the window's reported DPI.
    let ratio = bounds.scale_factor / scale_factor;
    let bounds = ScreenBounds {
        x: bounds.x * ratio,
        y: bounds.y * ratio,
        width: bounds.width * ratio,
        height: bounds.height * ratio,
        scale_factor,
    };
    let previous_scale = panel_size::scale();
    let panel_scale = panel_size::use_configured_size(monitor.as_ref()).scale();
    if let Err(err) = window.set_zoom(panel_scale) {
        error!("Failed to apply main panel zoom after DPI change: {err}");
    }
    let layout = clipboard_window_layout(bounds, panel_scale);
    if let Err(err) = set_window_size_for_scale(window, layout.width, layout.height, scale_factor) {
        error!("Failed to reapply clipboard size after DPI change: {}", err);
    } else {
        ui_text_scale::remember(window, layout.content_scale);
    }
    let y = if previous_scale != panel_scale {
        CLIPBOARD_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
        layout.target_y
    } else {
        // Keep an in-flight vertical animation at its current client origin.
        current_window_logical_y(window, scale_factor).unwrap_or(layout.target_y)
    };
    if let Err(err) = set_window_position_for_scale(window, layout.x, y, scale_factor) {
        error!("Failed to dock resized main panel after DPI change: {err}");
    }
    if previous_scale != panel_scale {
        let _ = window.emit("window-show-complete", ());
    }
}

#[cfg(not(target_os = "macos"))]
fn animate_clipboard_window_y(
    window: &tauri::WebviewWindow,
    motion: ClipboardWindowMotion,
    duration_ms: u64,
    generation: u64,
    animation: ClipboardWindowAnimation,
) -> Result<bool, String> {
    if system_reduces_motion() || (motion.from_y - motion.to_y).abs() < 0.5 {
        if CLIPBOARD_WINDOW_GENERATION.load(Ordering::SeqCst) != generation {
            return Ok(false);
        }
        #[cfg(target_os = "windows")]
        return panel_animation::windows::set_position(
            window,
            motion.x,
            motion.to_y,
            motion.scale_factor,
            generation,
        );
        #[cfg(not(target_os = "windows"))]
        {
            set_window_position_for_scale(window, motion.x, motion.to_y, motion.scale_factor)?;
            return Ok(true);
        }
    }

    let started = Instant::now();
    let duration = std::time::Duration::from_millis(duration_ms);
    loop {
        if CLIPBOARD_WINDOW_GENERATION.load(Ordering::SeqCst) != generation {
            return Ok(false);
        }

        let progress = (started.elapsed().as_secs_f64() / duration.as_secs_f64()).min(1.0);
        let eased = clipboard_window_animation_progress(progress, animation);
        let y = motion.from_y + (motion.to_y - motion.from_y) * eased;
        #[cfg(target_os = "windows")]
        if !panel_animation::windows::set_position(
            window,
            motion.x,
            y,
            motion.scale_factor,
            generation,
        )? {
            return Ok(false);
        }
        #[cfg(not(target_os = "windows"))]
        set_window_position_for_scale(window, motion.x, y, motion.scale_factor)?;

        if progress >= 1.0 {
            return Ok(true);
        }
        #[cfg(target_os = "windows")]
        panel_animation::windows::wait_for_frame();
        #[cfg(not(target_os = "windows"))]
        std::thread::sleep(std::time::Duration::from_millis(
            CLIPBOARD_ANIMATION_FRAME_MS,
        ));
    }
}

#[cfg(target_os = "macos")]
fn set_macos_clipboard_window_position(
    window: &tauri::WebviewWindow,
    x: f64,
    y: f64,
) -> Result<(), String> {
    use objc::{class, msg_send, sel, sel_impl};

    fn apply_on_main_thread(window: &tauri::WebviewWindow, x: f64, y: f64) -> Result<(), String> {
        use cocoa::appkit::NSWindow;
        use cocoa::base::{id, nil};
        use cocoa::foundation::NSPoint;
        use core_graphics::display::CGDisplay;

        let ns_window = window.ns_window().map_err(|err| err.to_string())? as id;
        if ns_window == nil {
            return Err("macOS clipboard window has no native handle".to_string());
        }
        // Match Tao's top-left screen coordinates, but commit this frame before returning.
        let top_left = NSPoint::new(x, CGDisplay::main().pixels_high() as f64 - y);
        unsafe { ns_window.setFrameTopLeftPoint_(top_left) };
        Ok(())
    }

    let on_main_thread: bool = unsafe { msg_send![class!(NSThread), isMainThread] };
    if on_main_thread {
        return apply_on_main_thread(window, x, y);
    }

    let animation_window = window.clone();
    let (positioned_tx, positioned_rx) = std::sync::mpsc::sync_channel(1);
    window
        .run_on_main_thread(move || {
            let result = apply_on_main_thread(&animation_window, x, y);
            let _ = positioned_tx.send(result);
        })
        .map_err(|err| err.to_string())?;

    positioned_rx
        .recv()
        .map_err(|err| format!("failed to update macOS clipboard window position: {err}"))?
}

fn park_clipboard_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    let monitors = window.available_monitors().map_err(|err| err.to_string())?;
    if monitors.is_empty() {
        return Err("cannot park without display bounds".into());
    }
    window
        .set_ignore_cursor_events(true)
        .map_err(|err| err.to_string())?;
    window.set_focusable(false).map_err(|err| err.to_string())?;
    #[cfg(target_os = "windows")]
    {
        // Windows desktop coordinates are physical, including mixed-DPI displays.
        let bottom = monitors
            .iter()
            .map(|monitor| i64::from(monitor.position().y) + i64::from(monitor.size().height))
            .max()
            .unwrap();
        let height = i64::from(window.outer_size().map_err(|err| err.to_string())?.height);
        let y = i32::try_from(bottom + height)
            .map_err(|_| "parking position exceeds desktop coordinates")?;
        let x = window.outer_position().map_err(|err| err.to_string())?.x;
        window
            .set_position(tauri::PhysicalPosition::new(x, y))
            .map_err(|err| err.to_string())?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let bounds = screen_bounds(window);
        let y = monitors
            .iter()
            .map(screen_bounds_from_monitor)
            .map(|screen| screen.y + screen.height)
            .fold(f64::NEG_INFINITY, f64::max)
            + CLIPBOARD_WINDOW_HEIGHT * panel_size::scale();
        #[cfg(target_os = "macos")]
        set_macos_clipboard_window_position(window, bounds.x, y)?;
        #[cfg(not(target_os = "macos"))]
        set_window_position_for_scale(window, bounds.x, y, bounds.scale_factor)?;
    }
    Ok(())
}

fn finish_hide_window_locked(
    window: &tauri::WebviewWindow,
    allow_onboarding_shortcut_demo: bool,
) -> Result<(), String> {
    if !should_commit_clipboard_hide(
        ONBOARDING_ACTIVE.load(Ordering::SeqCst),
        allow_onboarding_shortcut_demo,
    ) {
        CLIPBOARD_HIDING.store(false, Ordering::SeqCst);
        return Ok(());
    }
    let parked = if CLIPBOARD_PARK_WHEN_COLLAPSED && window.is_visible().unwrap_or(false) {
        match park_clipboard_window(window) {
            Ok(()) => true,
            Err(err) => {
                error!("Failed to park clipboard window; falling back to native hide: {err}");
                false
            }
        }
    } else {
        false
    };
    if !parked {
        window.hide().map_err(|err| err.to_string())?;
    }
    #[cfg(target_os = "macos")]
    if let Err(error) = panel_animation::macos::set_fraction(window, 0.0) {
        error!("Failed to restore parked main-panel content: {error}");
    }
    if !PREVIEW_PINNED.load(Ordering::SeqCst) {
        let _ = retain_preview_window(window.app_handle());
    }
    CLIPBOARD_VISIBLE.store(false, Ordering::SeqCst);
    background_resources::set_visible(window.app_handle(), false);
    CLIPBOARD_HIDING.store(false, Ordering::SeqCst);
    CLIPBOARD_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
    let _ = window.emit(
        if parked {
            "window-parked"
        } else {
            "window-hidden"
        },
        (),
    );
    #[cfg(target_os = "macos")]
    maybe_hide_macos_dock_icon();
    Ok(())
}

fn finish_hide_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if !panel_animation::macos::is_main_thread() {
        return panel_animation::macos::on_main(window, |owned| finish_hide_window(&owned));
    }
    let _transition = CLIPBOARD_WINDOW_TRANSITION_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    finish_hide_window_locked(window, false)
}

fn finish_animated_hide_window(
    window: &tauri::WebviewWindow,
    generation: u64,
    allow_onboarding_shortcut_demo: bool,
) -> Result<(), String> {
    if generation == 0 {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    let animation_result = panel_animation::macos::animate(
        window,
        ClipboardWindowAnimation::Hide,
        CLIPBOARD_HIDE_ANIMATION_MS,
        generation,
    );
    #[cfg(not(target_os = "macos"))]
    let animation_result = {
        let bounds = screen_bounds(window);
        let x = bounds.x;
        let target_y = bounds.y + bounds.height;
        let start_y = current_window_logical_y(window, bounds.scale_factor)
            .unwrap_or(clipboard_window_layout(bounds, panel_size::scale()).target_y);
        animate_clipboard_window_y(
            window,
            ClipboardWindowMotion {
                x,
                from_y: start_y,
                to_y: target_y,
                scale_factor: bounds.scale_factor,
            },
            CLIPBOARD_HIDE_ANIMATION_MS,
            generation,
            ClipboardWindowAnimation::Hide,
        )
    };
    #[cfg(target_os = "macos")]
    return panel_animation::macos::on_main(window, move |owned| {
        complete_animated_clipboard_hide(
            &owned,
            generation,
            allow_onboarding_shortcut_demo,
            animation_result,
        )
    });
    #[cfg(not(target_os = "macos"))]
    complete_animated_clipboard_hide(
        window,
        generation,
        allow_onboarding_shortcut_demo,
        animation_result,
    )
}

fn complete_animated_clipboard_hide(
    window: &tauri::WebviewWindow,
    generation: u64,
    allow_onboarding_shortcut_demo: bool,
    animation_result: Result<bool, String>,
) -> Result<(), String> {
    let _transition = CLIPBOARD_WINDOW_TRANSITION_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !should_finish_clipboard_hide(
        generation,
        CLIPBOARD_WINDOW_GENERATION.load(Ordering::SeqCst),
        ONBOARDING_ACTIVE.load(Ordering::SeqCst),
        allow_onboarding_shortcut_demo,
    ) {
        if clipboard_hide_blocked() {
            CLIPBOARD_HIDING.store(false, Ordering::SeqCst);
            #[cfg(target_os = "macos")]
            if CLIPBOARD_WINDOW_GENERATION.load(Ordering::SeqCst) == generation {
                panel_animation::macos::set_fraction(window, 0.0)?;
            }
        }
        return Ok(());
    }
    if let Err(err) = animation_result {
        error!("Failed to animate clipboard window down: {}", err);
    }
    finish_hide_window_locked(window, allow_onboarding_shortcut_demo)?;
    drop(_transition);
    restore_foreground_after_hide(window, generation);
    Ok(())
}

#[cfg(test)]
mod clipboard_window_animation_tests {
    use super::{
        clipboard_window_animation_progress, should_block_clipboard_hide,
        should_block_clipboard_hide_for_shortcut_demo, should_commit_clipboard_hide,
        should_finish_clipboard_hide, ClipboardWindowAnimation,
    };

    #[test]
    fn show_and_hide_curves_keep_exact_endpoints() {
        for animation in [
            ClipboardWindowAnimation::Show,
            ClipboardWindowAnimation::Hide,
        ] {
            assert_eq!(clipboard_window_animation_progress(0.0, animation), 0.0);
            assert_eq!(clipboard_window_animation_progress(1.0, animation), 1.0);
        }
    }

    #[test]
    fn onboarding_blocks_new_and_in_flight_clipboard_hides() {
        assert!(!should_block_clipboard_hide(false));
        assert!(should_block_clipboard_hide(true));
        assert!(should_finish_clipboard_hide(7, 7, false, false));
        assert!(!should_finish_clipboard_hide(7, 7, true, false));
        assert!(should_finish_clipboard_hide(7, 7, true, true));
        assert!(!should_finish_clipboard_hide(7, 8, false, false));
    }

    #[test]
    fn onboarding_only_allows_hide_for_the_explicit_shortcut_demo() {
        assert!(should_block_clipboard_hide_for_shortcut_demo(true, false));
        assert!(!should_block_clipboard_hide_for_shortcut_demo(true, true));
        assert!(!should_block_clipboard_hide_for_shortcut_demo(false, false));
        assert!(!should_commit_clipboard_hide(true, false));
        assert!(should_commit_clipboard_hide(true, true));
        assert!(should_commit_clipboard_hide(false, false));
    }

    #[test]
    fn show_arrives_quickly_and_hide_uses_symmetric_acceleration() {
        assert!(clipboard_window_animation_progress(0.5, ClipboardWindowAnimation::Show) > 0.5);
        assert!(
            (clipboard_window_animation_progress(0.5, ClipboardWindowAnimation::Hide) - 0.5).abs()
                < 0.0001
        );
    }
}

#[cfg(target_os = "windows")]
fn is_native_window_foreground(window: &tauri::WebviewWindow, _context: &str) -> bool {
    use std::ffi::c_void;

    type Hwnd = *mut c_void;

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> Hwnd;
    }

    let Ok(hwnd) = window.hwnd() else {
        return false;
    };
    let foreground = unsafe { GetForegroundWindow() };
    foreground == hwnd.0
}

#[cfg(not(target_os = "windows"))]
fn is_native_window_foreground(window: &tauri::WebviewWindow, _context: &str) -> bool {
    window.is_focused().unwrap_or(false)
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn mark_foreground_restore_for_hide(window: &tauri::WebviewWindow, generation: u64) {
    let restore_generation = if is_native_window_foreground(window, "clipboard hide") {
        generation
    } else {
        0
    };
    CLIPBOARD_RESTORE_FOCUS_GENERATION.store(restore_generation, Ordering::SeqCst);
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn mark_foreground_restore_for_hide(_window: &tauri::WebviewWindow, _generation: u64) {}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn take_clipboard_focus_restore(generation: u64) -> bool {
    if CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
        || CLIPBOARD_WINDOW_GENERATION.load(Ordering::SeqCst) != generation.wrapping_add(1)
    {
        return false;
    }
    let marked_generation = CLIPBOARD_RESTORE_FOCUS_GENERATION.load(Ordering::SeqCst);
    should_restore_foreground_after_hide(generation, marked_generation)
        && CLIPBOARD_RESTORE_FOCUS_GENERATION
            .compare_exchange(generation, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
}

#[cfg(target_os = "windows")]
fn restore_foreground_after_hide(_window: &tauri::WebviewWindow, generation: u64) {
    if take_clipboard_focus_restore(generation) {
        restore_foreground_app_before_paste();
    }
}

#[cfg(target_os = "macos")]
fn restore_foreground_after_hide(window: &tauri::WebviewWindow, generation: u64) {
    let parked = window.clone();
    let _ = window.run_on_main_thread(move || {
        use cocoa::base::{id, nil};
        use objc::{class, msg_send, sel, sel_impl};
        if !take_clipboard_focus_restore(generation) {
            return;
        }
        unsafe {
            let app: id = msg_send![class!(NSApplication), sharedApplication];
            let key: id = msg_send![app, keyWindow];
            let native = parked
                .ns_window()
                .ok()
                .map(|window| window as id)
                .unwrap_or(nil);
            // An auxiliary window that gained focus during collapse owns it now.
            if key != nil && key != native {
                return;
            }
            let active: bool = msg_send![app, isActive];
            if !active {
                return;
            }
            if LAST_FOREGROUND_APP_PID
                .lock()
                .ok()
                .and_then(|pid| *pid)
                .is_some()
            {
                restore_foreground_app_before_paste();
            } else {
                let _: () = msg_send![app, deactivate];
            }
        }
    });
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn restore_foreground_after_hide(_window: &tauri::WebviewWindow, _generation: u64) {}

#[cfg(target_os = "windows")]
fn activate_native_window(window: &tauri::WebviewWindow, _context: &str) {
    use std::ffi::c_void;

    type Hwnd = *mut c_void;

    #[link(name = "user32")]
    extern "system" {
        fn BringWindowToTop(hwnd: Hwnd) -> i32;
        fn SetActiveWindow(hwnd: Hwnd) -> Hwnd;
        fn SetForegroundWindow(hwnd: Hwnd) -> i32;
        fn SetFocus(hwnd: Hwnd) -> Hwnd;
    }

    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            let _ = SetActiveWindow(hwnd.0);
            let _ = BringWindowToTop(hwnd.0);
            let _ = SetForegroundWindow(hwnd.0);
            if let Some(child_hwnd) = find_webview_child_window(hwnd.0) {
                let _ = SetFocus(child_hwnd);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn find_webview_child_window(parent: *mut std::ffi::c_void) -> Option<*mut std::ffi::c_void> {
    use std::ffi::c_void;

    type Hwnd = *mut c_void;

    struct SearchState {
        candidate: Hwnd,
        candidate_priority: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumChildWindows(
            hwnd_parent: Hwnd,
            enum_func: extern "system" fn(Hwnd, isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn GetClassNameW(hwnd: Hwnd, class_name: *mut u16, max_count: i32) -> i32;
        fn IsWindowVisible(hwnd: Hwnd) -> i32;
    }

    extern "system" fn enum_child(hwnd: Hwnd, lparam: isize) -> i32 {
        let state = unsafe { &mut *(lparam as *mut SearchState) };
        let mut buffer = [0_u16; 256];
        let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
        if len <= 0 {
            return 1;
        }

        let class_name = String::from_utf16_lossy(&buffer[..len as usize]);
        let visible = unsafe { IsWindowVisible(hwnd) } != 0;

        let priority = if class_name == "WRY_WEBVIEW" {
            50
        } else if class_name == "Chrome_WidgetWin_1" {
            40
        } else if class_name == "Chrome_WidgetWin_0" {
            30
        } else if class_name.contains("WebView") {
            20
        } else if class_name.contains("Chrome_RenderWidgetHostHWND") {
            10
        } else {
            0
        };

        if visible && priority > state.candidate_priority {
            state.candidate = hwnd;
            state.candidate_priority = priority;
        }
        1
    }

    let mut state = SearchState {
        candidate: std::ptr::null_mut(),
        candidate_priority: 0,
    };
    unsafe {
        EnumChildWindows(parent, enum_child, &mut state as *mut SearchState as isize);
    }

    if state.candidate.is_null() {
        None
    } else {
        Some(state.candidate)
    }
}

#[cfg(target_os = "macos")]
fn activate_native_window(window: &tauri::WebviewWindow, context: &str) {
    use cocoa::appkit::{NSApplication, NSWindow};
    use cocoa::base::{id, nil, YES};

    let window_clone = window.clone();
    let context_for_thread = context.to_string();
    if let Err(err) = window.run_on_main_thread(move || unsafe {
        match window_clone.ns_window() {
            Ok(ns_window) => {
                let ns_window = ns_window as id;
                if ns_window != nil {
                    ns_window.orderFrontRegardless();
                }
                let app = NSApplication::sharedApplication(nil);
                if app != nil {
                    app.activateIgnoringOtherApps_(YES);
                }
                if ns_window != nil {
                    ns_window.makeKeyAndOrderFront_(nil);
                }
            }
            Err(err) => {
                let app = NSApplication::sharedApplication(nil);
                if app != nil {
                    app.activateIgnoringOtherApps_(YES);
                }
                error!(
                    "Failed to get macOS native window for {}: {:?}",
                    context_for_thread, err
                )
            }
        }
    }) {
        error!(
            "Failed to dispatch macOS window activation for {}: {:?}",
            context, err
        );
    }
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn activate_native_window(_window: &tauri::WebviewWindow, _context: &str) {}

fn focus_clipboard_window(window: &tauri::WebviewWindow, context: &str) {
    if memory_profile_active()
        || is_settings_panel_previewing()
        || !CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
    {
        return;
    }
    activate_native_window(window, context);
    if let Err(err) = window.set_focus() {
        error!("Failed to focus clipboard window: {:?}", err);
    }
    if let Err(err) = AsRef::<tauri::Webview>::as_ref(window).set_focus() {
        error!("Failed to focus clipboard webview: {:?}", err);
    }
}

fn hide_clipboard_window(window: &tauri::WebviewWindow) {
    hide_clipboard_window_with_onboarding_policy(window, false);
}

fn hide_clipboard_window_with_onboarding_policy(
    window: &tauri::WebviewWindow,
    allow_onboarding_shortcut_demo: bool,
) {
    if is_settings_panel_previewing() {
        return;
    }
    if should_block_clipboard_hide_for_shortcut_demo(
        ONBOARDING_ACTIVE.load(Ordering::SeqCst),
        allow_onboarding_shortcut_demo,
    ) {
        return;
    }
    remember_clipboard_monitor(window);
    let generation = {
        let _transition = CLIPBOARD_WINDOW_TRANSITION_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if should_block_clipboard_hide_for_shortcut_demo(
            ONBOARDING_ACTIVE.load(Ordering::SeqCst),
            allow_onboarding_shortcut_demo,
        ) {
            return;
        }
        if !CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
            || CLIPBOARD_HIDING.swap(true, Ordering::SeqCst)
        {
            return;
        }
        background_resources::set_visible(window.app_handle(), false);
        CLIPBOARD_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst) + 1
    };
    mark_foreground_restore_for_hide(window, generation);

    if let Err(err) = window.emit("window-hide", ()) {
        error!("Failed to emit window-hide event: {:?}", err);
    }

    let window = window.clone();
    std::thread::spawn(move || {
        if let Err(err) =
            finish_animated_hide_window(&window, generation, allow_onboarding_shortcut_demo)
        {
            error!("Failed to hide clipboard window: {:?}", err);
        }
    });
}

fn complete_clipboard_show(window: &tauri::WebviewWindow, generation: u64) {
    let _transition = CLIPBOARD_WINDOW_TRANSITION_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if panel_animation::model::may_complete_show(
        generation,
        CLIPBOARD_WINDOW_GENERATION.load(Ordering::SeqCst),
        CLIPBOARD_VISIBLE.load(Ordering::SeqCst),
        CLIPBOARD_HIDING.load(Ordering::SeqCst),
    ) {
        let _ = window.emit("window-show-complete", ());
    }
}

fn show_clipboard_window(window: &tauri::WebviewWindow) {
    #[cfg(target_os = "macos")]
    if !panel_animation::macos::is_main_thread() {
        let owned = window.clone();
        if let Err(error) = window.run_on_main_thread(move || show_clipboard_window(&owned)) {
            error!("Failed to schedule main-panel show: {error}");
        }
        return;
    }
    if is_settings_panel_previewing() {
        return;
    }
    let monitor = target_clipboard_monitor(window);
    let bounds = monitor
        .as_ref()
        .map(screen_bounds_from_monitor)
        .unwrap_or_else(default_screen_bounds);
    let layout;
    let panel_scale;
    let generation;
    #[cfg(not(target_os = "macos"))]
    let start_y;

    {
        let _transition = CLIPBOARD_WINDOW_TRANSITION_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if CLIPBOARD_VISIBLE.load(Ordering::SeqCst) && !CLIPBOARD_HIDING.load(Ordering::SeqCst) {
            return;
        }

        panel_scale = panel_size::use_configured_size(monitor.as_ref()).scale();
        layout = clipboard_window_layout(bounds, panel_scale);
        let x = layout.x;
        #[cfg(not(target_os = "macos"))]
        let hidden_y = layout.hidden_y;

        let was_visible = window.is_visible().unwrap_or(false);
        let was_presented = CLIPBOARD_VISIBLE.load(Ordering::SeqCst);
        if !was_presented {
            #[cfg(target_os = "windows")]
            windows_paste_focus::capture_foreground();
            record_foreground_app_before_clipboard();
        }
        generation = CLIPBOARD_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;

        #[cfg(not(target_os = "macos"))]
        {
            start_y = if was_visible && was_presented {
                current_window_logical_y(window, layout.scale_factor).unwrap_or(hidden_y)
            } else {
                hidden_y
            };
            let _ = set_window_position_for_scale(window, x, start_y, layout.scale_factor);
        }
        #[cfg(target_os = "macos")]
        let content_fraction = if system_reduces_motion() {
            0.0
        } else if was_visible && was_presented {
            panel_animation::macos::current_fraction(window).unwrap_or(1.0)
        } else {
            1.0
        };
        if let Err(err) = window.set_zoom(panel_scale) {
            error!("Failed to apply main panel zoom: {err}");
        }
        let _ = set_window_size_for_scale(window, layout.width, layout.height, layout.scale_factor);
        ui_text_scale::remember(window, layout.content_scale);
        #[cfg(not(target_os = "macos"))]
        let _ = set_window_position_for_scale(window, x, start_y, layout.scale_factor);
        #[cfg(target_os = "macos")]
        {
            if let Err(error) = set_macos_clipboard_window_position(window, x, layout.target_y) {
                error!("Failed to dock main-panel host: {error}");
            }
            // NSWindow updates its root view's frame while docking. Set the
            // animation origin afterwards, in this same AppKit event turn.
            if let Err(error) = panel_animation::macos::set_fraction(window, content_fraction) {
                error!("Failed to prepare main-panel content: {error}");
            }
        }

        if !memory_profile_active() {
            let _ = window.set_ignore_cursor_events(false);
            let _ = window.set_focusable(true);
        }
        if !was_visible {
            if let Err(err) = window.show() {
                error!("Failed to show clipboard window: {:?}", err);
                return;
            }
        }

        CLIPBOARD_VISIBLE.store(true, Ordering::SeqCst);
        CLIPBOARD_HIDING.store(false, Ordering::SeqCst);
        background_resources::set_visible(window.app_handle(), true);
        ensure_focus_watch(window.app_handle());
    }

    let x = layout.x;
    let target_y = layout.target_y;
    let cursor = cursor_physical_position().and_then(|cursor| {
        let scale_factor = layout.scale_factor;
        let target_x = (x * scale_factor).round() as i32;
        let target_y = (target_y * scale_factor).round() as i32;
        let (width, height) = clipboard_window_physical_size(layout);
        let width = width as i32;
        let height = height as i32;
        let content_scale = scale_factor * panel_scale * layout.content_scale;
        let cursor_x = (cursor.x - target_x) as f64 / content_scale;
        let cursor_y = (cursor.y - target_y) as f64 / content_scale;
        if cursor_x >= 0.0
            && cursor_y >= 0.0
            && cursor.x <= target_x + width
            && cursor.y <= target_y + height
        {
            Some(serde_json::json!({ "x": cursor_x, "y": cursor_y }))
        } else {
            None
        }
    });
    let cursor = if memory_profile_active() {
        None
    } else {
        cursor
    };
    if let Err(err) = window.emit("window-show", cursor) {
        error!("Failed to emit window-show event: {:?}", err);
    }

    focus_clipboard_window(window, "show clipboard");

    let animation_window = window.clone();
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        let result = panel_animation::macos::animate(
            &animation_window,
            ClipboardWindowAnimation::Show,
            CLIPBOARD_SHOW_ANIMATION_MS,
            generation,
        );
        #[cfg(not(target_os = "macos"))]
        let result = animate_clipboard_window_y(
            &animation_window,
            ClipboardWindowMotion {
                x,
                from_y: start_y,
                to_y: target_y,
                scale_factor: layout.scale_factor,
            },
            CLIPBOARD_SHOW_ANIMATION_MS,
            generation,
            ClipboardWindowAnimation::Show,
        );
        match result {
            Ok(true) => complete_clipboard_show(&animation_window, generation),
            Ok(false) => info!("Skip stale clipboard show generation {}", generation),
            Err(err) => {
                error!("Failed to animate clipboard window up: {}", err);
                if CLIPBOARD_WINDOW_GENERATION.load(Ordering::SeqCst) == generation {
                    #[cfg(target_os = "macos")]
                    let restored =
                        panel_animation::macos::on_main(&animation_window, move |owned| {
                            if CLIPBOARD_WINDOW_GENERATION.load(Ordering::SeqCst) != generation {
                                return Ok(false);
                            }
                            panel_animation::macos::set_fraction(&owned, 0.0)?;
                            set_macos_clipboard_window_position(&owned, x, target_y)?;
                            Ok(true)
                        });
                    #[cfg(target_os = "windows")]
                    let restored = panel_animation::windows::set_position(
                        &animation_window,
                        x,
                        target_y,
                        layout.scale_factor,
                        generation,
                    );
                    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                    let restored = set_window_position_for_scale(
                        &animation_window,
                        x,
                        target_y,
                        layout.scale_factor,
                    )
                    .map(|()| true);
                    if restored == Ok(true) {
                        complete_clipboard_show(&animation_window, generation);
                    }
                }
            }
        }
    });
}

#[tauri::command]
fn begin_hide_clipboard_window(window: tauri::WebviewWindow) -> u64 {
    if clipboard_hide_blocked() {
        return 0;
    }
    remember_clipboard_monitor(&window);
    let generation = {
        let _transition = CLIPBOARD_WINDOW_TRANSITION_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if clipboard_hide_blocked() {
            return 0;
        }
        if !CLIPBOARD_VISIBLE.load(Ordering::SeqCst) {
            return 0;
        }
        CLIPBOARD_HIDING.store(true, Ordering::SeqCst);
        background_resources::set_visible(window.app_handle(), false);
        CLIPBOARD_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst) + 1
    };
    mark_foreground_restore_for_hide(&window, generation);
    let _ = window.emit("window-hide", ());
    generation
}

#[tauri::command]
async fn finish_hide_clipboard_window(
    window: tauri::WebviewWindow,
    generation: u64,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        finish_animated_hide_window(&window, generation, false)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
fn hide_clipboard_if_inactive(window: tauri::WebviewWindow) {
    if memory_profile_active() || clipboard_blur_hide_suppressed() {
        return;
    }
    let app = window.app_handle();
    if preview_window_active(&app)
        || tab_editor_window_active(&app)
        || text_editor_window_active(&app)
        || memory_monitor_window_active(&app)
    {
        return;
    }
    if CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
        && !window.is_focused().unwrap_or(false)
        && !is_native_window_foreground(&window, "frontend blur hide guard")
    {
        hide_clipboard_window(&window);
    }
}

#[tauri::command]
fn auxiliary_window_ready(window: tauri::WebviewWindow) -> Result<(), String> {
    window
        .app_handle()
        .state::<auxiliary_windows::Readiness>()
        .signal(window.label())
}

#[tauri::command]
async fn open_dev_memory_window(
    app: tauri::AppHandle,
    source_window: tauri::WebviewWindow,
    language_code: String,
    theme_preview: String,
) -> Result<(), String> {
    open_dev_memory_window_from_source(app, Some(source_window), language_code, theme_preview).await
}

async fn open_dev_memory_window_from_source(
    app: tauri::AppHandle,
    source_window: Option<tauri::WebviewWindow>,
    language_code: String,
    theme_preview: String,
) -> Result<(), String> {
    if !get_developer_mode() {
        return Err("Memory monitor requires Debug + --dev-mode".into());
    }
    #[cfg(debug_assertions)]
    {
        if !matches!(theme_preview.as_str(), "light" | "dark") {
            return Err("unsupported theme preview".into());
        }
        let window =
            auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::DevMemory).await?;
        auxiliary_windows::on_main_thread(app.clone(), move || {
            if !auxiliary_windows::is_open(&window) {
                return Err("memory window closed while opening".into());
            }
            let was_visible = window.is_visible().unwrap_or(false);
            let _ = window.unminimize();
            if !was_visible {
                if let Some(source) = source_window.as_ref() {
                    center_window_on_source_monitor(&window, source)?;
                } else {
                    center_window_on_monitor(&window, main_panel_monitor(&app))?;
                }
            }
            dev_memory::keep_on_top(&window)?;
            window
                .emit(
                    "dev-memory-open",
                    serde_json::json!({ "languageCode": language_code, "themePreview": theme_preview }),
                )
                .map_err(|error| error.to_string())?;
            window.show().map_err(|error| error.to_string())?;
            activate_native_window(&window, "memory monitor open");
            window.set_focus().map_err(|error| error.to_string())?;
            AsRef::<tauri::Webview>::as_ref(&window)
                .set_focus()
                .map_err(|error| error.to_string())
        })
        .await
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (app, source_window, language_code, theme_preview);
        Err("Memory monitor is unavailable in release builds".into())
    }
}

#[tauri::command]
fn update_dev_tutorial_filters(
    window: tauri::WebviewWindow,
    tabs: serde_json::Value,
    preview_session: u64,
) -> Result<(), String> {
    let _ = (window, tabs, preview_session);
    Err("This tutorial renderer does not host WinUI filter drafts".into())
}

#[tauri::command]
fn close_dev_tutorial_window(app: tauri::AppHandle) -> Result<(), String> {
    if !get_developer_mode() {
        return Err("Tutorial preview requires Debug + --dev-mode".into());
    }
    #[cfg(all(debug_assertions, target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        return winui_panel::onboarding::close_preview(&app);
    }
    if let Some(window) = app.get_webview_window("devTutorial") {
        auxiliary_windows::destroy(&window)?;
    }
    Ok(())
}

#[cfg(debug_assertions)]
fn build_dev_tutorial_window(app: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let scale = ui_text_scale::current();
    let builder = WebviewWindowBuilder::new(app, "devTutorial", App("__dev-tutorial".into()))
        .title("vPaste · Tutorial preview")
        .visible(false)
        .focused(false)
        .decorations(true)
        .resizable(true)
        .always_on_top(true)
        .inner_size(1120.0 * scale, 440.0 * scale)
        .min_inner_size(860.0 * scale, 360.0 * scale);
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let builder = if main_panel_mode::winui() {
        builder
            .title("vPaste")
            .decorations(false)
            .transparent(true)
            .background_color(tauri::window::Color(0, 0, 0, 0))
            .skip_taskbar(true)
            .resizable(false)
            .minimizable(false)
            .maximizable(false)
            .shadow(false)
            .min_inner_size(1.0, 1.0)
    } else {
        builder
    };
    let window = builder.build()?;
    ui_text_scale::remember(&window, scale);
    apply_vpaste_window_icon(&window);
    Ok(window)
}

#[tauri::command]
fn close_dev_memory_window(app: tauri::AppHandle) -> Result<(), String> {
    if !get_developer_mode() {
        return Err("Memory monitor requires Debug + --dev-mode".into());
    }
    #[cfg(debug_assertions)]
    dev_memory::stop_monitoring_sync(&app);
    if let Some(window) = app.get_webview_window("devMemory") {
        auxiliary_windows::destroy(&window)?;
    }
    Ok(())
}

#[tauri::command]
async fn open_config_window(
    app: tauri::AppHandle,
    source_window: tauri::WebviewWindow,
    target: Option<String>,
) -> Result<(), String> {
    open_config_window_from_source(app, Some(source_window), target).await
}

async fn open_config_window_from_source(
    app: tauri::AppHandle,
    source_window: Option<tauri::WebviewWindow>,
    target: Option<String>,
) -> Result<(), String> {
    open_config_window_from_source_monitor(app, source_window, target, None).await
}

async fn open_config_window_from_source_monitor(
    app: tauri::AppHandle,
    source_window: Option<tauri::WebviewWindow>,
    target: Option<String>,
    monitor: Option<tauri::Monitor>,
) -> Result<(), String> {
    info!("Opening config window");
    let window = auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::Config).await?;
    auxiliary_windows::on_main_thread(app.clone(), move || {
        let target = target.unwrap_or_default();
        let _ = window.unminimize();
        let _ = window.set_always_on_top(false);
        let _ = window.set_title("vPaste设置");
        apply_vpaste_window_icon(&window);
        if let Some(source) = source_window.as_ref() {
            center_window_on_source_monitor(&window, source)?;
        } else {
            center_window_on_monitor(&window, monitor.or_else(|| main_panel_monitor(&app)))?;
        }
        if let Some(clipboard_window) = app.get_webview_window("clipboard") {
            let _ = finish_hide_window(&clipboard_window);
        }
        #[cfg(all(target_os = "windows", feature = "winui"))]
        if main_panel_mode::winui() {
            winui_panel::hide()?;
        }
        window.show().map_err(|err| err.to_string())?;
        activate_native_window(&window, "config open");
        window.set_focus().map_err(|err| err.to_string())?;
        let _ = AsRef::<tauri::Webview>::as_ref(&window).set_focus();
        let _ = window.emit("config-opened", target);
        Ok(())
    })
    .await
}

fn should_restore_winui_onboarding_on_config_close(
    is_winui: bool,
    onboarding_active: bool,
) -> bool {
    is_winui && onboarding_active
}

#[tauri::command]
fn close_config_window(app: tauri::AppHandle) -> Result<(), String> {
    panel_size::cancel(&app);
    panel_transparency::cancel(&app);
    #[cfg(target_os = "windows")]
    finish_windows_recording(&app);
    if let Some(window) = app.get_webview_window("config") {
        auxiliary_windows::destroy(&window).map_err(|err| err.to_string())?;
    }
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() && native_panel::onboarding::active() {
        let _ = native_panel::show_default(app.clone());
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if should_restore_winui_onboarding_on_config_close(
        main_panel_mode::winui(),
        ONBOARDING_ACTIVE.load(Ordering::SeqCst),
    ) {
        if let Some(result) = winui_panel::onboarding::show_if_active(&app) {
            let _ = result;
        }
    }
    Ok(())
}

#[tauri::command]
async fn open_test_room_window(
    app: tauri::AppHandle,
    source_window: tauri::WebviewWindow,
) -> Result<(), String> {
    open_test_room_window_from_source(app, Some(source_window)).await
}

async fn open_test_room_window_from_source(
    app: tauri::AppHandle,
    source_window: Option<tauri::WebviewWindow>,
) -> Result<(), String> {
    if let Some(message) = test_room_window_open_error(get_developer_mode()) {
        return Err(message.to_string());
    }
    let window = auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::TestRoom).await?;
    auxiliary_windows::on_main_thread(app.clone(), move || {
        let _ = window.unminimize();
        let was_maximized = window.is_maximized().unwrap_or(false);
        if was_maximized {
            let _ = window.unmaximize();
        }
        if let Some(source) = source_window.as_ref() {
            center_window_on_source_monitor(&window, source)?;
        } else {
            center_window_on_monitor(&window, main_panel_monitor(&app))?;
        }
        window.show().map_err(|err| err.to_string())?;
        if was_maximized {
            let _ = window.maximize();
        }
        activate_native_window(&window, "test room show");
        window.set_focus().map_err(|err| err.to_string())?;
        Ok(())
    })
    .await
}

#[tauri::command]
fn close_test_room_window(app: tauri::AppHandle) -> Result<(), String> {
    if !get_developer_mode() {
        return Err("测试间只在带 --dev-mode 参数的 Debug 构建中可用".to_string());
    }
    if let Some(window) = app.get_webview_window("testRoom") {
        auxiliary_windows::destroy(&window).map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn show_paste_fallback_notice(app: tauri::AppHandle) -> Result<(), String> {
    let clipboard_window = app.get_webview_window("clipboard");
    let notice_window =
        auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::PasteFallbackNotice).await?;
    auxiliary_windows::on_main_thread(app.clone(), move || {
        let bounds = clipboard_window
            .as_ref()
            .map(screen_bounds)
            .unwrap_or_else(|| {
                target_main_monitor(&app)
                    .as_ref()
                    .map(screen_bounds_from_monitor)
                    .unwrap_or_else(default_screen_bounds)
            });
        let text_scale = ui_text_scale::current();
        let size =
            ui_text_scale::logical_size(PASTE_FALLBACK_NOTICE_WIDTH, PASTE_FALLBACK_NOTICE_HEIGHT);
        let x = bounds.x + (bounds.width - size.width) / 2.0;
        let y = clipboard_window_layout(bounds, panel_size::scale()).target_y
            + PASTE_FALLBACK_NOTICE_TOP_INSET * text_scale;

        set_window_size_for_scale(&notice_window, size.width, size.height, bounds.scale_factor)?;
        set_window_position_for_scale(&notice_window, x, y, bounds.scale_factor)?;
        ui_text_scale::remember(&notice_window, text_scale);
        #[cfg(target_os = "windows")]
        if text_scale > 1.0 {
            fit_content_window_to_work_area(&notice_window)?;
        }
        let generation = PASTE_FALLBACK_NOTICE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        notice_window.show().map_err(|err| err.to_string())?;
        let notice_for_timer = notice_window.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(
                PASTE_FALLBACK_NOTICE_DURATION_MS,
            ));
            if PASTE_FALLBACK_NOTICE_GENERATION.load(Ordering::SeqCst) != generation {
                return;
            }
            let _ = auxiliary_windows::destroy(&notice_for_timer);
        });
        Ok(())
    })
    .await
}

#[tauri::command]
fn hide_paste_fallback_notice(app: tauri::AppHandle) -> Result<(), String> {
    PASTE_FALLBACK_NOTICE_GENERATION.fetch_add(1, Ordering::SeqCst);
    if let Some(window) = app.get_webview_window("pasteFallbackNotice") {
        auxiliary_windows::destroy(&window).map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn restore_foreground_app() {
    restore_foreground_app_before_paste();
}

#[tauri::command]
fn minimize_current_window(window: tauri::WebviewWindow) -> Result<(), String> {
    window.minimize().map_err(|err| err.to_string())
}

#[cfg(target_os = "windows")]
fn apply_vpaste_window_icon(window: &tauri::WebviewWindow) {
    if let Err(err) = windows_window_icon::apply(&window.as_ref().window()) {
        error!("Failed to schedule Windows window icon: {err}");
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_vpaste_window_icon(window: &tauri::WebviewWindow) {
    match build_vpaste_window_icon() {
        Ok(icon) => {
            if let Err(err) = window.set_icon(icon) {
                error!("Failed to set window icon: {:?}", err);
            }
        }
        Err(err) => error!("Failed to load window icon: {:?}", err),
    }
}

fn build_vpaste_window_icon() -> Result<TauriImage<'static>, image::ImageError> {
    #[cfg(target_os = "windows")]
    {
        const ICON_SIZE: u32 = 32;
        const ICON_INSET: u32 = 2;
        let logo =
            image::load_from_memory(include_bytes!("../icons/source/vpaste-app-icon-1024.png"))?
                .resize_exact(
                    ICON_SIZE - ICON_INSET * 2,
                    ICON_SIZE - ICON_INSET * 2,
                    image::imageops::FilterType::Lanczos3,
                )
                .to_rgba8();
        let mut icon = ImageBuffer::from_pixel(ICON_SIZE, ICON_SIZE, Rgba([0, 0, 0, 0]));
        image::imageops::overlay(&mut icon, &logo, ICON_INSET.into(), ICON_INSET.into());
        return Ok(TauriImage::new_owned(icon.into_raw(), ICON_SIZE, ICON_SIZE));
    }

    #[cfg(not(target_os = "windows"))]
    {
        let icon = image::load_from_memory(include_bytes!("../icons/icon.png"))?.to_rgba8();
        let (width, height) = icon.dimensions();
        Ok(TauriImage::new_owned(icon.into_raw(), width, height))
    }
}

#[cfg(all(test, target_os = "windows"))]
mod window_icon_tests {
    use super::build_vpaste_window_icon;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::Graphics::Gdi::{DeleteObject, GetBitmapBits, GetObjectW, BITMAP, HBITMAP};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetIconInfo, SendMessageW, HICON, ICONINFO, ICON_BIG, ICON_SMALL, WM_GETICON,
    };

    struct IconBitmaps(ICONINFO);

    impl Drop for IconBitmaps {
        fn drop(&mut self) {
            // SAFETY: GetIconInfo returns bitmap copies owned by this guard.
            unsafe {
                let _ = DeleteObject(self.0.hbmMask);
                let _ = DeleteObject(self.0.hbmColor);
            }
        }
    }

    fn read_bitmap(handle: HBITMAP) -> (BITMAP, Vec<u8>) {
        // SAFETY: the bitmap copy remains owned by the caller's IconBitmaps guard.
        unsafe {
            let mut bitmap = BITMAP::default();
            assert_ne!(
                GetObjectW(
                    handle,
                    std::mem::size_of::<BITMAP>() as i32,
                    Some((&mut bitmap as *mut BITMAP).cast()),
                ),
                0
            );
            let mut bytes = vec![0_u8; (bitmap.bmWidthBytes * bitmap.bmHeight) as usize];
            assert_eq!(
                GetBitmapBits(handle, bytes.len() as i32, bytes.as_mut_ptr().cast()),
                bytes.len() as i32
            );
            (bitmap, bytes)
        }
    }

    fn window_icon(window: &tauri::Window, kind: u32) -> HICON {
        let hwnd = HWND(window.hwnd().expect("get the fixture HWND").0 as isize);
        // SAFETY: only query an icon from a live hidden fixture.
        unsafe { HICON(SendMessageW(hwnd, WM_GETICON, WPARAM(kind as usize), LPARAM(0)).0) }
    }

    fn assert_native_icon_matches_image(handle: HICON, image: &tauri::image::Image<'_>) {
        assert!(!handle.is_invalid());
        let mut info = IconBitmaps(ICONINFO::default());
        // SAFETY: the icon is owned by the process-lifetime cache throughout inspection.
        unsafe { GetIconInfo(handle, &mut info.0).expect("read native icon bitmaps") };
        let (bitmap, mask) = read_bitmap(info.0.hbmMask);
        assert_eq!(
            (bitmap.bmWidth, bitmap.bmHeight, bitmap.bmBitsPixel),
            (32, 32, 1)
        );
        let stride = bitmap.bmWidthBytes as usize;
        let mismatches = image
            .rgba()
            .chunks_exact(4)
            .enumerate()
            .filter(|(pixel, rgba)| {
                let x = pixel % image.width() as usize;
                let y = pixel / image.width() as usize;
                let transparent = mask[y * stride + x / 8] & (0x80 >> (x % 8)) != 0;
                transparent != (rgba[3] == 0)
            })
            .count();
        assert_eq!(
            mismatches, 0,
            "native AND mask must match RGBA transparency"
        );

        let (bitmap, bgra) = read_bitmap(info.0.hbmColor);
        assert_eq!(
            (bitmap.bmWidth, bitmap.bmHeight, bitmap.bmBitsPixel),
            (32, 32, 32)
        );
        for (native, rgba) in bgra.chunks_exact(4).zip(image.rgba().chunks_exact(4)) {
            assert_eq!(
                native,
                &[rgba[2], rgba[1], rgba[0], rgba[3]],
                "preserve logo colors and alpha"
            );
        }
    }

    #[test]
    fn native_small_icon_mask_matches_image_alpha() {
        let image = build_vpaste_window_icon().expect("build the window icon");
        let mut app = tauri::Builder::<tauri::Wry>::new()
            .any_thread()
            .build(tauri::generate_context!())
            .expect("build an isolated icon-test runtime");
        let hidden_window = |label| {
            // Hidden fixtures only; never show or focus a user's window.
            tauri::WindowBuilder::new(&app, label)
                .visible(false)
                .focused(false)
                .skip_taskbar(true)
                .build()
                .expect("build a hidden window")
        };
        let first = hidden_window("window-icon-test-first");
        let second = hidden_window("window-icon-test-second");
        let big_icon_before = window_icon(&first, ICON_BIG);
        for window in [&first, &second] {
            super::windows_window_icon::apply(window).expect("set the window icon");
        }
        // Drain the updates once, not a polling loop.
        #[allow(deprecated)]
        app.run_iteration(|_, _| {});

        let handle = window_icon(&second, ICON_SMALL);
        assert_native_icon_matches_image(handle, &image);
        assert_eq!(
            window_icon(&first, ICON_SMALL),
            handle,
            "reuse the shared HICON"
        );
        assert_eq!(
            window_icon(&first, ICON_BIG),
            big_icon_before,
            "leave the taskbar icon unchanged"
        );
        assert!(!first.is_visible().expect("read fixture visibility"));
        assert!(!second.is_visible().expect("read fixture visibility"));

        first.destroy().expect("destroy the first hidden window");
        #[allow(deprecated)]
        app.run_iteration(|_, _| {});
        assert_eq!(window_icon(&second, ICON_SMALL), handle);
        assert_native_icon_matches_image(handle, &image);
        second.destroy().expect("destroy the second hidden window");
    }

    #[test]
    fn small_windows_icon_has_fully_transparent_corners() {
        let icon = build_vpaste_window_icon().expect("build the window icon");
        assert_eq!((icon.width(), icon.height()), (32, 32));
        let max_x = icon.width() - 1;
        let max_y = icon.height() - 1;
        let bytes = icon.rgba();

        for (x, y) in [(0, 0), (max_x, 0), (0, max_y), (max_x, max_y)] {
            let alpha = bytes[((y * icon.width() + x) * 4 + 3) as usize];
            assert_eq!(alpha, 0, "corner ({x}, {y})");
        }
    }

    #[test]
    fn small_windows_icon_keeps_the_two_pixel_transparent_inset() {
        let icon = build_vpaste_window_icon().expect("build the window icon");
        for y in 0..icon.height() {
            for x in 0..icon.width() {
                if x < 2 || y < 2 || x >= icon.width() - 2 || y >= icon.height() - 2 {
                    let alpha = icon.rgba()[((y * icon.width() + x) * 4 + 3) as usize];
                    assert_eq!(alpha, 0, "inset ({x}, {y})");
                }
            }
        }
    }
}

fn mark_onboarding_completed_in_config() -> bool {
    if !config::get().onboarding_completed {
        config::update(|current| current.onboarding_completed = true);
        true
    } else {
        false
    }
}

fn mark_onboarding_completed(app: &tauri::AppHandle) {
    if mark_onboarding_completed_in_config() {
        let _ = app.emit("onboarding-completed", ());
    }
}

fn begin_onboarding_impl(app: &tauri::AppHandle) -> Result<tauri::WebviewWindow, String> {
    if main_panel_mode::native() {
        return Err("The main-panel tutorial requires --main-ui=webview".into());
    }
    let window = app
        .get_webview_window("clipboard")
        .ok_or_else(|| "clipboard window not found".to_string())?;
    ONBOARDING_ACTIVE.store(true, Ordering::SeqCst);
    ONBOARDING_SHORTCUT_DEMO_ENABLED.store(false, Ordering::SeqCst);
    show_clipboard_window(&window);
    Ok(window)
}

#[tauri::command]
fn begin_onboarding(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        ONBOARDING_ACTIVE.store(true, Ordering::SeqCst);
        ONBOARDING_SHORTCUT_DEMO_ENABLED.store(false, Ordering::SeqCst);
        return Ok(());
    }
    begin_onboarding_impl(&app).map(|_| ())
}

#[derive(Debug, PartialEq, Eq)]
enum OnboardingRoute {
    MacosNative,
    WinUi,
    WebView,
}

fn onboarding_route(macos_native: bool, winui: bool) -> OnboardingRoute {
    if macos_native {
        OnboardingRoute::MacosNative
    } else if winui {
        OnboardingRoute::WinUi
    } else {
        OnboardingRoute::WebView
    }
}

fn show_onboarding_window(app: &tauri::AppHandle) -> Result<(), String> {
    match onboarding_route(
        cfg!(target_os = "macos") && main_panel_mode::native(),
        cfg!(all(target_os = "windows", feature = "winui")) && main_panel_mode::winui(),
    ) {
        OnboardingRoute::MacosNative => {
            #[cfg(target_os = "macos")]
            {
                info!("Opening tutorial in macOS native panel");
                return native_panel::open_onboarding(app.clone());
            }
            #[cfg(not(target_os = "macos"))]
            unreachable!()
        }
        OnboardingRoute::WinUi => {
            #[cfg(all(target_os = "windows", feature = "winui"))]
            {
                winui_panel::onboarding::open(app.clone());
                return Ok(());
            }
            #[cfg(not(all(target_os = "windows", feature = "winui")))]
            unreachable!()
        }
        OnboardingRoute::WebView => {
            info!("Opening tutorial in main panel");
            let window = begin_onboarding_impl(app)?;
            let _ = window.emit("tutorial-started", ());
            Ok(())
        }
    }
}

#[tauri::command]
fn open_onboarding_window(app: tauri::AppHandle) -> Result<(), String> {
    show_onboarding_window(&app)
}

fn should_restore_winui_after_permission_guide(is_winui: bool) -> bool {
    is_winui
}

fn restore_parent_after_permission_guide(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    if PERMISSION_GUIDE_RETURN_TO_NATIVE_PANEL.swap(false, Ordering::SeqCst) {
        let _ = native_panel::show_default(app.clone());
        return;
    }
    if PERMISSION_GUIDE_RETURN_TO_DEV_TUTORIAL.swap(false, Ordering::SeqCst) {
        if let Some(window) = app.get_webview_window("devTutorial") {
            let _ = window.show();
            activate_native_window(&window, "permission guide closed to tutorial preview");
            let _ = window.set_focus();
            return;
        }
    }
    if PERMISSION_GUIDE_RETURN_TO_CONFIG.swap(false, Ordering::SeqCst) {
        if let Some(window) = app.get_webview_window("config") {
            let _ = window.unminimize();
            let _ = window.show();
            activate_native_window(&window, "permission guide closed to config");
            let _ = window.set_focus();
            let _ = AsRef::<tauri::Webview>::as_ref(&window).set_focus();
            return;
        }
    }
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() {
        let _ = native_panel::show_default(app.clone());
        return;
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if should_restore_winui_after_permission_guide(main_panel_mode::winui()) {
        let _ = show_main_panel_for_app(app);
        return;
    }
    if let Some(window) = app.get_webview_window("clipboard") {
        show_clipboard_window(&window);
        focus_clipboard_window(&window, "permission guide closed");
    }
}

#[tauri::command]
async fn open_onboarding_permission_window(
    app: tauri::AppHandle,
    source_window: tauri::WebviewWindow,
    permission: String,
    language_code: Option<String>,
    theme_preview: Option<String>,
) -> Result<(), String> {
    open_onboarding_permission_window_from_source(
        app,
        Some(source_window),
        permission,
        language_code,
        theme_preview,
    )
    .await
}

async fn open_onboarding_permission_window_from_source(
    app: tauri::AppHandle,
    source_window: Option<tauri::WebviewWindow>,
    permission: String,
    language_code: Option<String>,
    theme_preview: Option<String>,
) -> Result<(), String> {
    if !matches!(permission.as_str(), "background" | "paste") {
        return Err(format!("unsupported onboarding permission: {}", permission));
    }
    let theme_preview = match theme_preview.as_deref() {
        None => None,
        Some("light") => Some("light"),
        Some("dark") => Some("dark"),
        Some(value) => return Err(format!("unsupported theme preview: {}", value)),
    };
    let window =
        auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::OnboardingPermission)
            .await?;
    auxiliary_windows::on_main_thread(app.clone(), move || {
        PERMISSION_GUIDE_RETURN_TO_CONFIG.store(
            source_window
                .as_ref()
                .is_some_and(|source| source.label() == "config"),
            Ordering::SeqCst,
        );
        PERMISSION_GUIDE_RETURN_TO_DEV_TUTORIAL.store(
            source_window
                .as_ref()
                .is_some_and(|source| source.label() == "devTutorial"),
            Ordering::SeqCst,
        );
        PERMISSION_GUIDE_RETURN_TO_NATIVE_PANEL.store(source_window.is_none(), Ordering::SeqCst);
        let _ = window.unminimize();
        if let Some(source) = source_window.as_ref() {
            center_window_on_source_monitor(&window, source)?;
        } else {
            center_window_on_monitor(&window, main_panel_monitor(&app))?;
        }
        #[cfg(target_os = "macos")]
        if source_window
            .as_ref()
            .is_none_or(|source| source.label() == "onboardingPermission")
        {
            if let Some(surface) = native_panel::preview::surface() {
                let bounds = surface.bounds;
                let size = window
                    .outer_size()
                    .map_err(|err| err.to_string())?
                    .to_logical::<f64>(window.scale_factor().map_err(|err| err.to_string())?);
                set_window_position_for_scale(
                    &window,
                    bounds.x + (bounds.width - size.width) / 2.0,
                    bounds.y + (bounds.height - size.height) / 2.0,
                    bounds.scale_factor,
                )?;
            }
        }
        let _ = window.set_shadow(false);
        window
            .set_always_on_top(true)
            .map_err(|err| err.to_string())?;
        #[cfg(target_os = "macos")]
        {
            let level = 102;
            let level = if native_panel::preview::active()
                || source_window
                    .as_ref()
                    .is_some_and(|source| source.label() == "devTutorial")
            {
                104
            } else {
                level
            };
            set_macos_window_level(&window, level);
        }
        window.show().map_err(|err| err.to_string())?;
        activate_native_window(&window, "onboarding permission open");
        window.set_focus().map_err(|err| err.to_string())?;
        let _ = AsRef::<tauri::Webview>::as_ref(&window).set_focus();
        #[cfg(target_os = "macos")]
        configure_macos_transparent_window(&window);
        window
            .emit(
                "onboarding-permission-open",
                serde_json::json!({
                    "permission": permission,
                    "languageCode": language_code.unwrap_or_default(),
                    "themePreview": theme_preview,
                }),
            )
            .map_err(|err| err.to_string())?;

        Ok(())
    })
    .await
}

#[tauri::command]
fn hide_onboarding_permission_window(
    app: tauri::AppHandle,
    restore_parent: bool,
) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("onboardingPermission") {
        auxiliary_windows::destroy(&window).map_err(|err| err.to_string())?;
    }
    if restore_parent {
        restore_parent_after_permission_guide(&app);
    }
    Ok(())
}

#[tauri::command]
fn notify_onboarding_permission_status_changed(
    app: tauri::AppHandle,
    permission: String,
) -> Result<(), String> {
    if !matches!(permission.as_str(), "background" | "paste") {
        return Err(format!("unsupported onboarding permission: {}", permission));
    }
    app.emit("onboarding-permission-status-changed", permission)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn complete_onboarding(app: tauri::AppHandle) -> Result<(), String> {
    mark_onboarding_completed(&app);
    ONBOARDING_ACTIVE.store(false, Ordering::SeqCst);
    ONBOARDING_SHORTCUT_DEMO_ENABLED.store(false, Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() {
        return native_panel::close_onboarding(&app);
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        return winui_panel::onboarding::close(&app);
    }
    if let Some(window) = app.get_webview_window("clipboard") {
        let _ = window.emit("tutorial-completed", ());
    }
    Ok(())
}

#[tauri::command]
fn set_onboarding_shortcut_demo_enabled(enabled: bool) {
    let active = ONBOARDING_ACTIVE.load(Ordering::SeqCst);
    ONBOARDING_SHORTCUT_DEMO_ENABLED.store(enabled && active, Ordering::SeqCst);
}

fn prewarm_preview_window(app: tauri::AppHandle) {
    // First-page profiling compares only the selected main renderer.
    if memory_profile_active() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let started = Instant::now();
        match auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::ClipboardPreview).await
        {
            Ok(window) => info!(
                "preview warmup complete: elapsed_ms={} visible={}",
                started.elapsed().as_millis(),
                window.is_visible().unwrap_or(false)
            ),
            Err(err) => log::warn!("Preview warmup failed; manual opening can retry: {err}"),
        }
    });
}

fn build_preview_window(app: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let system_frame =
        cfg!(all(target_os = "windows", feature = "winui")) && main_panel_mode::winui();
    let route = if system_frame {
        "clipboard/preview?chrome=winui"
    } else {
        "clipboard/preview"
    };
    let builder = WebviewWindowBuilder::new(app, "clipboardPreview", App(route.into()))
        .title("vPaste Preview")
        .visible(false)
        .focused(false)
        .decorations(false)
        .transparent(true)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .resizable(false)
        .shadow(system_frame)
        .inner_size(PREVIEW_WINDOW_WIDTH, PREVIEW_WINDOW_HEIGHT);
    let builder = if system_frame {
        builder
    } else {
        builder.background_color(tauri::window::Color(0, 0, 0, 0))
    };
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let builder = if system_frame {
        builder.theme(winui_auxiliary_theme(&config::get().theme_mode))
    } else {
        builder
    };
    #[cfg(target_os = "macos")]
    let builder = builder
        .hidden_title(true)
        .title_bar_style(TitleBarStyle::Overlay);
    builder.build().inspect(|window| {
        if !system_frame {
            let _ = window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
            let _ = window.set_shadow(false);
        }
        apply_vpaste_window_icon(window);
        #[cfg(all(target_os = "windows", feature = "winui"))]
        if system_frame {
            apply_winui_auxiliary_frame(window);
            winui_panel::preview::install_escape_handler(window);
        }
        #[cfg(target_os = "macos")]
        {
            set_macos_window_level(window, 102); // Above NSPopUpMenuWindowLevel
            configure_macos_overlay_window(window);
        }
        // In WinUI mode only a committed link needs the separate webpage
        // renderer. sync_preview_browser creates it on demand.
        if !main_panel_mode::winui() {
            browser_preview::prewarm(window.app_handle());
        }
    })
}

#[cfg(all(target_os = "windows", feature = "winui"))]
fn winui_auxiliary_theme(mode: &str) -> Option<tauri::Theme> {
    match mode {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    }
}

#[cfg(all(target_os = "windows", feature = "winui"))]
fn apply_winui_auxiliary_frame(window: &tauri::WebviewWindow) {
    use std::mem::size_of_val;
    use std::ptr::{from_mut, from_ref};
    use tauri::window::Color;
    use windows::Win32::{
        Foundation::{BOOL, HWND},
        Graphics::{
            Dwm::{
                DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_NONE,
                DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            },
            Gdi::{GetSysColor, COLOR_WINDOW},
        },
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Controls::MARGINS,
            WindowsAndMessaging::{
                SystemParametersInfoW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
            },
        },
    };
    let Ok(handle) = window.hwnd() else { return };
    let handle = HWND(handle.0 as _);
    let dark = window.theme().ok() == Some(tauri::Theme::Dark);
    let dark_mode = BOOL::from(dark);
    let mut contrast = HIGHCONTRASTW::default();
    contrast.cbSize = size_of_val(&contrast) as u32;
    // SAFETY: the borrowed HWND and the Win32 attribute buffers are live
    // for these synchronous calls. The OS owns the frame and its shadow.
    let host_fill = unsafe {
        let high_contrast = SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some(from_mut(&mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && contrast.dwFlags.contains(HCF_HIGHCONTRASTON);
        let backdrop = if high_contrast {
            DWMSBT_NONE
        } else {
            DWMSBT_TRANSIENTWINDOW
        };
        let _ = DwmSetWindowAttribute(
            handle,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            from_ref(&dark_mode).cast(),
            size_of_val(&dark_mode) as u32,
        );
        let _ = DwmSetWindowAttribute(
            handle,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            from_ref(&DWMWCP_ROUND).cast(),
            size_of_val(&DWMWCP_ROUND) as u32,
        );
        let material = DwmSetWindowAttribute(
            handle,
            DWMWA_SYSTEMBACKDROP_TYPE,
            from_ref(&backdrop).cast(),
            size_of_val(&backdrop) as u32,
        )
        .is_ok();
        // Extend across the client so the compositor can see through the
        // transparent WebView2 surface, not just its one-pixel outer edge.
        let margin = if material && !high_contrast { -1 } else { 1 };
        let extended = DwmExtendFrameIntoClientArea(
            handle,
            &MARGINS {
                cxLeftWidth: margin,
                cxRightWidth: margin,
                cyTopHeight: margin,
                cyBottomHeight: margin,
            },
        )
        .is_ok();
        if high_contrast {
            let rgba = GetSysColor(COLOR_WINDOW);
            Some(Color(
                rgba as u8,
                (rgba >> 8) as u8,
                (rgba >> 16) as u8,
                255,
            ))
        } else if material && extended {
            None
        } else if dark {
            Some(Color(32, 32, 32, 255))
        } else {
            Some(Color(243, 243, 243, 255))
        }
    };
    // Tauri's combined setter applies the color to both layers. Tao's
    // Win32 WM_ERASEBKGND ignores alpha, so passing transparent black to
    // the host still installs a black erase brush over the DWM backdrop.
    let webview = AsRef::<tauri::Webview>::as_ref(window);
    let _ = webview.window().set_background_color(host_fill);
    let _ = webview.set_background_color(Some(host_fill.unwrap_or(Color(0, 0, 0, 0))));
}

fn preview_window_active(app: &tauri::AppHandle) -> bool {
    if browser_preview::foreground(app, "webpage preview active") {
        return true;
    }
    if PREVIEW_PINNED.load(Ordering::SeqCst)
        || now_millis() < PREVIEW_IGNORE_BLUR_UNTIL.load(Ordering::SeqCst)
    {
        return preview_window_visible(app);
    }
    app.get_webview_window("clipboardPreview")
        .map(|window| {
            window.is_visible().unwrap_or(false)
                && (window.is_focused().unwrap_or(false)
                    || is_native_window_foreground(&window, "preview active guard"))
        })
        .unwrap_or(false)
}

fn preview_window_visible(app: &tauri::AppHandle) -> bool {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if winui_panel::preview::reader_visible() {
        return true;
    }
    app.get_webview_window("clipboardPreview")
        .map(|window| window.is_visible().unwrap_or(false))
        .unwrap_or(false)
}

fn app_window_is_foreground(app: &tauri::AppHandle, label: &str, context: &str) -> bool {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if label == "clipboardPreview" && winui_panel::preview::reader_foreground() {
        return true;
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if label == "clipboard" && main_panel_mode::winui() {
        return winui_panel::preview::foreground();
    }
    #[cfg(target_os = "macos")]
    if label == "clipboard" && native_panel::preview::active() {
        return native_panel::is_key_window();
    }
    if label == "clipboardPreview" && browser_preview::foreground(app, context) {
        return true;
    }
    app.get_webview_window(label)
        .map(|window| is_native_window_foreground(&window, context))
        .unwrap_or(false)
}

fn retain_preview_window(app: &tauri::AppHandle) -> Result<(), String> {
    if MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst) {
        return Ok(());
    }
    close_preview_window(app)
}

fn close_preview_window(app: &tauri::AppHandle) -> Result<(), String> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        winui_panel::preview::closed();
    }
    #[cfg(target_os = "macos")]
    native_panel::preview::closed();
    PREVIEW_HOVER.store(false, Ordering::SeqCst);
    PREVIEW_HOVER_REQUEST.fetch_add(1, Ordering::SeqCst);
    PREVIEW_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
    PREVIEW_PINNED.store(false, Ordering::SeqCst);
    MACOS_IMAGE_TEXT_DRAFT_PROTECTED.store(false, Ordering::SeqCst);
    WINUI_IMAGE_TEXT_PREVIEW.store(false, Ordering::SeqCst);
    WINUI_PDF_PREVIEW.store(false, Ordering::SeqCst);
    if let Some(preview_window) = app.get_webview_window("clipboardPreview") {
        let _closed = clear_preview_content(&preview_window);
        if auxiliary_windows::is_open(&preview_window) {
            preview_window.hide().map_err(|err| err.to_string())?;
        }
        #[cfg(all(target_os = "windows", feature = "winui"))]
        if main_panel_mode::winui() {
            winui_panel::preview::release_closed_renderer(app, preview_window, _closed);
        }
    } else {
        cancel_preview_content();
    }
    Ok(())
}

fn hide_preview_and_clipboard(app: &tauri::AppHandle, context: &str) {
    info!("Hide preview and clipboard: {}", context);
    let _ = retain_preview_window(app);
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        let _ = winui_panel::hide();
        return;
    }
    #[cfg(target_os = "macos")]
    if native_panel::preview::active() {
        native_panel::preview::hide(app);
    }
    if let Some(clipboard_window) = app.get_webview_window("clipboard") {
        hide_clipboard_window(&clipboard_window);
    }
}

fn handle_config_focus_lost(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(35));
        let Some(config_window) = app.get_webview_window("config") else {
            return;
        };
        let config_focused = config_window.is_focused().unwrap_or(false);
        let config_foreground =
            is_native_window_foreground(&config_window, "config blur self guard");
        if config_focused || config_foreground || memory_monitor_window_active(&app) {
            return;
        }

        if let Some(clipboard_window) = app.get_webview_window("clipboard") {
            let clipboard_focused = clipboard_window.is_focused().unwrap_or(false);
            let clipboard_foreground =
                is_native_window_foreground(&clipboard_window, "config blur clipboard guard");
            if !clipboard_focused && !clipboard_foreground {
                let _ = finish_hide_window(&clipboard_window);
            }
        }
    });
}

fn cursor_inside_window(window: &tauri::WebviewWindow) -> bool {
    let Some(cursor) = cursor_physical_position() else {
        return false;
    };
    let Ok(position) = window.outer_position() else {
        return false;
    };
    let Ok(size) = window.outer_size() else {
        return false;
    };
    let x = cursor.x;
    let y = cursor.y;
    let left = position.x;
    let top = position.y;
    let right = left.saturating_add(size.width as i32);
    let bottom = top.saturating_add(size.height as i32);
    x >= left && x <= right && y >= top && y <= bottom
}

fn cursor_inside_app_windows(app: &tauri::AppHandle) -> bool {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if winui_panel::preview::reader_cursor_inside() || winui_panel::preview::queue_cursor_inside() {
        return true;
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if winui_panel::preview::cursor_inside() {
        return true;
    }
    #[cfg(target_os = "macos")]
    if native_panel::preview::cursor_inside()
        || (main_panel_mode::native() && native_panel::queue_window::cursor_inside())
    {
        return true;
    }
    [
        "clipboard",
        "clipboardPreview",
        "tabEditor",
        "emojiPicker",
        "textEditor",
        "devMemory",
    ]
    .iter()
    .any(|label| {
        app.get_webview_window(label)
            .map(|window| window.is_visible().unwrap_or(false) && cursor_inside_window(&window))
            .unwrap_or(false)
    })
}

fn tab_editor_window_active(app: &tauri::AppHandle) -> bool {
    app.get_webview_window("tabEditor")
        .map(|window| {
            window.is_visible().unwrap_or(false)
                && (window.is_focused().unwrap_or(false)
                    || is_native_window_foreground(&window, "tab editor active guard"))
        })
        .unwrap_or(false)
}

fn text_editor_window_active(app: &tauri::AppHandle) -> bool {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() && winui_panel::text_editor_focused() {
        return true;
    }
    app.get_webview_window("textEditor")
        .map(|window| {
            window.is_visible().unwrap_or(false)
                && (window.is_focused().unwrap_or(false)
                    || is_native_window_foreground(&window, "text editor active guard"))
        })
        .unwrap_or(false)
}

fn memory_monitor_window_active(app: &tauri::AppHandle) -> bool {
    #[cfg(debug_assertions)]
    {
        app.get_webview_window("devMemory").is_some_and(|window| {
            window.is_visible().unwrap_or(false)
                && (window.is_focused().unwrap_or(false)
                    || is_native_window_foreground(&window, "memory monitor active guard"))
        })
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = app;
        false
    }
}

#[cfg(target_os = "windows")]
fn mouse_button_pressed() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(virtual_key: i32) -> i16;
    }

    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const VK_MBUTTON: i32 = 0x04;
    unsafe {
        GetAsyncKeyState(VK_LBUTTON) < 0
            || GetAsyncKeyState(VK_RBUTTON) < 0
            || GetAsyncKeyState(VK_MBUTTON) < 0
    }
}

#[cfg(target_os = "macos")]
fn mouse_button_pressed() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceButtonState(state_id: u32, button: u32) -> bool;
    }

    const COMBINED_SESSION_STATE: u32 = 0;
    const LEFT_BUTTON: u32 = 0;
    const RIGHT_BUTTON: u32 = 1;
    const CENTER_BUTTON: u32 = 2;
    unsafe {
        CGEventSourceButtonState(COMBINED_SESSION_STATE, LEFT_BUTTON)
            || CGEventSourceButtonState(COMBINED_SESSION_STATE, RIGHT_BUTTON)
            || CGEventSourceButtonState(COMBINED_SESSION_STATE, CENTER_BUTTON)
    }
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn mouse_button_pressed() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn virtual_key_pressed(virtual_key: i32) -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(virtual_key: i32) -> i16;
    }

    unsafe { GetAsyncKeyState(virtual_key) < 0 }
}

#[cfg(target_os = "windows")]
fn quick_input_trigger_virtual_key(trigger_key: &str) -> Option<i32> {
    match trigger_key.trim().to_ascii_uppercase().as_str() {
        "0" => Some(0x30),
        "1" => Some(0x31),
        "2" => Some(0x32),
        "3" => Some(0x33),
        "4" => Some(0x34),
        "5" => Some(0x35),
        "6" => Some(0x36),
        "7" => Some(0x37),
        "8" => Some(0x38),
        "9" => Some(0x39),
        "A" => Some(0x41),
        "F" => Some(0x46),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
#[tauri::command]
fn is_alt_key_pressed() -> bool {
    const VK_MENU: i32 = 0x12;
    const VK_LMENU: i32 = 0xA4;
    const VK_RMENU: i32 = 0xA5;
    virtual_key_pressed(VK_MENU) || virtual_key_pressed(VK_LMENU) || virtual_key_pressed(VK_RMENU)
}

#[cfg(target_os = "windows")]
#[tauri::command]
fn is_quick_input_modifier_pressed(trigger_key: String) -> bool {
    is_alt_key_pressed()
        || quick_input_trigger_virtual_key(&trigger_key)
            .map(virtual_key_pressed)
            .unwrap_or(false)
}

#[cfg(target_os = "macos")]
#[tauri::command]
fn is_alt_key_pressed() -> bool {
    use core_graphics::event::CGEventFlags;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state_id: u32) -> CGEventFlags;
    }

    const COMBINED_SESSION_STATE: u32 = 0;
    unsafe {
        CGEventSourceFlagsState(COMBINED_SESSION_STATE).contains(CGEventFlags::CGEventFlagAlternate)
    }
}

#[cfg(target_os = "macos")]
#[tauri::command]
fn is_quick_input_modifier_pressed(_trigger_key: String) -> bool {
    is_alt_key_pressed()
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
#[tauri::command]
fn is_alt_key_pressed() -> bool {
    false
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
#[tauri::command]
fn is_quick_input_modifier_pressed(_trigger_key: String) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
fn watch_tray_menu_outside_click(window: tauri::WebviewWindow) {
    let generation = TRAY_MENU_WATCH_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(160));
        loop {
            if TRAY_MENU_WATCH_GENERATION.load(Ordering::SeqCst) != generation {
                break;
            }
            if !window.is_visible().unwrap_or(false) {
                break;
            }
            if mouse_button_pressed() && !cursor_inside_window(&window) {
                let _ = hide_tray_menu(window.clone());
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    });
}

fn should_dismiss_paste_queue_menu(
    menu_open: bool,
    mouse_pressed: bool,
    cursor_inside: bool,
) -> bool {
    menu_open && mouse_pressed && !cursor_inside
}

fn watch_paste_queue_menu_outside_click(app: tauri::AppHandle, generation: u64) {
    std::thread::spawn(move || loop {
        if PASTE_QUEUE_MENU_GENERATION.load(Ordering::SeqCst) != generation
            || !PASTE_QUEUE_MENU_OPEN.load(Ordering::SeqCst)
        {
            break;
        }
        let Some(window) = app.get_webview_window("pasteQueue") else {
            break;
        };
        if !window.is_visible().unwrap_or(false) {
            break;
        }
        if should_dismiss_paste_queue_menu(
            true,
            mouse_button_pressed(),
            cursor_inside_window(&window),
        ) {
            if PASTE_QUEUE_MENU_GENERATION.load(Ordering::SeqCst) == generation
                && PASTE_QUEUE_MENU_OPEN.swap(false, Ordering::SeqCst)
            {
                PASTE_QUEUE_MENU_GENERATION.fetch_add(1, Ordering::SeqCst);
                let _ = window.emit("paste-queue-dismiss-menu", ());
            }
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(12));
    });
}

#[derive(Clone, Copy, Serialize)]
struct PasteQueuePointerPosition {
    x: f64,
    y: f64,
    inside: bool,
}

fn paste_queue_pointer_position(
    window: &tauri::WebviewWindow,
) -> Option<(PasteQueuePointerPosition, (i32, i32, bool))> {
    let cursor = window.cursor_position().ok()?;
    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    let scale = window.scale_factor().ok()?;
    let physical_x = cursor.x - position.x as f64;
    let physical_y = cursor.y - position.y as f64;
    let inside = physical_x >= 0.0
        && physical_y >= 0.0
        && physical_x <= size.width as f64
        && physical_y <= size.height as f64;
    let payload = PasteQueuePointerPosition {
        x: physical_x / scale,
        y: physical_y / scale,
        inside,
    };
    let identity = if inside {
        (cursor.x.round() as i32, cursor.y.round() as i32, true)
    } else {
        (0, 0, false)
    };
    Some((payload, identity))
}

fn watch_paste_queue_pointer(app: tauri::AppHandle, generation: u64) {
    std::thread::spawn(move || {
        let mut last_position = None;
        let mut last_foreground_recorded_at = Instant::now()
            .checked_sub(std::time::Duration::from_millis(100))
            .unwrap_or_else(Instant::now);
        loop {
            if PASTE_QUEUE_POINTER_GENERATION.load(Ordering::SeqCst) != generation
                || !paste_queue::is_active()
            {
                break;
            }
            let Some(window) = app.get_webview_window("pasteQueue") else {
                break;
            };
            if !window.is_visible().unwrap_or(false) {
                break;
            }
            if let Some((payload, identity)) = paste_queue_pointer_position(&window) {
                if last_position != Some(identity) {
                    let _ = window.emit("paste-queue-pointer-position", payload);
                    last_position = Some(identity);
                }
            }
            if should_track_paste_queue_foreground_target(
                paste_queue::is_active(),
                main_surface_visible(),
            ) && last_foreground_recorded_at.elapsed() >= std::time::Duration::from_millis(100)
            {
                record_foreground_app_before_clipboard();
                last_foreground_recorded_at = Instant::now();
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        if let Some(window) = app.get_webview_window("pasteQueue") {
            let _ = window.emit(
                "paste-queue-pointer-position",
                PasteQueuePointerPosition {
                    x: -1.0,
                    y: -1.0,
                    inside: false,
                },
            );
        }
    });
}

fn should_track_paste_queue_foreground_target(active: bool, clipboard_visible: bool) -> bool {
    active && !clipboard_visible
}

fn should_capture_paste_queue_uia_focus(origin: PasteQueueRequestOrigin) -> bool {
    origin == PasteQueueRequestOrigin::QueueWindow
}

#[cfg(test)]
mod paste_queue_menu_tests {
    use super::{
        should_dismiss_paste_queue_menu, should_prepare_paste_queue_click_target,
        should_refresh_paste_queue_click_target, should_track_paste_queue_foreground_target,
        wait_for_empty_paste_queue_capture, PasteQueueRequestOrigin,
    };

    #[test]
    fn empty_queue_shortcut_waits_for_the_new_capture() {
        let mut waited = false;
        let result = wait_for_empty_paste_queue_capture(
            PasteQueueRequestOrigin::Shortcut,
            None,
            || Ok(None),
            || {
                waited = true;
                Ok(Some("new-item".to_string()))
            },
        );
        assert_eq!(result, Ok(()));
        assert!(waited);
    }

    #[test]
    fn existing_queue_item_and_queue_window_click_do_not_wait_for_capture() {
        assert_eq!(
            wait_for_empty_paste_queue_capture(
                PasteQueueRequestOrigin::Shortcut,
                None,
                || Ok(Some("first-item".to_string())),
                || panic!("existing FIFO head must not wait"),
            ),
            Ok(()),
        );
        assert_eq!(
            wait_for_empty_paste_queue_capture(
                PasteQueueRequestOrigin::QueueWindow,
                Some("selected-item"),
                || panic!("queue click must not inspect the head"),
                || panic!("queue click must not wait"),
            ),
            Ok(()),
        );
    }

    #[test]
    fn empty_queue_capture_failure_does_not_fall_through_to_paste() {
        assert_eq!(
            wait_for_empty_paste_queue_capture(
                PasteQueueRequestOrigin::Shortcut,
                None,
                || Ok(None),
                || Err("capture failed".to_string()),
            ),
            Err("capture failed".to_string()),
        );
    }

    #[test]
    fn only_an_outside_mouse_press_dismisses_an_open_menu() {
        assert!(should_dismiss_paste_queue_menu(true, true, false));
        assert!(!should_dismiss_paste_queue_menu(true, true, true));
        assert!(!should_dismiss_paste_queue_menu(true, false, false));
        assert!(!should_dismiss_paste_queue_menu(false, true, false));
    }

    #[test]
    fn every_queue_window_click_restores_the_previous_target() {
        assert!(should_prepare_paste_queue_click_target(
            PasteQueueRequestOrigin::QueueWindow,
            true,
        ));
        assert!(should_prepare_paste_queue_click_target(
            PasteQueueRequestOrigin::QueueWindow,
            false,
        ));
        assert!(!should_prepare_paste_queue_click_target(
            PasteQueueRequestOrigin::Shortcut,
            true,
        ));
    }

    #[test]
    fn queue_click_refreshes_the_target_when_the_main_panel_is_hidden() {
        assert!(should_refresh_paste_queue_click_target(
            PasteQueueRequestOrigin::QueueWindow,
            false,
        ));
        assert!(!should_refresh_paste_queue_click_target(
            PasteQueueRequestOrigin::QueueWindow,
            true,
        ));
        assert!(!should_refresh_paste_queue_click_target(
            PasteQueueRequestOrigin::Shortcut,
            false,
        ));
    }

    #[test]
    fn active_queue_tracks_external_foreground_while_main_panel_is_hidden() {
        assert!(should_track_paste_queue_foreground_target(true, false));
        assert!(!should_track_paste_queue_foreground_target(false, false));
        assert!(!should_track_paste_queue_foreground_target(true, true));
    }

    #[test]
    fn macos_native_onboarding_routes_settings_and_startup_without_webview() {
        assert_eq!(
            super::onboarding_route(true, false),
            super::OnboardingRoute::MacosNative
        );
        assert_eq!(
            super::onboarding_route(false, true),
            super::OnboardingRoute::WinUi
        );
        assert_eq!(
            super::onboarding_route(false, false),
            super::OnboardingRoute::WebView
        );
        let source = include_str!("main.rs");
        let show_fn = source
            .split("fn show_onboarding_window(")
            .nth(1)
            .and_then(|rest| {
                rest.split("#[tauri::command]\nfn open_onboarding_window")
                    .next()
            })
            .expect("show_onboarding_window body");
        assert!(
            show_fn.contains("native_panel::open_onboarding"),
            "show_onboarding_window must route macOS native mode to native_panel::open_onboarding"
        );
        let startup_section = source
            .rsplit("let show_panel_on_startup = should_show_panel_on_startup(")
            .next()
            .and_then(|rest| rest.split("if !local_acceptance_no_capture() {").next())
            .expect("startup onboarding section");
        assert!(
            startup_section.contains("if !config.onboarding_completed {"),
            "first-run startup must invoke onboarding without skipping macOS native mode"
        );
        assert!(
            !startup_section.contains("main_panel_mode::native()"),
            "first-run startup must not skip macOS native onboarding"
        );
    }

    #[test]
    fn winui_regression_restores_onboarding_and_main_panel_after_config_or_permission_guide() {
        assert!(super::should_restore_winui_after_permission_guide(true));
        assert!(!super::should_restore_winui_after_permission_guide(false));
        assert!(super::should_restore_winui_onboarding_on_config_close(
            true, true
        ));
        assert!(!super::should_restore_winui_onboarding_on_config_close(
            true, false
        ));
        assert!(!super::should_restore_winui_onboarding_on_config_close(
            false, true
        ));
    }

    #[test]
    fn winui_regression_paste_queue_click_captures_windows_uia_child_focus_before_paste() {
        assert!(super::should_capture_paste_queue_uia_focus(
            super::PasteQueueRequestOrigin::QueueWindow,
        ));
    }

    #[test]
    fn winui_regression_toggle_prioritizes_open_native_editor_and_syncs_scale_and_cleanup() {
        assert_eq!(
            super::resolve_toggle_editor_action(false, true),
            super::ToggleEditorAction::WinUiEditor
        );
        assert_eq!(
            super::resolve_toggle_editor_action(true, true),
            super::ToggleEditorAction::WebviewEditor
        );
        assert!(super::should_refresh_winui_layout_on_ui_scale_change(true));
        assert!(!super::should_refresh_winui_layout_on_ui_scale_change(
            false
        ));
        assert!(super::should_emit_history_reset_after_storage_cleanup(3));
        assert!(!super::should_emit_history_reset_after_storage_cleanup(0));
    }
}

fn preview_blur_state(app: &tauri::AppHandle) -> preview_focus::State {
    preview_focus::State {
        pinned: PREVIEW_PINNED.load(Ordering::SeqCst),
        keep_draft: MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst),
        close_on_clipboard_focus: WINUI_IMAGE_TEXT_PREVIEW.load(Ordering::SeqCst),
        cursor_inside_app: cursor_inside_app_windows(app),
        preview_foreground: app_window_is_foreground(app, "clipboardPreview", "preview blur guard"),
        clipboard_foreground: app_window_is_foreground(
            app,
            "clipboard",
            "preview blur guard clipboard",
        ),
        memory_monitor_active: memory_monitor_window_active(app),
        focus_handoff: now_millis() < PREVIEW_FOCUS_HANDOFF_UNTIL.load(Ordering::SeqCst),
    }
}

fn begin_preview_focus_handoff() {
    PREVIEW_FOCUS_HANDOFF_UNTIL.store(
        now_millis().saturating_add(PREVIEW_FOCUS_HANDOFF_MS),
        Ordering::SeqCst,
    );
}

/// 为非悬停预览及 WinUI 原生 OCR 窗口设置开窗失焦保护宽限期；悬停预览清零宽限期。
fn begin_preview_opening_grace(takes_focus: bool) {
    PREVIEW_IGNORE_BLUR_UNTIL.store(
        if takes_focus {
            now_millis().saturating_add(PREVIEW_OPENING_GRACE_MS)
        } else {
            0
        },
        Ordering::SeqCst,
    );
}

fn focus_preview_window(window: &tauri::WebviewWindow, context: &str) -> Result<(), String> {
    begin_preview_focus_handoff();
    if browser_preview::focus_under_cursor(window.app_handle())? {
        return Ok(());
    }
    focus_clipboard_window(window, context);
    window.set_focus().map_err(|err| err.to_string())?;
    AsRef::<tauri::Webview>::as_ref(window)
        .set_focus()
        .map_err(|err| err.to_string())
}

fn move_focus_to_clipboard(app: &tauri::AppHandle, context: &str) {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        begin_preview_focus_handoff();
        let _ = winui_panel::preview::focus();
        return;
    }
    #[cfg(target_os = "macos")]
    if native_panel::preview::active() {
        begin_preview_focus_handoff();
        let _ = native_panel::preview::focus(app);
        return;
    }
    if let Some(clipboard_window) = app.get_webview_window("clipboard") {
        if !is_native_window_foreground(&clipboard_window, context) {
            begin_preview_focus_handoff();
            focus_clipboard_window(&clipboard_window, context);
        }
    }
}

/// Window under the cursor, preview first because it floats above the clipboard.
fn cursor_focus_region(app: &tauri::AppHandle) -> Option<preview_focus::FocusTarget> {
    use preview_focus::FocusTarget;
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if winui_panel::preview::reader_cursor_inside() {
        return Some(FocusTarget::Preview);
    }
    if preview_window_visible(app)
        && app
            .get_webview_window("clipboardPreview")
            .is_some_and(|window| cursor_inside_window(&window))
    {
        return Some(FocusTarget::Preview);
    }
    #[cfg(target_os = "macos")]
    if native_panel::preview::active()
        && if main_panel_mode::native() {
            native_panel::queue_window::cursor_inside()
        } else {
            app.get_webview_window("pasteQueue").is_some_and(|window| {
                window.is_visible().unwrap_or(false) && cursor_inside_window(&window)
            })
        }
    {
        return None;
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if winui_panel::preview::queue_cursor_inside() {
        return None;
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if winui_panel::preview::cursor_inside() {
        return Some(FocusTarget::Clipboard);
    }
    #[cfg(target_os = "macos")]
    if native_panel::preview::cursor_inside() {
        return Some(FocusTarget::Clipboard);
    }
    if CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
        && app
            .get_webview_window("clipboard")
            .is_some_and(|window| cursor_inside_window(&window))
    {
        return Some(FocusTarget::Clipboard);
    }
    None
}

/// Another vPaste window (tag editor, text editor, settings, emoji picker...) is
/// in use; moving the cursor across the clipboard must not pull focus from it.
fn other_vpaste_window_focused(app: &tauri::AppHandle) -> bool {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() && winui_panel::other_native_window_foreground() {
        return true;
    }
    app.webview_windows().iter().any(|(label, window)| {
        label != "clipboard"
            && label != "clipboardPreview"
            && label != browser_preview::LABEL
            && window.is_visible().unwrap_or(false)
            && window.is_focused().unwrap_or(false)
    })
}

/// 判断光标进入主面板时 focus_watch 是否允许将焦点拉回主面板。
/// WinUI 图片文字识别窗在前台或刚打开交接期内，禁止 focus_watch 把焦点抢回主面板，避免瞬态失焦关闭识别窗。
fn focus_watch_clipboard_available(
    main_surface_visible: bool,
    clipboard_hiding: bool,
    winui_image_text_preview: bool,
    preview_foreground: bool,
    ocr_opening_or_handoff: bool,
) -> bool {
    main_surface_visible
        && !clipboard_hiding
        && !(winui_image_text_preview && (preview_foreground || ocr_opening_or_handoff))
}

fn focus_watch_state(app: &tauri::AppHandle) -> preview_focus::WatchState {
    let clipboard_foreground = app_window_is_foreground(app, "clipboard", "focus watch");
    let preview_foreground = app_window_is_foreground(app, "clipboardPreview", "focus watch");
    let now = now_millis();
    let ocr_opening_or_handoff = now < PREVIEW_FOCUS_HANDOFF_UNTIL.load(Ordering::SeqCst)
        || now < PREVIEW_IGNORE_BLUR_UNTIL.load(Ordering::SeqCst);
    preview_focus::WatchState {
        clipboard_available: focus_watch_clipboard_available(
            main_surface_visible(),
            CLIPBOARD_HIDING.load(Ordering::SeqCst),
            WINUI_IMAGE_TEXT_PREVIEW.load(Ordering::SeqCst),
            preview_foreground,
            ocr_opening_or_handoff,
        ) && !other_vpaste_window_focused(app),
        clipboard_foreground,
        preview_follows: preview_window_visible(app) && !PREVIEW_HOVER.load(Ordering::SeqCst),
        preview_foreground,
        vpaste_foreground: clipboard_foreground || preview_foreground,
    }
}

fn main_surface_visible() -> bool {
    #[cfg(target_os = "macos")]
    if native_panel::preview::active() {
        return true;
    }
    CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
}
fn focus_watch_needed() -> bool {
    main_surface_visible()
}

/// Lets keyboard focus follow the cursor: entering the clipboard always takes
/// focus back (from the preview, another app or nowhere); entering a Space or
/// pinned preview moves focus to it while vPaste is foreground. Polls the cursor
/// natively because a WebView in an unfocused window does not reliably receive
/// pointer-move events (notably WKWebView in a non-key window on macOS).
fn ensure_focus_watch(app: &tauri::AppHandle) {
    use preview_focus::{Eligibility, FocusTarget, FocusWatch};
    if FOCUS_WATCH_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let mut watch = FocusWatch::new(cursor_focus_region(&app));
        loop {
            std::thread::sleep(std::time::Duration::from_millis(FOCUS_WATCH_INTERVAL_MS));
            if !focus_watch_needed() {
                FOCUS_WATCH_RUNNING.store(false, Ordering::SeqCst);
                // A show that raced with this exit found the flag still set; keep running for it.
                if focus_watch_needed() && !FOCUS_WATCH_RUNNING.swap(true, Ordering::SeqCst) {
                    watch = FocusWatch::new(cursor_focus_region(&app));
                    continue;
                }
                return;
            }
            let Some(target) = watch.pending(cursor_focus_region(&app)) else {
                continue;
            };
            #[cfg(all(target_os = "windows", feature = "winui"))]
            if main_panel_mode::winui() && (winui_panel::dragging() || winui_panel::modal_active())
            {
                continue;
            }
            let eligibility = preview_focus::eligibility(target, focus_watch_state(&app));
            watch.resolve(eligibility);
            if eligibility != Eligibility::Ready {
                continue;
            }
            match target {
                FocusTarget::Clipboard => {
                    #[cfg(all(target_os = "windows", feature = "winui"))]
                    if main_panel_mode::winui() {
                        begin_preview_focus_handoff();
                        let _ = winui_panel::preview::focus();
                        continue;
                    }
                    #[cfg(target_os = "macos")]
                    if native_panel::preview::active() {
                        begin_preview_focus_handoff();
                        let _ = native_panel::preview::focus(&app);
                        continue;
                    }
                    if let Some(clipboard_window) = app.get_webview_window("clipboard") {
                        begin_preview_focus_handoff();
                        activate_from_background(
                            &clipboard_window,
                            "clipboard focus follows cursor",
                        );
                        focus_clipboard_window(&clipboard_window, "clipboard focus follows cursor");
                    }
                }
                FocusTarget::Preview => {
                    #[cfg(all(target_os = "windows", feature = "winui"))]
                    if winui_panel::preview::reader_visible() {
                        begin_preview_focus_handoff();
                        winui_panel::preview::focus_reader();
                        continue;
                    }
                    if let Some(preview_window) = app.get_webview_window("clipboardPreview") {
                        if let Err(err) =
                            focus_preview_window(&preview_window, "preview focus follows cursor")
                        {
                            error!("Failed to focus preview under cursor: {err}");
                        }
                    }
                }
            }
        }
    });
}

/// Windows refuses SetForegroundWindow from a background process; attaching to
/// the foreground thread's input lets the clipboard take focus back from another app.
#[cfg(target_os = "windows")]
fn activate_from_background(window: &tauri::WebviewWindow, context: &str) {
    use std::ffi::c_void;

    type Hwnd = *mut c_void;

    #[link(name = "user32")]
    extern "system" {
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, attach: i32) -> i32;
        fn GetCurrentThreadId() -> u32;
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
    }

    let window_clone = window.clone();
    let context = context.to_string();
    let _ = window.run_on_main_thread(move || unsafe {
        let foreground = GetForegroundWindow();
        let mut process_id = 0_u32;
        let foreground_thread = if foreground.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, &mut process_id)
        };
        let current_thread = GetCurrentThreadId();
        let attached = foreground_thread != 0
            && process_id != std::process::id()
            && foreground_thread != current_thread
            && AttachThreadInput(current_thread, foreground_thread, 1) != 0;
        activate_native_window(&window_clone, &context);
        if attached {
            let _ = AttachThreadInput(current_thread, foreground_thread, 0);
        }
    });
}

/// macOS activation (`activateIgnoringOtherApps`) already works from the background.
#[cfg(not(target_os = "windows"))]
fn activate_from_background(_window: &tauri::WebviewWindow, _context: &str) {}

fn handle_main_panel_focus_lost(app: tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    if native_panel::onboarding::active() {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(35));
        #[cfg(target_os = "macos")]
        if main_panel_mode::native() && native_panel::queue_window::confirming() {
            return;
        }
        if tab_editor_window_active(&app)
            || text_editor_window_active(&app)
            || memory_monitor_window_active(&app)
            || native_auxiliary_window_active()
        {
            return;
        }
        if preview_window_visible(&app) {
            let pinned = PREVIEW_PINNED.load(Ordering::SeqCst);
            let preview_foreground =
                app_window_is_foreground(&app, "clipboardPreview", "clipboard blur preview guard");
            let clipboard_foreground =
                app_window_is_foreground(&app, "clipboard", "clipboard blur self guard");
            let cursor_inside_app = cursor_inside_app_windows(&app);
            if pinned || preview_foreground || clipboard_foreground || cursor_inside_app {
                return;
            }
            hide_preview_and_clipboard(&app, "clipboard blur outside app");
            return;
        }
        #[cfg(target_os = "macos")]
        if native_panel::preview::active() {
            if !native_panel::is_key_window() {
                hide_preview_and_clipboard(&app, "native main blur outside app");
            }
            return;
        }
        if let Some(window) = app.get_webview_window("clipboard") {
            let tauri_focused = window.is_focused().unwrap_or(false);
            let native_foreground = is_native_window_foreground(&window, "focus-loss hide guard");
            let tab_editor_active =
                tab_editor_window_active(&app) || memory_monitor_window_active(&app);
            if CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
                && !tauri_focused
                && !native_foreground
                && !tab_editor_active
            {
                hide_clipboard_window(&window);
            }
        }
    });
}

fn handle_preview_focus_lost(app: tauri::AppHandle) {
    use preview_focus::{Action, Phase};
    let generation = PREVIEW_WINDOW_GENERATION.load(Ordering::SeqCst);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(35));
        if PREVIEW_WINDOW_GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }

        let mut action = preview_focus::decide(
            preview_blur_state(&app),
            Phase::Initial {
                opening_grace: now_millis() < PREVIEW_IGNORE_BLUR_UNTIL.load(Ordering::SeqCst),
            },
        );
        if action == Action::Recheck {
            std::thread::sleep(std::time::Duration::from_millis(120));
            if PREVIEW_WINDOW_GENERATION.load(Ordering::SeqCst) != generation
                || !preview_window_visible(&app)
            {
                return;
            }
            action = preview_focus::decide(preview_blur_state(&app), Phase::GraceRecheck);
        }
        match action {
            Action::Keep | Action::Recheck => {}
            Action::HidePreview => {
                let _ = retain_preview_window(&app);
                move_focus_to_clipboard(&app, "preview blur to clipboard");
            }
            Action::HideBoth => hide_preview_and_clipboard(&app, "preview blur outside app"),
        }
    });
}

fn preview_size_for_image(width: u32, height: u32, bounds: ScreenBounds) -> PreviewWindowSize {
    let max_width = (bounds.width * 0.86).max(240.0);
    let max_height = (bounds.height * 0.84).max(180.0);
    let min_width = PREVIEW_IMAGE_MIN_WIDTH.min(max_width);
    let min_height = PREVIEW_IMAGE_MIN_HEIGHT.min(max_height);
    let image_width = width as f64;
    let image_height = height as f64;
    let upscale = if image_width > 0.0 && image_height > 0.0 {
        (360.0 / image_width)
            .min(280.0 / image_height)
            .clamp(1.0, 2.2)
    } else {
        1.0
    };
    let natural_width = image_width * upscale + PREVIEW_IMAGE_PADDING;
    let natural_height = image_height * upscale + PREVIEW_IMAGE_PADDING;
    let scale = (max_width / natural_width)
        .min(max_height / natural_height)
        .min(1.0);
    PreviewWindowSize {
        width: (natural_width * scale).clamp(min_width, max_width).round(),
        height: (natural_height * scale)
            .clamp(min_height, max_height)
            .round(),
    }
}

fn preview_window_size(
    item_type: &str,
    content: &str,
    preview_content: &str,
    preview_asset_path: &str,
    rich_html: &str,
    bounds: ScreenBounds,
) -> PreviewWindowSize {
    if item_type == "Image" {
        let path = if preview_content.is_empty() {
            content
        } else {
            preview_content
        };
        if let Ok((width, height)) = (!preview_asset_path.is_empty())
            .then(|| image::image_dimensions(preview_asset_path).map_err(|err| err.to_string()))
            .unwrap_or_else(|| Err("no preview asset".to_string()))
            .or_else(|_| image_dimensions_secure(path))
            .or_else(|_| image::image_dimensions(path).map_err(|err| err.to_string()))
        {
            return preview_size_for_image(width, height, bounds);
        }
        return PreviewWindowSize {
            width: 900.0_f64.min(bounds.width * 0.82).round(),
            height: 680.0_f64.min(bounds.height * 0.82).round(),
        };
    }

    if item_type == "File" {
        if let Ok(info) = build_file_preview_info(content.to_string()) {
            if info.kind == "pdf-preview" {
                return PreviewWindowSize {
                    width: (bounds.width * 0.8).round(),
                    height: (bounds.height * 0.8).round(),
                };
            }
            if info.kind == "text-preview" {
                return PreviewWindowSize {
                    width: PREVIEW_WINDOW_WIDTH.min(bounds.width * 0.8).round(),
                    height: PREVIEW_WINDOW_HEIGHT.min(bounds.height * 0.8).round(),
                };
            }
            if info.kind == "single-preview" && !info.preview_path.is_empty() {
                if let Ok((width, height)) = image::image_dimensions(&info.preview_path) {
                    let mut size = preview_size_for_image(width, height, bounds);
                    size.height = (size.height + 54.0).min(bounds.height * 0.8).round();
                    return size;
                }
            }
        }
    }

    if item_type == "Color" {
        return PreviewWindowSize {
            width: 460.0,
            height: 360.0,
        };
    }

    if item_type == "Link" {
        return PreviewWindowSize {
            width: 980.0_f64.min(bounds.width * 0.84).round(),
            height: 700.0_f64.min(bounds.height * 0.84).round(),
        };
    }

    if !rich_html.trim().is_empty() {
        return PreviewWindowSize {
            width: 840.0_f64.min(bounds.width * 0.8).round(),
            height: 620.0_f64.min(bounds.height * 0.8).round(),
        };
    }

    PreviewWindowSize {
        width: PREVIEW_WINDOW_WIDTH.min(bounds.width * 0.8).round(),
        height: PREVIEW_WINDOW_HEIGHT.min(bounds.height * 0.8).round(),
    }
}

fn image_text_preview_source(hash: &str) -> String {
    clipboard::db::db()
        .query_row(
            "SELECT content FROM clipboard WHERE hash = ?1 AND item_type = 'Image'",
            [hash],
            |row| row.get(0),
        )
        .unwrap_or_default()
}

fn centered_preview_position(
    bounds: ScreenBounds,
    size: PreviewWindowSize,
) -> LogicalPosition<f64> {
    LogicalPosition {
        x: bounds.x + (bounds.width - size.width) / 2.0,
        y: bounds.y + (bounds.height - size.height) / 2.0,
    }
}

#[cfg(test)]
mod image_text_preview_tests {
    use super::*;

    #[test]
    fn comparison_uses_the_original_image_path_and_keeps_missing_images_safe() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().into_owned());
        config::save(config::Config::default());
        clipboard::db::init();
        clipboard::db::db()
            .execute_batch(
                "INSERT INTO clipboard(hash,time,content,preview_content,item_type)
                 VALUES('image',1,'original.png','thumbnail.png','Image'),
                       ('text',2,'not an image','text-preview','Text');",
            )
            .unwrap();
        assert_eq!(image_text_preview_source("image"), "original.png");
        assert!(image_text_preview_source("text").is_empty());
        assert!(image_text_preview_source("deleted").is_empty());
    }

    #[test]
    fn image_text_uses_text_preview_dimensions_and_centers_within_the_screen() {
        for bounds in [
            ScreenBounds {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
                scale_factor: 1.0,
            },
            ScreenBounds {
                x: -1280.0,
                y: -200.0,
                width: 1280.0,
                height: 720.0,
                scale_factor: 1.5,
            },
            ScreenBounds {
                x: 0.0,
                y: 0.0,
                width: 480.0,
                height: 320.0,
                scale_factor: 2.0,
            },
        ] {
            let size = preview_window_size("ImageText", "image-hash", "", "", "", bounds);
            let position = centered_preview_position(bounds, size);
            assert!(size.width <= bounds.width * 0.8);
            assert!(size.height <= bounds.height * 0.8);
            assert_eq!(position.x + size.width / 2.0, bounds.x + bounds.width / 2.0);
            assert_eq!(
                position.y + size.height / 2.0,
                bounds.y + bounds.height / 2.0
            );
        }
    }
}

fn preview_position_avoiding_clipboard(
    app: &tauri::AppHandle,
    bounds: ScreenBounds,
    size: PreviewWindowSize,
) -> LogicalPosition<f64> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if let Some(surface) = winui_panel::preview::surface() {
        return centered_preview_position(surface.preview_area(PREVIEW_CLIPBOARD_GAP), size);
    }
    #[cfg(target_os = "macos")]
    if let Some(surface) = native_panel::preview::surface() {
        let area = surface.preview_area(PREVIEW_CLIPBOARD_GAP);
        return centered_preview_position(area, size);
    }
    let fallback = centered_preview_position(bounds, size);

    let Some(clipboard_window) = app.get_webview_window("clipboard") else {
        return fallback;
    };
    if !CLIPBOARD_VISIBLE.load(Ordering::SeqCst) {
        return fallback;
    }

    let Ok(clipboard_position) = clipboard_window.outer_position() else {
        return fallback;
    };
    let Ok(scale_factor) = clipboard_window.scale_factor() else {
        return fallback;
    };

    let clipboard_top = clipboard_position.y as f64 / scale_factor;
    let available_height = (clipboard_top - bounds.y - PREVIEW_CLIPBOARD_GAP).max(0.0);
    let x = (bounds.x + (bounds.width - size.width) / 2.0)
        .clamp(bounds.x, bounds.x + (bounds.width - size.width).max(0.0));

    if available_height >= size.height {
        LogicalPosition {
            x,
            y: bounds.y + (available_height - size.height) / 2.0,
        }
    } else {
        LogicalPosition {
            x,
            y: bounds.y + PREVIEW_CLIPBOARD_GAP,
        }
    }
}

fn preview_bounds_avoiding_clipboard(app: &tauri::AppHandle, bounds: ScreenBounds) -> ScreenBounds {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if let Some(surface) = winui_panel::preview::surface() {
        return surface.preview_area(PREVIEW_CLIPBOARD_GAP);
    }
    #[cfg(target_os = "macos")]
    if let Some(surface) = native_panel::preview::surface() {
        return surface.preview_area(PREVIEW_CLIPBOARD_GAP);
    }
    let Some(clipboard_window) = app.get_webview_window("clipboard") else {
        return bounds;
    };
    if !CLIPBOARD_VISIBLE.load(Ordering::SeqCst) {
        return bounds;
    }

    let Ok(clipboard_position) = clipboard_window.outer_position() else {
        return bounds;
    };
    let Ok(scale_factor) = clipboard_window.scale_factor() else {
        return bounds;
    };

    let clipboard_top = clipboard_position.y as f64 / scale_factor;
    let available_height = (clipboard_top - bounds.y - PREVIEW_CLIPBOARD_GAP).max(0.0);
    if available_height <= 0.0 {
        return bounds;
    }

    ScreenBounds {
        height: available_height.min(bounds.height),
        ..bounds
    }
}

fn cancel_preview_content() -> u64 {
    let mut pending = PREVIEW_PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let closed = PREVIEW_REQUESTS.cancel();
    *pending = None;
    closed
}

fn clear_preview_content(window: &tauri::WebviewWindow) -> u64 {
    let closed = cancel_preview_content();
    browser_preview::clear(window.app_handle());
    let _ = window.emit("preview-clear", ());
    closed
}

#[cfg(target_os = "windows")]
fn set_preview_rect(
    window: &tauri::WebviewWindow,
    rect: PreviewRect,
    scale: f64,
) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
    let handle = window.hwnd().map_err(|err| err.to_string())?;
    let before_scale = window.scale_factor().unwrap_or(scale);
    let apply_once = || -> Result<(), String> {
        // SetWindowPos sizes the outer frame; our target sizes the WebView client area.
        let outer = window.outer_size().map_err(|err| err.to_string())?;
        let inner = window.inner_size().map_err(|err| err.to_string())?;
        let position = tauri::PhysicalPosition::new(
            (rect.x * scale).round() as i32,
            (rect.y * scale).round() as i32,
        );
        // The WinUI fallback now has a system frame. Keep its client attached to
        // the same anchor instead of introducing a jump by the frame inset.
        let position = if main_panel_mode::winui() {
            clipboard_window_outer_position(window, position)?
        } else {
            position
        };
        unsafe {
            SetWindowPos(
                HWND(handle.0 as _),
                HWND::default(),
                position.x,
                position.y,
                (rect.width * scale).round() as i32
                    + outer.width.saturating_sub(inner.width) as i32,
                (rect.height * scale).round() as i32
                    + outer.height.saturating_sub(inner.height) as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
        .map_err(|err| err.to_string())
    };
    apply_once()?;
    // 跨不同 DPI 屏幕首次定位时，SetWindowPos 会同步触发 Tao 的 WM_DPICHANGED 并应用系统建议矩形；
    // 在新 DPI 与边框厚度生效后补写一次目标矩形，避免预览窗被二次缩放或发生外框偏移。
    let after_scale = window.scale_factor().unwrap_or(scale);
    if needs_cross_dpi_reposition(before_scale, scale)
        || needs_cross_dpi_reposition(before_scale, after_scale)
    {
        apply_once()?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn set_preview_rect(
    window: &tauri::WebviewWindow,
    rect: PreviewRect,
    _scale: f64,
) -> Result<(), String> {
    use cocoa::appkit::NSWindow;
    use cocoa::base::{id, YES};
    use cocoa::foundation::{NSPoint, NSRect, NSSize};
    // Called on the AppKit main thread. Keep Tao's screen coordinate conversion,
    // including mixed-DPI monitors, by applying the delta to the current NSRect.
    let position = window
        .outer_position()
        .map_err(|err| err.to_string())?
        .to_logical::<f64>(window.scale_factor().map_err(|err| err.to_string())?);
    let native = window.ns_window().map_err(|err| err.to_string())? as id;
    unsafe {
        let frame = native.frame();
        native.setFrame_display_(
            NSRect::new(
                NSPoint::new(
                    frame.origin.x + rect.x - position.x,
                    frame.origin.y + position.y - rect.y + frame.size.height - rect.height,
                ),
                NSSize::new(rect.width, rect.height),
            ),
            YES,
        );
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn set_preview_rect(
    window: &tauri::WebviewWindow,
    rect: PreviewRect,
    scale: f64,
) -> Result<(), String> {
    set_window_position_for_scale(window, rect.x, rect.y, scale)?;
    set_window_size_for_scale(window, rect.width, rect.height, scale)
}

fn current_preview_rect(window: &tauri::WebviewWindow, scale: f64) -> Result<PreviewRect, String> {
    #[cfg(target_os = "windows")]
    let position = if main_panel_mode::winui() {
        window.inner_position()
    } else {
        window.outer_position()
    };
    #[cfg(not(target_os = "windows"))]
    let position = window.outer_position();
    let position = position
        .map_err(|err| err.to_string())?
        .to_logical::<f64>(scale);
    let size = window
        .inner_size()
        .map_err(|err| err.to_string())?
        .to_logical::<f64>(scale);
    Ok(PreviewRect {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    })
}

fn animate_preview_rect(
    window: tauri::WebviewWindow,
    prepared: &PreparedPreview,
    from: PreviewRect,
    duration_ms: u64,
    easing: [f64; 4],
) {
    let request = prepared.payload.request_id;
    let target = prepared.rect;
    let scale = prepared.scale_factor;
    std::thread::spawn(move || {
        let started = Instant::now();
        let duration = std::time::Duration::from_millis(duration_ms.clamp(1, 320));
        let mut frames = 0;
        let mut longest_frame = std::time::Duration::ZERO;
        while PREVIEW_REQUESTS.current(request) {
            let progress = (started.elapsed().as_secs_f64() / duration.as_secs_f64()).min(1.0);
            let rect = from.interpolate(target, preview_motion::eased_progress(progress, easing));
            let update_window = window.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let frame_started = Instant::now();
            // One frame in flight, with the version check at the actual native write.
            if window
                .run_on_main_thread(move || {
                    let result = if PREVIEW_REQUESTS.current(request) {
                        set_preview_rect(&update_window, rect, scale)
                    } else {
                        Ok(())
                    };
                    let _ = tx.send(result);
                })
                .is_err()
            {
                return;
            }
            match rx.recv() {
                Ok(Ok(())) => {}
                failure => {
                    error!("Failed to animate preview rectangle: {:?}", failure);
                    return;
                }
            }
            longest_frame = longest_frame.max(frame_started.elapsed());
            frames += 1;
            if progress >= 1.0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(
                CLIPBOARD_ANIMATION_FRAME_MS,
            ));
        }
        log::debug!("Preview geometry request={request}, frames={frames}, elapsed_ms={}, longest_frame_ms={}",
            started.elapsed().as_millis(), longest_frame.as_millis());
    });
}

#[tauri::command]
fn pending_preview_item() -> Option<PreviewPayload> {
    PREVIEW_PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .filter(|pending| PREVIEW_REQUESTS.current(pending.payload.request_id))
        .map(|pending| pending.payload.clone())
}

#[tauri::command]
fn commit_preview_window(
    app: tauri::AppHandle,
    request_id: u64,
    reduced_motion: bool,
    duration_ms: u64,
    easing: [f64; 4],
) -> Result<bool, String> {
    let prepared = {
        let mut pending = PREVIEW_PENDING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !PREVIEW_REQUESTS.current(request_id)
            || pending
                .as_ref()
                .is_none_or(|pending| pending.payload.request_id != request_id)
        {
            return Ok(false);
        }
        pending.take().unwrap()
    };
    let render_wait_ms = prepared
        .started
        .elapsed()
        .as_millis()
        .saturating_sub(prepared.window_ready_ms + prepared.prepare_ms);
    let commit_started = Instant::now();
    let Some(window) = app.get_webview_window("clipboardPreview") else {
        return Ok(false);
    };
    if !auxiliary_windows::is_open(&window) || !PREVIEW_REQUESTS.current(request_id) {
        return Ok(false);
    }
    let visible = window.is_visible().unwrap_or(false);
    if !preview_request_allowed(prepared.mode, visible || PREVIEW_REQUESTS.active()) {
        return Ok(false);
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let (native_reader_handoff, native_reader_rect) = if main_panel_mode::winui() {
        let Some(handoff) = winui_panel::preview::reader_handoff(request_id) else {
            return Ok(false);
        };
        handoff
    } else {
        (false, None)
    };
    let cursor_in_preview = cursor_physical_position().is_some_and(|cursor| {
        let rect = prepared.rect;
        preview_focus::rect_contains_point(
            (rect.x, rect.y, rect.width, rect.height),
            prepared.scale_factor,
            (cursor.x, cursor.y),
        )
    });
    browser_preview::prepare(
        &app,
        request_id,
        (prepared.payload.item_type == "Link").then_some(prepared.payload.content.as_str()),
    );
    let focus_target = preview_focus::commit_focus_target(
        prepared.mode.takes_focus(),
        cursor_in_preview,
        prepared.payload.item_type == "ImageText",
    );
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let focus_target = focus_target.or_else(|| {
        (native_reader_handoff && prepared.mode != PreviewMode::Hover)
            .then_some(preview_focus::FocusTarget::Preview)
    });
    let from = current_preview_rect(&window, prepared.scale_factor)?;
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let from = native_reader_rect.map_or(from, |rect| PreviewRect {
        x: f64::from(rect.left) / prepared.scale_factor,
        y: f64::from(rect.top) / prepared.scale_factor,
        width: f64::from(rect.right - rect.left) / prepared.scale_factor,
        height: f64::from(rect.bottom - rect.top) / prepared.scale_factor,
    });
    let continuous = visible;
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let continuous = continuous || native_reader_rect.is_some();
    let animated = continuous
        && !reduced_motion
        && !system_reduces_motion()
        && !from.near(prepared.rect)
        && easing.iter().all(|value| value.is_finite());
    if !animated {
        set_preview_rect(&window, prepared.rect, prepared.scale_factor)?;
    } else if !visible {
        set_preview_rect(&window, from, prepared.scale_factor)?;
    }
    if prepared.payload.native_toolbar {
        // The shared window can switch between a regular preview and the OCR
        // editor without being destroyed. Restore the appropriate Z-order.
        let topmost = prepared.payload.item_type != "ImageText";
        if window.is_always_on_top().unwrap_or(!topmost) != topmost {
            window
                .set_always_on_top(topmost)
                .map_err(|err| err.to_string())?;
        }
    }
    if prepared.payload.protect_image_text_draft {
        window
            .set_always_on_top(false)
            .map_err(|err| err.to_string())?;
    }
    if !visible {
        window
            .set_focusable(focus_target == Some(preview_focus::FocusTarget::Preview))
            .map_err(|err| err.to_string())?;
        window.show().map_err(|err| err.to_string())?;
        window.set_focusable(true).map_err(|err| err.to_string())?;
        // On macOS this API queues a floating-level write after our native
        // level, putting the preview below the main panel (101).
        #[cfg(not(target_os = "macos"))]
        if !prepared.payload.native_toolbar {
            let _ = window.set_always_on_top(true);
        }
    }
    MACOS_IMAGE_TEXT_DRAFT_PROTECTED
        .store(prepared.payload.protect_image_text_draft, Ordering::SeqCst);
    // Keep the native content visible until the ready shared window is mapped.
    // A stale shared commit must not retire a newer native selection.
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        winui_panel::preview::retire_reader(request_id);
    }
    if animated {
        animate_preview_rect(window.clone(), &prepared, from, duration_ms, easing);
    }
    #[cfg(target_os = "macos")]
    native_panel::preview::set_pdf_window(prepared.is_pdf.then_some(&window));
    // Restore the native level for first show and visible-window reuse alike.
    #[cfg(target_os = "macos")]
    if !prepared.payload.protect_image_text_draft {
        let level = 102;
        #[cfg(debug_assertions)]
        let level = if native_panel::preview::active() {
            104
        } else {
            level
        };
        set_macos_window_level(&window, level);
        #[cfg(debug_assertions)]
        if let Some(browser) = app.get_webview_window(browser_preview::LABEL) {
            set_macos_window_level(&browser, level);
        }
    }
    match focus_target {
        Some(preview_focus::FocusTarget::Preview) => {
            focus_preview_window(&window, "preview show under cursor")?
        }
        Some(preview_focus::FocusTarget::Clipboard) => {
            move_focus_to_clipboard(&app, "preview show keeps clipboard focus")
        }
        None => {}
    }
    #[cfg(all(debug_assertions, target_os = "macos"))]
    if native_panel::preview::active() && std::env::args().any(|arg| arg == "--native-panel-check")
    {
        eprintln!(
            "[native-preview] mode={:?} direction={} rect={:?} main={:?} visible={} mainKey={} animated={} reduced={}",
            prepared.mode,
            prepared.payload.navigation_direction,
            prepared.rect,
            native_panel::preview::surface().map(|surface| surface.rect),
            window.is_visible().unwrap_or(false),
            native_panel::is_key_window(),
            animated,
            reduced_motion || system_reduces_motion()
        );
    }
    info!(
        "preview timing: request={} first_show={} window_ready_ms={} prepare_ms={} render_wait_ms={} commit_ms={} total_ms={}",
        request_id,
        !visible,
        prepared.window_ready_ms,
        prepared.prepare_ms,
        render_wait_ms,
        commit_started.elapsed().as_millis(),
        prepared.started.elapsed().as_millis()
    );
    Ok(true)
}

fn preview_origin_current(native_request: Option<u64>) -> bool {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    {
        return native_request.is_none_or(winui_panel::preview::current);
    }
    #[cfg(target_os = "macos")]
    {
        native_request.is_none_or(native_panel::preview::current)
    }
    #[cfg(not(any(target_os = "macos", all(target_os = "windows", feature = "winui"))))]
    {
        let _ = native_request;
        true
    }
}

#[tauri::command]
async fn show_preview_window(
    app: tauri::AppHandle,
    item_type: String,
    content: String,
    preview_content: String,
    text_content: String,
    rich_html: String,
    app_source: String,
    mode: Option<PreviewMode>,
    hover_request: Option<u64>,
    navigation_direction: Option<i8>,
    rich_resources: Option<Vec<rich_card_assets::RichImageResource>>,
    history_hash: Option<String>,
    text_truncated: Option<bool>,
) -> Result<(), String> {
    prepare_preview_window(
        app,
        item_type,
        content,
        preview_content,
        text_content,
        rich_html,
        app_source,
        mode,
        hover_request,
        navigation_direction,
        rich_resources,
        history_hash,
        text_truncated,
        None,
    )
    .await
}

async fn prepare_preview_window(
    app: tauri::AppHandle,
    item_type: String,
    content: String,
    preview_content: String,
    text_content: String,
    rich_html: String,
    app_source: String,
    mode: Option<PreviewMode>,
    hover_request: Option<u64>,
    navigation_direction: Option<i8>,
    rich_resources: Option<Vec<rich_card_assets::RichImageResource>>,
    history_hash: Option<String>,
    text_truncated: Option<bool>,
    native_request: Option<u64>,
) -> Result<(), String> {
    let started = Instant::now();
    let mode = mode.unwrap_or_default();
    let image_text = item_type == "ImageText";
    let native_toolbar = cfg!(target_os = "windows") && main_panel_mode::winui();
    let protect_image_text_draft = cfg!(target_os = "macos") && image_text;
    if mode == PreviewMode::Hover {
        let navigation_foreground =
            app_window_is_foreground(&app, "clipboard", "hover preview native guard")
                || ["clipboard", "clipboardPreview"].iter().any(|label| {
                    (*label == "clipboard" || PREVIEW_HOVER.load(Ordering::SeqCst))
                        && app.get_webview_window(label).is_some_and(|window| {
                            window.is_focused().unwrap_or(false)
                                || is_native_window_foreground(
                                    &window,
                                    "hover preview foreground guard",
                                )
                        })
                });
        if !main_surface_visible()
            || !navigation_foreground
            || !matches!(item_type.as_str(), "Text" | "TextFile" | "Image" | "Link")
            || hover_request.unwrap_or(0) < PREVIEW_HOVER_REQUEST.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        PREVIEW_HOVER_REQUEST.fetch_max(hover_request.unwrap_or(0), Ordering::SeqCst);
    }
    if !preview_request_allowed(
        mode,
        preview_window_visible(&app) || PREVIEW_REQUESTS.active(),
    ) {
        return Ok(());
    }
    let request_id = {
        let mut pending = PREVIEW_PENDING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !preview_origin_current(native_request)
            || MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        PREVIEW_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
        let request_id = PREVIEW_REQUESTS.begin();
        *pending = None;
        PREVIEW_HOVER.store(mode == PreviewMode::Hover, Ordering::SeqCst);
        if mode == PreviewMode::Manual {
            PREVIEW_HOVER_REQUEST.fetch_add(1, Ordering::SeqCst);
            // The WinUI OCR editor protects its draft without starting pinned.
            WINUI_IMAGE_TEXT_PREVIEW.store(image_text && native_toolbar, Ordering::SeqCst);
            PREVIEW_PINNED.store(
                image_text && !native_toolbar && !protect_image_text_draft,
                Ordering::SeqCst,
            );
        }
        request_id
    };
    let window =
        auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::ClipboardPreview).await?;
    let window_ready_ms = started.elapsed().as_millis();
    if !PREVIEW_REQUESTS.current(request_id) || !preview_origin_current(native_request) {
        #[cfg(all(target_os = "windows", feature = "winui"))]
        if main_panel_mode::winui() {
            if let Some(closed) = PREVIEW_REQUESTS.inactive_version() {
                winui_panel::preview::release_closed_renderer(&app, window, closed);
            }
        }
        return Ok(());
    }
    let prepare_started = Instant::now();
    let bounds = clipboard_screen_bounds(&app, &window);
    let preview_bounds = if image_text {
        bounds
    } else {
        preview_bounds_avoiding_clipboard(&app, bounds)
    };
    let native_layout = native_request.is_some() && !image_text;
    if native_layout && (preview_bounds.width <= 0.0 || preview_bounds.height <= 0.0) {
        return Err("No screen space is available above the main panel".into());
    }
    let (payload, size, is_pdf_preview) = tauri::async_runtime::spawn_blocking(move || {
        let (
            item_type,
            content,
            preview_content,
            text_content,
            rich_html,
            rich_resources,
            app_source,
            text_truncated,
            has_rich_format,
        ) = if let Some(hash) = history_hash {
            let (item, render, has_rich_format) = clipboard::history_preview_payload(&hash, mode)?;
            let (text, truncated) = if item.item_type == clipboard::item::ItemType::TextFile {
                let preview = clipboard::plain_text_preview(&hash)?;
                (preview.text, preview.truncated)
            } else {
                (item.text_content, false)
            };
            let render = render.unwrap_or_default();
            (
                item.item_type.to_string(),
                item.content,
                item.preview_content,
                text,
                render.html,
                Some(render.resources),
                item.app_source,
                truncated,
                has_rich_format,
            )
        } else {
            let has_rich_format = !rich_html.trim().is_empty();
            (
                item_type,
                content,
                preview_content,
                text_content,
                rich_html,
                rich_resources,
                app_source,
                text_truncated.unwrap_or(false),
                has_rich_format,
            )
        };
        let preview_content = if item_type == "ImageText" {
            image_text_preview_source(&content)
        } else {
            preview_content
        };
        let source_image_path = if content.is_empty() {
            &preview_content
        } else {
            &content
        };
        let preview_asset_path = if item_type == "Image" {
            image_preview_asset_path(source_image_path).unwrap_or_default()
        } else {
            String::new()
        };
        let mut size = preview_window_size(
            &item_type,
            &content,
            &preview_content,
            &preview_asset_path,
            &rich_html,
            preview_bounds,
        );
        if native_layout {
            let fit = (preview_bounds.width / size.width)
                .min(preview_bounds.height / size.height)
                .min(1.0);
            size.width *= fit;
            size.height *= fit;
        }
        let is_pdf_preview = item_type == "File"
            && build_file_preview_info(content.clone())
                .is_ok_and(|info| info.kind == "pdf-preview");
        Ok::<_, String>((
            PreviewPayload {
                text_truncated,
                request_id,
                navigation_direction: navigation_direction.unwrap_or(0).clamp(-1, 1),
                hover: mode == PreviewMode::Hover,
                native_toolbar,
                protect_image_text_draft,
                item_type,
                content,
                preview_content,
                preview_asset_path,
                text_content,
                rich_html,
                has_rich_format,
                rich_resources: rich_resources.unwrap_or_default(),
                app_source,
            },
            size,
            is_pdf_preview,
        ))
    })
    .await
    .map_err(|err| err.to_string())??;
    let prepare_ms = prepare_started.elapsed().as_millis();
    if !PREVIEW_REQUESTS.current(request_id) || !preview_origin_current(native_request) {
        return Ok(());
    }
    if mode == PreviewMode::Hover
        && hover_request.unwrap_or(0) != PREVIEW_HOVER_REQUEST.load(Ordering::SeqCst)
    {
        return Ok(());
    }
    if !preview_request_allowed(
        mode,
        preview_window_visible(&app) || PREVIEW_REQUESTS.active(),
    ) {
        return Ok(());
    }
    auxiliary_windows::on_main_thread(app.clone(), move || {
        if !auxiliary_windows::is_open(&window)
            || !PREVIEW_REQUESTS.current(request_id)
            || !preview_origin_current(native_request)
        {
            return Ok(());
        }
        PREVIEW_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
        begin_preview_opening_grace(mode != PreviewMode::Hover);
        let position = if image_text {
            centered_preview_position(bounds, size)
        } else {
            preview_position_avoiding_clipboard(&app, bounds, size)
        };
        {
            let mut pending = PREVIEW_PENDING
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !PREVIEW_REQUESTS.current(request_id) || !preview_origin_current(native_request) {
                return Ok(());
            }
            WINUI_PDF_PREVIEW.store(is_pdf_preview, Ordering::SeqCst);
            *pending = Some(PreparedPreview {
                payload: payload.clone(),
                #[cfg(target_os = "macos")]
                is_pdf: is_pdf_preview,
                mode,
                rect: PreviewRect {
                    x: position.x,
                    y: position.y,
                    width: size.width,
                    height: size.height,
                },
                scale_factor: bounds.scale_factor,
                started,
                window_ready_ms,
                prepare_ms,
            });
        }
        window
            .emit("preview-item", payload)
            .map_err(|err| err.to_string())
    })
    .await
}

#[tauri::command]
fn resize_preview_image_window(
    app: tauri::AppHandle,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let Some(window) = app.get_webview_window("clipboardPreview") else {
        return Ok(());
    };
    let bounds = clipboard_screen_bounds(&app, &window);
    let preview_bounds = preview_bounds_avoiding_clipboard(&app, bounds);
    let size = preview_size_for_image(width, height, preview_bounds);
    set_window_size_for_scale(&window, size.width, size.height, bounds.scale_factor)?;
    let position = preview_position_avoiding_clipboard(&app, bounds, size);
    set_window_position_for_scale(&window, position.x, position.y, bounds.scale_factor)
}

#[tauri::command]
fn preview_navigate_selection(
    app: tauri::AppHandle,
    direction: i8,
    key: String,
    ctrl_key: Option<bool>,
) -> Result<(), String> {
    let direction = if direction < 0 { -1 } else { 1 };
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        winui_panel::preview::navigate(direction, &key, ctrl_key.unwrap_or(false));
        return Ok(());
    }
    let payload =
        serde_json::json!({"direction":direction,"key":key,"ctrlKey":ctrl_key.unwrap_or(false)});
    #[cfg(target_os = "macos")]
    if native_panel::preview::route(serde_json::json!({"event":"preview-navigation",
        "direction":direction,"key":key,"ctrlKey":ctrl_key.unwrap_or(false)}))
    {
        return Ok(());
    }
    app.emit_to("clipboard", "preview-navigate-selection", payload)
        .map_err(|error| error.to_string())
}
#[tauri::command]
fn preview_pointer_changed(app: tauri::AppHandle, inside: bool) -> Result<(), String> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        winui_panel::preview::pointer_changed(inside);
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if native_panel::preview::route(serde_json::json!({"event":"preview-hover","inside":inside})) {
        return Ok(());
    }
    app.emit_to("clipboard", "preview-hover", inside)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn is_preview_window_visible(app: tauri::AppHandle) -> bool {
    preview_window_visible(&app) || PREVIEW_REQUESTS.active()
}

fn preview_protected_from_replacement() -> bool {
    PREVIEW_PINNED.load(Ordering::SeqCst) || WINUI_IMAGE_TEXT_PREVIEW.load(Ordering::SeqCst)
}

fn preview_request_allowed(mode: PreviewMode, visible: bool) -> bool {
    !MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst)
        && mode.allows(
            visible,
            PREVIEW_HOVER.load(Ordering::SeqCst),
            preview_protected_from_replacement(),
        )
}

#[tauri::command]
fn set_preview_pinned(app: tauri::AppHandle, pinned: bool) -> Result<(), String> {
    if MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst)
        || WINUI_IMAGE_TEXT_PREVIEW.load(Ordering::SeqCst)
    {
        if let Some(window) = app.get_webview_window("clipboardPreview") {
            window
                .set_always_on_top(pinned)
                .map_err(|err| err.to_string())?;
        }
    }
    PREVIEW_PINNED.store(pinned, Ordering::SeqCst);
    if pinned {
        #[cfg(all(target_os = "windows", feature = "winui"))]
        if main_panel_mode::winui() {
            winui_panel::preview::pinned();
        }
        cancel_preview_content();
        PREVIEW_HOVER.store(false, Ordering::SeqCst);
        PREVIEW_HOVER_REQUEST.fetch_add(1, Ordering::SeqCst);
        if let Some(window) = app.get_webview_window("clipboardPreview") {
            let _ = window.emit("preview-promoted", ());
        }
    }
    Ok(())
}

#[tauri::command]
fn dismiss_hover_preview_window(app: tauri::AppHandle, request: Option<u64>) -> Result<(), String> {
    if let Some(request) = request {
        if request < PREVIEW_HOVER_REQUEST.load(Ordering::SeqCst) {
            return Ok(());
        }
        PREVIEW_HOVER_REQUEST.fetch_max(request, Ordering::SeqCst);
    } else {
        PREVIEW_HOVER_REQUEST.fetch_add(1, Ordering::SeqCst);
    }
    if PREVIEW_HOVER.swap(false, Ordering::SeqCst) && !PREVIEW_PINNED.load(Ordering::SeqCst) {
        retain_preview_window(&app)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn set_macos_window_level(window: &tauri::WebviewWindow, level: isize) {
    use cocoa::base::id;
    use objc::{msg_send, sel, sel_impl};
    let window_clone = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(ns_window) = window_clone.ns_window() {
            unsafe {
                if !ns_window.is_null() {
                    let id = ns_window as id;
                    let _: () = msg_send![id, setLevel:level];
                }
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn configure_macos_transparent_window(window: &tauri::WebviewWindow) {
    use cocoa::appkit::{NSColor, NSWindow};
    use cocoa::base::{id, nil, NO};

    let window_clone = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(ns_window) = window_clone.ns_window() {
            unsafe {
                if !ns_window.is_null() {
                    let ns_window = ns_window as id;
                    ns_window.setOpaque_(NO);
                    ns_window.setBackgroundColor_(NSColor::clearColor(nil));
                    ns_window.setHasShadow_(NO);
                    ns_window.invalidateShadow();
                }
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn enable_macos_mouse_moved_events(window: &tauri::WebviewWindow) {
    use cocoa::base::id;
    use objc::{msg_send, sel, sel_impl};
    let window_clone = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(ns_window) = window_clone.ns_window() {
            unsafe {
                if !ns_window.is_null() {
                    let id = ns_window as id;
                    let _: () = msg_send![id, setAcceptsMouseMovedEvents:true];
                }
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn macos_overlay_collection_behavior() -> cocoa::appkit::NSWindowCollectionBehavior {
    use cocoa::appkit::NSWindowCollectionBehavior;
    NSWindowCollectionBehavior::NSWindowCollectionBehaviorCanJoinAllSpaces
        | NSWindowCollectionBehavior::NSWindowCollectionBehaviorFullScreenAuxiliary
        | NSWindowCollectionBehavior::NSWindowCollectionBehaviorIgnoresCycle
}

#[cfg(target_os = "macos")]
fn configure_macos_overlay_window(window: &tauri::WebviewWindow) {
    use cocoa::appkit::NSWindow;
    use cocoa::base::id;
    let window_clone = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(ns_window) = window_clone.ns_window() {
            unsafe {
                if !ns_window.is_null() {
                    let ns_window = ns_window as id;
                    ns_window.setCollectionBehavior_(macos_overlay_collection_behavior());
                }
            }
        }
    });
}

#[cfg(all(test, target_os = "macos"))]
mod macos_overlay_window_tests {
    use super::macos_overlay_collection_behavior;
    use cocoa::appkit::NSWindowCollectionBehavior;

    #[test]
    fn overlay_collection_behavior_enables_all_spaces_and_fullscreen_auxiliary() {
        let behavior = macos_overlay_collection_behavior();
        assert!(behavior
            .contains(NSWindowCollectionBehavior::NSWindowCollectionBehaviorCanJoinAllSpaces));
        assert!(behavior
            .contains(NSWindowCollectionBehavior::NSWindowCollectionBehaviorFullScreenAuxiliary));
        assert!(
            behavior.contains(NSWindowCollectionBehavior::NSWindowCollectionBehaviorIgnoresCycle)
        );
    }
}

#[cfg(target_os = "macos")]
fn hide_macos_dock_icon() {
    use cocoa::base::id;
    use objc::{class, msg_send, sel, sel_impl};

    unsafe {
        let app: id = msg_send![class!(NSApplication), sharedApplication];
        let _: bool = msg_send![app, setActivationPolicy:1_i64];
    }
}

#[cfg(target_os = "macos")]
fn maybe_hide_macos_dock_icon() {
    if CLIPBOARD_VISIBLE.load(Ordering::SeqCst) {
        return;
    }

    hide_macos_dock_icon();
}

#[tauri::command]
fn hide_preview_window(app: tauri::AppHandle, window: tauri::WebviewWindow) -> Result<(), String> {
    if MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst)
        && window.label() != "clipboardPreview"
    {
        return app
            .emit_to("clipboardPreview", "preview-close-requested", ())
            .map_err(|err| err.to_string());
    }
    close_preview_and_focus(app)
}

fn close_preview_and_focus(app: tauri::AppHandle) -> Result<(), String> {
    close_preview_window(&app)?;
    #[cfg(target_os = "macos")]
    if native_panel::preview::active() {
        return native_panel::preview::focus(&app);
    }
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() {
        return native_panel::show_default(app);
    }
    move_focus_to_clipboard(&app, "preview closed");
    Ok(())
}

fn show_main_panel_for_app(app: &tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() {
        return native_panel::show_default(app.clone());
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        if let Some(result) = winui_panel::onboarding::show_if_active(app) {
            return result;
        }
        return winui_panel::show(app.clone());
    }
    let window = app
        .get_webview_window("clipboard")
        .ok_or_else(|| "clipboard window not found".to_string())?;
    show_clipboard_window(&window);
    Ok(())
}

#[tauri::command]
fn show_main_panel(app: tauri::AppHandle) -> Result<(), String> {
    show_main_panel_for_app(&app)
}

#[tauri::command]
fn hide_tray_menu(window: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        // Reuse the styled menu instead of booting WebView2 at every click.
        TRAY_MENU_WATCH_GENERATION.fetch_add(1, Ordering::SeqCst);
        return window.hide().map_err(|err| err.to_string());
    }
    #[cfg(not(target_os = "windows"))]
    auxiliary_windows::destroy(&window).map_err(|err| err.to_string())
}

#[tauri::command]
fn resize_tray_menu(window: tauri::WebviewWindow, width: u32, height: u32) -> Result<(), String> {
    ui_text_scale::set_content_size(&window, width as f64, height as f64)?;
    #[cfg(target_os = "windows")]
    if ui_text_scale::current() > 1.0 {
        fit_content_window_to_work_area(&window)?;
    }
    Ok(())
}

#[tauri::command]
async fn open_tab_editor_window(
    app: tauri::AppHandle,
    source_window: tauri::WebviewWindow,
    x: f64,
    y: f64,
    width: Option<f64>,
    height: Option<f64>,
    payload: String,
    offset_x: Option<f64>,
    offset_y: Option<f64>,
) -> Result<(), String> {
    // Capture the client origin before the source panel can be parked while loading.
    let source_scale = ui_text_scale::current()
        * if source_window.label() == "clipboard" {
            panel_size::scale()
        } else {
            1.0
        };
    let local_position = if cfg!(target_os = "windows") && source_scale != 1.0 {
        if let (Some(offset_x), Some(offset_y)) = (offset_x, offset_y) {
            let origin = source_window
                .inner_position()
                .map_err(|error| error.to_string())?;
            let dpi = source_window
                .scale_factor()
                .map_err(|error| error.to_string())?;
            Some((
                origin.x as f64 / dpi + offset_x * source_scale,
                origin.y as f64 / dpi + offset_y * source_scale,
            ))
        } else {
            None
        }
    } else {
        None
    };
    let bounds = clipboard_screen_bounds(&app, &source_window);
    #[cfg(target_os = "windows")]
    let source_monitor = source_window_monitor(&source_window)
        .or_else(|| source_window.current_monitor().ok().flatten());
    let window = auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::TabEditor).await?;
    auxiliary_windows::on_main_thread(app.clone(), move || {
        let content_width = width.unwrap_or(TAB_EDITOR_CONTENT_WIDTH);
        let content_height = height.unwrap_or(TAB_EDITOR_DEFAULT_CONTENT_HEIGHT);
        ui_text_scale::set_content_size(
            &window,
            content_width + AUXILIARY_WINDOW_GUTTER * 2.0,
            content_height + AUXILIARY_WINDOW_GUTTER * 2.0,
        )?;
        let (x, y) = local_position.unwrap_or((x, y));
        set_window_position_for_scale(
            &window,
            x - ui_text_scale::value(AUXILIARY_WINDOW_GUTTER),
            y - ui_text_scale::value(AUXILIARY_WINDOW_GUTTER),
            bounds.scale_factor,
        )?;
        #[cfg(target_os = "windows")]
        if ui_text_scale::current() > 1.0 || local_position.is_some() {
            if let Some(monitor) = source_monitor.as_ref() {
                fit_content_window_to_monitor(&window, monitor)?;
            } else {
                fit_content_window_to_work_area(&window)?;
            }
        }
        #[cfg(target_os = "macos")]
        if native_panel::preview::active() {
            set_macos_window_level(&window, 104);
        }
        window.show().map_err(|err| err.to_string())?;
        let _ = activate_native_window(&window, "tab editor open");
        window.set_focus().map_err(|err| err.to_string())?;
        window
            .emit("tab-editor-open", payload)
            .map_err(|err| err.to_string())
    })
    .await
}

fn popup_position_above_or_below(
    anchor: (f64, f64, f64, f64),
    popup_size: (f64, f64),
    gap: f64,
    bounds: (f64, f64, f64, f64),
) -> (f64, f64) {
    let (anchor_left, anchor_top, anchor_right, anchor_bottom) = anchor;
    let (popup_width, popup_height) = popup_size;
    let (min_x, min_y, max_x, max_y) = bounds;
    let anchor_center_x = (anchor_left + anchor_right) / 2_f64;
    let x = (anchor_center_x - popup_width / 2_f64).clamp(min_x, max_x.max(min_x));
    let above_y = anchor_top - popup_height - gap;
    let below_y = anchor_bottom + gap;
    let y = if above_y >= min_y {
        above_y
    } else if below_y <= max_y {
        below_y
    } else {
        above_y.clamp(min_y, max_y.max(min_y))
    };
    (x, y)
}

#[tauri::command]
async fn open_emoji_picker_window(
    app: tauri::AppHandle,
    anchor_left: f64,
    anchor_top: f64,
    anchor_right: f64,
    anchor_bottom: f64,
    payload: String,
) -> Result<(), String> {
    const PICKER_GAP: f64 = 5_f64;
    const SCREEN_MARGIN: f64 = 8_f64;

    let editor = app
        .get_webview_window("tabEditor")
        .ok_or_else(|| "tab editor window not found".to_string())?;
    let window =
        auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::EmojiPicker).await?;
    auxiliary_windows::on_main_thread(app.clone(), move || {
        #[cfg(target_os = "macos")]
        if native_panel::preview::active() {
            set_macos_window_level(&window, 105);
        }
        let editor_position = editor.outer_position().map_err(|err| err.to_string())?;
        let scale_factor =
            editor.scale_factor().map_err(|err| err.to_string())? * ui_text_scale::current();
        let picker_width = EMOJI_PICKER_CONTENT_WIDTH * scale_factor;
        let picker_height = EMOJI_PICKER_CONTENT_HEIGHT * scale_factor;
        let window_gutter = AUXILIARY_WINDOW_GUTTER * scale_factor;
        let gap = PICKER_GAP * scale_factor;
        let margin = SCREEN_MARGIN * scale_factor;
        let button_left = editor_position.x as f64 + anchor_left * scale_factor;
        let button_top = editor_position.y as f64 + anchor_top * scale_factor;
        let button_right = editor_position.x as f64 + anchor_right * scale_factor;
        let button_bottom = editor_position.y as f64 + anchor_bottom * scale_factor;

        let monitor = editor
            .current_monitor()
            .map_err(|err| err.to_string())?
            .ok_or_else(|| "tab editor monitor not found".to_string())?;
        let monitor_position = monitor.position();
        let monitor_size = monitor.size();
        let min_x = monitor_position.x as f64 + margin;
        let min_y = monitor_position.y as f64 + margin;
        let max_x = monitor_position.x as f64 + monitor_size.width as f64 - picker_width - margin;
        let max_y = monitor_position.y as f64 + monitor_size.height as f64 - picker_height - margin;

        let (x, y) = popup_position_above_or_below(
            (button_left, button_top, button_right, button_bottom),
            (picker_width, picker_height),
            gap,
            (min_x, min_y, max_x, max_y),
        );

        ui_text_scale::set_content_size(
            &window,
            EMOJI_PICKER_CONTENT_WIDTH + AUXILIARY_WINDOW_GUTTER * 2.0,
            EMOJI_PICKER_CONTENT_HEIGHT + AUXILIARY_WINDOW_GUTTER * 2.0,
        )?;
        window
            .set_position(tauri::Position::Physical(tauri::PhysicalPosition {
                x: (x - window_gutter).round() as i32,
                y: (y - window_gutter).round() as i32,
            }))
            .map_err(|err| err.to_string())?;
        #[cfg(target_os = "windows")]
        if ui_text_scale::current() > 1.0 {
            fit_content_window_to_monitor(&window, &monitor)?;
        }
        window.show().map_err(|err| err.to_string())?;
        let _ = activate_native_window(&window, "emoji picker open");
        window.set_focus().map_err(|err| err.to_string())?;
        window
            .emit("emoji-picker-open", payload)
            .map_err(|err| err.to_string())
    })
    .await
}

#[cfg(test)]
mod popup_position_tests {
    use super::popup_position_above_or_below;

    #[test]
    fn places_popup_above_the_anchor_when_space_is_available() {
        let position = popup_position_above_or_below(
            (200.0, 300.0, 240.0, 332.0),
            (100.0, 80.0),
            5.0,
            (8.0, 8.0, 892.0, 712.0),
        );

        assert_eq!(position, (170.0, 215.0));
    }

    #[test]
    fn falls_back_below_the_anchor_near_the_top_edge() {
        let position = popup_position_above_or_below(
            (200.0, 40.0, 240.0, 72.0),
            (100.0, 80.0),
            5.0,
            (8.0, 8.0, 892.0, 712.0),
        );

        assert_eq!(position, (170.0, 77.0));
    }

    #[test]
    fn keeps_popup_inside_the_horizontal_monitor_bounds() {
        let position = popup_position_above_or_below(
            (6.0, 300.0, 38.0, 332.0),
            (100.0, 80.0),
            5.0,
            (8.0, 8.0, 892.0, 712.0),
        );

        assert_eq!(position, (8.0, 215.0));
    }
}

#[tauri::command]
fn hide_emoji_picker_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("emojiPicker") {
        auxiliary_windows::destroy(&window).map_err(|err| err.to_string())?;
    }
    if let Some(tab_editor_window) = app.get_webview_window("tabEditor") {
        let _ = tab_editor_window.set_focus();
    }
    Ok(())
}

#[tauri::command]
fn hide_tab_editor_window(window: tauri::WebviewWindow) -> Result<(), String> {
    let app = window.app_handle().clone();
    if let Some(emoji_picker_window) = app.get_webview_window("emojiPicker") {
        let _ = auxiliary_windows::destroy(&emoji_picker_window);
    }
    auxiliary_windows::destroy(&window).map_err(|err| err.to_string())?;
    #[cfg(target_os = "macos")]
    if native_panel::tab_editor_closed(&app) {
        return Ok(());
    }
    if let Some(clipboard_window) = app.get_webview_window("clipboard") {
        focus_clipboard_window(&clipboard_window, "tab editor closed");
    }
    Ok(())
}

#[tauri::command]
fn apply_custom_tabs_from_editor(
    app: tauri::AppHandle,
    payload: serde_json::Value,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        // The editor also saves these itself, but as a separate request; store
        // them before the native panel re-reads its tabs.
        if let Some(tabs) = payload.get("tabs") {
            save_custom_tabs(tabs.clone())?;
        }
        native_panel::tabs_changed(&payload);
    }
    app.emit_to("clipboard", "custom-tabs-changed", payload)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}

#[cfg(target_os = "windows")]
fn shell_compatible_windows_path(path: &str) -> String {
    if let Some(path) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{path}")
    } else if let Some(path) = path.strip_prefix(r"\\?\") {
        path.to_string()
    } else {
        path.to_string()
    }
}

#[cfg(target_os = "windows")]
unsafe fn create_shell_file_data_object(
    paths: &[String],
) -> Result<windows::Win32::System::Com::IDataObject, String> {
    use windows::Win32::System::Com::IBindCtx;
    use windows::Win32::UI::Shell::BHID_DataObject;

    let items = create_shell_file_item_array(paths)?;
    items
        .BindToHandler(None::<&IBindCtx>, &BHID_DataObject)
        .map_err(|err| format!("create Shell file data object failed: {err}"))
}

#[cfg(target_os = "windows")]
unsafe fn create_shell_file_item_array(
    paths: &[String],
) -> Result<windows::Win32::UI::Shell::IShellItemArray, String> {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHCreateShellItemArrayFromIDLists};

    if paths.is_empty() {
        return Err("native drag requires at least one file".to_string());
    }

    let mut pidls = Vec::with_capacity(paths.len());
    for path in paths {
        let path = HSTRING::from(path);
        let pidl = ILCreateFromPathW(&path);
        if pidl.is_null() {
            for pidl in pidls {
                ILFree(Some(pidl));
            }
            return Err("create Shell drag item failed".to_string());
        }
        pidls.push(pidl);
    }

    let pidl_refs = pidls
        .iter()
        .map(|pidl| *pidl as *const _)
        .collect::<Vec<_>>();
    let result = SHCreateShellItemArrayFromIDLists(&pidl_refs)
        .map_err(|err| format!("create Shell drag item array failed: {err}"));

    for pidl in pidls {
        ILFree(Some(pidl));
    }
    result
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn materialize_native_drag_image(path: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    let _decode_guard = image_preview::decode_lock()?;
    let metadata = image_preview::metadata_for_path(path)?;
    clipboard_budget::validate_dimensions(
        metadata.width,
        metadata.height,
        clipboard_budget::ImageOperation::Restore,
    )?;
    let source_bytes =
        clipboard_budget::read_file_limited(path, clipboard_budget::IMAGE_SOURCE_BYTES)?;
    let is_gif = image_mime_from_bytes(&source_bytes) == "image/gif";
    let (extension, drag_bytes) = if is_gif {
        ("gif", source_bytes)
    } else {
        let png_bytes = png_clipboard_bytes_from_image_bytes(source_bytes)
            .ok_or_else(|| "convert dragged image to PNG failed".to_string())?;
        ("png", png_bytes)
    };

    let mut hasher = Sha256::new();
    hasher.update(path.as_bytes());
    hasher.update(&drag_bytes);
    let cache_path = PathBuf::from(app_runtime_dir(&["image_clipboard_cache"])).join(format!(
        "{}.{}",
        hex::encode(hasher.finalize()),
        extension
    ));
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    if !cache_path.exists() {
        fs::write(&cache_path, drag_bytes)
            .map_err(|err| format!("write native drag image failed: {err}"))?;
    }
    Ok(cache_path.to_string_lossy().to_string())
}

#[cfg(all(test, target_os = "windows"))]
mod native_file_drag_tests {
    use super::{
        create_shell_file_data_object, create_shell_file_item_array, shell_compatible_windows_path,
    };

    #[test]
    fn removes_the_verbatim_prefix_from_local_paths_for_the_shell() {
        assert_eq!(
            shell_compatible_windows_path(r"\\?\D:\Clipboard\photo.png"),
            r"D:\Clipboard\photo.png"
        );
    }

    #[test]
    fn converts_verbatim_unc_paths_to_regular_unc_paths_for_the_shell() {
        assert_eq!(
            shell_compatible_windows_path(r"\\?\UNC\server\share\file.txt"),
            r"\\server\share\file.txt"
        );
    }

    #[test]
    fn preserves_paths_that_are_already_shell_compatible() {
        assert_eq!(
            shell_compatible_windows_path(r"C:\Clipboard\file.txt"),
            r"C:\Clipboard\file.txt"
        );
    }

    #[test]
    fn shell_file_data_object_exposes_every_file_through_cf_hdrop() {
        use std::fs;
        use std::ptr;
        use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize, CF_HDROP};

        let first_path = std::env::temp_dir().join(format!(
            "vpaste-native-drag-test-{}-first.txt",
            std::process::id()
        ));
        let second_path = std::env::temp_dir().join(format!(
            "vpaste-native-drag-test-{}-second.txt",
            std::process::id()
        ));
        fs::write(&first_path, b"vPaste native drag test one")
            .expect("create first native drag test file");
        fs::write(&second_path, b"vPaste native drag test two")
            .expect("create second native drag test file");
        let paths = vec![
            first_path.to_string_lossy().to_string(),
            second_path.to_string_lossy().to_string(),
        ];

        unsafe {
            OleInitialize(None).expect("initialize OLE for native drag test");
            let item_array =
                create_shell_file_item_array(&paths).expect("create Shell file item array");
            assert_eq!(item_array.GetCount().expect("count Shell file items"), 2);
            let data_object =
                create_shell_file_data_object(&paths).expect("create Shell file data object");
            let format = FORMATETC {
                cfFormat: CF_HDROP.0,
                ptd: ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };

            assert!(data_object.QueryGetData(&format).is_ok());
            drop(data_object);
            drop(item_array);
            OleUninitialize();
        }

        fs::remove_file(first_path).expect("remove first native drag test file");
        fs::remove_file(second_path).expect("remove second native drag test file");
    }
}

#[cfg(target_os = "windows")]
#[tauri::command]
fn native_drag_file(paths: Vec<String>, is_image: bool) -> Result<bool, String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Ole::{
        IDropSource, OleInitialize, OleUninitialize, DROPEFFECT_COPY, DROPEFFECT_NONE,
    };
    use windows::Win32::UI::Shell::SHDoDragDrop;

    if paths.is_empty() {
        return Err("native drag requires at least one file".to_string());
    }
    if is_image && paths.len() != 1 {
        return Err("image drag requires exactly one source file".to_string());
    }
    info!(
        "[native-file-drag] stage=command-received is_image={is_image} count={}",
        paths.len()
    );
    let mut paths = paths
        .into_iter()
        .map(|path| {
            let path = PathBuf::from(path).canonicalize().map_err(|err| {
                error!("[native-file-drag] stage=canonicalize-failed error={err}");
                format!("resolve drag file path failed: {err}")
            })?;
            let path = path
                .to_str()
                .ok_or_else(|| "drag file path is not valid unicode".to_string())?;
            Ok(shell_compatible_windows_path(path))
        })
        .collect::<Result<Vec<_>, String>>()?;
    info!(
        "[native-file-drag] stage=canonicalized count={}",
        paths.len()
    );
    if is_image {
        paths[0] = materialize_native_drag_image(&paths[0]).map_err(|err| {
            error!("[native-file-drag] stage=image-materialize-failed error={err}");
            err
        })?;
        info!("[native-file-drag] stage=image-materialized");
    }
    info!("[native-file-drag] stage=shell-path-ready");

    unsafe {
        OleInitialize(None).map_err(|err| {
            error!("[native-file-drag] stage=ole-initialize-failed error={err}");
            format!("initialize Windows OLE failed: {err}")
        })?;
        info!("[native-file-drag] stage=ole-initialized");
        let result = (|| {
            let data_object = create_shell_file_data_object(&paths).map_err(|err| {
                error!("[native-file-drag] stage=data-object-create-failed error={err}");
                err
            })?;
            info!("[native-file-drag] stage=data-object-created format=shell-item");
            info!("[native-file-drag] stage=shell-drag-starting");
            let effect = SHDoDragDrop(HWND(0), &data_object, None::<&IDropSource>, DROPEFFECT_COPY)
                .map_err(|err| {
                    error!("[native-file-drag] stage=shell-drag-failed error={err}");
                    format!("native drag failed: {err}")
                })?;
            info!(
                "[native-file-drag] stage=shell-drag-finished effect={}",
                effect.0
            );
            Ok(effect != DROPEFFECT_NONE)
        })();
        OleUninitialize();
        info!("[native-file-drag] stage=ole-uninitialized result={result:?}");
        result
    }
}

#[cfg(target_os = "macos")]
#[tauri::command]
async fn capture_native_drag_preview(
    window: tauri::WebviewWindow,
    rect: native_drag_snapshot::CardRect,
) -> Result<Vec<u8>, String> {
    if window.label() != "clipboard" {
        return Err("drag card snapshots require the clipboard window".into());
    }
    rect.validate()?;
    // DOM rectangles use CSS pixels; WKSnapshotConfiguration uses view points.
    let zoom = panel_size::scale();
    let rect = native_drag_snapshot::CardRect {
        x: rect.x * zoom,
        y: rect.y * zoom,
        width: rect.width * zoom,
        height: rect.height * zoom,
        corner_radius: rect.corner_radius * zoom,
    };
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    window
        .with_webview(move |webview| unsafe {
            native_drag_snapshot::capture(webview.inner().cast(), rect, move |result| {
                let _ = sender.send(result);
            });
        })
        .map_err(|error| format!("schedule drag card snapshot failed: {error}"))?;
    tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .map_err(|_| "drag card snapshot timed out".to_string())?
        .ok_or_else(|| "drag card snapshot ended without a result".to_string())?
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
fn capture_native_drag_preview() -> Result<Vec<u8>, String> {
    Err("native drag card snapshots are only needed on macOS".into())
}

#[cfg(target_os = "macos")]
#[tauri::command]
async fn native_drag_file(
    window: tauri::WebviewWindow,
    paths: Vec<String>,
    is_image: bool,
    preview_png: Option<Vec<u8>>,
) -> Result<bool, String> {
    use drag::{DragItem, DragResult, Options};

    if paths.is_empty() {
        return Err("native drag requires at least one file".to_string());
    }
    if is_image && paths.len() != 1 {
        return Err("image drag requires exactly one source file".to_string());
    }
    info!(
        "[native-file-drag] stage=command-received platform=macos is_image={is_image} count={}",
        paths.len()
    );
    let mut paths = paths
        .into_iter()
        .map(|path| {
            PathBuf::from(path)
                .canonicalize()
                .map_err(|err| format!("resolve drag file path failed: {err}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let drag_image = native_drag_preview::for_drag(&paths, preview_png.as_deref())?;
    if is_image {
        let path = paths[0]
            .to_str()
            .ok_or_else(|| "drag file path is not valid unicode".to_string())?;
        paths[0] = PathBuf::from(materialize_native_drag_image(path)?);
        info!("[native-file-drag] stage=image-materialized platform=macos");
    }

    let app = window.app_handle().clone();
    let (result_tx, mut result_rx) = tokio::sync::mpsc::unbounded_channel::<Result<bool, String>>();
    app.run_on_main_thread(move || {
        let drop_tx = result_tx.clone();
        let start_result = drag::start_drag(
            &window,
            DragItem::Files(paths),
            drag_image,
            move |result, _cursor_position| {
                let dropped = matches!(result, DragResult::Dropped);
                let _ = drop_tx.send(Ok(dropped));
            },
            Options::default(),
        );
        if let Err(err) = start_result {
            let _ = result_tx.send(Err(format!("native macOS drag failed: {err}")));
        }
    })
    .map_err(|err| format!("schedule native macOS drag failed: {err}"))?;

    let result = result_rx
        .recv()
        .await
        .ok_or_else(|| "native macOS drag ended without a result".to_string())?;
    info!("[native-file-drag] stage=drag-finished platform=macos result={result:?}");
    result
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
#[tauri::command]
fn native_drag_file(_paths: Vec<String>, _is_image: bool) -> Result<(), String> {
    Err("native file drag is only implemented on Windows and macOS".to_string())
}

fn parse_file_clipboard_content(content: &str) -> Result<Vec<String>, String> {
    serde_json::from_str::<Vec<String>>(content)
        .map_err(|err| format!("parse file clipboard content failed: {}", err))
}

fn file_extension(path: &str) -> String {
    PathBuf::from(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_uppercase())
        .unwrap_or_else(|| "FILE".to_string())
}

fn is_plain_text_preview_extension(extension: &str) -> bool {
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "txt"
            | "md"
            | "markdown"
            | "json"
            | "jsonl"
            | "log"
            | "csv"
            | "tsv"
            | "xml"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "rs"
            | "js"
            | "jsx"
            | "ts"
            | "tsx"
            | "css"
            | "scss"
            | "html"
            | "htm"
            | "py"
            | "java"
            | "c"
            | "cpp"
            | "h"
            | "hpp"
            | "cs"
            | "go"
            | "sql"
            | "sh"
            | "bat"
            | "ps1"
    )
}

fn is_image_preview_extension(extension: &str) -> bool {
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" | "svg"
    )
}

#[tauri::command]
fn read_preview_text_file(path: String) -> Result<clipboard_budget::TextPreview, String> {
    clipboard_budget::read_text_preview(&path)
}

#[tauri::command]
fn validate_file_item(content: String) -> Result<Vec<String>, String> {
    let paths = parse_file_clipboard_content(&content)?;
    Ok(paths
        .into_iter()
        .filter(|path| !PathBuf::from(path).exists())
        .collect())
}

fn containing_folder_from_file_content(content: &str) -> Result<PathBuf, String> {
    let paths = parse_file_clipboard_content(content)?;
    let first_path = paths.first().ok_or_else(|| "文件路径为空".to_string())?;
    let path = PathBuf::from(first_path);
    path.parent()
        .map(|parent| parent.to_path_buf())
        .ok_or_else(|| "无法解析所在路径".to_string())
}

#[tauri::command]
fn containing_folder_path(content: String) -> Result<String, String> {
    Ok(containing_folder_from_file_content(&content)?
        .to_string_lossy()
        .to_string())
}

#[cfg(target_os = "windows")]
fn open_folder_with_default_handler(folder: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let folder = folder
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        ShellExecuteW(
            None,
            None,
            PCWSTR(folder.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    let result_code = result.0 as isize;
    if result_code > 32 {
        Ok(())
    } else {
        Err(format!("系统文件夹处理器返回错误码：{}", result_code))
    }
}

#[tauri::command]
fn open_containing_folder(content: String) -> Result<(), String> {
    let folder = containing_folder_from_file_content(&content)?;
    if !folder.exists() {
        return Err(format!("所在路径不存在：{}", folder.to_string_lossy()));
    }

    #[cfg(target_os = "windows")]
    {
        open_folder_with_default_handler(&folder)
            .map_err(|err| format!("打开所在路径失败：{}", err))
    }

    #[cfg(target_os = "macos")]
    {
        let mut command = std::process::Command::new("open");
        command.arg(&folder);
        command
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("打开所在路径失败：{}", err))
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(&folder);
        command
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("打开所在路径失败：{}", err))
    }
}

#[tauri::command]
fn reveal_file_in_folder(path: String) -> Result<(), String> {
    let file_path = PathBuf::from(path);
    if !file_path.exists() {
        return Err(format!("文件不存在：{}", file_path.to_string_lossy()));
    }

    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer.exe");
        command.arg(format!("/select,{}", file_path.to_string_lossy()));
        command
    };

    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg("-R").arg(&file_path);
        command
    };

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let mut command = {
        let folder = file_path
            .parent()
            .ok_or_else(|| "无法解析所在路径".to_string())?;
        let mut command = std::process::Command::new("xdg-open");
        command.arg(folder);
        command
    };

    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("定位导出文件失败：{}", err))
}

#[tauri::command]
fn open_url_in_browser(url: String) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url.trim()).map_err(|err| err.to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("只支持打开 http/https 链接".to_string());
    }

    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer.exe");
        command.arg(parsed.as_str());
        command
    };

    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(parsed.as_str());
        command
    };

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(parsed.as_str());
        command
    };

    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("打开链接失败：{}", err))
}

#[cfg(target_os = "macos")]
fn is_process_trusted_with_prompt(prompt: bool) -> bool {
    use cocoa::base::{id, nil};
    use cocoa::foundation::NSString;
    use objc::{class, msg_send, sel, sel_impl};

    type CFDictionaryRef = *const std::ffi::c_void;
    type Boolean = u8;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> Boolean;
    }

    unsafe {
        let options: id = msg_send![class!(NSMutableDictionary), dictionary];
        if options != nil {
            let key = NSString::alloc(nil).init_str("AXTrustedCheckOptionPrompt");
            let value: id = if prompt {
                msg_send![class!(NSNumber), numberWithBool: true]
            } else {
                msg_send![class!(NSNumber), numberWithBool: false]
            };
            let _: () = msg_send![options, setObject: value forKey: key];
        }

        AXIsProcessTrustedWithOptions(options as CFDictionaryRef) != 0
    }
}

#[cfg(not(target_os = "macos"))]
fn is_process_trusted_with_prompt(_prompt: bool) -> bool {
    true
}

fn lower_onboarding_permission_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("onboardingPermission") {
        let _ = window.set_always_on_top(false);
        #[cfg(target_os = "macos")]
        set_macos_window_level(&window, 0);
    }
}

#[tauri::command]
fn ensure_paste_accessibility_permission(
    _app: tauri::AppHandle,
) -> PasteAccessibilityPermissionStatus {
    let granted = is_process_trusted_with_prompt(true);
    PasteAccessibilityPermissionStatus {
        granted,
        needs_settings: !granted,
    }
}

#[tauri::command]
fn check_paste_accessibility_permission() -> PasteAccessibilityPermissionStatus {
    let granted = is_process_trusted_with_prompt(false);
    PasteAccessibilityPermissionStatus {
        granted,
        needs_settings: !granted,
    }
}

#[tauri::command]
fn get_onboarding_permission_status() -> OnboardingPermissionStatus {
    #[cfg(all(target_os = "macos", not(debug_assertions)))]
    let background = match macos_background_agent_status() {
        Some(status) => OnboardingPermissionItemStatus {
            done: status == MacosServiceStatus::Enabled,
            needs_settings: status == MacosServiceStatus::RequiresApproval,
            error: None,
        },
        None => OnboardingPermissionItemStatus {
            done: false,
            needs_settings: false,
            error: Some("macOS background service is unavailable".to_string()),
        },
    };
    #[cfg(all(target_os = "macos", debug_assertions))]
    let background = OnboardingPermissionItemStatus {
        done: DEBUG_BACKGROUND_AGENT_ENABLED.load(Ordering::SeqCst),
        needs_settings: !DEBUG_BACKGROUND_AGENT_ENABLED.load(Ordering::SeqCst),
        error: None,
    };
    #[cfg(not(target_os = "macos"))]
    let background = OnboardingPermissionItemStatus {
        done: true,
        needs_settings: false,
        error: None,
    };
    let paste_done = is_process_trusted_with_prompt(false);

    OnboardingPermissionStatus {
        background,
        paste: OnboardingPermissionItemStatus {
            done: paste_done,
            needs_settings: !paste_done,
            error: None,
        },
    }
}

#[tauri::command]
fn enable_onboarding_background_service(
    app: tauri::AppHandle,
) -> Result<OnboardingPermissionItemStatus, String> {
    #[cfg(target_os = "macos")]
    {
        #[cfg(debug_assertions)]
        {
            DEBUG_BACKGROUND_AGENT_ENABLED.store(true, Ordering::SeqCst);
            let _ = app.emit("onboarding-permission-status-changed", "background");
            lower_onboarding_permission_window(&app);
            open_login_items_settings()?;
            return Ok(OnboardingPermissionItemStatus {
                done: true,
                needs_settings: false,
                error: None,
            });
        }

        #[cfg(not(debug_assertions))]
        {
            let enabled = sync_macos_background_agent(true)
                .ok_or_else(|| "macOS background service is unavailable".to_string())??;
            let status = macos_background_agent_status().unwrap_or(MacosServiceStatus::NotFound);
            let needs_settings = status == MacosServiceStatus::RequiresApproval;
            let _ = app.emit("onboarding-permission-status-changed", "background");

            lower_onboarding_permission_window(&app);
            open_login_items_settings()?;

            Ok(OnboardingPermissionItemStatus {
                done: enabled,
                needs_settings,
                error: None,
            })
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err("background service permission is only available on macOS".to_string())
    }
}

#[cfg(target_os = "macos")]
fn open_macos_settings_candidates(candidates: &[&str]) -> Result<(), String> {
    for candidate in candidates {
        let status = std::process::Command::new("open")
            .arg(candidate)
            .status()
            .map_err(|err| format!("打开系统设置失败：{}", err))?;
        if status.success() {
            return Ok(());
        }
    }

    let fallback = std::process::Command::new("open")
        .arg("-b")
        .arg("com.apple.systempreferences")
        .status()
        .map_err(|err| format!("打开系统设置失败：{}", err))?;
    if fallback.success() {
        Ok(())
    } else {
        Err("无法打开系统设置".to_string())
    }
}

#[cfg(target_os = "macos")]
fn open_login_items_settings() -> Result<(), String> {
    if let Some(service_class) = objc::runtime::Class::get("SMAppService") {
        unsafe {
            use objc::{msg_send, sel, sel_impl};
            let _: () = msg_send![service_class, openSystemSettingsLoginItems];
        }
        return Ok(());
    }
    open_macos_settings_candidates(&[
        "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
        "x-apple.systempreferences:com.apple.preference.users?LoginItems",
        "x-apple.systempreferences:com.apple.preference.users",
    ])
}

#[tauri::command]
fn open_accessibility_settings(app: tauri::AppHandle) -> Result<(), String> {
    lower_onboarding_permission_window(&app);
    #[cfg(target_os = "macos")]
    {
        open_macos_settings_candidates(&[
            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility",
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
            "x-apple.systempreferences:com.apple.Settings.PrivacySecurity.extension?Privacy_Accessibility",
            "x-apple.systempreferences:com.apple.preference.security",
        ])
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(())
    }
}

#[cfg(all(target_os = "windows", feature = "winui-rc"))]
const APP_VERSION: &str = env!("VPASTE_WINDOWS_INTERNAL_RC_VERSION");
#[cfg(not(all(target_os = "windows", feature = "winui-rc")))]
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[tauri::command]
fn get_app_version() -> AppVersionInfo {
    AppVersionInfo {
        version: APP_VERSION.to_string(),
    }
}

#[tauri::command]
fn set_item_favorite(hash: String, favorite: bool) -> Result<(), String> {
    let affected = clipboard::set_favorite(&hash, favorite).map_err(|err| err.to_string())?;
    if affected == 0 {
        Err("粘贴项不存在".to_string())
    } else {
        Ok(())
    }
}

#[tauri::command]
fn set_item_pin(app: tauri::AppHandle, hash: String, pinned: bool) -> Result<u64, String> {
    let pinned_at = clipboard::set_pin(&hash, pinned)?;
    let _ = app.emit(
        "clipboard-item-pinned",
        serde_json::json!({
            "hash": hash,
            "pinned": pinned,
            "pinnedAt": pinned_at,
            "source": "webview",
        }),
    );
    Ok(pinned_at)
}

#[tauri::command]
fn get_tab_order() -> Result<Vec<String>, String> {
    clipboard::db::read_tab_order(&clipboard::db::db()).map_err(|err| err.to_string())
}

#[tauri::command]
fn save_tab_order(app: tauri::AppHandle, order: Vec<String>) -> Result<(), String> {
    let conn = clipboard::db::db();
    clipboard::db::write_tab_order(&conn, &order).map_err(|err| err.to_string())?;
    let order = clipboard::db::read_tab_order(&conn).map_err(|err| err.to_string())?;
    publish_tab_order(&app, &order)
}

fn publish_tab_order(app: &tauri::AppHandle, order: &[String]) -> Result<(), String> {
    app.emit("tab-order-changed", serde_json::json!({"order": order}))
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn reorder_tab(
    app: tauri::AppHandle,
    source_id: String,
    target_id: String,
    before: bool,
) -> Result<Vec<String>, String> {
    let custom = get_custom_tabs()?;
    let mut known = custom
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tab| tab["id"].as_str().map(String::from))
        .collect::<Vec<_>>();
    known.extend(
        clipboard::list_tags()?
            .into_iter()
            .map(|tag| format!("record:{}", tag.id)),
    );
    let order = clipboard::db::reorder_tab_order(
        &clipboard::db::db(),
        &known,
        &source_id,
        &target_id,
        before,
    )?;
    publish_tab_order(&app, &order)?;
    Ok(order)
}

#[tauri::command]
fn list_item_tags() -> Result<Vec<clipboard::item::ItemTag>, String> {
    clipboard::list_tags()
}

#[tauri::command]
fn create_item_tag(name: String) -> Result<clipboard::item::ItemTag, String> {
    clipboard::create_tag(&name)
}

#[tauri::command]
fn rename_item_tag(id: i64, name: String) -> Result<clipboard::item::ItemTag, String> {
    clipboard::rename_tag(id, &name)
}

#[tauri::command]
fn delete_item_tag(id: i64) -> Result<(), String> {
    let affected = clipboard::delete_tag(id)?;
    if affected == 0 {
        Err("标签不存在".to_string())
    } else {
        Ok(())
    }
}

#[tauri::command]
fn assign_item_tag(hash: String, tag_id: i64) -> Result<(), String> {
    clipboard::assign_tag(&hash, tag_id)
}

#[tauri::command]
fn remove_item_tag(hash: String, tag_id: i64) -> Result<(), String> {
    clipboard::remove_tag(&hash, tag_id)
}

#[tauri::command]
fn list_recent_app_sources(days: u64) -> Result<Vec<String>, String> {
    clipboard::recent_app_sources(days)
}

#[tauri::command]
fn list_recent_app_source_options(days: u64) -> Result<Vec<clipboard::AppSourceOption>, String> {
    clipboard::recent_app_source_options(days)
}

#[tauri::command]
async fn refresh_link_previews(
    urls: Vec<String>,
) -> Result<Vec<clipboard::LinkPreviewUpdate>, String> {
    tauri::async_runtime::spawn_blocking(move || clipboard::refresh_link_previews(urls))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
fn delete_clipboard_item(app: tauri::AppHandle, hash: String) -> Result<(), String> {
    let affected = clipboard::delete_by_hash(&hash)?;
    if affected == 0 {
        Err("粘贴项不存在".to_string())
    } else {
        paste_queue::emit_state(&app);
        Ok(())
    }
}

#[tauri::command]
fn plain_text_content(hash: String) -> Result<String, String> {
    clipboard::plain_text_content(&hash)
}

#[tauri::command]
fn plain_text_preview(hash: String) -> Result<clipboard_budget::TextPreview, String> {
    clipboard::plain_text_preview(&hash)
}

#[tauri::command]
async fn open_text_editor_window(app: tauri::AppHandle, hash: String) -> Result<(), String> {
    show_text_editor_window(app, hash, None).await
}

async fn show_text_editor_window(
    app: tauri::AppHandle,
    hash: String,
    prepared: Option<Result<clipboard::editor::TextDocument, String>>,
) -> Result<(), String> {
    let window = auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::TextEditor).await?;
    auxiliary_windows::on_main_thread(app.clone(), move || {
        if !window.is_visible().map_err(|err| err.to_string())? {
            *TEXT_EDITOR_TARGET.lock().unwrap() = Some(TextEditorTarget { hash, prepared });
            center_window_on_monitor(&window, main_panel_monitor(&app))?;
            window.show().map_err(|err| err.to_string())?;
            window
                .emit("text-editor-open", ())
                .map_err(|err| err.to_string())?;
        }
        activate_native_window(&window, "text editor open");
        window.set_focus().map_err(|err| err.to_string())
    })
    .await
}

#[tauri::command]
async fn get_text_editor_document() -> Result<Option<clipboard::editor::TextDocument>, String> {
    let hash = {
        let mut target = TEXT_EDITOR_TARGET.lock().unwrap();
        let Some(target) = target.as_mut() else {
            return Ok(None);
        };
        // WinUI already loaded this revision to select the format-preserving editor.
        if let Some(document) = target.prepared.take() {
            return document.map(Some);
        }
        target.hash.clone()
    };
    tauri::async_runtime::spawn_blocking(move || clipboard::editor::load(&hash).map(Some))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn save_clipboard_text(
    app: tauri::AppHandle,
    update: clipboard::editor::TextUpdate,
) -> Result<clipboard::item::Item, String> {
    let previous_hash = TEXT_EDITOR_TARGET
        .lock()
        .unwrap()
        .as_ref()
        .map(|target| target.hash.clone());
    #[cfg(any(target_os = "macos", all(target_os = "windows", feature = "winui")))]
    let native_target = previous_hash.clone().filter(|_| {
        #[cfg(target_os = "macos")]
        {
            main_panel_mode::native()
        }
        #[cfg(all(target_os = "windows", feature = "winui"))]
        {
            main_panel_mode::winui()
        }
    });
    let item = save_clipboard_text_for_hash(app, previous_hash, update).await?;
    #[cfg(any(target_os = "macos", all(target_os = "windows", feature = "winui")))]
    if let Some(hash) = native_target {
        if let Some(target) = TEXT_EDITOR_TARGET
            .lock()
            .unwrap()
            .as_mut()
            .filter(|target| target.hash == hash)
        {
            target.hash.clone_from(&item.hash);
        }
    }
    Ok(item)
}

async fn save_clipboard_text_for_hash(
    app: tauri::AppHandle,
    previous_hash: Option<String>,
    update: clipboard::editor::TextUpdate,
) -> Result<clipboard::item::Item, String> {
    let item = tauri::async_runtime::spawn_blocking(move || clipboard::editor::save(update))
        .await
        .map_err(|err| err.to_string())??;
    if let Err(err) = app.emit(
        "clipboard-item-edited",
        serde_json::json!({ "previousHash": previous_hash, "hash": item.hash }),
    ) {
        error!("failed to notify edited clipboard item: {err}");
    }
    Ok(item)
}

#[tauri::command]
fn hide_text_editor_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("textEditor") {
        auxiliary_windows::destroy(&window).map_err(|err| err.to_string())?;
    }
    let _target = TEXT_EDITOR_TARGET.lock().unwrap().take();
    TEXT_EDITOR_FOCUSED.store(false, Ordering::SeqCst);
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        begin_preview_focus_handoff();
        return winui_panel::restore_after_editor(_target.map(|target| target.hash));
    }
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() {
        return native_panel::show_after_editor(app, _target.map(|target| target.hash));
    }
    if let Some(window) = app.get_webview_window("clipboard") {
        if !CLIPBOARD_VISIBLE.load(Ordering::SeqCst) {
            show_clipboard_window(&window);
        } else {
            focus_clipboard_window(&window, "text editor closed");
        }
    }
    Ok(())
}

fn build_text_editor_window(app: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let text_scale = ui_text_scale::current();
    // Keep the same document/IPC route while matching the native editor's
    // chrome for the Windows WinUI renderer's formatting-preserving fallback.
    let system_frame =
        cfg!(all(target_os = "windows", feature = "winui")) && main_panel_mode::winui();
    let route = if system_frame {
        "text-editor.html?chrome=winui"
    } else {
        "text-editor"
    };
    let builder = WebviewWindowBuilder::new(app, "textEditor", App(route.into()))
        .title("vPaste")
        .visible(false)
        .focused(false)
        .decorations(false)
        .transparent(true)
        .skip_taskbar(true)
        .always_on_top(true)
        .resizable(false)
        .shadow(system_frame)
        .inner_size(596.0 * text_scale, 476.0 * text_scale);
    let builder = if system_frame {
        builder
    } else {
        builder.background_color(tauri::window::Color(0, 0, 0, 0))
    };
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let builder = if system_frame {
        builder.theme(winui_auxiliary_theme(&config::get().theme_mode))
    } else {
        builder
    };
    let window = builder.build()?;
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if system_frame {
        apply_winui_auxiliary_frame(&window);
    }
    ui_text_scale::remember(&window, text_scale);
    apply_vpaste_window_icon(&window);
    #[cfg(target_os = "macos")]
    set_macos_window_level(&window, 101);
    Ok(window)
}

fn paste_queue_shortcut_allowed(active: bool, editor_focused: bool) -> bool {
    active && !editor_focused
}

#[test]
fn queue_paste_yields_only_to_a_focused_text_editor() {
    assert!(paste_queue_shortcut_allowed(true, false));
    assert!(!paste_queue_shortcut_allowed(true, true));
    assert!(!paste_queue_shortcut_allowed(false, false));
    assert!(!paste_queue_shortcut_allowed(false, true));
}

#[tauri::command]
fn color_conversion_options(content: String) -> Vec<clipboard::color::ColorVariant> {
    clipboard::color::color_variants(&content)
}

#[tauri::command]
fn export_image_item(source_path: String, target_path: String) -> Result<(), String> {
    let _decode_guard = image_preview::decode_lock()?;
    let source = PathBuf::from(source_path);
    let target = PathBuf::from(target_path);
    if !source.exists() {
        return Err("图片缓存不存在或已被清理".to_string());
    }
    let image = if file_extension(&source.to_string_lossy()) == "SVG" {
        rasterize_svg_for_export(&source)?
    } else {
        image_reader_secure(&source)?
    };
    let format = image::ImageFormat::from_path(&target).map_err(|err| err.to_string())?;
    let mut encoded = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut encoded, format)
        .map_err(|err| err.to_string())?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(&target, encoded.into_inner()).map_err(|err| err.to_string())
}

fn rasterize_svg_for_export(source: &Path) -> Result<image::DynamicImage, String> {
    if fs::metadata(source).map_err(|err| err.to_string())?.len()
        > image_preview::CARD_PREVIEW_MAX_SOURCE_BYTES
    {
        return Err("SVG source exceeds the 32 MiB export limit".to_string());
    }
    let mut options = resvg::usvg::Options {
        resources_dir: source.parent().map(Path::to_path_buf),
        ..Default::default()
    };
    options.fontdb_mut().load_system_fonts();
    let bytes = clipboard_budget::read_file_limited(source, clipboard_budget::IMAGE_SOURCE_BYTES)?;
    let tree = resvg::usvg::Tree::from_data(&bytes, &options).map_err(|err| err.to_string())?;
    let size = tree.size().to_int_size();
    if size.width() > 16_384
        || size.height() > 16_384
        || u64::from(size.width()) * u64::from(size.height())
            > clipboard_budget::ImageOperation::Restore.pixels()
    {
        return Err("SVG dimensions exceed the export pixel limit".to_string());
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())
        .ok_or_else(|| "Cannot allocate SVG export image".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    // tiny-skia pixels are premultiplied; image encoders expect straight alpha.
    let pixels = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    let rgba = image::RgbaImage::from_raw(size.width(), size.height(), pixels)
        .ok_or_else(|| "Invalid SVG export pixel buffer".to_string())?;
    Ok(image::DynamicImage::ImageRgba8(rgba))
}

#[tauri::command]
async fn file_preview_info(content: String) -> Result<FilePreviewInfo, String> {
    tauri::async_runtime::spawn_blocking(move || build_file_preview_info(content))
        .await
        .map_err(|err| err.to_string())?
}

#[cfg(test)]
mod image_export_tests {
    use super::*;

    #[test]
    fn svg_text_is_rendered() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("text.svg");
        let target = root.path().join("text.png");
        fs::write(&source, r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40"><text x="4" y="30" font-size="24" font-family="Arial">Test</text></svg>"#).unwrap();
        export_image_item(
            source.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        )
        .unwrap();
        let decoded = image::open(target).unwrap().to_rgba8();
        assert!(decoded.pixels().filter(|pixel| pixel.0[3] > 0).count() > 30);
    }

    #[test]
    fn oversized_source_and_invalid_target_format_preserve_destination() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("large.svg");
        fs::File::create(&source)
            .unwrap()
            .set_len(image_preview::CARD_PREVIEW_MAX_SOURCE_BYTES + 1)
            .unwrap();
        let target = root.path().join("output.png");
        fs::write(&target, b"existing output").unwrap();
        assert!(export_image_item(
            source.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned()
        )
        .is_err());
        assert_eq!(fs::read(&target).unwrap(), b"existing output");

        let source = root.path().join("source.png");
        image::RgbaImage::new(2, 2).save(&source).unwrap();
        let target = root.path().join("output.unknown");
        fs::write(&target, b"existing output").unwrap();
        assert!(export_image_item(
            source.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned()
        )
        .is_err());
        assert_eq!(fs::read(&target).unwrap(), b"existing output");
    }

    #[test]
    fn svg_exports_are_real_raster_images() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("drawing.svg");
        fs::write(&source, br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#ff0000"/></svg>"##).unwrap();
        for (ext, format) in [
            ("png", image::ImageFormat::Png),
            ("jpg", image::ImageFormat::Jpeg),
            ("webp", image::ImageFormat::WebP),
            ("bmp", image::ImageFormat::Bmp),
        ] {
            let target = root.path().join(format!("output.{ext}"));
            export_image_item(
                source.to_string_lossy().into_owned(),
                target.to_string_lossy().into_owned(),
            )
            .unwrap();
            let bytes = fs::read(target).unwrap();
            assert_eq!(image::guess_format(&bytes).unwrap(), format);
            let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(decoded.dimensions(), (16, 16));
            let pixel = decoded.get_pixel(8, 8).0;
            assert!(pixel[0] >= 250 && pixel[1] <= 5 && pixel[2] <= 5);
        }
    }

    #[test]
    fn invalid_or_oversized_svg_preserves_existing_destination() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("drawing.svg");
        let target = root.path().join("output.png");
        for svg in [
            "not an image",
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100000" height="100000"/>"#,
        ] {
            fs::write(&source, svg).unwrap();
            fs::write(&target, b"existing output").unwrap();
            assert!(export_image_item(
                source.to_string_lossy().into_owned(),
                target.to_string_lossy().into_owned()
            )
            .is_err());
            assert_eq!(fs::read(&target).unwrap(), b"existing output");
        }
    }

    #[test]
    fn svg_png_export_preserves_straight_alpha() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("alpha.svg");
        let target = root.path().join("output.png");
        fs::write(&source, br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="8" height="16" fill="#ff0000" opacity="0.5"/></svg>"##).unwrap();
        export_image_item(
            source.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        )
        .unwrap();
        let decoded = image::open(target).unwrap().to_rgba8();
        let pixel = decoded.get_pixel(4, 8).0;
        assert_eq!(pixel[0], 255);
        assert!((127..=128).contains(&pixel[3]));
        assert_eq!(decoded.get_pixel(12, 8).0[3], 0);
    }

    #[test]
    fn ordinary_raster_export_still_converts_formats() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 0, 255]))
            .save(&source)
            .unwrap();
        for ext in ["png", "jpg", "webp", "bmp"] {
            let target = root.path().join(format!("output.{ext}"));
            export_image_item(
                source.to_string_lossy().into_owned(),
                target.to_string_lossy().into_owned(),
            )
            .unwrap();
            assert_eq!(image::open(target).unwrap().width(), 16);
        }
    }
}

fn build_file_preview_info(content: String) -> Result<FilePreviewInfo, String> {
    let paths = parse_file_clipboard_content(&content)?;
    let missing_paths: Vec<String> = paths
        .iter()
        .filter(|path| !PathBuf::from(path).exists())
        .cloned()
        .collect();
    let exists = missing_paths.is_empty();
    let display_path = paths.first().cloned().unwrap_or_default();

    if paths.len() > 1 {
        let contains_directories = paths.iter().any(|path| PathBuf::from(path).is_dir());
        return Ok(FilePreviewInfo {
            kind: "multiple".to_string(),
            paths,
            exists,
            missing_paths,
            display_path,
            secondary_text: String::new(),
            extension: String::new(),
            preview_path: String::new(),
            contains_directories,
            image_width: None,
            image_height: None,
        });
    }

    let extension = display_path
        .is_empty()
        .then(String::new)
        .unwrap_or_else(|| file_extension(&display_path));
    let is_directory = PathBuf::from(&display_path).is_dir();
    let lower_extension = extension.to_ascii_lowercase();
    let is_pdf = lower_extension == "pdf";
    let is_text_preview = is_plain_text_preview_extension(&extension);
    let is_image_preview = is_image_preview_extension(&extension);
    // Ordinary files stay icon-only: do not invoke Shell thumbnail handlers
    // (video/document codecs) while rendering a clipboard card or Space preview.
    let preview_path = if exists && !is_directory && is_image_preview {
        display_path.clone()
    } else {
        String::new()
    };
    let image_dimensions = if !preview_path.is_empty() {
        image_preview::metadata_for_path(&preview_path)
            .ok()
            .filter(|metadata| {
                !metadata.preview_limited && metadata.width > 0 && metadata.height > 0
            })
            .map(|metadata| (metadata.width, metadata.height))
    } else {
        None
    };
    let kind = if is_directory {
        "single-folder"
    } else if !exists {
        "single-icon"
    } else if is_pdf {
        "pdf-preview"
    } else if is_text_preview {
        "text-preview"
    } else if preview_path.is_empty() {
        "single-icon"
    } else {
        "single-preview"
    };

    Ok(FilePreviewInfo {
        kind: kind.to_string(),
        paths,
        exists,
        missing_paths,
        display_path,
        secondary_text: String::new(),
        extension,
        preview_path,
        contains_directories: is_directory,
        image_width: image_dimensions.map(|(width, _)| width),
        image_height: image_dimensions.map(|(_, height)| height),
    })
}

#[tauri::command]
async fn wait_for_clipboard_capture() -> Result<Option<String>, String> {
    // The isolated fixture has no live clipboard monitor or pending capture.
    if local_acceptance_no_capture() {
        return Ok(None);
    }
    #[cfg(debug_assertions)]
    if memory_profile_active() {
        return Ok(None);
    }
    #[cfg(target_os = "windows")]
    {
        return tauri::async_runtime::spawn_blocking(clipboard::windows::listen::wait_for_capture)
            .await
            .map_err(|err| err.to_string())?;
    }
    #[cfg(not(target_os = "windows"))]
    Ok(None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToggleEditorAction {
    WebviewEditor,
    WinUiEditor,
    TogglePanel,
}

fn resolve_toggle_editor_action(
    has_visible_webview_editor: bool,
    has_open_winui_editor: bool,
) -> ToggleEditorAction {
    if has_visible_webview_editor {
        ToggleEditorAction::WebviewEditor
    } else if has_open_winui_editor {
        ToggleEditorAction::WinUiEditor
    } else {
        ToggleEditorAction::TogglePanel
    }
}

fn toggle_clipboard_window(app: &tauri::AppHandle) {
    let webview_editor = app
        .get_webview_window("textEditor")
        .filter(|editor| editor.is_visible().unwrap_or(false));
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let winui_editor_open = main_panel_mode::winui() && winui_panel::editor_open();
    #[cfg(not(all(target_os = "windows", feature = "winui")))]
    let winui_editor_open = false;

    match resolve_toggle_editor_action(webview_editor.is_some(), winui_editor_open) {
        ToggleEditorAction::WebviewEditor => {
            if let Some(editor) = webview_editor {
                activate_native_window(&editor, "text editor shortcut focus");
                let _ = editor.set_focus();
            }
            return;
        }
        ToggleEditorAction::WinUiEditor => {
            #[cfg(all(target_os = "windows", feature = "winui"))]
            winui_panel::raise_editor_if_open();
            return;
        }
        ToggleEditorAction::TogglePanel => {}
    }
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() || native_panel::onboarding::active() {
        if let Err(error) = native_panel::toggle(app.clone()) {
            error!("Failed to toggle native main panel: {error}");
        }
        return;
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        if winui_panel::onboarding::toggle_if_active(app) {
            return;
        }
        if let Err(error) = winui_panel::toggle(app.clone()) {
            error!("Failed to toggle WinUI main panel: {error}");
        }
        return;
    }
    if let Some(window) = app.get_webview_window("clipboard") {
        if CLIPBOARD_VISIBLE.load(Ordering::SeqCst) && !CLIPBOARD_HIDING.load(Ordering::SeqCst) {
            let allow_onboarding_shortcut_demo =
                ONBOARDING_SHORTCUT_DEMO_ENABLED.load(Ordering::SeqCst);
            hide_clipboard_window_with_onboarding_policy(&window, allow_onboarding_shortcut_demo);
        } else {
            show_clipboard_window(&window);
        }
    } else {
        error!("Clipboard window handle not found when toggling shortcut");
    }
}
fn splicing_with_app_data_dir(path: &[&str]) -> String {
    return get_app_data_dir()
        + std::path::MAIN_SEPARATOR.to_string().as_str()
        + path
            .join(std::path::MAIN_SEPARATOR.to_string().as_str())
            .as_str();
}

pub fn app_runtime_dir(path: &[&str]) -> String {
    splicing_with_app_data_dir(path)
}

pub fn history_storage_dir() -> String {
    let configured = config::get().storage_dir.trim().to_string();
    if configured.is_empty() {
        get_app_data_dir()
    } else {
        configured
    }
}

fn splicing_with_history_storage_dir(path: &[&str]) -> String {
    history_storage_dir()
        + std::path::MAIN_SEPARATOR.to_string().as_str()
        + path
            .join(std::path::MAIN_SEPARATOR.to_string().as_str())
            .as_str()
}

fn custom_tabs_path() -> PathBuf {
    PathBuf::from(history_storage_dir()).join(CUSTOM_TABS_FILE)
}

/// 校验历史存储目录可创建且可写入，防止将失效或只读路径写入配置。
fn validate_writable_history_storage_dir(dir: &str) -> Result<(), String> {
    let path = Path::new(dir);
    runtime_mode::ensure_writable_directory(path)
        .map_err(|err| format!("存储目录不可写（{}）：{err}", path.display()))?;
    ensure_history_storage_dirs_at(dir)
        .map_err(|err| format!("创建历史存储子目录失败（{}）：{err}", path.display()))?;
    Ok(())
}

/// 启动期准备历史存储目录：若自定义存储路径不可访问，自动安全回退到默认应用数据目录，避免启动期 panic 秒退。
fn prepare_startup_history_storage(default_dir: &str) -> Result<Option<String>, String> {
    if let Err(primary_err) = ensure_history_storage_dirs() {
        let configured = config::get().storage_dir.trim().to_string();
        if !configured.is_empty() && configured != default_dir {
            error!(
                "Custom history storage directory `{}` is unavailable ({}); attempting fallback to default directory `{}`",
                configured, primary_err, default_dir
            );
            ensure_history_storage_dirs_at(default_dir).map_err(|fallback_err| {
                format!(
                    "无法访问自定义存储目录（{configured}：{primary_err}），且默认存储目录（{default_dir}）也不可用：{fallback_err}"
                )
            })?;
            if let Err(update_err) = config::try_update(|cfg| cfg.storage_dir.clear()) {
                log::warn!(
                    "Failed to persist fallback storage_dir reset to config.json ({update_err}); applying in-memory fallback for current session"
                );
                config::update(|cfg| cfg.storage_dir.clear());
            }
            return Ok(Some(format!(
                "无法访问之前配置的存储目录：\n{configured}\n（原因：{primary_err}）\n\nvPaste 已安全回退到默认目录继续运行，原路径中的文件未被修改。"
            )));
        }
        return Err(primary_err);
    }
    Ok(None)
}

/// 切换 storage_dir 后若新目录的数据库打开失败，将配置中的 storage_dir 回滚至旧值并重新初始化旧库。
fn rollback_storage_dir_after_db_failure(previous_storage_dir: &str) -> Result<(), String> {
    if let Err(err) = config::try_update(|cfg| cfg.storage_dir = previous_storage_dir.to_string()) {
        log::warn!("Failed to persist storage_dir rollback ({err}); reverting in-memory config");
        config::update(|cfg| cfg.storage_dir = previous_storage_dir.to_string());
    }
    clipboard::db::try_init().map_err(|err| err.to_string())
}

fn ensure_history_storage_dirs() -> Result<(), String> {
    ensure_history_storage_dirs_at(&history_storage_dir())
}

fn ensure_history_storage_dirs_at(root: &str) -> Result<(), String> {
    for path in [
        PathBuf::from(root),
        PathBuf::from(root).join("data"),
        PathBuf::from(root).join("rich_formats"),
    ] {
        fs::create_dir_all(&path)
            .map_err(|err| format!("create storage path failed: {}: {err}", path.display()))?;
    }
    ensure_runtime_storage_dirs()?;
    Ok(())
}

fn ensure_runtime_storage_dirs() -> Result<(), String> {
    for path in [
        PathBuf::from(app_runtime_dir(&["logs"])),
        PathBuf::from(app_runtime_dir(&["file_previews"])),
        PathBuf::from(app_runtime_dir(&["image_clipboard_cache"])),
        PathBuf::from(app_runtime_dir(&["app_icons"])),
        PathBuf::from(app_runtime_dir(&["lang"])),
        PathBuf::from(app_runtime_dir(&["search"])),
    ] {
        fs::create_dir_all(&path)
            .map_err(|err| format!("create runtime path failed: {}: {err}", path.display()))?;
    }
    Ok(())
}

fn cleanup_runtime_cache_dir(name: &str, max_age_days: u64) {
    let dir = PathBuf::from(app_runtime_dir(&[name]));
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let cutoff = now_millis().saturating_sub(max_age_days.saturating_mul(DAY_MILLIS));
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        if modified >= cutoff {
            continue;
        }
        if metadata.is_dir() {
            let _ = fs::remove_dir_all(path);
        } else if metadata.is_file() {
            let _ = fs::remove_file(path);
        }
    }
}

fn collect_cache_files(dir: &Path, files: &mut Vec<(PathBuf, u64, u64)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            collect_cache_files(&path, files);
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        files.push((path, metadata.len(), modified));
    }
}

fn cleanup_runtime_cache_dir_by_size(name: &str, max_bytes: u64) {
    let dir = PathBuf::from(app_runtime_dir(&[name]));
    let mut files = Vec::new();
    collect_cache_files(&dir, &mut files);
    let mut total: u64 = files.iter().map(|(_, size, _)| *size).sum();
    if total <= max_bytes {
        return;
    }

    files.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in files {
        if total <= max_bytes {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

fn cleanup_runtime_caches() {
    cleanup_runtime_cache_dir("file_previews", 14);
    cleanup_runtime_cache_dir("image_clipboard_cache", 90);
    cleanup_runtime_cache_dir("image_preview_cache", 90);
    cleanup_runtime_cache_dir_by_size("image_clipboard_cache", IMAGE_CLIPBOARD_CACHE_MAX_BYTES);
    cleanup_runtime_cache_dir_by_size("image_preview_cache", IMAGE_PREVIEW_CACHE_MAX_BYTES);
    cleanup_runtime_cache_dir("logs", 14);
}

#[tauri::command]
fn list_language_packs() -> Result<Vec<LanguagePackFile>, String> {
    let lang_dir = PathBuf::from(app_runtime_dir(&["lang"]));
    fs::create_dir_all(&lang_dir).map_err(|err| err.to_string())?;
    let mut packs = Vec::new();

    for entry in fs::read_dir(&lang_dir).map_err(|err| err.to_string())? {
        let entry = entry.map_err(|err| err.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }

        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) => {
                error!(
                    "read language file failed: {}: {}",
                    path.to_string_lossy(),
                    err
                );
                continue;
            }
        };
        let value: serde_json::Value = match serde_json::from_str(&content) {
            Ok(value) => value,
            Err(err) => {
                error!(
                    "parse language file failed: {}: {}",
                    path.to_string_lossy(),
                    err
                );
                continue;
            }
        };
        let Some(code) = value.get("code").and_then(|value| value.as_str()) else {
            continue;
        };
        let name = value
            .get("name")
            .and_then(|value| value.as_str())
            .unwrap_or(code)
            .to_string();
        let native_name = value
            .get("nativeName")
            .or_else(|| value.get("native_name"))
            .and_then(|value| value.as_str())
            .unwrap_or(name.as_str())
            .to_string();
        let translations = value
            .get("translations")
            .cloned()
            .filter(|value| value.is_object())
            .unwrap_or_else(|| serde_json::Value::Object(Default::default()));

        packs.push(LanguagePackFile {
            code: code.to_string(),
            name,
            native_name,
            translations,
        });
    }

    Ok(packs)
}

// 自定义筛选标签内存缓存（按文件路径隔离），消除每次切换自定义标签时的同步读盘与 JSON 反序列化。
static CUSTOM_TABS_CACHE: std::sync::LazyLock<
    std::sync::Mutex<Option<(PathBuf, serde_json::Value)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

fn invalidate_custom_tabs_cache_for(path: &Path) {
    if let Ok(mut guard) = CUSTOM_TABS_CACHE.lock() {
        if guard.as_ref().is_some_and(|(cached, _)| cached == path) {
            *guard = None;
        }
    }
}

#[tauri::command]
fn get_custom_tabs() -> Result<serde_json::Value, String> {
    let path = custom_tabs_path();
    if let Ok(guard) = CUSTOM_TABS_CACHE.lock() {
        if let Some((cached_path, cached_value)) = guard.as_ref() {
            if cached_path == &path {
                return Ok(cached_value.clone());
            }
        }
    }
    ensure_history_storage_dirs()?;
    let value = if !path.exists() {
        serde_json::Value::Array(Vec::new())
    } else {
        let content = history_store::read_file(&path)
            .and_then(|bytes| String::from_utf8(bytes).map_err(|err| err.to_string()))
            .map_err(|err| err.to_string())?;
        let parsed: serde_json::Value =
            serde_json::from_str(&content).map_err(|err| err.to_string())?;
        if parsed.is_array() {
            parsed
        } else {
            serde_json::Value::Array(Vec::new())
        }
    };
    if let Ok(mut guard) = CUSTOM_TABS_CACHE.lock() {
        *guard = Some((path, value.clone()));
    }
    Ok(value)
}

#[tauri::command]
fn save_custom_tabs(tabs: serde_json::Value) -> Result<(), String> {
    ensure_history_storage_dirs()?;
    let path = custom_tabs_path();
    let value = if tabs.is_array() {
        tabs
    } else {
        serde_json::Value::Array(Vec::new())
    };
    let content = serde_json::to_string_pretty(&value).map_err(|err| err.to_string())?;
    if let Err(err) = history_store::write_file(&path, content.as_bytes()) {
        invalidate_custom_tabs_cache_for(&path);
        return Err(err);
    }
    if let Ok(mut guard) = CUSTOM_TABS_CACHE.lock() {
        *guard = Some((path, value));
    }
    Ok(())
}

#[cfg(test)]
fn copy_history_file(source: &Path, target: &Path, overwrite: bool) -> Result<bool, String> {
    copy_history_file_with_progress(source, target, overwrite, None)
}

fn copy_history_file_with_progress(
    source: &Path,
    target: &Path,
    overwrite: bool,
    mut progress: Option<&mut HistoryArchiveProgressState>,
) -> Result<bool, String> {
    if !source.is_file() || (!overwrite && target.exists()) {
        if source.is_file() {
            if let (Some(progress), Ok(metadata)) = (progress.as_deref_mut(), fs::metadata(source))
            {
                progress.add_file(metadata.len());
            }
        }
        return Ok(false);
    }
    let source_bytes = fs::metadata(source).map_err(|err| err.to_string())?.len();
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let bytes = history_store::read_file(source)?;
    history_store::write_file(target, &bytes)?;
    if let Some(progress) = progress {
        progress.add_file(source_bytes);
    }
    Ok(true)
}

#[cfg(test)]
fn copy_history_dir_contents_recursive(source: &Path, target: &Path) -> Result<usize, String> {
    copy_history_dir_contents_recursive_with_progress(source, target, None)
}

fn copy_history_dir_contents_recursive_with_progress(
    source: &Path,
    target: &Path,
    mut progress: Option<&mut HistoryArchiveProgressState>,
) -> Result<usize, String> {
    if !source.exists() {
        return Ok(0);
    }
    fs::create_dir_all(target).map_err(|err| err.to_string())?;
    let mut copied = 0_usize;
    for entry in fs::read_dir(source).map_err(|err| err.to_string())? {
        let entry = entry.map_err(|err| err.to_string())?;
        let source_path = entry.path();
        let target_path = target.join(entry.file_name());
        if source_path.is_dir() {
            copied += copy_history_dir_contents_recursive_with_progress(
                &source_path,
                &target_path,
                progress.as_deref_mut(),
            )?;
        } else if copy_history_file_with_progress(
            &source_path,
            &target_path,
            false,
            progress.as_deref_mut(),
        )? {
            copied += 1;
        }
    }
    Ok(copied)
}

fn database_table_exists(conn: &rusqlite::Connection, table: &str) -> Result<bool, String> {
    conn.query_row(
        "select count(*) from sqlite_master where type = 'table' and name = ?1",
        [table],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .map_err(|err| err.to_string())
}

fn rewrite_internal_storage_paths(value: String, source_dir: &str, target_dir: &str) -> String {
    if value.is_empty() {
        return value;
    }
    // Managed file references are filesystem paths, not strings whose original
    // platform's separators should survive relocation. '/' also works on Windows.
    let normalized = value.replace('\\', "/");
    let root = source_dir.replace('\\', "/");
    if !root.is_empty() {
        if let Some(relative) = normalized.strip_prefix(&format!("{}/", root.trim_end_matches('/')))
        {
            if relative.starts_with("data/") || relative.starts_with("rich_formats/") {
                if relative.split('/').any(|part| {
                    part.is_empty() || part == "." || part == ".." || part.contains(':')
                }) {
                    return value;
                }
                return format!(
                    "{}/{}",
                    target_dir.replace('\\', "/").trim_end_matches('/'),
                    relative
                );
            }
        }
    }
    let source_backslash = source_dir.trim_end_matches(['\\', '/']).replace('/', "\\");
    let target_backslash = target_dir.trim_end_matches(['\\', '/']).replace('/', "\\");
    let source_slash = source_dir.trim_end_matches(['\\', '/']).replace('\\', "/");
    let target_slash = target_dir.trim_end_matches(['\\', '/']).replace('\\', "/");
    let encode = |path: &str| {
        path.bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                    (byte as char).to_string()
                }
                b' ' => "%20".to_string(),
                b':' => "%3A".to_string(),
                b'\\' => "%5C".to_string(),
                b'/' => "%2F".to_string(),
                _ => format!("%{:02X}", byte),
            })
            .collect::<String>()
    };
    let source_backslash_encoded = encode(&source_backslash);
    let target_backslash_encoded = encode(&target_backslash);
    let source_slash_encoded = encode(&source_slash);
    let target_slash_encoded = encode(&target_slash);
    value
        .replace(&source_backslash, &target_backslash)
        .replace(&source_slash, &target_slash)
        .replace(&source_backslash_encoded, &target_backslash_encoded)
        .replace(&source_slash_encoded, &target_slash_encoded)
}

#[cfg(test)]
#[path = "history_import_tests.rs"]
mod history_import_tests;

fn relocate_imported_rich_source(
    source: String,
    archive_dir: &str,
    old_dir: &str,
    target_dir: &str,
) -> Result<(String, usize), String> {
    let Some(json) = source.strip_prefix("vpaste-rich:") else {
        return Ok((
            rewrite_internal_storage_paths(source, old_dir, target_dir),
            0,
        ));
    };
    let Ok(mut meta) = serde_json::from_str::<serde_json::Value>(json) else {
        return Ok((source, 0));
    };
    let prefix = format!("{}/", old_dir.replace('\\', "/").trim_end_matches('/'));
    if old_dir.is_empty() {
        return Ok((source, 0));
    }
    let mut copied = 0;
    for field in ["html_path", "rtf_path", "png_path"] {
        let Some(path) = meta.get(field).and_then(|value| value.as_str()) else {
            continue;
        };
        let normalized = path.replace('\\', "/");
        let Some(relative) = normalized.strip_prefix(&prefix) else {
            continue;
        };
        let parts: Vec<_> = relative.split('/').collect();
        if parts.len() < 2
            || !["data", "rich_formats"].contains(&parts[0])
            || parts
                .iter()
                .any(|part| part.is_empty() || *part == "." || *part == ".." || part.contains(':'))
        {
            continue;
        }
        let relative: PathBuf = parts.iter().collect();
        let target = Path::new(target_dir).join(&relative);
        // Only rebind attachments actually carried by this archive and copied to the target.
        if Path::new(archive_dir).join(&relative).is_file() && target.is_file() {
            if field == "html_path" {
                copied += rich_card_assets::relocate(
                    path,
                    &target.to_string_lossy(),
                    Path::new(archive_dir),
                    Path::new(target_dir),
                )?;
            }
            meta[field] = serde_json::Value::String(target.to_string_lossy().into_owned());
        }
    }
    Ok((format!("vpaste-rich:{meta}"), copied))
}

fn merge_clipboard_database(
    source_dir: &str,
    target_dir: &str,
    rewrite_source_dir: &str,
) -> Result<(usize, usize, usize), String> {
    let source_db = PathBuf::from(source_dir).join("vpaste.db");
    if !source_db.exists() {
        return Ok((0, 0, 0));
    }

    let source_conn = rusqlite::Connection::open_with_flags(
        source_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|err| err.to_string())?;
    clipboard::db::validate_schema(&source_conn).map_err(|err| err.to_string())?;

    let target_db = PathBuf::from(target_dir).join("vpaste.db");
    let mut target_conn = rusqlite::Connection::open(target_db).map_err(|err| err.to_string())?;
    clipboard::db::init_schema(&target_conn).map_err(|err| err.to_string())?;
    let transaction = target_conn.transaction().map_err(|err| err.to_string())?;

    let source_columns = source_conn
        .prepare("PRAGMA table_info(clipboard)")
        .map_err(|err| err.to_string())?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| err.to_string())?
        .collect::<Result<std::collections::HashSet<_>, _>>()
        .map_err(|err| err.to_string())?;
    let pinned_expr = if source_columns.contains("pinned") {
        "coalesce(pinned, 0)"
    } else {
        "0"
    };
    let pinned_at_expr = if source_columns.contains("pinned_at") {
        "coalesce(pinned_at, 0)"
    } else {
        "0"
    };
    let select_sql = format!(
        "
        select hash, time, content, preview_content, item_type, search_index, source,
               app_source, app_icon_path, title_color, icon, label,
               {pinned_expr} as pinned, {pinned_at_expr} as pinned_at
        from clipboard
        order by time asc, id asc
        "
    );
    let mut statement = source_conn
        .prepare(&select_sql)
        .map_err(|err| err.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                row.get::<_, Option<i64>>(5)?.unwrap_or(1),
                row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                row.get::<_, Option<String>>(8)?.unwrap_or_default(),
                row.get::<_, Option<String>>(9)?.unwrap_or_default(),
                row.get::<_, Option<String>>(10)?.unwrap_or_default(),
                row.get::<_, Option<i64>>(11)?.unwrap_or(0),
                row.get::<_, Option<i64>>(12)?.unwrap_or(0),
                row.get::<_, Option<i64>>(13)?.unwrap_or(0),
            ))
        })
        .map_err(|err| err.to_string())?;

    let mut merged = 0_usize;
    let mut skipped = 0_usize;
    let mut copied_resources = 0_usize;
    for row in rows {
        let (
            hash,
            time,
            mut content,
            mut preview_content,
            item_type,
            search_index,
            mut source,
            app_source,
            mut app_icon_path,
            title_color,
            icon,
            label,
            pinned_raw,
            pinned_at_raw,
        ) = row.map_err(|err| err.to_string())?;
        let pinned = i64::from(pinned_raw != 0);
        let pinned_at = if pinned != 0 { pinned_at_raw.max(0) } else { 0 };
        if !matches!(item_type.as_str(), "Text" | "File") {
            content = rewrite_internal_storage_paths(content, rewrite_source_dir, target_dir);
            preview_content =
                rewrite_internal_storage_paths(preview_content, rewrite_source_dir, target_dir);
        }
        let relocated =
            relocate_imported_rich_source(source, source_dir, rewrite_source_dir, target_dir)?;
        source = relocated.0;
        copied_resources += relocated.1;
        app_icon_path =
            rewrite_internal_storage_paths(app_icon_path, rewrite_source_dir, target_dir);
        let changed = transaction
            .execute(
                "
                insert or ignore into clipboard(
                    hash, time, content, preview_content, item_type, search_index, source,
                    app_source, app_icon_path, title_color, icon, label, pinned, pinned_at
                )
                values(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                ",
                rusqlite::params![
                    hash,
                    time,
                    content.clone(),
                    preview_content.clone(),
                    item_type,
                    search_index,
                    source.clone(),
                    app_source,
                    app_icon_path,
                    title_color,
                    icon,
                    label,
                    pinned,
                    pinned_at
                ],
            )
            .map_err(|err| err.to_string())?;
        if changed > 0 {
            merged += 1;
        } else {
            skipped += 1;
            transaction
                .execute(
                    "
                    update clipboard
                    set time = max(time, ?1),
                        app_source = case when ?2 <> '' then ?2 else app_source end,
                        app_icon_path = case when ?3 <> '' then ?3 else app_icon_path end,
                        title_color = case when ?4 <> '' then ?4 else title_color end,
                        label = max(label, ?5),
                        pinned = max(pinned, ?6),
                        pinned_at = case
                            when max(pinned, ?6) = 0 then 0
                            else max(pinned_at, ?7)
                        end
                    where hash = ?8
                    ",
                    rusqlite::params![
                        time,
                        app_source,
                        app_icon_path,
                        title_color,
                        label,
                        pinned,
                        pinned_at,
                        hash
                    ],
                )
                .map_err(|err| err.to_string())?;
        }
    }

    if database_table_exists(&source_conn, "tags")? {
        let mut statement = source_conn
            .prepare("select name, created_at, updated_at from tags order by id")
            .map_err(|err| err.to_string())?;
        let tags = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|err| err.to_string())?;
        for tag in tags {
            let (name, created_at, updated_at) = tag.map_err(|err| err.to_string())?;
            transaction
                .execute(
                    "insert or ignore into tags(name, created_at, updated_at)
                     values(?1, ?2, ?3)",
                    rusqlite::params![name, created_at, updated_at],
                )
                .map_err(|err| err.to_string())?;
            transaction
                .execute(
                    "update tags
                     set created_at = min(created_at, ?1), updated_at = max(updated_at, ?2)
                     where name = ?3 collate nocase",
                    rusqlite::params![created_at, updated_at, name],
                )
                .map_err(|err| err.to_string())?;
        }
    }

    if database_table_exists(&source_conn, "clipboard_tags")?
        && database_table_exists(&source_conn, "tags")?
    {
        let mut statement = source_conn
            .prepare(
                "select c.hash, t.name, ct.created_at
                 from clipboard_tags ct
                 join clipboard c on c.id = ct.clipboard_id
                 join tags t on t.id = ct.tag_id
                 order by ct.created_at, c.id, t.id",
            )
            .map_err(|err| err.to_string())?;
        let associations = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|err| err.to_string())?;
        for association in associations {
            let (hash, tag_name, created_at) = association.map_err(|err| err.to_string())?;
            transaction
                .execute(
                    "insert or ignore into clipboard_tags(clipboard_id, tag_id, created_at)
                     select c.id, t.id, ?1
                     from clipboard c, tags t
                     where c.hash = ?2 and t.name = ?3 collate nocase",
                    rusqlite::params![created_at, hash, tag_name],
                )
                .map_err(|err| err.to_string())?;
        }
    }

    if database_table_exists(&source_conn, "paste_queue")? {
        let queue_query =
            "select hash, position, queued_at, time, content, preview_content, item_type,
                    search_index, source, app_source, app_icon_path, title_color, label
             from paste_queue order by position, rowid";
        let mut statement = source_conn
            .prepare(queue_query)
            .map_err(|err| err.to_string())?;
        let queue_items = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, u64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, i64>(12)?,
                ))
            })
            .map_err(|err| err.to_string())?;
        let mut next_position = transaction
            .query_row(
                "select coalesce(max(position), -1) + 1 from paste_queue",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|err| err.to_string())?;
        for queue_item in queue_items {
            let (
                hash,
                queued_at,
                time,
                mut content,
                mut preview_content,
                item_type,
                search_index,
                mut source,
                app_source,
                mut app_icon_path,
                title_color,
                label,
            ) = queue_item.map_err(|err| err.to_string())?;
            if !matches!(item_type.as_str(), "Text" | "File") {
                content = rewrite_internal_storage_paths(content, rewrite_source_dir, target_dir);
                preview_content =
                    rewrite_internal_storage_paths(preview_content, rewrite_source_dir, target_dir);
            }
            let relocated =
                relocate_imported_rich_source(source, source_dir, rewrite_source_dir, target_dir)?;
            source = relocated.0;
            copied_resources += relocated.1;
            app_icon_path =
                rewrite_internal_storage_paths(app_icon_path, rewrite_source_dir, target_dir);
            let changed = transaction
                .execute(
                    "insert or ignore into paste_queue(
                        hash, position, queued_at, time, content, preview_content, item_type,
                        search_index, source, app_source, app_icon_path, title_color, label
                     ) values(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    rusqlite::params![
                        hash,
                        next_position,
                        queued_at,
                        time,
                        content,
                        preview_content,
                        item_type,
                        search_index,
                        source,
                        app_source,
                        app_icon_path,
                        title_color,
                        label
                    ],
                )
                .map_err(|err| err.to_string())?;
            if changed > 0 {
                next_position += 1;
            }
        }
    }

    transaction.commit().map_err(|err| err.to_string())?;

    Ok((merged, skipped, copied_resources))
}

fn rebuild_current_search_index() -> Result<(), String> {
    clipboard::rebuild_search_index()
}

/// 将启动阶段的 Tantivy 索引重建与待处理更新恢复放到后台线程异步执行，
/// 防止大历史库升级 schema 时阻塞 Tauri setup 主线程及托盘/窗口初始化。
fn spawn_startup_search_index_maintenance() {
    if let Err(err) = std::thread::Builder::new()
        .name("vpaste-search-init".to_string())
        .spawn(|| {
            if !search::engine::is_ready() {
                if let Err(err) = clipboard::ensure_search_index_ready(|| true) {
                    error!("Failed to initialize clipboard search index: {err}");
                    return;
                }
            }
            if let Err(err) = search::engine::resume_pending_updates() {
                error!("Failed to resume clipboard search index updates: {err}");
            }
        })
    {
        error!("Failed to spawn startup search index maintenance thread: {err}");
    }
}

const HISTORY_ARCHIVE_METADATA: &str = "vpaste-export.json";
const HISTORY_ARCHIVE_DB: &str = "vpaste.db";
const CUSTOM_TABS_FILE: &str = "custom_tabs.json";
const HISTORY_ARCHIVE_VERSION: u32 = 3;
const HISTORY_ARCHIVE_MAGIC: &[u8] = b"VPASTE-HISTORY";
const HISTORY_ARCHIVE_METADATA_MAX_BYTES: u64 = 1024 * 1024;
const HISTORY_ARCHIVE_PATH_MAX_BYTES: u32 = 4096;
const HISTORY_ARCHIVE_DIRS: [&str; 3] = ["data", "rich_formats", "rich_preview_assets"];
// Rich assets are copied by record while rebinding their source-path identity.
const HISTORY_IMPORT_COPY_DIRS: [&str; 2] = ["data", "rich_formats"];
const HISTORY_ARCHIVE_FILES: [&str; 1] = [CUSTOM_TABS_FILE];
impl HistoryArchiveTotals {
    fn empty() -> Self {
        Self {
            total_files: 0,
            total_bytes: 0,
        }
    }

    fn add_file(&mut self, bytes: u64) {
        self.total_files += 1;
        self.total_bytes = self.total_bytes.saturating_add(bytes);
    }
}

impl HistoryArchiveProgressState {
    fn new(
        app: Option<&tauri::AppHandle>,
        operation: &'static str,
        totals: HistoryArchiveTotals,
    ) -> Self {
        Self {
            app: app.cloned(),
            operation,
            stage: "scan",
            processed_files: 0,
            total_files: totals.total_files,
            processed_bytes: 0,
            total_bytes: totals.total_bytes,
        }
    }

    fn set_stage(&mut self, stage: &'static str) {
        self.stage = stage;
        self.processed_files = 0;
        self.processed_bytes = 0;
        self.emit();
    }

    fn set_totals(&mut self, totals: HistoryArchiveTotals) {
        self.total_files = totals.total_files;
        self.total_bytes = totals.total_bytes;
        self.processed_files = 0;
        self.processed_bytes = 0;
        self.emit();
    }

    fn add_file(&mut self, bytes: u64) {
        self.processed_files = self.processed_files.saturating_add(1);
        self.processed_bytes = self.processed_bytes.saturating_add(bytes);
        self.emit();
    }

    fn finish(&mut self) {
        self.stage = "done";
        self.processed_files = self.total_files;
        self.processed_bytes = self.total_bytes;
        self.emit();
    }

    fn emit(&self) {
        if let Some(app) = &self.app {
            let payload = HistoryArchiveProgressPayload {
                operation: self.operation.to_string(),
                stage: self.stage.to_string(),
                processed_files: self.processed_files,
                total_files: self.total_files,
                processed_bytes: self.processed_bytes,
                total_bytes: self.total_bytes,
            };
            let _ = app.emit("history-archive-progress", payload);
        }
    }
}

fn add_path_totals(path: &Path, totals: &mut HistoryArchiveTotals) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            add_path_totals(&entry.path(), totals)?;
        }
    } else if path.is_file() {
        let bytes = fs::metadata(path).map_err(|err| err.to_string())?.len();
        totals.add_file(bytes);
    }
    Ok(())
}

fn history_export_totals(root: &Path) -> Result<HistoryArchiveTotals, String> {
    let mut totals = HistoryArchiveTotals::empty();
    add_path_totals(&root.join(HISTORY_ARCHIVE_DB), &mut totals)?;
    for file_name in HISTORY_ARCHIVE_FILES {
        add_path_totals(&root.join(file_name), &mut totals)?;
    }
    for dir_name in HISTORY_ARCHIVE_DIRS {
        add_path_totals(&root.join(dir_name), &mut totals)?;
    }
    Ok(totals)
}

fn history_import_payload_totals(root: &Path) -> Result<HistoryArchiveTotals, String> {
    let mut totals = HistoryArchiveTotals::empty();
    for file_name in HISTORY_ARCHIVE_FILES {
        add_path_totals(&root.join(file_name), &mut totals)?;
    }
    for dir_name in HISTORY_IMPORT_COPY_DIRS {
        add_path_totals(&root.join(dir_name), &mut totals)?;
    }
    Ok(totals)
}

fn archive_path_name(root: &Path, path: &Path) -> Result<String, String> {
    path.strip_prefix(root)
        .map_err(|err| err.to_string())
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
}

fn write_u32(writer: &mut File, value: u32) -> Result<(), String> {
    writer
        .write_all(&value.to_le_bytes())
        .map_err(|err| err.to_string())
}

fn write_u64(writer: &mut File, value: u64) -> Result<(), String> {
    writer
        .write_all(&value.to_le_bytes())
        .map_err(|err| err.to_string())
}

fn read_u32(reader: &mut File) -> Result<u32, String> {
    let mut bytes = [0_u8; 4];
    reader
        .read_exact(&mut bytes)
        .map_err(|err| err.to_string())?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64(reader: &mut File) -> Result<u64, String> {
    let mut bytes = [0_u8; 8];
    reader
        .read_exact(&mut bytes)
        .map_err(|err| err.to_string())?;
    Ok(u64::from_le_bytes(bytes))
}

fn write_history_archive_header(
    writer: &mut File,
    metadata: &serde_json::Value,
    entry_count: u64,
) -> Result<(), String> {
    let metadata_bytes = metadata.to_string().into_bytes();
    writer
        .write_all(HISTORY_ARCHIVE_MAGIC)
        .map_err(|err| err.to_string())?;
    write_u32(writer, HISTORY_ARCHIVE_VERSION)?;
    write_u64(writer, metadata_bytes.len() as u64)?;
    writer
        .write_all(&metadata_bytes)
        .map_err(|err| err.to_string())?;
    write_u64(writer, entry_count)
}

fn read_history_archive_header(reader: &mut File) -> Result<(serde_json::Value, u64), String> {
    let mut magic = vec![0_u8; HISTORY_ARCHIVE_MAGIC.len()];
    reader
        .read_exact(&mut magic)
        .map_err(|_| "导入文件不是有效的 vPaste 历史包".to_string())?;
    if magic != HISTORY_ARCHIVE_MAGIC {
        return Err("导入文件不是有效的 vPaste 历史包".to_string());
    }

    let version = read_u32(reader)?;
    if version != HISTORY_ARCHIVE_VERSION {
        return Err(format!("不支持的 vPaste 历史包版本：{}", version));
    }

    let metadata_len = read_u64(reader)?;
    if metadata_len == 0 || metadata_len > HISTORY_ARCHIVE_METADATA_MAX_BYTES {
        return Err("vPaste 历史包元数据无效".to_string());
    }
    let mut metadata_bytes = vec![0_u8; metadata_len as usize];
    reader
        .read_exact(&mut metadata_bytes)
        .map_err(|err| err.to_string())?;
    let metadata = serde_json::from_slice::<serde_json::Value>(&metadata_bytes)
        .map_err(|_| "vPaste 历史包元数据无法解析".to_string())?;
    if metadata.get("format").and_then(|value| value.as_str()) != Some("vpaste-history") {
        return Err("导入文件不是有效的 vPaste 历史包".to_string());
    }

    let entry_count = read_u64(reader)?;
    Ok((metadata, entry_count))
}

fn write_history_archive_entry_header(
    writer: &mut File,
    name: &str,
    size: u64,
) -> Result<(), String> {
    let name_bytes = name.as_bytes();
    if name_bytes.is_empty() || name_bytes.len() > HISTORY_ARCHIVE_PATH_MAX_BYTES as usize {
        return Err(format!("archive path is invalid: {name}"));
    }
    write_u32(writer, name_bytes.len() as u32)?;
    writer
        .write_all(name_bytes)
        .map_err(|err| err.to_string())?;
    write_u64(writer, size)
}

fn read_history_archive_entry_header(reader: &mut File) -> Result<(String, u64), String> {
    let path_len = read_u32(reader)?;
    if path_len == 0 || path_len > HISTORY_ARCHIVE_PATH_MAX_BYTES {
        return Err("vPaste 历史包包含无效路径".to_string());
    }
    let mut path_bytes = vec![0_u8; path_len as usize];
    reader
        .read_exact(&mut path_bytes)
        .map_err(|err| err.to_string())?;
    let name =
        String::from_utf8(path_bytes).map_err(|_| "vPaste 历史包包含无效路径".to_string())?;
    let size = read_u64(reader)?;
    Ok((name, size))
}

fn validate_archive_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('\\') {
        return Err("vPaste 历史包包含无效路径".to_string());
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return Err("vPaste 历史包包含无效路径".to_string());
    }
    if path
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err("vPaste 历史包包含无效路径".to_string());
    }
    if name != HISTORY_ARCHIVE_DB
        && name != CUSTOM_TABS_FILE
        && !name.starts_with("data/")
        && !name.starts_with("rich_formats/")
        && !name.starts_with("rich_preview_assets/")
    {
        return Err("vPaste 历史包包含不受支持的路径".to_string());
    }
    Ok(())
}

fn validate_archive_metadata(metadata: &serde_json::Value) -> Result<String, String> {
    let source_dir = metadata
        .get("source_dir")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "vPaste 历史包缺少来源目录信息".to_string())?
        .to_string();
    Ok(source_dir)
}

fn validate_history_archive(archive_path: &str) -> Result<(String, HistoryArchiveTotals), String> {
    let mut reader = File::open(archive_path).map_err(|err| err.to_string())?;
    let (metadata, entry_count) = read_history_archive_header(&mut reader)?;
    let source_dir = validate_archive_metadata(&metadata)?;
    let mut totals = HistoryArchiveTotals::empty();
    let mut has_db = false;
    let mut names = HashSet::new();

    for _ in 0..entry_count {
        let (name, size) = read_history_archive_entry_header(&mut reader)?;
        validate_archive_entry_name(&name)?;
        if !names.insert(name.clone()) {
            return Err("vPaste 历史包包含重复路径".to_string());
        }
        if name == HISTORY_ARCHIVE_DB {
            has_db = true;
        }
        totals.add_file(size);
        reader
            .seek(SeekFrom::Current(size as i64))
            .map_err(|err| err.to_string())?;
    }

    if !has_db {
        return Err("导入文件不是有效的 vPaste 历史包".to_string());
    }
    let position = reader.stream_position().map_err(|err| err.to_string())?;
    let length = reader.metadata().map_err(|err| err.to_string())?.len();
    if position != length {
        return Err("vPaste 历史包末尾包含无效数据".to_string());
    }
    Ok((source_dir, totals))
}

fn add_path_to_history_archive(
    root: &Path,
    path: &Path,
    writer: &mut File,
    progress: &mut HistoryArchiveProgressState,
) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            add_path_to_history_archive(root, &entry.path(), writer, progress)?;
        }
    } else if path.is_file() {
        let name = archive_path_name(root, path)?;
        validate_archive_entry_name(&name)?;
        let source_bytes = fs::metadata(path).map_err(|err| err.to_string())?.len();
        write_history_archive_entry_header(writer, &name, source_bytes)?;
        let mut source = File::open(path).map_err(|err| err.to_string())?;
        io::copy(&mut source, writer).map_err(|err| err.to_string())?;
        progress.add_file(source_bytes);
    }
    Ok(())
}

fn export_history_archive_impl(
    app: Option<&tauri::AppHandle>,
    archive_path: String,
) -> Result<HistoryArchiveInfo, String> {
    let _cleanup = auto_cleanup::pause();
    ensure_history_storage_dirs()?;
    clipboard::db::try_init().map_err(|err| err.to_string())?;
    let _: (i64, i64, i64) = clipboard::db::db()
        .query_row("pragma wal_checkpoint(full)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|err| format!("checkpoint history database failed: {err}"))?;
    let root = PathBuf::from(history_storage_dir());
    let mut progress =
        HistoryArchiveProgressState::new(app, "export", history_export_totals(&root)?);
    progress.emit();
    let archive_path_buf = PathBuf::from(&archive_path);
    if let Some(parent) = archive_path_buf.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }

    let mut writer = File::create(&archive_path_buf).map_err(|err| err.to_string())?;

    progress.set_stage("write");
    let metadata = serde_json::json!({
        "format": "vpaste-history",
        "version": HISTORY_ARCHIVE_VERSION,
        "exported_at": now_millis(),
        "source_dir": root.to_string_lossy().to_string(),
    });
    write_history_archive_header(&mut writer, &metadata, progress.total_files as u64)?;

    add_path_to_history_archive(
        &root,
        &root.join(HISTORY_ARCHIVE_DB),
        &mut writer,
        &mut progress,
    )?;
    for file_name in HISTORY_ARCHIVE_FILES {
        add_path_to_history_archive(&root, &root.join(file_name), &mut writer, &mut progress)?;
    }
    for dir_name in HISTORY_ARCHIVE_DIRS {
        add_path_to_history_archive(&root, &root.join(dir_name), &mut writer, &mut progress)?;
    }
    writer.flush().map_err(|err| err.to_string())?;
    progress.finish();

    Ok(HistoryArchiveInfo {
        archive_path,
        merged_items: 0,
        skipped_items: 0,
        copied_files: 0,
        message: "历史已导出".to_string(),
    })
}

#[tauri::command]
async fn export_history_archive(
    app: tauri::AppHandle,
    archive_path: String,
) -> Result<HistoryArchiveInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        export_history_archive_impl(Some(&app), archive_path)
    })
    .await
    .map_err(|err| format!("导出任务失败：{err}"))?
}

fn extract_history_archive(
    archive_path: &str,
    target_dir: &Path,
    progress: &mut HistoryArchiveProgressState,
) -> Result<(), String> {
    let (_, totals) = validate_history_archive(archive_path)?;
    let mut reader = File::open(archive_path).map_err(|err| err.to_string())?;
    let (metadata, entry_count) = read_history_archive_header(&mut reader)?;
    progress.set_totals(totals);
    progress.set_stage("extract");

    fs::create_dir_all(target_dir).map_err(|err| err.to_string())?;
    fs::write(
        target_dir.join(HISTORY_ARCHIVE_METADATA),
        metadata.to_string(),
    )
    .map_err(|err| err.to_string())?;

    for _ in 0..entry_count {
        let (name, size) = read_history_archive_entry_header(&mut reader)?;
        validate_archive_entry_name(&name)?;
        let outpath = target_dir.join(&name);
        if let Some(parent) = outpath.parent() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let mut outfile = File::create(&outpath).map_err(|err| err.to_string())?;
        let copied = io::copy(&mut Read::by_ref(&mut reader).take(size), &mut outfile)
            .map_err(|err| err.to_string())?;
        if copied != size {
            return Err("vPaste 历史包内容不完整".to_string());
        }
        progress.add_file(copied);
    }
    Ok(())
}

fn import_custom_tabs(
    source: &Path,
    target: &Path,
    progress: Option<&mut HistoryArchiveProgressState>,
) -> Result<bool, String> {
    if !source.is_file() {
        return Ok(false);
    }
    let bytes = history_store::read_file(source)?;
    let imported: Vec<serde_json::Value> = serde_json::from_slice(&bytes)
        .map_err(|err| format!("Invalid imported custom tabs: {err}"))?;
    let mut local: Vec<serde_json::Value> = if target.exists() {
        serde_json::from_slice(&history_store::read_file(target)?)
            .map_err(|err| format!("Invalid local custom tabs: {err}"))?
    } else {
        Vec::new()
    };
    let mut ids: std::collections::HashSet<String> = local
        .iter()
        .filter_map(|tab| tab.get("id").and_then(|id| id.as_str()).map(str::to_owned))
        .collect();
    let mut changed = false;
    for tab in imported {
        let id = tab
            .get("id")
            .and_then(|id| id.as_str())
            .ok_or_else(|| "Imported custom tab is missing a string id".to_string())?;
        if tab.get("name").and_then(|name| name.as_str()).is_none() {
            return Err("Imported custom tab is missing a string name".to_string());
        }
        if ids.insert(id.to_owned()) {
            local.push(tab);
            changed = true;
        }
    }
    if changed {
        let merged = serde_json::to_vec_pretty(&local).map_err(|err| err.to_string())?;
        history_store::write_file(target, &merged)?;
        invalidate_custom_tabs_cache_for(target);
    }
    if let Some(progress) = progress {
        progress.add_file(bytes.len() as u64);
    }
    Ok(changed)
}

fn prepare_history_import(
    archive_path: &str,
    target_dir: &str,
    progress: &mut HistoryArchiveProgressState,
) -> Result<(tempfile::TempDir, String), String> {
    let (rewrite_source_dir, _) = validate_history_archive(archive_path)?;
    let temp_dir = tempfile::tempdir().map_err(|err| err.to_string())?;
    extract_history_archive(archive_path, temp_dir.path(), progress)?;

    let source_db = temp_dir.path().join(HISTORY_ARCHIVE_DB);
    if !source_db.exists() {
        return Err("导入文件不是有效的 vPaste 历史包".to_string());
    }

    let source_conn = rusqlite::Connection::open_with_flags(
        &source_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|err| err.to_string())?;
    clipboard::db::validate_schema(&source_conn).map_err(|err| err.to_string())?;
    drop(source_conn);
    clipboard::db::validate_existing_database(&PathBuf::from(target_dir).join(HISTORY_ARCHIVE_DB))
        .map_err(|err| err.to_string())?;
    Ok((temp_dir, rewrite_source_dir))
}

fn import_history_archive_impl(
    app: tauri::AppHandle,
    archive_path: String,
) -> Result<HistoryArchiveInfo, String> {
    let _cleanup = auto_cleanup::pause();
    auto_cleanup::request();
    ensure_history_storage_dirs()?;
    let target_dir = history_storage_dir();
    let mut progress =
        HistoryArchiveProgressState::new(Some(&app), "import", HistoryArchiveTotals::empty());
    progress.emit();
    let (temp_dir, rewrite_source_dir) =
        prepare_history_import(&archive_path, &target_dir, &mut progress)?;
    progress.set_totals(history_import_payload_totals(temp_dir.path())?);
    progress.set_stage("copy");
    let mut copied_files = 0_usize;
    for file_name in HISTORY_ARCHIVE_FILES {
        let source_path = temp_dir.path().join(file_name);
        if import_custom_tabs(
            &source_path,
            &PathBuf::from(&target_dir).join(file_name),
            Some(&mut progress),
        )? {
            copied_files += 1;
        }
    }
    for dir_name in HISTORY_IMPORT_COPY_DIRS {
        copied_files += copy_history_dir_contents_recursive_with_progress(
            &temp_dir.path().join(dir_name),
            &PathBuf::from(&target_dir).join(dir_name),
            Some(&mut progress),
        )?;
    }

    progress.set_totals(HistoryArchiveTotals::empty());
    progress.set_stage("merge");
    let (merged_items, skipped_items, copied_resources) = merge_clipboard_database(
        temp_dir.path().to_str().unwrap_or(""),
        &target_dir,
        &rewrite_source_dir,
    )?;
    copied_files += copied_resources;
    clipboard::db::try_init().map_err(|err| err.to_string())?;
    progress.set_stage("index");
    if let Err(err) = rebuild_current_search_index() {
        error!(
            "Failed to rebuild search index after importing history: {}",
            err
        );
    }
    if let Ok(tabs) = get_custom_tabs() {
        let _ = app.emit_to(
            "clipboard",
            "custom-tabs-changed",
            serde_json::json!({ "tabs": tabs }),
        );
    }
    paste_queue::emit_state(&app);
    progress.finish();
    let _ = app.emit("history-reset", ());

    Ok(HistoryArchiveInfo {
        archive_path,
        merged_items,
        skipped_items,
        copied_files,
        message: format!(
            "导入完成，合并 {} 条，跳过重复 {} 条，复制 {} 个文件",
            merged_items, skipped_items, copied_files
        ),
    })
}

#[tauri::command]
async fn import_history_archive(
    app: tauri::AppHandle,
    archive_path: String,
) -> Result<HistoryArchiveInfo, String> {
    tauri::async_runtime::spawn_blocking(move || import_history_archive_impl(app, archive_path))
        .await
        .map_err(|err| format!("导入任务失败：{err}"))?
}

#[cfg(test)]
mod history_archive_v3_tests {
    use super::*;

    fn archive_with_entries(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let mut archive = tempfile::NamedTempFile::new().unwrap();
        let metadata = serde_json::json!({
            "format": "vpaste-history",
            "version": 3,
            "exported_at": 1,
            "source_dir": "/old/history"
        });
        write_history_archive_header(archive.as_file_mut(), &metadata, entries.len() as u64)
            .unwrap();
        for (name, bytes) in entries {
            write_history_archive_entry_header(archive.as_file_mut(), name, bytes.len() as u64)
                .unwrap();
            archive.as_file_mut().write_all(bytes).unwrap();
        }
        archive.as_file_mut().flush().unwrap();
        archive
    }

    #[test]
    fn v3_metadata_has_no_encryption_node() {
        let archive = archive_with_entries(&[(HISTORY_ARCHIVE_DB, b"sqlite")]);
        let mut reader = File::open(archive.path()).unwrap();
        let (metadata, _) = read_history_archive_header(&mut reader).unwrap();
        assert_eq!(metadata["version"], 3);
        assert!(metadata.get("encryption").is_none());
        validate_history_archive(archive.path().to_str().unwrap()).unwrap();
    }

    #[test]
    fn unsupported_archive_version_has_no_migration_instructions() {
        let archive = tempfile::NamedTempFile::new().unwrap();
        let mut file = archive.reopen().unwrap();
        file.write_all(HISTORY_ARCHIVE_MAGIC).unwrap();
        file.write_all(&2_u32.to_le_bytes()).unwrap();
        file.flush().unwrap();
        let error =
            read_history_archive_header(&mut File::open(archive.path()).unwrap()).unwrap_err();
        assert!(error.contains("不支持的 vPaste 历史包版本"));
        assert!(!error.contains("converter"));
    }

    #[test]
    fn unsupported_import_payload_cannot_copy_attachments_or_create_destination_database() {
        let root = tempfile::tempdir().unwrap();
        let source_path = root.path().join("unsupported.db");
        let connection = rusqlite::Connection::open(&source_path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE clipboard(content TEXT); INSERT INTO clipboard VALUES('untouched');",
            )
            .unwrap();
        drop(connection);
        let bytes = fs::read(source_path).unwrap();
        let archive = archive_with_entries(&[
            (HISTORY_ARCHIVE_DB, &bytes),
            ("data/new-attachment", b"must not be copied"),
            (CUSTOM_TABS_FILE, b"[]"),
        ]);
        let target = root.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("existing-file"), b"kept").unwrap();
        let mut progress =
            HistoryArchiveProgressState::new(None, "import", HistoryArchiveTotals::empty());
        assert!(prepare_history_import(
            archive.path().to_str().unwrap(),
            target.to_str().unwrap(),
            &mut progress
        )
        .is_err());
        assert_eq!(fs::read(target.join("existing-file")).unwrap(), b"kept");
        assert_eq!(fs::read_dir(target).unwrap().count(), 1);
    }

    #[test]
    fn rejects_duplicate_unsafe_and_trailing_entries() {
        let duplicate =
            archive_with_entries(&[(HISTORY_ARCHIVE_DB, b"one"), (HISTORY_ARCHIVE_DB, b"two")]);
        assert!(validate_history_archive(duplicate.path().to_str().unwrap())
            .unwrap_err()
            .contains("重复"));

        let unsafe_path = archive_with_entries(&[(HISTORY_ARCHIVE_DB, b"db"), ("../x", b"x")]);
        assert!(validate_history_archive(unsafe_path.path().to_str().unwrap()).is_err());

        let mut trailing = archive_with_entries(&[(HISTORY_ARCHIVE_DB, b"db")]);
        trailing.as_file_mut().write_all(b"extra").unwrap();
        trailing.as_file_mut().flush().unwrap();
        assert!(validate_history_archive(trailing.path().to_str().unwrap())
            .unwrap_err()
            .contains("末尾"));
    }

    #[test]
    fn database_merge_preserves_tags_and_paste_queue() {
        let workspace = tempfile::tempdir().unwrap();
        let source_dir = workspace.path().join("source");
        let target_dir = workspace.path().join("target");
        fs::create_dir_all(&source_dir).unwrap();
        fs::create_dir_all(&target_dir).unwrap();

        let source_db = source_dir.join(HISTORY_ARCHIVE_DB);
        let source_conn = rusqlite::Connection::open(&source_db).unwrap();
        clipboard::db::init_schema(&source_conn).unwrap();
        source_conn
            .execute(
                "insert into clipboard(
                    id, hash, time, content, preview_content, item_type, search_index, source,
                    app_source, app_icon_path, title_color, icon, label
                 ) values(1, 'imported', 10, 'body', 'body', 'Text', 1, '', '', '', '', '', 0)",
                [],
            )
            .unwrap();
        source_conn
            .execute(
                "insert into tags(id, name, created_at, updated_at)
                 values(7, 'important', 11, 12)",
                [],
            )
            .unwrap();
        source_conn
            .execute(
                "insert into clipboard_tags(clipboard_id, tag_id, created_at)
                 values(1, 7, 13)",
                [],
            )
            .unwrap();
        source_conn
            .execute(
                "insert into paste_queue(
                    hash, position, queued_at, time, content, preview_content, item_type,
                    search_index, source, app_source, app_icon_path, title_color, label
                 ) values('imported', 0, 14, 10, 'body', 'body', 'Text', 1, '', '', '', '', 0)",
                [],
            )
            .unwrap();
        drop(source_conn);

        let target_db = target_dir.join(HISTORY_ARCHIVE_DB);
        let target_conn = rusqlite::Connection::open(&target_db).unwrap();
        clipboard::db::init_schema(&target_conn).unwrap();
        target_conn
            .execute(
                "insert into paste_queue(
                    hash, position, queued_at, time, content, preview_content, item_type,
                    search_index, source, app_source, app_icon_path, title_color, label
                 ) values('existing', 0, 1, 1, 'existing', 'existing', 'Text', 1, '', '', '', '', 0)",
                [],
            )
            .unwrap();
        drop(target_conn);

        assert_eq!(
            merge_clipboard_database(
                source_dir.to_str().unwrap(),
                target_dir.to_str().unwrap(),
                "/old/history",
            )
            .unwrap(),
            (1, 0, 0)
        );

        let target_conn = rusqlite::Connection::open(target_db).unwrap();
        let imported_tag: String = target_conn
            .query_row(
                "select t.name
                 from clipboard_tags ct
                 join clipboard c on c.id = ct.clipboard_id
                 join tags t on t.id = ct.tag_id
                 where c.hash = 'imported'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let imported_queue: (i64, String) = target_conn
            .query_row(
                "select position, content from paste_queue where hash = 'imported'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();

        assert_eq!(imported_tag, "important");
        assert_eq!(imported_queue, (1, "body".to_string()));
    }
}

#[cfg(test)]
mod file_preview_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn ordinary_files_do_not_request_shell_thumbnails() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let previous = GLOBAL_APP_DATA_DIR
            .lock()
            .unwrap()
            .replace(workspace.path().to_string_lossy().into_owned());
        for extension in ["mp4", "mov", "mp3", "docx", "zip"] {
            let file = workspace.path().join(format!("sample.{extension}"));
            fs::write(&file, b"file preview must not invoke a Shell handler").unwrap();
            let info = build_file_preview_info(
                serde_json::to_string(&vec![file.to_string_lossy()]).unwrap(),
            )
            .unwrap();
            assert_eq!(info.kind, "single-icon");
            assert!(info.preview_path.is_empty());
            assert_eq!((info.image_width, info.image_height), (None, None));
        }
        *GLOBAL_APP_DATA_DIR.lock().unwrap() = previous;
        assert!(
            !workspace.path().join("file_previews").exists(),
            "ordinary files must not even initialize the Shell thumbnail cache"
        );
    }

    #[test]
    fn gif_file_preview_uses_original_path_and_dimensions() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        *GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(workspace.path().to_string_lossy().into_owned());
        let gif_path = workspace.path().join("sample.gif");
        let image = image::RgbaImage::from_pixel(2, 3, image::Rgba([255, 0, 0, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Gif)
            .unwrap();
        fs::write(&gif_path, bytes).unwrap();

        let info = build_file_preview_info(
            serde_json::to_string(&vec![gif_path.to_string_lossy().to_string()]).unwrap(),
        )
        .unwrap();

        assert_eq!(info.kind, "single-preview");
        assert_eq!(info.preview_path, gif_path.to_string_lossy());
        assert_eq!(info.image_width, Some(2));
        assert_eq!(info.image_height, Some(3));
    }

    #[test]
    fn image_file_preview_uses_original_path_for_file_semantics() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        *GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(workspace.path().to_string_lossy().into_owned());
        let image_path = workspace.path().join("sample.png");
        let image = image::RgbaImage::from_pixel(4, 5, image::Rgba([0, 128, 255, 255]));
        image
            .save_with_format(&image_path, image::ImageFormat::Png)
            .unwrap();

        let info = build_file_preview_info(
            serde_json::to_string(&vec![image_path.to_string_lossy().to_string()]).unwrap(),
        )
        .unwrap();

        assert_eq!(info.kind, "single-preview");
        assert_eq!(info.preview_path, image_path.to_string_lossy());
        assert_eq!(info.image_width, Some(4));
        assert_eq!(info.image_height, Some(5));
    }

    #[test]
    fn multiple_file_preview_leaves_secondary_text_for_frontend_i18n() {
        let workspace = tempfile::tempdir().unwrap();
        let first_path = workspace.path().join("first.txt");
        let second_path = workspace.path().join("second.txt");
        fs::write(&first_path, "first").unwrap();
        fs::write(&second_path, "second").unwrap();

        let info = build_file_preview_info(
            serde_json::to_string(&vec![
                first_path.to_string_lossy().to_string(),
                second_path.to_string_lossy().to_string(),
            ])
            .unwrap(),
        )
        .unwrap();

        assert_eq!(info.kind, "multiple");
        assert_eq!(info.display_path, first_path.to_string_lossy());
        assert!(info.secondary_text.is_empty());
        assert!(!info.contains_directories);
    }

    #[test]
    fn multiple_file_preview_reports_when_the_selection_contains_a_directory() {
        let workspace = tempfile::tempdir().unwrap();
        let file_path = workspace.path().join("first.txt");
        let directory_path = workspace.path().join("folder");
        fs::write(&file_path, "first").unwrap();
        fs::create_dir(&directory_path).unwrap();

        let info = build_file_preview_info(
            serde_json::to_string(&vec![
                file_path.to_string_lossy().to_string(),
                directory_path.to_string_lossy().to_string(),
            ])
            .unwrap(),
        )
        .unwrap();

        assert_eq!(info.kind, "multiple");
        assert!(info.contains_directories);
    }

    #[test]
    fn missing_text_and_pdf_files_use_the_missing_file_presentation() {
        let workspace = tempfile::tempdir().unwrap();
        for (extension, available_kind) in [("txt", "text-preview"), ("pdf", "pdf-preview")] {
            let file = workspace.path().join(format!("sample.{extension}"));
            let content = serde_json::to_string(&[file.to_string_lossy()]).unwrap();
            let missing = build_file_preview_info(content.clone()).unwrap();
            assert!(!missing.exists);
            assert_eq!(missing.kind, "single-icon", "{extension}");
            assert_eq!(missing.missing_paths, vec![file.to_string_lossy()]);

            fs::write(&file, b"fixture document").unwrap();
            let available = build_file_preview_info(content).unwrap();
            assert!(available.exists);
            assert_eq!(available.kind, available_kind);
        }
    }
}

#[tauri::command]
fn get_storage_paths() -> StoragePaths {
    StoragePaths {
        app_data_dir: get_app_data_dir(),
        config_path: splicing_with_app_data_dir(&["config.json"]),
        history_storage_dir: history_storage_dir(),
        database_path: splicing_with_history_storage_dir(&["vpaste.db"]),
        internal_data_dir: splicing_with_history_storage_dir(&["data"]),
        search_index_dir: app_runtime_dir(&["search"]),
        logs_dir: app_runtime_dir(&["logs"]),
        file_previews_dir: app_runtime_dir(&["file_previews"]),
        image_clipboard_cache_dir: app_runtime_dir(&["image_clipboard_cache"]),
    }
}

#[tauri::command]
async fn estimate_storage_cleanup(days: u64) -> Result<StorageCleanupInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let estimate = clipboard::cleanup_estimate(days)?;
        Ok(StorageCleanupInfo {
            bytes: estimate.bytes,
            items: estimate.items,
        })
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn estimate_auto_cleanup(
    policy: config::AutoCleanupPolicy,
) -> Result<StorageCleanupInfo, String> {
    policy.validate()?;
    tauri::async_runtime::spawn_blocking(move || {
        let estimate = clipboard::auto_cleanup_estimate(policy)?;
        Ok(StorageCleanupInfo {
            bytes: estimate.bytes,
            items: estimate.items,
        })
    })
    .await
    .map_err(|err| err.to_string())?
}

fn should_emit_history_reset_after_storage_cleanup(cleaned_items: usize) -> bool {
    cleaned_items > 0
}

fn discard_native_history_removal() -> bool {
    let discarded = clipboard::native_removal::discard();
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if discarded {
        winui_panel::history_removal_discarded();
    }
    #[cfg(target_os = "macos")]
    if discarded {
        native_panel::history_removal_discarded();
    }
    discarded
}

#[tauri::command]
async fn cleanup_storage_history(
    app: tauri::AppHandle,
    days: u64,
) -> Result<StorageCleanupInfo, String> {
    let info = tauri::async_runtime::spawn_blocking(move || {
        let (_activity, _storage) = (auto_cleanup::pause(), image_ocr::storage_guard());
        let estimate = clipboard::cleanup_older_than(days)?;
        let discarded = discard_native_history_removal();
        Ok::<_, String>((
            StorageCleanupInfo {
                bytes: estimate.bytes,
                items: estimate.items,
            },
            discarded,
        ))
    })
    .await
    .map_err(|err| err.to_string())??;
    let (info, discarded) = info;
    if should_emit_history_reset_after_storage_cleanup(info.items) {
        let _ = app.emit("history-reset", ());
    } else if discarded {
        let _ = app.emit("listen_new_clipboard", ());
    }
    Ok(info)
}

#[tauri::command]
fn get_config(app: tauri::AppHandle, skip_autostart_refresh: Option<bool>) -> String {
    if skip_autostart_refresh != Some(true) && !memory_profile_active() {
        if let Err(err) = refresh_stored_autostart_from_system(&app) {
            error!("Failed to refresh stored autostart status: {}", err);
        }
    }
    let mut payload = serde_json::to_value(config::get()).unwrap();
    payload["system_language"] = serde_json::Value::String(config::default_language());
    payload.to_string()
}

fn refresh_stored_autostart_from_system(app: &tauri::AppHandle) -> Result<bool, String> {
    let current = config::get();
    let actual_startup = check_autostart_enabled(app)?;
    if current.startup != actual_startup {
        info!(
            "Updating stored autostart preference from {} to actual status {}",
            current.startup, actual_startup
        );
        config::update(|config| config.startup = actual_startup);
    }
    Ok(actual_startup)
}

fn is_blocked_main_shortcut_for_platform(shortcut: Shortcut, is_windows: bool) -> bool {
    match shortcut.key {
        Code::KeyV => {
            shortcut.mods
                == if is_windows {
                    Modifiers::CONTROL
                } else {
                    Modifiers::SUPER
                }
        }
        Code::Space => shortcut.mods == Modifiers::ALT || shortcut.mods == Modifiers::SUPER,
        Code::Tab | Code::KeyQ => shortcut.mods == Modifiers::SUPER,
        _ => false,
    }
}

fn is_reserved_quick_input_shortcut_for_platform(shortcut: Shortcut, is_macos: bool) -> bool {
    shortcut.mods - Modifiers::SHIFT == Modifiers::ALT
        && match shortcut.key {
            Code::Digit1
            | Code::Digit2
            | Code::Digit3
            | Code::Digit4
            | Code::Digit5
            | Code::Digit6
            | Code::Digit7
            | Code::Digit8
            | Code::Digit9 => true,
            Code::KeyA | Code::KeyF => is_macos,
            _ => false,
        }
}

fn parse_shortcut(shortcut: &str, label: &str) -> Result<Shortcut, String> {
    let normalized = shortcut
        .split('+')
        .map(|part| match part.trim().to_ascii_lowercase().as_str() {
            "meta" | "win" | "windows" => "Super",
            "return" => "Enter",
            "spacebar" => "Space",
            _ => part.trim(),
        })
        .collect::<Vec<_>>()
        .join("+");
    normalized
        .parse::<Shortcut>()
        .map_err(|err| format!("{}快捷键无效或暂不支持：{} ({})", label, shortcut, err))
}

type Binding = Result<Option<Shortcut>, String>;

fn parse_optional_shortcut(shortcut: Option<&str>, label: &str) -> Binding {
    shortcut
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| parse_shortcut(value, label))
        .transpose()
}

fn validate_main_window_shortcut(shortcut: Option<&str>) -> Binding {
    let Some(key) = parse_optional_shortcut(shortcut, "唤起主窗口")? else {
        return Ok(None);
    };
    if key.mods.is_empty() {
        return Err("唤起主窗口快捷键至少需要包含一个修饰键".into());
    }
    if is_blocked_main_shortcut_for_platform(key, cfg!(target_os = "windows")) {
        return Err("该唤起主窗口快捷键被系统保留，请换一个快捷键".into());
    }
    if is_reserved_quick_input_shortcut_for_platform(key, cfg!(target_os = "macos")) {
        return Err("该快捷键已保留给快捷输入，请换一个快捷键".into());
    }
    Ok(Some(key))
}

fn validate_paste_as_text_shortcut(shortcut: Option<&str>) -> Binding {
    let Some(key) = parse_optional_shortcut(shortcut, "粘贴为文本")? else {
        return Ok(None);
    };
    if is_reserved_quick_input_shortcut_for_platform(key, cfg!(target_os = "macos")) {
        return Err("该快捷键已保留给快捷输入，请换一个快捷键".into());
    }
    if matches!(
        key.key,
        Code::Space
            | Code::ArrowDown
            | Code::ArrowLeft
            | Code::ArrowRight
            | Code::Tab
            | Code::Escape
    ) || (key.key == Code::KeyF && key.mods.intersects(Modifiers::CONTROL | Modifiers::SUPER))
        || (key.mods.is_empty()
            && (matches!(key.key, Code::Enter | Code::F2 | Code::KeyP)
                || key.key
                    == if cfg!(target_os = "macos") {
                        Code::Backspace
                    } else {
                        Code::Delete
                    }))
    {
        return Err("该快捷键已被主窗口操作占用，请换一个快捷键".into());
    }
    Ok(Some(key))
}

fn validate_paste_queue_shortcut(shortcut: Option<&str>) -> Binding {
    let Some(key) = parse_optional_shortcut(shortcut, "开关粘贴队列")? else {
        return Ok(None);
    };
    if key.mods.is_empty() {
        return Err("粘贴队列快捷键至少需要包含一个修饰键".into());
    }
    if key.key == Code::KeyV && (key.mods == Modifiers::CONTROL || key.mods == Modifiers::SUPER) {
        return Err("Ctrl/Command+V 由激活后的粘贴队列自动接管".into());
    }
    if is_blocked_main_shortcut_for_platform(key, cfg!(target_os = "windows"))
        || is_reserved_quick_input_shortcut_for_platform(key, cfg!(target_os = "macos"))
    {
        return Err("该粘贴队列快捷键被系统或快捷输入占用，请换一个快捷键".into());
    }
    Ok(Some(key))
}

fn shortcut_bindings(keys: &config::Shortcutkey) -> [Binding; 3] {
    let bindings = [
        validate_main_window_shortcut(keys.main_window.as_deref()),
        validate_paste_queue_shortcut(keys.paste_queue_toggle.as_deref()),
        validate_paste_as_text_shortcut(keys.paste_into_plain_text.as_deref()),
    ];
    std::array::from_fn(|i| {
        let key = bindings[i].clone()?;
        if key.is_some()
            && bindings
                .iter()
                .enumerate()
                .any(|(j, other)| i != j && other.as_ref().ok() == Some(&key))
        {
            return Err("唤起主窗口、粘贴队列和粘贴为文本不能使用同一个快捷键".into());
        }
        Ok(key)
    })
}

fn validate_shortcut_config(config: &Config) -> Result<[Option<Shortcut>; 2], String> {
    let [main, queue, plain] = shortcut_bindings(&config.shortcut_keys);
    plain?;
    Ok([main?, queue?])
}

fn replace_shortcuts<T>(
    old: [Option<Shortcut>; 2],
    new: [Option<Shortcut>; 2],
    mut change: impl FnMut(Shortcut, bool) -> Result<(), String>,
    commit: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let mut undo = Vec::new();
    let result = (|| {
        for (keys, keep, enable) in [(new, old, true), (old, new, false)] {
            for key in keys
                .into_iter()
                .flatten()
                .filter(|key| !keep.contains(&Some(*key)))
            {
                change(key, enable)?;
                undo.push((key, !enable));
            }
        }
        commit()
    })();
    result.map_err(|mut err| {
        for (key, enable) in undo.into_iter().rev() {
            if let Err(reason) = change(key, enable) {
                error!("Shortcut rollback failed for {key:?}: {reason}");
                err.push_str(&format!("；恢复快捷键失败：{reason}"));
            }
        }
        err
    })
}

fn register_main_window_shortcut(
    app: &tauri::AppHandle,
    shortcut: Option<Shortcut>,
) -> Result<ShortcutRegistrationInfo, String> {
    let Some(shortcut) = shortcut else {
        return Ok(ShortcutRegistrationInfo {
            registered: false,
            conflict: false,
        });
    };

    #[cfg(target_os = "windows")]
    if windows_main_shortcut::matches(shortcut) {
        windows_main_shortcut::ensure_available(app)?;
        windows_main_shortcut::set_enabled(true);
        return Ok(ShortcutRegistrationInfo {
            registered: true,
            conflict: false,
        });
    }

    let manager = app.global_shortcut();
    if manager.is_registered(shortcut) {
        return Ok(ShortcutRegistrationInfo {
            registered: true,
            conflict: false,
        });
    }

    match manager.register(shortcut) {
        Ok(()) => Ok(ShortcutRegistrationInfo {
            registered: true,
            conflict: false,
        }),
        Err(err) => {
            error!("Failed to register shortcut: {}", err);
            Ok(ShortcutRegistrationInfo {
                registered: false,
                conflict: true,
            })
        }
    }
}

fn unregister_main_window_shortcut(
    app: &tauri::AppHandle,
    shortcut: Option<Shortcut>,
) -> Result<(), String> {
    let Some(shortcut) = shortcut else {
        return Ok(());
    };

    #[cfg(target_os = "windows")]
    if windows_main_shortcut::matches(shortcut) {
        windows_main_shortcut::set_enabled(false);
        return Ok(());
    }

    let manager = app.global_shortcut();
    if manager.is_registered(shortcut) {
        manager
            .unregister(shortcut)
            .map_err(|err| format!("注销快捷键失败：{}", err))?;
    }
    Ok(())
}

fn configured_main_window_shortcut() -> Binding {
    let [main, _, _] = shortcut_bindings(&config::get().shortcut_keys);
    main
}

fn configured_paste_queue_shortcut() -> Binding {
    let [_, queue, _] = shortcut_bindings(&config::get().shortcut_keys);
    queue
}

#[tauri::command]
fn begin_main_shortcut_recording(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    windows_main_shortcut::ensure_available(&app)?;
    let current_shortcut = match configured_main_window_shortcut() {
        Ok(shortcut) => shortcut,
        Err(err) => {
            error!(
                "Ignoring invalid current shortcut before recording: {}",
                err
            );
            None
        }
    };
    unregister_main_window_shortcut(&app, current_shortcut)?;
    #[cfg(target_os = "windows")]
    windows_main_shortcut::set_recording(true);
    Ok(())
}

#[tauri::command]
fn end_main_shortcut_recording(app: tauri::AppHandle) -> Result<ShortcutRegistrationInfo, String> {
    #[cfg(target_os = "windows")]
    windows_main_shortcut::set_recording(false);
    let current_shortcut = configured_main_window_shortcut()?;
    register_main_window_shortcut(&app, current_shortcut)
}

#[cfg(target_os = "windows")]
fn finish_windows_recording(app: &tauri::AppHandle) {
    if !windows_main_shortcut::set_recording(false) {
        return;
    }
    let reason = match end_main_shortcut_recording(app.clone()) {
        Ok(info) if !info.conflict => return,
        Ok(_) => "快捷键已被其他应用占用".to_string(),
        Err(err) => err,
    };
    error!("Failed to restore main shortcut: {reason}");
    app.dialog()
        .message(format!("未能恢复全局快捷键：{reason}"))
        .title("vPaste")
        .kind(MessageDialogKind::Error)
        .show(|_| {});
}

#[tauri::command]
fn begin_paste_queue_shortcut_recording(app: tauri::AppHandle) -> Result<(), String> {
    unregister_main_window_shortcut(&app, configured_paste_queue_shortcut().unwrap_or(None))
}

#[tauri::command]
fn end_paste_queue_shortcut_recording(
    app: tauri::AppHandle,
) -> Result<ShortcutRegistrationInfo, String> {
    register_main_window_shortcut(&app, configured_paste_queue_shortcut()?)
}

#[tauri::command]
fn check_paste_queue_shortcut_registration(
    app: tauri::AppHandle,
    shortcut: String,
) -> Result<ShortcutRegistrationInfo, String> {
    let parsed = validate_paste_queue_shortcut(Some(&shortcut))?;
    let Some(parsed) = parsed else {
        return Ok(ShortcutRegistrationInfo {
            registered: false,
            conflict: false,
        });
    };
    if app.global_shortcut().is_registered(parsed) {
        return Ok(ShortcutRegistrationInfo {
            registered: true,
            conflict: false,
        });
    }
    let info = register_main_window_shortcut(&app, Some(parsed))?;
    if info.registered {
        unregister_main_window_shortcut(&app, Some(parsed))?;
    }
    Ok(info)
}

#[tauri::command]
fn check_main_shortcut_registration(
    app: tauri::AppHandle,
    shortcut: String,
) -> Result<ShortcutRegistrationInfo, String> {
    let parsed = validate_main_window_shortcut(Some(&shortcut))?;
    let Some(shortcut) = parsed else {
        return Ok(ShortcutRegistrationInfo {
            registered: false,
            conflict: false,
        });
    };

    #[cfg(target_os = "windows")]
    if windows_main_shortcut::matches(shortcut) {
        windows_main_shortcut::ensure_available(&app)?;
        return Ok(ShortcutRegistrationInfo {
            registered: true,
            conflict: false,
        });
    }

    if app.global_shortcut().is_registered(shortcut) {
        return Ok(ShortcutRegistrationInfo {
            registered: true,
            conflict: false,
        });
    }

    let info = register_main_window_shortcut(&app, Some(shortcut))?;
    if info.registered {
        unregister_main_window_shortcut(&app, Some(shortcut))?;
    }
    Ok(info)
}

#[cfg(test)]
mod save_config_tests {
    use super::{apply_system_settings, keep_background_settings, Config, SettingChange};
    use std::cell::RefCell;

    #[test]
    fn saving_settings_keeps_values_changed_in_the_background() {
        let mut current = Config::default();
        current.last_update_check_at = "2026-12-24T08:00:00Z".into();
        current.last_seen_changelog_version = Some("2.1.1".into());
        current.winui_panel_transparency = Some(42);
        current.clipboard_panel_size = Some(crate::panel_size::PanelSize::Small);
        let mut next = Config::default();
        next.multilingual = "ja".into();
        next.last_update_check_at = "stale".into();
        next.winui_panel_transparency = Some(90);

        keep_background_settings(&current, &mut next);

        assert_eq!(next.last_update_check_at, current.last_update_check_at);
        assert_eq!(
            next.last_seen_changelog_version,
            current.last_seen_changelog_version
        );
        assert_eq!(
            next.clipboard_panel_size,
            Some(crate::panel_size::PanelSize::Small)
        );
        assert_eq!(next.winui_panel_transparency, Some(42));
        assert_eq!(next.multilingual, "ja", "edited settings are kept");
    }

    fn change(previous: bool, next: bool) -> SettingChange {
        SettingChange { previous, next }
    }

    /// Runs apply_system_settings against recorded fakes.
    fn run(
        startup: SettingChange,
        tray: SettingChange,
        autostart_result: impl Fn(bool) -> Result<bool, String>,
        tray_result: impl Fn(bool) -> Result<(), String>,
        persist_result: Result<u8, String>,
    ) -> (Result<u8, String>, Vec<String>) {
        let calls = RefCell::new(Vec::new());
        let result = apply_system_settings(
            startup,
            tray,
            |enabled| {
                calls.borrow_mut().push(format!("autostart {enabled}"));
                autostart_result(enabled)
            },
            |visible| {
                calls.borrow_mut().push(format!("tray {visible}"));
                tray_result(visible)
            },
            || {
                calls.borrow_mut().push("persist".into());
                persist_result
            },
        );
        (result, calls.into_inner())
    }

    #[test]
    fn unchanged_system_settings_only_persist() {
        let (result, calls) = run(
            change(true, true),
            change(false, false),
            |_| unreachable!(),
            |_| unreachable!(),
            Ok(7),
        );
        assert_eq!(result, Ok(7));
        assert_eq!(calls, ["persist"]);
    }

    #[test]
    fn changed_system_settings_apply_before_persisting() {
        let (result, calls) = run(
            change(false, true),
            change(true, false),
            Ok,
            |_| Ok(()),
            Ok(7),
        );
        assert_eq!(result, Ok(7));
        assert_eq!(calls, ["autostart true", "tray false", "persist"]);
    }

    #[test]
    fn autostart_that_does_not_take_effect_stops_the_save() {
        let (result, calls) = run(
            change(false, true),
            change(true, true),
            |_| Ok(false),
            |_| unreachable!(),
            Ok(7),
        );
        assert_eq!(
            result,
            Err("无法注册开机启动项，开关已保持关闭".to_string())
        );
        assert_eq!(calls, ["autostart true", "autostart false"]);

        let (result, _) = run(
            change(true, false),
            change(true, true),
            |_| Ok(true),
            |_| unreachable!(),
            Ok(7),
        );
        assert_eq!(
            result,
            Err("无法移除开机启动项，开关状态未保存".to_string())
        );
    }

    #[test]
    fn persist_failure_restores_tray_then_autostart() {
        let (result, calls) = run(
            change(false, true),
            change(true, false),
            Ok,
            |_| Ok(()),
            Err("disk full".into()),
        );
        assert_eq!(result, Err("disk full".to_string()));
        assert_eq!(
            calls,
            [
                "autostart true",
                "tray false",
                "persist",
                "tray true",
                "autostart false"
            ]
        );
    }

    #[test]
    fn restore_failures_are_reported_with_the_original_error() {
        let (result, _) = run(
            change(false, true),
            change(true, false),
            // Autostart cannot be turned back off.
            |_| Ok(true),
            |visible| {
                if visible {
                    Err("tray busy".into())
                } else {
                    Ok(())
                }
            },
            Err("disk full".into()),
        );
        let error = result.unwrap_err();
        assert!(error.starts_with("disk full"));
        assert!(error.contains("；恢复托盘失败：tray busy"));
        assert!(error.contains("；恢复自启失败：Ok(true)"));
    }
}

#[cfg(test)]
mod shortcut_policy_tests {
    use super::*;

    #[test]
    fn normal_paste_command_exposes_failures_to_tauri() {
        #[cfg(target_os = "macos")]
        type PasteCommand =
            fn(&str, Option<bool>, Option<String>, CopyReceipt) -> Result<(), String>;
        #[cfg(not(target_os = "macos"))]
        type PasteCommand = fn(&str, Option<bool>, Option<String>) -> Result<(), String>;
        let _: PasteCommand = paste;
    }

    #[test]
    fn normalizes_modifier_aliases_for_policy_checks() {
        assert_eq!(parsed("Control+V"), parsed("Ctrl+KeyV"));
        for alias in ["Meta+V", "Windows+V", "Super+KeyV"] {
            assert_eq!(parsed("Command+V"), parsed(alias));
        }
    }

    fn parsed(value: &str) -> Shortcut {
        parse_shortcut(value, "test").unwrap()
    }

    #[test]
    fn shortcut_aliases_and_local_actions_cannot_collide() {
        assert!(is_blocked_main_shortcut_for_platform(
            parsed("Command+KeyV"),
            false
        ));
        assert!(is_blocked_main_shortcut_for_platform(
            parsed("Ctrl+KeyV"),
            true
        ));
        assert!(is_reserved_quick_input_shortcut_for_platform(
            parsed("Alt+Digit1"),
            false
        ));
        assert!(validate_main_window_shortcut(Some("CommandOrControl+K")).is_ok());
        let mut config = Config::default();
        config.shortcut_keys.paste_into_plain_text = Some("Option+KeyV".into());
        assert!(validate_shortcut_config(&config).is_err());
        config.shortcut_keys.paste_into_plain_text = Some("Shift+Alt+KeyV".into());
        assert!(validate_shortcut_config(&config).is_err());
    }

    #[test]
    fn shortcut_changes_roll_back_partial_registration_and_commit_failures() {
        let [a, b, c, d] =
            ["Alt+J", "Alt+K", "Alt+L", "Alt+M"].map(|s| s.parse::<Shortcut>().unwrap());
        let old = [Some(a), Some(b)];
        for failure in [Some((d, true)), Some((b, false)), None] {
            let mut active = vec![a, b];
            let mut committed = false;
            let result = replace_shortcuts(
                old,
                [Some(c), Some(d)],
                |key, enable| {
                    if failure == Some((key, enable)) {
                        return Err("registration".into());
                    }
                    if enable {
                        active.push(key);
                    } else {
                        active.retain(|k| *k != key);
                    }
                    Ok(())
                },
                || {
                    committed = true;
                    Err::<(), _>("commit".into())
                },
            );
            assert!(result.is_err());
            assert_eq!(committed, failure.is_none());
            assert!(active.len() == 2 && active.contains(&a) && active.contains(&b));
        }
        replace_shortcuts(
            old,
            [Some(b), Some(a)],
            |_, _| panic!("swap must retain both keys"),
            || Ok(()),
        )
        .unwrap();
    }

    #[test]
    fn invalid_legacy_queue_is_repairable_and_duplicates_disable_both_bindings() {
        let mut config = Config::default();
        config.shortcut_keys.paste_queue_toggle = Some("Alt+Dead".into());
        let [main, queue, _] = shortcut_bindings(&config.shortcut_keys);
        let old = [main.ok().flatten(), queue.ok().flatten()];
        config.shortcut_keys.paste_queue_toggle = Some("Alt+K".into());
        let mut changes = Vec::new();
        replace_shortcuts(
            old,
            validate_shortcut_config(&config).unwrap(),
            |key, enabled| {
                changes.push((key, enabled));
                Ok(())
            },
            || Ok(()),
        )
        .unwrap();
        assert_eq!(changes, [(parsed("Alt+K"), true)]);
        config.shortcut_keys.paste_queue_toggle = Some("Option+KeyV".into());
        let [main, queue, _] = shortcut_bindings(&config.shortcut_keys);
        assert!(main.is_err() && queue.is_err());
    }

    #[test]
    fn validates_main_window_shortcut_policy() {
        assert!(validate_main_window_shortcut(Some("Alt+V")).is_ok());
        assert_eq!(
            validate_main_window_shortcut(Some("Super+V")).is_ok(),
            cfg!(target_os = "windows")
        );
        assert_eq!(
            validate_main_window_shortcut(Some("Command+V")).is_ok(),
            cfg!(target_os = "windows")
        );
        assert!(validate_main_window_shortcut(Some("Alt+Space")).is_err());
        assert!(validate_main_window_shortcut(Some("A")).is_err());
        assert!(validate_main_window_shortcut(Some("Space")).is_err());
    }

    #[test]
    fn allows_win_v_main_shortcut_only_on_windows() {
        assert!(!is_blocked_main_shortcut_for_platform(
            parsed("Super+V"),
            true
        ));
        assert!(!is_blocked_main_shortcut_for_platform(
            parsed("Windows+V"),
            true
        ));
        assert!(is_blocked_main_shortcut_for_platform(
            parsed("Command+V"),
            false
        ));
        for platform_is_windows in [true, false] {
            assert!(is_blocked_main_shortcut_for_platform(
                parsed("Super+Tab"),
                platform_is_windows
            ));
            assert!(is_blocked_main_shortcut_for_platform(
                parsed("Alt+Space"),
                platform_is_windows
            ));
        }
    }

    #[test]
    fn win_v_stays_unavailable_for_the_paste_queue() {
        assert!(validate_paste_queue_shortcut(Some("Super+V")).is_err());
        assert!(validate_paste_queue_shortcut(Some("Command+V")).is_err());
    }

    #[test]
    fn detects_macos_quick_input_reservations() {
        assert!(is_reserved_quick_input_shortcut_for_platform(
            parsed("Alt+A"),
            true
        ));
        assert!(is_reserved_quick_input_shortcut_for_platform(
            parsed("Alt+F"),
            true
        ));
        assert!(is_reserved_quick_input_shortcut_for_platform(
            parsed("Alt+1"),
            true
        ));
        assert!(is_reserved_quick_input_shortcut_for_platform(
            parsed("Alt+9"),
            true
        ));
        assert!(!is_reserved_quick_input_shortcut_for_platform(
            parsed("Alt+V"),
            true
        ));
        assert!(!is_reserved_quick_input_shortcut_for_platform(
            parsed("Alt+A"),
            false
        ));
    }

    #[test]
    fn validates_paste_as_text_shortcut_policy() {
        assert!(validate_paste_as_text_shortcut(Some("Shift+Enter")).is_ok());
        assert!(validate_paste_as_text_shortcut(Some("Command+F")).is_err());
        assert!(validate_paste_as_text_shortcut(Some("Control+F")).is_err());
        assert!(validate_paste_as_text_shortcut(Some("Space")).is_err());
        assert!(validate_paste_as_text_shortcut(Some("ArrowDown")).is_err());
        assert!(validate_paste_as_text_shortcut(Some("Tab")).is_err());
        assert!(validate_paste_as_text_shortcut(Some("Escape")).is_err());
        assert!(validate_paste_as_text_shortcut(Some("Enter")).is_err());
    }

    #[test]
    fn validates_paste_queue_toggle_shortcut_policy() {
        assert!(validate_paste_queue_shortcut(Some("Alt+Shift+V")).is_ok());
        assert!(validate_paste_queue_shortcut(Some("Control+V")).is_err());
        assert!(validate_paste_queue_shortcut(Some("Command+V")).is_err());
        assert!(validate_paste_queue_shortcut(Some("V")).is_err());
    }

    #[test]
    fn rejects_matching_main_and_paste_queue_shortcuts() {
        let mut config = Config::default();
        config.shortcut_keys.main_window = Some("Alt+V".to_string());
        config.shortcut_keys.paste_queue_toggle = Some("V+Alt".to_string());
        assert!(validate_shortcut_config(&config).is_err());
    }

    #[test]
    fn paste_queue_intercepts_only_the_platform_paste_modifier() {
        let mut state = PasteQueueInputState {
            control: true,
            ..Default::default()
        };
        assert!(exact_paste_queue_modifier_for_platform(&state, false));
        assert!(!exact_paste_queue_modifier_for_platform(&state, true));

        state.control = false;
        state.meta = true;
        assert!(exact_paste_queue_modifier_for_platform(&state, true));
        assert!(!exact_paste_queue_modifier_for_platform(&state, false));

        state.shift = true;
        assert!(!exact_paste_queue_modifier_for_platform(&state, true));
    }

    #[test]
    fn paste_queue_ignores_internal_and_repeated_v_presses() {
        let mut state = PasteQueueInputState::default();
        #[cfg(target_os = "macos")]
        {
            state.meta = true;
        }
        #[cfg(not(target_os = "macos"))]
        {
            state.control = true;
        }

        assert_eq!(begin_paste_queue_v_press(&mut state, true), (true, true));
        assert_eq!(begin_paste_queue_v_press(&mut state, true), (true, false));

        state.v_down = false;
        state.swallow_v = false;
        assert_eq!(
            handle_paste_queue_key_event(&mut state, rdev::Key::KeyV, true, true, true),
            (false, false)
        );
        assert_eq!(begin_paste_queue_v_press(&mut state, false), (false, false));
    }

    #[test]
    fn macos_paste_queue_interceptor_uses_raw_key_events() {
        assert_eq!(
            paste_queue_interceptor_backend_for_platform(true, false),
            PasteQueueInterceptorBackend::RawMacEventTap
        );
        assert_eq!(
            paste_queue_interceptor_backend_for_platform(false, true),
            PasteQueueInterceptorBackend::RawWindowsKeyboardHook
        );
    }

    #[test]
    fn rejects_unsupported_shortcut_keys_without_panicking() {
        assert!(validate_main_window_shortcut(Some("Alt+Dead")).is_err());
        assert!(validate_paste_as_text_shortcut(Some("Shift+Unidentified")).is_err());
    }
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
const MACOS_BACKGROUND_AGENT_PLIST: &str = "com.loxonl.vpaste.background.plist";

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn macos_background_agent() -> Option<cocoa::base::id> {
    use cocoa::base::{id, nil};
    use cocoa::foundation::NSString;
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    let service_class = Class::get("SMAppService")?;
    let plist_name = unsafe { NSString::alloc(nil).init_str(MACOS_BACKGROUND_AGENT_PLIST) };
    let service: id = unsafe { msg_send![service_class, agentServiceWithPlistName: plist_name] };
    unsafe {
        let _: () = msg_send![plist_name, release];
    }
    (service != nil).then_some(service)
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn macos_main_app_service() -> Option<cocoa::base::id> {
    use cocoa::base::{id, nil};
    use objc::runtime::Class;
    use objc::{msg_send, sel, sel_impl};

    let service_class = Class::get("SMAppService")?;
    let service: id = unsafe { msg_send![service_class, mainAppService] };
    (service != nil).then_some(service)
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn macos_service_status(service: cocoa::base::id) -> MacosServiceStatus {
    use objc::{msg_send, sel, sel_impl};

    let status: isize = unsafe { msg_send![service, status] };
    macos_service_status_from_raw(status)
}

#[cfg(any(all(target_os = "macos", not(debug_assertions)), test))]
fn macos_service_status_from_raw(status: isize) -> MacosServiceStatus {
    match status {
        0 => MacosServiceStatus::NotRegistered,
        1 => MacosServiceStatus::Enabled,
        2 => MacosServiceStatus::RequiresApproval,
        _ => MacosServiceStatus::NotFound,
    }
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn macos_main_app_service_status() -> Option<MacosServiceStatus> {
    macos_main_app_service().map(macos_service_status)
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn macos_service_error(error: cocoa::base::id) -> String {
    use cocoa::base::nil;
    use objc::{msg_send, sel, sel_impl};

    if error == nil {
        return "unknown Service Management error".to_string();
    }
    let description: cocoa::base::id = unsafe { msg_send![error, localizedDescription] };
    nsstring_to_string(description)
        .unwrap_or_else(|| "unknown Service Management error".to_string())
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn macos_background_agent_status() -> Option<MacosServiceStatus> {
    macos_background_agent().map(macos_service_status)
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn sync_macos_background_agent(enabled: bool) -> Option<Result<bool, String>> {
    use cocoa::base::{id, nil};
    use objc::{msg_send, sel, sel_impl};

    let service: id = macos_background_agent()?;
    let before = macos_service_status(service);
    if enabled && before == MacosServiceStatus::Enabled {
        return Some(Ok(true));
    }
    if enabled && before == MacosServiceStatus::RequiresApproval {
        return Some(Ok(false));
    }
    if !enabled && before == MacosServiceStatus::NotRegistered {
        return Some(Ok(false));
    }

    let mut error: id = nil;
    let succeeded: bool = unsafe {
        if enabled {
            msg_send![service, registerAndReturnError: &mut error]
        } else {
            msg_send![service, unregisterAndReturnError: &mut error]
        }
    };
    let after = macos_service_status(service);

    if enabled && after == MacosServiceStatus::RequiresApproval {
        info!("macOS background agent is awaiting user approval");
        return Some(Ok(false));
    }
    if succeeded {
        return Some(Ok(after == MacosServiceStatus::Enabled));
    }

    Some(Err(format!(
        "failed to {} macOS background agent: {}",
        if enabled { "register" } else { "unregister" },
        macos_service_error(error)
    )))
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn sync_macos_main_app_service(startup: bool) -> Option<Result<bool, String>> {
    use cocoa::base::{id, nil};
    use objc::{msg_send, sel, sel_impl};

    let service: id = macos_main_app_service()?;

    let before = macos_service_status(service);
    if startup && before == MacosServiceStatus::Enabled {
        return Some(Ok(true));
    }
    if startup && before == MacosServiceStatus::RequiresApproval {
        return Some(Ok(false));
    }
    if !startup && before == MacosServiceStatus::NotRegistered {
        return Some(Ok(false));
    }

    let mut error: id = nil;
    let succeeded: bool = unsafe {
        if startup {
            msg_send![service, registerAndReturnError: &mut error]
        } else {
            msg_send![service, unregisterAndReturnError: &mut error]
        }
    };
    let after = macos_service_status(service);

    if startup && after == MacosServiceStatus::RequiresApproval {
        info!("macOS main app login item is awaiting user approval");
        return Some(Ok(false));
    }
    if succeeded {
        return Some(Ok(after == MacosServiceStatus::Enabled));
    }

    Some(Err(format!(
        "failed to {} macOS main app login item: {}",
        if startup { "register" } else { "unregister" },
        macos_service_error(error)
    )))
}

fn check_autostart_enabled(app: &tauri::AppHandle) -> Result<bool, String> {
    if main_panel_mode::WINDOWS_INTERNAL_RC {
        return Ok(false);
    }
    #[cfg(target_os = "windows")]
    if runtime_mode::is_portable() {
        return portable_autostart::is_enabled();
    }

    #[cfg(all(target_os = "macos", not(debug_assertions)))]
    if let Some(status) = macos_main_app_service_status() {
        return Ok(status == MacosServiceStatus::Enabled);
    }

    app.autolaunch()
        .is_enabled()
        .map_err(|err| format!("failed to check autostart status: {}", err))
}

fn sync_autostart(app: &tauri::AppHandle, startup: bool) -> Result<bool, String> {
    if main_panel_mode::WINDOWS_INTERNAL_RC {
        return Ok(false);
    }
    #[cfg(target_os = "windows")]
    if runtime_mode::is_portable() {
        return portable_autostart::set_enabled(startup);
    }

    #[cfg(all(target_os = "macos", not(debug_assertions)))]
    {
        if let Some(result) = sync_macos_main_app_service(startup) {
            if result.is_ok() {
                if let Err(err) = app.autolaunch().disable() {
                    error!("Failed to remove legacy macOS LaunchAgent entry: {}", err);
                }
            }
            if startup && result.as_ref().is_ok_and(|enabled| !*enabled) {
                lower_onboarding_permission_window(app);
                let _ = open_login_items_settings();
            }
            return result;
        }
    }

    if startup {
        app.autolaunch()
            .enable()
            .map_err(|err| format!("failed to enable autostart: {}", err))?;
    } else {
        app.autolaunch()
            .disable()
            .map_err(|err| format!("failed to disable autostart: {}", err))?;
    }
    let enabled = check_autostart_enabled(app)?;
    info!(
        "autostart sync completed (requested: {}, enabled: {})",
        startup, enabled
    );
    Ok(enabled)
}

#[cfg(any(target_os = "windows", test))]
fn is_legacy_autostart_entry(value: &str, current_exe: Option<&str>, portable: bool) -> bool {
    // Portable startup ownership is enforced by portable_autostart. Its legacy
    // cleanup must not remove another checkout's or installation's login entry.
    if portable {
        return false;
    }
    let text = value.replace('/', "\\").to_ascii_lowercase();
    if current_exe
        .filter(|path| !path.is_empty())
        .map(|path| text.contains(&path.replace('/', "\\").to_ascii_lowercase()))
        .unwrap_or(false)
    {
        return false;
    }

    text.contains("cargo")
        || text.contains("target\\debug")
        || text.contains("vpaste-desktop.exe")
        || text.contains("antigravity\\vpaste-desktop")
}

#[cfg(test)]
mod autostart_tests {
    use super::{
        is_legacy_autostart_entry, macos_service_status_from_raw, MacosServiceStatus,
        OnboardingPermissionItemStatus, OnboardingPermissionStatus,
    };

    #[test]
    fn keeps_the_current_debug_autostart_entry() {
        let current = r"E:\Coding\vPaste\src-tauri\target\debug\vPaste.exe";
        assert!(!is_legacy_autostart_entry(
            &format!(r#""{current}""#),
            Some(current),
            false
        ));
    }

    #[test]
    fn removes_another_checkout_debug_autostart_entry() {
        assert!(is_legacy_autostart_entry(
            r#""E:\Coding\old-vPaste\src-tauri\target\debug\vPaste.exe""#,
            Some(r"E:\Coding\vPaste\src-tauri\target\debug\vPaste.exe"),
            false
        ));
    }

    #[test]
    fn portable_sessions_keep_other_checkout_startup_entries() {
        let portable = r"E:\Portable vPaste\vPaste.exe";
        for value in [
            r#""E:\Coding\vPaste\src-tauri\target\debug\vPaste.exe" --dev-mode --main-ui=winui"#,
            r#""E:\Antigravity\vPaste-desktop\vpaste-desktop.exe""#,
            r#"cargo run --bin vPaste"#,
        ] {
            assert!(!is_legacy_autostart_entry(value, Some(portable), true));
            assert!(is_legacy_autostart_entry(value, Some(portable), false));
        }
    }

    #[test]
    fn keeps_a_release_autostart_entry() {
        assert!(!is_legacy_autostart_entry(
            r#""C:\Program Files\vPaste\vPaste.exe""#,
            None,
            false
        ));
    }

    #[test]
    fn maps_macos_main_app_service_statuses() {
        assert_eq!(
            macos_service_status_from_raw(0),
            MacosServiceStatus::NotRegistered
        );
        assert_eq!(
            macos_service_status_from_raw(1),
            MacosServiceStatus::Enabled
        );
        assert_eq!(
            macos_service_status_from_raw(2),
            MacosServiceStatus::RequiresApproval
        );
        assert_eq!(
            macos_service_status_from_raw(3),
            MacosServiceStatus::NotFound
        );
    }

    #[test]
    fn onboarding_permissions_include_background_but_not_autostart() {
        let status = OnboardingPermissionStatus {
            background: OnboardingPermissionItemStatus {
                done: false,
                needs_settings: true,
                error: None,
            },
            paste: OnboardingPermissionItemStatus {
                done: false,
                needs_settings: true,
                error: None,
            },
        };
        let value = serde_json::to_value(status).unwrap();

        assert!(value.get("paste").is_some());
        assert!(value.get("background").is_some());
        assert!(value.get("startup").is_none());
    }
}

#[cfg(target_os = "windows")]
fn cleanup_legacy_autostart_entries() {
    if local_acceptance_no_capture() {
        return;
    }
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    let candidates = [
        "vPaste",
        "vpaste",
        "vpaste-desktop",
        "vPaste.exe",
        "vpaste-desktop.exe",
    ];
    let current_exe = std::env::current_exe()
        .ok()
        .and_then(|path| path.to_str().map(str::to_owned));
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(run_key) = hkcu.open_subkey_with_flags(
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        KEY_READ | KEY_SET_VALUE,
    ) else {
        return;
    };
    for name in candidates {
        let Ok(value) = run_key.get_value::<String, _>(name) else {
            continue;
        };
        if is_legacy_autostart_entry(&value, current_exe.as_deref(), runtime_mode::is_portable()) {
            let _ = run_key.delete_value(name);
            info!("removed legacy autostart entry: {}", name);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn cleanup_legacy_autostart_entries() {}

/// Keeps values the app changes in the background, so that saving a Settings
/// form that took its snapshot earlier cannot roll them back.
fn keep_background_settings(current: &Config, next: &mut Config) {
    next.last_update_check_at = current.last_update_check_at.clone();
    next.last_seen_changelog_version = current.last_seen_changelog_version.clone();
    // Panel sizing and WinUI transparency can change after the Settings form took its snapshot.
    next.clipboard_panel_size = current.clipboard_panel_size;
    next.winui_panel_transparency = current.winui_panel_transparency;
}

/// Applies the launch-at-login and tray changes, then persists the settings.
/// When any step fails, both system settings are restored to `previous` and
/// restore failures are appended to the error.
fn apply_system_settings<T>(
    startup: SettingChange,
    tray: SettingChange,
    mut sync_autostart: impl FnMut(bool) -> Result<bool, String>,
    mut sync_tray: impl FnMut(bool) -> Result<(), String>,
    persist: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let result = (|| {
        if startup.changed() && sync_autostart(startup.next)? != startup.next {
            return Err(if startup.next {
                "无法注册开机启动项，开关已保持关闭".to_string()
            } else {
                "无法移除开机启动项，开关状态未保存".to_string()
            });
        }
        if tray.changed() {
            sync_tray(tray.next)?;
        }
        persist()
    })();
    result.map_err(|mut err| {
        if tray.changed() {
            if let Err(reason) = sync_tray(tray.previous) {
                err.push_str(&format!("；恢复托盘失败：{reason}"));
            }
        }
        if startup.changed() {
            match sync_autostart(startup.previous) {
                Ok(actual) if actual == startup.previous => (),
                other => err.push_str(&format!("；恢复自启失败：{other:?}")),
            }
        }
        err
    })
}

#[derive(Clone, Copy, Debug)]
struct SettingChange {
    previous: bool,
    next: bool,
}

impl SettingChange {
    fn changed(self) -> bool {
        self.previous != self.next
    }
}

fn persist_settings_config(mut next: Config) -> Result<Config, String> {
    #[cfg(all(target_os = "macos", debug_assertions))]
    let mut language_changed = false;
    let saved = config::try_update(|current| {
        #[cfg(all(target_os = "macos", debug_assertions))]
        {
            language_changed = current.multilingual != next.multilingual;
        }
        keep_background_settings(current, &mut next);
        *current = next;
    })?;
    #[cfg(all(target_os = "macos", debug_assertions))]
    if language_changed {
        native_panel::developer::set_language_preview(None);
    }
    Ok(saved)
}

#[tauri::command]
fn save_config(app: tauri::AppHandle, config: String) -> Result<SettingsSaveInfo, String> {
    let _cleanup = auto_cleanup::pause();
    let _ocr_storage = image_ocr::storage_guard();
    let mut config_struct: Config =
        serde_json::from_str(&config).map_err(|err| format!("配置格式无效，无法保存：{}", err))?;
    #[cfg(not(target_os = "windows"))]
    if runtime_mode::is_portable() {
        config_struct.startup = false;
    }
    config_struct.shortcut_keys.plain_text_migrated = true;
    let next_keys = validate_shortcut_config(&config_struct)?;
    config_struct.auto_cleanup.validate()?;

    let previous_config = config::get();
    let previous_history_dir = history_storage_dir();
    let next_history_dir = if config_struct.storage_dir.trim().is_empty() {
        get_app_data_dir()
    } else {
        config_struct.storage_dir.trim().to_string()
    };
    if previous_history_dir != next_history_dir || !config_struct.storage_dir.trim().is_empty() {
        validate_writable_history_storage_dir(&next_history_dir)?;
    }
    clipboard::db::validate_existing_database(
        &PathBuf::from(&next_history_dir).join(HISTORY_ARCHIVE_DB),
    )
    .map_err(|err| err.to_string())?;
    let [main, queue, _] = shortcut_bindings(&previous_config.shortcut_keys);
    let configured = [main, queue].map(|binding| binding.ok().flatten());
    let previous_keys = configured.map(|binding| {
        binding.filter(|key| {
            #[cfg(target_os = "windows")]
            if windows_main_shortcut::matches(*key) {
                return windows_main_shortcut::is_enabled();
            }
            app.global_shortcut().is_registered(*key)
        })
    });
    let automatic_updates_enabled = config_struct.update_check_enabled;
    let next_theme_mode = config_struct.theme_mode.clone();
    let previous_startup = if runtime_mode::is_portable() {
        previous_config.startup
    } else {
        check_autostart_enabled(&app)?
    };
    let startup = SettingChange {
        previous: previous_startup,
        next: config_struct.startup,
    };
    let tray = SettingChange {
        previous: TRAY_ICON_VISIBLE.load(Ordering::SeqCst),
        next: config_struct.display_tray_icon,
    };
    let change = |key, enable: bool| {
        if !enable {
            return unregister_main_window_shortcut(&app, Some(key));
        }
        if !register_main_window_shortcut(&app, Some(key))?.registered {
            return Err(format!("快捷键 {key} 已被其他应用占用"));
        }
        Ok(())
    };
    let saved_config = replace_shortcuts(previous_keys, next_keys, change, || {
        apply_system_settings(
            startup,
            tray,
            |enabled| sync_autostart(&app, enabled),
            |visible| sync_tray_visibility(&app, visible).map(|_| ()),
            || persist_settings_config(config_struct),
        )
    })
    .map_err(|mut err| {
        // The recorder may already have released its old key before saving.
        for key in configured
            .into_iter()
            .flatten()
            .filter(|key| !previous_keys.contains(&Some(*key)))
        {
            if let Err(reason) = change(key, true) {
                error!("Failed to restore suspended shortcut {key}: {reason}");
                err.push_str(&format!("；恢复快捷键失败：{reason}"));
            }
        }
        err
    })?;
    if previous_history_dir != next_history_dir {
        discard_native_history_removal();
    }
    image_ocr::settings_changed();
    app_updater::set_automatic_updates_enabled(automatic_updates_enabled);
    sync_tray_theme_for_mode(&app, &next_theme_mode);
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() && previous_config.theme_mode != next_theme_mode {
        for label in ["textEditor", "clipboardPreview"] {
            if let Some(window) = app.get_webview_window(label) {
                let _ = window.set_theme(winui_auxiliary_theme(&next_theme_mode));
                apply_winui_auxiliary_frame(&window);
            }
        }
    }
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() && paste_queue::is_active() {
        paste_queue::emit_state(&app);
    }
    #[cfg(target_os = "macos")]
    if native_panel::onboarding::active() {
        native_panel::onboarding::refresh_from_config(&app, &previous_config, &saved_config);
    } else if previous_config.multilingual != saved_config.multilingual {
        native_panel::refresh_language(&app, &saved_config);
    }
    let _ = app.emit("language-changed", &saved_config.multilingual);
    let _ = app.emit("theme-changed", next_theme_mode);
    let _ = app.emit("clipboard-behavior-config-changed", saved_config);
    if let Err(err) = ensure_history_storage_dirs() {
        error!(
            "Failed to prepare history storage dirs after saving config: {}",
            err
        );
    }
    let saved = SettingsSaveInfo {
        message: "配置已保存".into(),
        shortcut_conflict: false,
    };
    if let Err(err) = clipboard::db::try_init() {
        error!("Failed to initialize history after saving settings: {err}");
        if previous_history_dir != next_history_dir {
            if let Err(rollback_err) =
                rollback_storage_dir_after_db_failure(&previous_config.storage_dir)
            {
                error!("Failed to rollback storage_dir after db::try_init error: {rollback_err}");
            }
            return Err(format!(
                "无法打开目标目录的历史数据库，已自动恢复原存储路径：{err}"
            ));
        }
        app.dialog()
            .message(format!(
                "Settings saved. Cannot open vPaste history:\n{err}"
            ))
            .title("vPaste")
            .kind(MessageDialogKind::Error)
            .show(|_| {});
        return Ok(saved);
    }
    let target_dir = history_storage_dir();
    if previous_history_dir != target_dir || !search::engine::is_ready() {
        if previous_history_dir != target_dir {
            image_ocr::resume_requested_jobs();
        }
        if let Err(err) = rebuild_current_search_index() {
            error!("Failed to rebuild search index after changing history storage: {err}");
        }
    }
    image_ocr::wake();
    if previous_history_dir != target_dir {
        let _ = app.emit("history-reset", ());
    }
    auto_cleanup::request();
    Ok(saved)
}
#[tauri::command]
fn get_app_data_dir() -> String {
    let data_dir_lock = GLOBAL_APP_DATA_DIR.lock();
    match data_dir_lock {
        Ok(data_dir) => {
            let data_dir = data_dir.clone().take();
            if let Some(data_dir) = data_dir {
                data_dir
            } else {
                panic!("data_dir is none");
            }
        }
        Err(err) => {
            panic!("{:?}", err);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn mark_next_clipboard_change_as_internal() {
    CLIPBOARD_IGNORE_NEXT_CHANGE.store(true, Ordering::SeqCst);
    let reset_delay_ms = {
        #[cfg(target_os = "windows")]
        {
            CLIPBOARD_IGNORE_CHANGES_UNTIL.store(
                now_millis().saturating_add(INTERNAL_CLIPBOARD_IGNORE_WINDOW_MS),
                Ordering::SeqCst,
            );
            INTERNAL_CLIPBOARD_IGNORE_WINDOW_MS
        }
        #[cfg(not(target_os = "windows"))]
        {
            900
        }
    };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(reset_delay_ms));
        CLIPBOARD_IGNORE_NEXT_CHANGE.store(false, Ordering::SeqCst);
    });
}

#[cfg(target_os = "windows")]
fn image_dib_cache_path(path: &str) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    use std::time::UNIX_EPOCH;

    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();

    let mut hasher = Sha256::new();
    hasher.update(path.as_bytes());
    hasher.update(metadata.len().to_le_bytes());
    hasher.update(modified.to_le_bytes());
    let key = hex::encode(hasher.finalize());

    Some(PathBuf::from(app_runtime_dir(&["image_clipboard_cache"])).join(format!("{key}.dib")))
}

#[cfg(target_os = "windows")]
fn read_image_dib_cache(cache_path: &Path) -> Result<Vec<u8>, String> {
    clipboard_budget::read_file_limited(
        cache_path,
        clipboard_budget::ImageOperation::Restore.pixels() as usize * 4 + 124,
    )
}

#[cfg(target_os = "windows")]
fn write_image_dib_cache(cache_path: &Path, dib: &[u8]) -> Result<(), String> {
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(cache_path, dib).map_err(|err| format!("write image clipboard cache failed: {err}"))
}

#[cfg(target_os = "windows")]
fn image_png_cache_path(dib_cache_path: &Path) -> PathBuf {
    dib_cache_path.with_extension("png")
}

#[cfg(target_os = "windows")]
fn image_not_png_marker_path(dib_cache_path: &Path) -> PathBuf {
    dib_cache_path.with_extension("not-png")
}

#[cfg(target_os = "windows")]
fn write_image_png_cache(dib_cache_path: &Path, bytes: &[u8]) -> Result<(), String> {
    let png_cache_path = image_png_cache_path(dib_cache_path);
    if let Some(parent) = png_cache_path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(&png_cache_path, bytes)
        .map_err(|err| format!("write image PNG clipboard cache failed: {err}"))?;
    let _ = fs::remove_file(image_not_png_marker_path(dib_cache_path));
    Ok(())
}

#[cfg(target_os = "windows")]
fn image_clipboard_file_path(path: &str, bytes: &[u8]) -> PathBuf {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(path.as_bytes());
    hasher.update(bytes.len().to_le_bytes());
    hasher.update(bytes);
    PathBuf::from(app_runtime_dir(&["image_clipboard_cache"]))
        .join(format!("{}.png", hex::encode(hasher.finalize())))
}

#[cfg(target_os = "windows")]
fn write_image_clipboard_file(path: &str, bytes: &[u8]) -> Result<String, String> {
    let file_path = image_clipboard_file_path(path, bytes);
    if let Some(parent) = file_path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    if !file_path.exists() {
        fs::write(&file_path, bytes)
            .map_err(|err| format!("write image clipboard file failed: {err}"))?;
    }
    Ok(file_path.to_string_lossy().to_string())
}

#[cfg(target_os = "windows")]
fn mark_image_not_png(dib_cache_path: &Path) {
    let marker_path = image_not_png_marker_path(dib_cache_path);
    if let Some(parent) = marker_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(marker_path, []);
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn png_clipboard_bytes_from_image_bytes(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let mime = image_mime_from_bytes(&bytes);
    if mime == "image/gif" {
        return None;
    }
    if mime == "image/png" {
        return Some(bytes);
    }

    let image =
        clipboard_budget::decode_image(&bytes, clipboard_budget::ImageOperation::Restore).ok()?;
    let mut png_bytes = clipboard_budget::ImageWriter(Vec::new());
    image
        .write_to(&mut png_bytes, image::ImageFormat::Png)
        .ok()?;
    Some(png_bytes.0)
}

#[cfg(target_os = "windows")]
fn cached_or_load_png_bytes(path: &str, dib_cache_path: &Path) -> Result<Option<Vec<u8>>, String> {
    let png_cache_path = image_png_cache_path(dib_cache_path);
    if png_cache_path.exists() {
        return clipboard_budget::read_file_limited(
            &png_cache_path,
            clipboard_budget::IMAGE_SOURCE_BYTES,
        )
        .map(Some)
        .map_err(|err| format!("read image PNG clipboard cache failed: {err}"));
    }
    if image_not_png_marker_path(dib_cache_path).exists() {
        return Ok(None);
    }

    let bytes = clipboard_budget::read_file_limited(path, clipboard_budget::IMAGE_SOURCE_BYTES)?;
    if let Some(png_bytes) = png_clipboard_bytes_from_image_bytes(bytes) {
        let _ = write_image_png_cache(dib_cache_path, &png_bytes);
        Ok(Some(png_bytes))
    } else {
        mark_image_not_png(dib_cache_path);
        Ok(None)
    }
}

#[cfg(target_os = "windows")]
fn copy_image_to_clipboard_fast(path: &str) -> Result<(), String> {
    use clipboard_win::{
        formats::{FileList, CF_DIB, CF_DIBV5},
        Clipboard, Setter,
    };

    let start = Instant::now();
    let metadata = history_image_metadata_for_path(path)?;
    if metadata.source_bytes > clipboard_budget::IMAGE_SOURCE_BYTES as u64 {
        return Err(clipboard_budget::limit_error());
    }
    clipboard_budget::validate_dimensions(
        metadata.width,
        metadata.height,
        clipboard_budget::ImageOperation::Restore,
    )?;
    let cache_path = image_dib_cache_path(path);
    let mut png_bytes: Option<Vec<u8>> = None;
    let dib = if let Some(cache_path) = cache_path.as_ref() {
        if cache_path.exists() {
            let read_start = Instant::now();
            let dib = read_image_dib_cache(cache_path)?;
            info!(
                "Read image DIB cache in {}ms, bytes={}",
                read_start.elapsed().as_millis(),
                dib.len()
            );
            dib
        } else {
            let convert_start = Instant::now();
            let image_bytes =
                clipboard_budget::read_file_limited(path, clipboard_budget::IMAGE_SOURCE_BYTES)?;
            if copy_gif_bytes_to_clipboard_as_file(path, &image_bytes)? {
                info!(
                    "Copied GIF image as file list in {}ms",
                    start.elapsed().as_millis()
                );
                return Ok(());
            }
            let dib = clipboard::windows::image_convert::convert_image_bytes_to_dib(&image_bytes)?;
            if let Some(bytes) = png_clipboard_bytes_from_image_bytes(image_bytes) {
                let _ = write_image_png_cache(cache_path, &bytes);
                png_bytes = Some(bytes);
            } else {
                mark_image_not_png(cache_path);
            }
            info!(
                "Converted image to DIB in {}ms",
                convert_start.elapsed().as_millis()
            );
            let _ = write_image_dib_cache(cache_path, &dib);
            dib
        }
    } else {
        let image_bytes =
            clipboard_budget::read_file_limited(path, clipboard_budget::IMAGE_SOURCE_BYTES)?;
        if copy_gif_bytes_to_clipboard_as_file(path, &image_bytes)? {
            info!(
                "Copied GIF image as file list in {}ms",
                start.elapsed().as_millis()
            );
            return Ok(());
        }
        let dib = clipboard::windows::image_convert::convert_image_bytes_to_dib(&image_bytes)?;
        if let Some(bytes) = png_clipboard_bytes_from_image_bytes(image_bytes) {
            png_bytes = Some(bytes);
        }
        dib
    };

    if png_bytes.is_none() {
        if let Some(cache_path) = cache_path.as_ref() {
            png_bytes = cached_or_load_png_bytes(path, cache_path)?;
        }
    }
    let dibv5 = clipboard::windows::image_convert::convert_bitmap_to_dibv5(&dib)
        .map_err(|err| {
            info!("Could not build CF_DIBV5 clipboard payload: {}", err);
            err
        })
        .ok();
    let legacy_dib_compatible = clipboard::windows::image_convert::legacy_dib_is_compatible(&dib)
        .map_err(|err| {
        format!("inspect image alpha for legacy clipboard format failed: {err}")
    })?;

    let clipboard_start = Instant::now();
    let _access = clipboard::windows::lock_clipboard_access();
    let _clipboard = Clipboard::new_attempts(10).map_err(|err| format!("{:?}", err))?;
    mark_next_clipboard_change_as_internal();
    clipboard_win::raw::empty().map_err(|err| {
        error!("Failed to clear clipboard before image restore: {:?}", err);
        format!("{:?}", err)
    })?;
    let mut has_file_drop_format = false;
    if let Some(bytes) = png_bytes.as_ref() {
        match write_image_clipboard_file(path, bytes).and_then(|file_path| {
            FileList
                .write_clipboard(&[file_path])
                .map_err(|err| format!("set image clipboard file list failed: {:?}", err))
        }) {
            Ok(()) => {
                has_file_drop_format = true;
            }
            Err(err) => {
                info!("Could not set image clipboard file list: {}", err);
            }
        }
    }

    let mut has_dibv5_format = false;
    if let Some(bytes) = dibv5.as_ref() {
        match clipboard_win::raw::set_without_clear(CF_DIBV5, bytes) {
            Ok(()) => {
                has_dibv5_format = true;
                if legacy_dib_compatible {
                    if let Err(err) = clipboard_win::raw::set_without_clear(CF_DIB, &dib) {
                        error!("Failed to set image DIB after DIBV5: {:?}", err);
                    }
                }
            }
            Err(err) => {
                error!("Failed to set image DIBV5: {:?}", err);
                if legacy_dib_compatible {
                    clipboard_win::raw::set_without_clear(CF_DIB, &dib).map_err(|err| {
                        error!("Failed to set image DIB: {:?}", err);
                        format!("{:?}", err)
                    })?;
                }
            }
        }
    } else if legacy_dib_compatible {
        clipboard_win::raw::set_without_clear(CF_DIB, &dib).map_err(|err| {
            error!("Failed to set image DIB: {:?}", err);
            format!("{:?}", err)
        })?;
    }
    let has_png_format = png_bytes.is_some();
    if let Some(bytes) = png_bytes.as_ref() {
        if let Some(png_format) = registered_clipboard_format("PNG") {
            let _ = clipboard_win::raw::set_without_clear(png_format, bytes);
        }
    }
    write_internal_clipboard_marker_without_open();
    info!(
        "Copied image to clipboard in {}ms, total {}ms, dib_bytes={}, dibv5={}, legacy_dib={}, png={}, hdrop={}",
        clipboard_start.elapsed().as_millis(),
        start.elapsed().as_millis(),
        dib.len(),
        has_dibv5_format,
        legacy_dib_compatible,
        has_png_format,
        has_file_drop_format
    );
    Ok(())
}

#[cfg(target_os = "windows")]
fn copy_gif_bytes_to_clipboard_as_file(path: &str, bytes: &[u8]) -> Result<bool, String> {
    use clipboard_win::{formats::FileList, Clipboard, Setter};
    use sha2::{Digest, Sha256};

    let is_gif = infer::get(&bytes)
        .map(|kind| kind.mime_type() == "image/gif")
        .unwrap_or_else(|| path.to_ascii_lowercase().ends_with(".gif"));
    if !is_gif {
        return Ok(false);
    }

    let mut hasher = Sha256::new();
    hasher.update(path.as_bytes());
    hasher.update(bytes.len().to_le_bytes());
    let cache_path = PathBuf::from(app_runtime_dir(&["image_clipboard_cache"]))
        .join(format!("{}.gif", hex::encode(hasher.finalize())));
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(&cache_path, bytes).map_err(|err| err.to_string())?;

    let files = vec![cache_path.to_string_lossy().to_string()];
    let _access = clipboard::windows::lock_clipboard_access();
    let _clipboard = Clipboard::new_attempts(10).map_err(|err| format!("{:?}", err))?;
    mark_next_clipboard_change_as_internal();
    clipboard_win::raw::empty().map_err(|err| {
        error!("Failed to clear clipboard before GIF restore: {:?}", err);
        format!("{:?}", err)
    })?;
    FileList.write_clipboard(&files).map_err(|err| {
        error!("Failed to set gif file list: {:?}", err);
        format!("{:?}", err)
    })?;
    write_internal_clipboard_marker_without_open();
    Ok(true)
}

#[cfg(target_os = "windows")]
fn prewarm_image_clipboard_cache_path(path: &str) -> Result<bool, String> {
    const MAX_PREWARM_IMAGE_BYTES: u64 = 4 * 1024 * 1024;

    let Some(cache_path) = image_dib_cache_path(path) else {
        return Ok(false);
    };
    if cache_path.exists()
        && (image_png_cache_path(&cache_path).exists()
            || image_not_png_marker_path(&cache_path).exists())
    {
        return Ok(false);
    }
    if fs::metadata(path)
        .map(|metadata| metadata.len() > MAX_PREWARM_IMAGE_BYTES)
        .unwrap_or(false)
    {
        info!("Skip large image clipboard cache prewarm for {}", path);
        return Ok(false);
    }
    let _decode_guard = image_preview::decode_lock()?;
    let image_bytes =
        clipboard_budget::read_file_limited(path, clipboard_budget::IMAGE_SOURCE_BYTES)?;
    let metadata = history_image_metadata_from_bytes(path, &image_bytes)?;
    if metadata.preview_limited {
        return Ok(false);
    }
    let is_gif = infer::get(&image_bytes)
        .map(|kind| kind.mime_type() == "image/gif")
        .unwrap_or_else(|| path.to_ascii_lowercase().ends_with(".gif"));
    if is_gif {
        return Ok(false);
    }
    if let Some(png_bytes) = png_clipboard_bytes_from_image_bytes(image_bytes.clone()) {
        let _ = write_image_png_cache(&cache_path, &png_bytes);
    } else {
        mark_image_not_png(&cache_path);
    }
    let convert_start = Instant::now();
    if !cache_path.exists() {
        let dib = clipboard::windows::image_convert::convert_image_bytes_to_dib(&image_bytes)?;
        write_image_dib_cache(&cache_path, &dib)?;
    }
    info!(
        "Prewarmed image DIB cache in {}ms for {}",
        convert_start.elapsed().as_millis(),
        path
    );
    Ok(true)
}

#[tauri::command]
fn prewarm_image_clipboard_cache(paths: Vec<String>) {
    #[cfg(target_os = "windows")]
    {
        std::thread::spawn(move || {
            for path in paths.into_iter().filter(|path| !path.is_empty()).take(6) {
                if let Err(err) = prewarm_image_clipboard_cache_path(&path) {
                    info!("Skip image clipboard cache prewarm for {}: {}", path, err);
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = paths;
    }
}

#[tauri::command]
fn prewarm_image_preview_cache(paths: Vec<String>) {
    std::thread::spawn(move || {
        for path in paths.into_iter().filter(|path| !path.is_empty()).take(6) {
            let _ = history_image_metadata_for_path(&path);
            if let Err(err) = image_card_preview_asset_path(&path) {
                info!("Skip image preview cache prewarm for {}: {}", path, err);
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
    });
}

#[cfg(target_os = "windows")]
fn registered_clipboard_format(name: &str) -> Option<u32> {
    clipboard_win::raw::register_format(name).map(|code| code.get())
}

#[cfg(target_os = "windows")]
fn copy_text_to_windows_clipboard(text: &str) -> Result<(), String> {
    let _access = clipboard::windows::lock_clipboard_access();
    // Preserve arboard's previous short retries when another app owns the clipboard.
    let mut opened = clipboard_win::Clipboard::new();
    for _ in 0..5 {
        if opened.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        opened = clipboard_win::Clipboard::new();
    }
    let _clipboard = opened.map_err(|err| err.to_string())?;
    clipboard_win::raw::set_string(text).map_err(|err| err.to_string())?;
    // Publish the payload and origin marker in the same clipboard transaction.
    // Otherwise the listener can enqueue our own text between the two writes.
    write_internal_clipboard_marker_without_open();
    Ok(())
}

#[cfg(target_os = "windows")]
fn write_internal_clipboard_marker() {
    let _clipboard = match clipboard_win::Clipboard::new_attempts(10) {
        Ok(clipboard) => clipboard,
        Err(err) => {
            error!("Failed to open clipboard for internal marker: {:?}", err);
            return;
        }
    };

    write_internal_clipboard_marker_without_open();
}

#[cfg(target_os = "windows")]
fn write_internal_clipboard_marker_without_open() {
    let marker = generate_internal_clipboard_marker();
    if let Ok(mut current_marker) = CLIPBOARD_INTERNAL_MARKER.lock() {
        *current_marker = marker;
    }

    match registered_clipboard_format(clipboard::windows::listen::VPASTE_INTERNAL_CLIPBOARD_FORMAT)
    {
        Some(format) => {
            if let Err(err) = clipboard_win::raw::set_without_clear(format, &marker) {
                error!("Failed to write internal clipboard marker: {:?}", err);
            }
        }
        None => error!("Failed to register internal clipboard marker format"),
    }
}

#[cfg(any(test, target_os = "windows"))]
fn generate_internal_clipboard_marker() -> [u8; 16] {
    let mut marker = [0_u8; 16];
    rand::thread_rng().fill_bytes(&mut marker);
    marker
}

#[cfg(test)]
mod internal_clipboard_marker_tests {
    use super::*;

    #[test]
    fn generated_internal_clipboard_marker_has_expected_size() {
        let marker = generate_internal_clipboard_marker();

        assert_eq!(marker.len(), 16);
    }
}

fn image_dimensions_secure(path: &str) -> Result<(u32, u32), String> {
    let metadata = image_preview::metadata_for_path(path)?;
    if metadata.preview_limited {
        return Err(clipboard_budget::limit_error());
    }
    Ok((metadata.width, metadata.height))
}

fn image_reader_secure(path: &Path) -> Result<image::DynamicImage, String> {
    let bytes = clipboard_budget::read_file_limited(path, clipboard_budget::IMAGE_SOURCE_BYTES)?;
    clipboard_budget::decode_image(&bytes, clipboard_budget::ImageOperation::Restore)
}

fn image_mime_from_bytes(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return "image/x-icon";
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return "image/webp";
    }
    if image_preview::is_svg_bytes(bytes) {
        return "image/svg+xml";
    }
    infer::get(bytes)
        .map(|kind| kind.mime_type())
        .unwrap_or("image/png")
}

fn image_extension_from_bytes(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return "ico";
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return "webp";
    }
    if image_preview::is_svg_bytes(bytes) {
        return "svg";
    }
    infer::get(bytes)
        .map(|kind| kind.extension())
        .unwrap_or("png")
}

fn image_data_url(path: &str) -> Result<String, String> {
    use base64::{engine::general_purpose, Engine as _};
    let asset = image_preview_asset_path(path)?;
    let bytes = image_preview::read_card_source(&asset)?;
    let mime = image_mime_from_bytes(&bytes);
    Ok(format!(
        "data:{};base64,{}",
        mime,
        general_purpose::STANDARD.encode(bytes)
    ))
}

fn plain_cache_file_matches_bytes(path: &Path, bytes: &[u8]) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.len() == bytes.len() as u64)
        .unwrap_or(false)
}

fn valid_png_cache_file(path: &Path) -> bool {
    image::image_dimensions(path).is_ok()
}

fn publish_image_cache_file(
    cache_path: &Path,
    bytes: &[u8],
    is_current: impl Fn(&Path) -> bool,
) -> Result<(), String> {
    let parent = cache_path
        .parent()
        .ok_or_else(|| "image cache path has no parent".to_string())?;
    fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    let temp_id = IMAGE_PREVIEW_CACHE_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let file_name = cache_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("image-cache");
    let temp_path = parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        temp_id
    ));
    if let Err(err) = fs::write(&temp_path, bytes) {
        let _ = fs::remove_file(&temp_path);
        return Err(err.to_string());
    }

    let publish_result = (|| {
        let _guard = IMAGE_PREVIEW_CACHE_PUBLISH_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if is_current(cache_path) {
            Ok(())
        } else {
            if cache_path.exists() {
                fs::remove_file(cache_path).map_err(|err| err.to_string())?;
            }
            fs::rename(&temp_path, cache_path).map_err(|err| err.to_string())
        }
    })();
    if temp_path.exists() {
        let _ = fs::remove_file(temp_path);
    }
    publish_result
}

fn image_preview_asset_path(path: &str) -> Result<String, String> {
    let resource = media_resources::build(path, media_resources::MediaIntent::Preview, false)?;
    if resource.asset_path.is_empty() {
        return Err(clipboard_budget::limit_error());
    }
    Ok(resource.asset_path)
}

fn image_preview_asset_from_bytes(path: &str, bytes: &[u8]) -> Result<String, String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let extension = image_extension_from_bytes(&bytes);
    let mut hasher = DefaultHasher::new();
    "preview-asset-v3".hash(&mut hasher);
    path.hash(&mut hasher);
    // The URL must change even when an edited file retains the same byte length.
    bytes.hash(&mut hasher);
    let cache_dir = PathBuf::from(app_runtime_dir(&["image_preview_cache"]));
    fs::create_dir_all(&cache_dir).map_err(|err| err.to_string())?;
    let cache_path = cache_dir.join(format!("{:x}.{}", hasher.finish(), extension));
    if !plain_cache_file_matches_bytes(&cache_path, &bytes) {
        publish_image_cache_file(&cache_path, &bytes, |candidate| {
            plain_cache_file_matches_bytes(candidate, &bytes)
        })?;
    }
    Ok(cache_path.to_string_lossy().to_string())
}

fn image_metadata_cache_path(path: &str) -> Option<PathBuf> {
    image_preview::metadata_cache_path(path)
}

fn history_image_metadata_from_bytes(
    path: &str,
    bytes: &[u8],
) -> Result<HistoryImageMetadata, String> {
    image_preview::metadata_from_bytes(path, bytes)
}

fn history_image_metadata_for_path(path: &str) -> Result<HistoryImageMetadata, String> {
    image_preview::metadata_for_path(path)
}

#[cfg(target_os = "windows")]
fn wait_for_quick_input_release(
    trigger_key: Option<&str>,
    timeout_ms: u64,
    release_if_still_pressed: bool,
) -> bool {
    let started = Instant::now();
    while is_alt_key_pressed()
        || trigger_key
            .and_then(quick_input_trigger_virtual_key)
            .map(virtual_key_pressed)
            .unwrap_or(false)
    {
        if started.elapsed() >= std::time::Duration::from_millis(timeout_ms) {
            if release_if_still_pressed {
                release_quick_input_keys(trigger_key);
                std::thread::sleep(std::time::Duration::from_millis(30));
                return !is_alt_key_pressed()
                    && !trigger_key
                        .and_then(quick_input_trigger_virtual_key)
                        .map(virtual_key_pressed)
                        .unwrap_or(false);
            }
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    true
}

#[cfg(not(target_os = "windows"))]
fn wait_for_quick_input_release(
    _trigger_key: Option<&str>,
    _timeout_ms: u64,
    _release_if_still_pressed: bool,
) -> bool {
    true
}

#[cfg(target_os = "windows")]
fn release_quick_input_keys(trigger_key: Option<&str>) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
        VK_MENU,
    };

    const VK_LMENU_VALUE: u16 = 0xA4;
    const VK_RMENU_VALUE: u16 = 0xA5;

    fn key_up(key: VIRTUAL_KEY) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    let mut inputs = vec![
        key_up(VK_MENU),
        key_up(VIRTUAL_KEY(VK_LMENU_VALUE)),
        key_up(VIRTUAL_KEY(VK_RMENU_VALUE)),
    ];
    if let Some(trigger_key) = trigger_key.and_then(quick_input_trigger_virtual_key) {
        inputs.push(key_up(VIRTUAL_KEY(trigger_key as u16)));
    }
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        error!(
            "SendInput released {} of {} quick input keys",
            sent,
            inputs.len()
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn release_quick_input_keys(_trigger_key: Option<&str>) {}

fn image_card_preview_asset_path(path: &str) -> Result<String, String> {
    let resource = media_resources::build(path, media_resources::MediaIntent::Card, false)?;
    if resource.asset_path.is_empty() {
        return Err(clipboard_budget::limit_error());
    }
    Ok(resource.asset_path)
}

#[cfg(test)]
mod image_cache_tests {
    use super::*;

    #[test]
    fn file_preview_refreshes_equal_size_image_replacements() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().into_owned());
        let source = root.path().join("drawing.bmp");
        let content = serde_json::to_string(&vec![source.to_string_lossy()]).unwrap();
        let preview = || {
            let info = build_file_preview_info(content.clone()).unwrap();
            assert_eq!(info.kind, "single-preview");
            tauri::async_runtime::block_on(history_file_preview_asset_path(info.preview_path))
                .unwrap()
        };

        image::RgbImage::from_pixel(16, 16, image::Rgb([255, 0, 0]))
            .save(&source)
            .unwrap();
        let original_len = fs::metadata(&source).unwrap().len();
        let red = preview();
        assert_eq!(preview(), red);
        let modified = fs::metadata(&red).unwrap().modified().unwrap();
        assert_eq!(preview(), red);
        assert_eq!(fs::metadata(&red).unwrap().modified().unwrap(), modified);

        image::RgbImage::from_pixel(16, 16, image::Rgb([0, 0, 255]))
            .save(&source)
            .unwrap();
        assert_eq!(fs::metadata(&source).unwrap().len(), original_len);
        let blue = preview();
        assert_ne!(blue, red, "changed content needs a fresh webview asset URL");
        assert_eq!(
            image::open(&blue).unwrap().to_rgb8().get_pixel(0, 0).0,
            [0, 0, 255]
        );
        assert_eq!(fs::read(&blue).unwrap(), fs::read(&source).unwrap());
        assert_eq!(preview(), blue);

        image::RgbImage::from_pixel(17, 16, image::Rgb([0, 255, 0]))
            .save(&source)
            .unwrap();
        let green = preview();
        assert_ne!(green, blue);
        assert_eq!(
            image::open(green).unwrap().to_rgb8().get_pixel(0, 0).0,
            [0, 255, 0]
        );
    }

    #[test]
    fn history_image_metadata_uses_persistent_cache() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(app_data.path().to_string_lossy().to_string());

        let source_path = app_data.path().join("source.png");
        let image = image::RgbaImage::from_pixel(3, 2, image::Rgba([12, 34, 56, 255]));
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        history_store::write_file(&source_path, &png).unwrap();

        let source = source_path.to_string_lossy().to_string();
        let metadata = history_image_metadata_for_path(&source).unwrap();
        assert_eq!(metadata.width, 3);
        assert_eq!(metadata.height, 2);
        assert!(!metadata.is_gif);

        let cache_path = image_metadata_cache_path(&source).unwrap();
        assert!(cache_path.exists());
        fs::write(&cache_path, r#"{"width":9,"height":8,"isGif":true}"#).unwrap();

        let cached = history_image_metadata_for_path(&source).unwrap();
        assert_eq!(cached.width, 9);
        assert_eq!(cached.height, 8);
        assert!(cached.is_gif);
    }

    #[test]
    fn image_preview_caches_replace_unrenderable_files() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(app_data.path().to_string_lossy().to_string());

        let source_path = app_data.path().join("source.png");
        let image = image::RgbaImage::from_pixel(12, 8, image::Rgba([12, 34, 56, 255]));
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        history_store::write_file(&source_path, &png).unwrap();
        let source = source_path.to_string_lossy().to_string();

        let preview_path = PathBuf::from(image_preview_asset_path(&source).unwrap());
        history_store::write_file(&preview_path, b"invalid cache").unwrap();
        let repaired_preview = PathBuf::from(image_preview_asset_path(&source).unwrap());
        assert_eq!(preview_path, repaired_preview);
        assert_eq!(fs::read(&repaired_preview).unwrap(), png);

        let card_path = PathBuf::from(image_card_preview_asset_path(&source).unwrap());
        fs::write(&card_path, b"truncated png").unwrap();
        let repaired_card = PathBuf::from(image_card_preview_asset_path(&source).unwrap());
        assert_eq!(card_path, repaired_card);
        let (width, height) = image::image_dimensions(&repaired_card).unwrap();
        assert!(width > 0);
        assert!(height > 0);
    }

    #[test]
    fn oversized_source_metadata_skips_original_file_decode() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let app_data = tempfile::tempdir().unwrap();
        *GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(app_data.path().to_string_lossy().to_string());
        let source = app_data.path().join("oversized-image.bin");
        let file = fs::File::create(&source).unwrap();
        file.set_len(32 * 1024 * 1024 + 1).unwrap();

        let metadata = history_image_metadata_for_path(source.to_str().unwrap()).unwrap();

        assert_eq!(metadata.source_bytes, 32 * 1024 * 1024 + 1);
        assert!(metadata.preview_limited);
        assert_eq!((metadata.width, metadata.height), (0, 0));
    }
}

#[tauri::command]
async fn open_history_view(
    app: tauri::AppHandle,
    query: history_views::HistoryQuery,
) -> Result<history_views::HistoryViewPage, String> {
    let resources = app
        .state::<background_resources::BackgroundResources>()
        .inner()
        .clone();
    let epoch = resources.epoch();
    let request = history_views::reserve_open();
    let requested_query = query.clone();
    let page = tauri::async_runtime::spawn_blocking(move || {
        history_views::open(requested_query, epoch, request)
    })
    .await
    .map_err(|err| err.to_string())??;
    if resources.epoch() != epoch {
        history_views::close(&page.token.view_id);
        return Err("history view expired".into());
    }
    resources.select_history_link_view(epoch, request, query);
    Ok(page)
}

#[tauri::command]
async fn read_history_view_page(
    view_id: String,
    revision: u64,
    page_index: usize,
) -> Result<history_views::HistoryViewPage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        history_views::read_page(&view_id, revision, page_index)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn read_history_card_payloads(
    app: tauri::AppHandle,
    view_id: String,
    revision: u64,
    hashes: Vec<String>,
) -> Result<history_views::CardResponse, String> {
    let response = tauri::async_runtime::spawn_blocking(move || {
        history_views::read_cards(&view_id, revision, hashes)
    })
    .await
    .map_err(|err| err.to_string())??;
    let resources = app
        .state::<background_resources::BackgroundResources>()
        .inner()
        .clone();
    resources.submit_refs(
        app.clone(),
        &response
            .cards
            .iter()
            .map(|card| &card.item)
            .collect::<Vec<_>>(),
        response.resource_epoch,
        false,
    );
    Ok(response)
}

#[tauri::command]
async fn set_history_viewport(
    view_id: String,
    revision: u64,
    start: usize,
    end: usize,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        history_views::set_viewport(&view_id, revision, start, end)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
fn close_history_view(view_id: String) {
    history_views::close(&view_id);
}

#[tauri::command]
async fn show_image_text_window(app: tauri::AppHandle, hash: String) -> Result<(), String> {
    show_preview_window(
        app,
        "ImageText".to_string(),
        hash,
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        Some(PreviewMode::Manual),
        None,
        None,
        None,
        None,
        None,
    )
    .await
}

#[tauri::command]
async fn show_history_preview(
    app: tauri::AppHandle,
    hash: String,
    item_type: String,
    mode: Option<PreviewMode>,
    hover_request: Option<u64>,
    navigation_direction: Option<i8>,
) -> Result<(), String> {
    show_preview_window(
        app,
        item_type,
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        mode,
        hover_request,
        navigation_direction,
        None,
        Some(hash),
        None,
    )
    .await
}

#[tauri::command]
async fn read_history_rich_render(
    hash: String,
) -> Result<rich_card_assets::RichRenderPayload, String> {
    tauri::async_runtime::spawn_blocking(move || {
        clipboard::rich_render_for_hash(&hash)
            .ok_or_else(|| "rich preview is unavailable".to_string())
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn resolve_history_media(
    path: String,
    intent: media_resources::MediaIntent,
    refresh: Option<bool>,
    card_pixel_width: Option<u32>,
) -> Result<media_resources::MediaResource, String> {
    match card_pixel_width {
        Some(width) => {
            media_resources::resolve_for_card_width(path, intent, refresh.unwrap_or(false), width)
                .await
        }
        None => media_resources::resolve(path, intent, refresh.unwrap_or(false)).await,
    }
}

#[tauri::command]
async fn history_file_preview_asset_path(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || image_preview_asset_path(&path))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn history_image_card_preview_asset_path(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || image_card_preview_asset_path(&path))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn history_image_metadata(path: String) -> Result<HistoryImageMetadata, String> {
    tauri::async_runtime::spawn_blocking(move || history_image_metadata_for_path(&path))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn history_image_dimensions(path: String) -> Result<(u32, u32), String> {
    tauri::async_runtime::spawn_blocking(move || {
        history_image_metadata_for_path(&path).map(|metadata| (metadata.width, metadata.height))
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn history_image_is_gif(path: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        history_image_metadata_for_path(&path).map(|metadata| metadata.is_gif)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn history_file_data_url(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if history_store::file_len(&path)? > image_preview::CARD_PREVIEW_MAX_SOURCE_BYTES {
            return Err("image exceeds the automatic preview budget".to_string());
        }
        image_data_url(&path)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[allow(dead_code)]
fn is_png_file_by_infer(path: &str) -> bool {
    infer::get_from_path(path)
        .ok()
        .flatten()
        .map(|kind| kind.mime_type() == "image/png")
        .unwrap_or_else(|| path.to_ascii_lowercase().ends_with(".png"))
}

#[cfg(target_os = "windows")]
fn write_registered_clipboard_file(format_name: &str, path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Ok(());
    }
    if !PathBuf::from(path).exists() {
        info!(
            "Skip missing rich clipboard format {}: {}",
            format_name, path
        );
        return Ok(());
    }
    let format = registered_clipboard_format(format_name)
        .ok_or_else(|| format!("register clipboard format failed: {}", format_name))?;
    let bytes = clipboard_budget::read_file_limited(path, clipboard_budget::RICH_CAPTURE_BYTES)
        .map_err(|err| format!("read {} failed: {}", format_name, err))?;
    if bytes.is_empty() {
        return Ok(());
    }
    clipboard_win::raw::set_without_clear(format, &bytes)
        .map_err(|err| format!("write {} failed: {:?}", format_name, err))
}

#[cfg(target_os = "windows")]
fn copy_rich_to_clipboard(text: &str, meta: &clipboard::RichClipboardMeta) -> Result<(), String> {
    use clipboard_win::Clipboard;

    let _access = clipboard::windows::lock_clipboard_access();
    let _clipboard = Clipboard::new_attempts(10).map_err(|err| format!("{:?}", err))?;
    clipboard_win::raw::set_string(text).map_err(|err| format!("{:?}", err))?;
    for (format_name, path) in [
        ("HTML Format", meta.html_path.as_str()),
        ("Rich Text Format", meta.rtf_path.as_str()),
        ("PNG", meta.png_path.as_str()),
    ] {
        if let Err(err) = write_registered_clipboard_file(format_name, path) {
            error!("{}", err);
        }
    }
    write_internal_clipboard_marker_without_open();
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod macos_rich_restore_tests {
    use super::*;

    #[test]
    fn missing_rich_attachment_is_reported_before_clipboard_write() {
        let root = tempfile::tempdir().unwrap();
        let meta = clipboard::RichClipboardMeta {
            version: 1,
            html_path: root
                .path()
                .join("missing.html")
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        };
        assert!(prepare_macos_rich_formats(&meta).is_err());
    }

    #[test]
    fn existing_rich_attachments_keep_their_original_bytes() {
        let root = tempfile::tempdir().unwrap();
        let html = root.path().join("source.html");
        let rtf = root.path().join("source.rtf");
        std::fs::write(&html, b"<b>Hello</b>").unwrap();
        std::fs::write(&rtf, br"{\rtf1 Hello}").unwrap();
        let meta = clipboard::RichClipboardMeta {
            version: 1,
            html_path: html.to_string_lossy().into_owned(),
            rtf_path: rtf.to_string_lossy().into_owned(),
            ..Default::default()
        };
        assert_eq!(
            prepare_macos_rich_formats(&meta).unwrap(),
            vec![
                ("public.html", b"<b>Hello</b>".to_vec()),
                ("public.rtf", br"{\rtf1 Hello}".to_vec()),
            ]
        );
    }
}

#[cfg(target_os = "macos")]
fn prepare_macos_rich_formats(
    meta: &clipboard::RichClipboardMeta,
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    [
        ("public.html", meta.html_path.as_str()),
        ("public.rtf", meta.rtf_path.as_str()),
    ]
    .into_iter()
    .filter(|(_, path)| !path.is_empty())
    .map(|(pasteboard_type, path)| {
        let bytes = clipboard_budget::read_file_limited(path, clipboard_budget::RICH_CAPTURE_BYTES)
            .map_err(|err| format!("read {pasteboard_type} rich clipboard file failed: {err}"))?;
        if bytes.is_empty() {
            return Err(format!("{pasteboard_type} rich clipboard file is empty"));
        }
        Ok((pasteboard_type, bytes))
    })
    .collect()
}

#[cfg(target_os = "macos")]
fn write_macos_pasteboard_data(
    pasteboard: cocoa::base::id,
    pasteboard_type: &str,
    bytes: &[u8],
) -> Result<(), String> {
    unsafe {
        use cocoa::base::nil;
        use cocoa::foundation::NSString;
        use objc::{class, msg_send, sel, sel_impl};

        let ns_type = NSString::alloc(nil).init_str(pasteboard_type);
        let data: cocoa::base::id = msg_send![
            class!(NSData),
            dataWithBytes:bytes.as_ptr()
            length:bytes.len()
        ];
        let ok: bool = msg_send![pasteboard, setData:data forType:ns_type];
        let _: () = msg_send![ns_type, release];
        if !ok {
            return Err(format!("write {} failed", pasteboard_type));
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn copy_rich_to_clipboard(text: &str, meta: &clipboard::RichClipboardMeta) -> Result<(), String> {
    let formats = prepare_macos_rich_formats(meta)?;
    unsafe {
        use cocoa::base::{id, nil};
        use cocoa::foundation::NSString;
        use objc::{class, msg_send, sel, sel_impl};

        let pasteboard: id = msg_send![class!(NSPasteboard), generalPasteboard];
        if pasteboard == nil {
            return Err("macOS pasteboard is not available".to_string());
        }

        let _: isize = msg_send![pasteboard, clearContents];

        let text_type = NSString::alloc(nil).init_str("public.utf8-plain-text");
        let text_value = NSString::alloc(nil).init_str(text);
        let ok: bool = msg_send![pasteboard, setString:text_value forType:text_type];
        let _: () = msg_send![text_value, release];
        let _: () = msg_send![text_type, release];
        if !ok {
            return Err("write public.utf8-plain-text failed".to_string());
        }

        for (pasteboard_type, bytes) in formats {
            write_macos_pasteboard_data(pasteboard, pasteboard_type, &bytes)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn copy_files_to_macos_pasteboard(files: &[String]) -> Result<(), String> {
    if files.is_empty() {
        return Err("file clipboard content is empty".to_string());
    }

    unsafe {
        use cocoa::base::{id, nil};
        use cocoa::foundation::NSString;
        use objc::{class, msg_send, sel, sel_impl};

        let pasteboard: id = msg_send![class!(NSPasteboard), generalPasteboard];
        if pasteboard == nil {
            return Err("macOS pasteboard is not available".to_string());
        }

        let _: isize = msg_send![pasteboard, clearContents];

        let file_urls: id = msg_send![class!(NSMutableArray), arrayWithCapacity:files.len()];
        for path in files {
            let ns_path = NSString::alloc(nil).init_str(path);
            let file_url: id = msg_send![class!(NSURL), fileURLWithPath:ns_path];
            let _: () = msg_send![ns_path, release];
            if file_url == nil {
                return Err(format!("create macOS file URL failed: {}", path));
            }
            let _: () = msg_send![file_urls, addObject:file_url];
        }

        let ok: bool = msg_send![pasteboard, writeObjects:file_urls];
        if !ok {
            return Err("write macOS file URLs failed".to_string());
        }

        let filenames_type = NSString::alloc(nil).init_str("NSFilenamesPboardType");
        let legacy_paths: id = msg_send![class!(NSMutableArray), arrayWithCapacity:files.len()];
        for path in files {
            let ns_path = NSString::alloc(nil).init_str(path);
            let _: () = msg_send![legacy_paths, addObject:ns_path];
            let _: () = msg_send![ns_path, release];
        }

        let ok: bool = msg_send![pasteboard, setPropertyList:legacy_paths forType:filenames_type];
        let _: () = msg_send![filenames_type, release];
        if !ok {
            return Err("write macOS legacy filename list failed".to_string());
        }
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn normalize_macos_file_clipboard_paths(files: Vec<String>) -> Vec<String> {
    files
        .into_iter()
        .map(|path| resolve_macos_file_reference_path(&path).unwrap_or(path))
        .collect()
}

#[cfg(target_os = "macos")]
fn resolve_macos_file_reference_path(path: &str) -> Option<String> {
    let value = path.trim();
    if value != "/.file" && !value.starts_with("/.file/") {
        return None;
    }

    let file_url = format!("file://{}", value);
    unsafe {
        use cocoa::base::{id, nil};
        use cocoa::foundation::NSString;
        use objc::{class, msg_send, sel, sel_impl};

        let ns_value = NSString::alloc(nil).init_str(&file_url);
        let url: id = msg_send![class!(NSURL), URLWithString:ns_value];
        let _: () = msg_send![ns_value, release];
        if url == nil {
            return None;
        }

        let file_path_url: id = msg_send![url, filePathURL];
        if file_path_url == nil {
            return None;
        }

        let resolved_path: id = msg_send![file_path_url, path];
        nsstring_to_string(resolved_path)
            .map(|path| path.trim().trim_matches('\0').to_string())
            .filter(|path| PathBuf::from(path).is_absolute())
            .filter(|path| path != "/.file" && !path.starts_with("/.file/"))
    }
}

#[cfg(target_os = "macos")]
fn nsstring_to_string(value: cocoa::base::id) -> Option<String> {
    if value == cocoa::base::nil {
        return None;
    }

    unsafe {
        use std::ffi::CStr;

        use objc::{msg_send, sel, sel_impl};

        let c_string: *const std::os::raw::c_char = msg_send![value, UTF8String];
        if c_string.is_null() {
            return None;
        }

        Some(CStr::from_ptr(c_string).to_string_lossy().into_owned())
    }
}

// Learn more about Tauri commands at https://tauri.app/v1/guides/features/command
#[tauri::command]
fn copy(
    app: tauri::AppHandle,
    item: String,
    item_type: String,
    hash: Option<String>,
) -> Result<CopyReceipt, String> {
    let _cleanup = auto_cleanup::pause();
    let rich_meta = hash.as_deref().and_then(clipboard::rich_clipboard_meta);
    let receipt = copy_with_rich_meta(app, item, item_type, rich_meta)?;
    if let Some(hash) = hash {
        if let Err(err) = clipboard::touch(&hash) {
            error!("Failed to update clipboard item recency: {err}");
        }
    }
    Ok(receipt)
}

fn validate_rich_restore_budget(
    text: &str,
    meta: &clipboard::RichClipboardMeta,
) -> Result<(), String> {
    let mut size = text.len() as u64;
    if size > clipboard_budget::TEXT_CAPTURE_BYTES as u64 {
        return Err(clipboard_budget::limit_error());
    }
    for path in [&meta.html_path, &meta.rtf_path, &meta.png_path] {
        if !path.is_empty() && Path::new(path).exists() {
            size = size.saturating_add(history_store::file_len(path)?);
        }
    }
    if size > clipboard_budget::RICH_CAPTURE_BYTES as u64 {
        return Err(clipboard_budget::limit_error());
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
type CopyReceipt = ();

#[cfg(target_os = "macos")]
#[derive(Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyReceipt {
    change_count: isize,
    target_pid: Option<i32>,
}

#[cfg(target_os = "macos")]
fn require_macos_generation(expected: isize, current: isize) -> Result<(), String> {
    if clipboard::macos::listen::same_snapshot(expected, current) {
        Ok(())
    } else {
        Err("剪贴板内容已变化，已取消粘贴，请重试".into())
    }
}

#[cfg(target_os = "macos")]
fn require_macos_write(
    expected: isize,
    internal: Option<isize>,
    current: isize,
) -> Result<(), String> {
    if internal != Some(expected) {
        return Err("粘贴请求已失效，请重试".into());
    }
    require_macos_generation(expected, current)
}

#[cfg(target_os = "macos")]
fn finish_macos_write(
    write: Option<(std::sync::MutexGuard<'_, Option<isize>>, isize)>,
    target_pid: Option<i32>,
) -> Result<CopyReceipt, String> {
    let (mut internal, expected) = write.ok_or("Missing pasteboard write")?;
    let change_count = clipboard::macos::listen::pasteboard_change_count();
    require_macos_generation(expected, change_count)?;
    *internal = Some(change_count);
    Ok(CopyReceipt {
        change_count,
        target_pid,
    })
}

fn copy_with_rich_meta(
    app: tauri::AppHandle,
    item: String,
    item_type: String,
    rich_meta: Option<clipboard::RichClipboardMeta>,
) -> Result<CopyReceipt, String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    #[cfg(target_os = "macos")]
    let target_pid = macos_recorded_paste_target();

    info!("Attempting to copy item of type: {}", item_type);

    #[cfg(not(target_os = "macos"))]
    let mut marked_internal_clipboard_change = false;
    #[cfg(not(target_os = "macos"))]
    let mut mark_internal = || {
        if !marked_internal_clipboard_change {
            mark_next_clipboard_change_as_internal();
            marked_internal_clipboard_change = true;
        }
    };

    #[cfg(target_os = "macos")]
    let mut write = None;
    #[cfg(target_os = "macos")]
    let mut mark_internal = || {
        use clipboard::macos::listen::{pasteboard_change_count, INTERNAL_WRITE};
        let guard = INTERNAL_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        // Each writer clears the pasteboard once. Reject any intervening owner.
        write = Some((guard, pasteboard_change_count() + 1));
    };

    if item_type == "Image" {
        let _decode_guard = image_preview::decode_lock()?;
        info!("Copying image from path: {}", item);
        #[cfg(target_os = "windows")]
        {
            if let Err(err) = copy_image_to_clipboard_fast(&item) {
                if clipboard_budget::is_limit_error(&err) {
                    return Err(err);
                }
                error!("Fast image clipboard copy failed, falling back: {}", err);
                let fallback_start = Instant::now();
                let img = image_reader_secure(Path::new(&item)).map_err(|e| {
                    error!("Failed to decode image: {}", e);
                    e.to_string()
                })?;
                let rgba = img.into_rgba8();
                let width = rgba.width();
                let height = rgba.height();
                let bytes = rgba.into_vec();
                let image = tauri::image::Image::new(&bytes, width, height);
                mark_internal();
                let _access = clipboard::windows::lock_clipboard_access();
                app.clipboard().write_image(&image).map_err(|e| {
                    error!("Failed to set image: {}", e);
                    e.to_string()
                })?;
                write_internal_clipboard_marker();
                info!(
                    "Fallback image clipboard copy consumed {}ms",
                    fallback_start.elapsed().as_millis()
                );
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let fallback_start = Instant::now();
            #[cfg(target_os = "macos")]
            let gif_bytes = if image_preview::metadata_for_path(&item)?.is_gif {
                Some(clipboard_budget::read_file_limited(
                    &item,
                    clipboard_budget::IMAGE_SOURCE_BYTES,
                )?)
            } else {
                None
            };
            let img = image_reader_secure(Path::new(&item)).map_err(|e| {
                error!("Failed to decode image: {}", e);
                e.to_string()
            })?;
            let rgba = img.into_rgba8();
            let width = rgba.width();
            let height = rgba.height();
            let bytes = rgba.into_vec();
            let image = tauri::image::Image::new(&bytes, width, height);
            mark_internal();
            app.clipboard().write_image(&image).map_err(|e| {
                error!("Failed to set image: {}", e);
                e.to_string()
            })?;
            #[cfg(target_os = "macos")]
            if let Some(bytes) = gif_bytes {
                unsafe {
                    use cocoa::base::{id, nil};
                    use objc::{class, msg_send, sel, sel_impl};
                    let pasteboard: id = msg_send![class!(NSPasteboard), generalPasteboard];
                    if pasteboard == nil {
                        return Err("macOS pasteboard is not available".into());
                    }
                    write_macos_pasteboard_data(pasteboard, "com.compuserve.gif", &bytes)?;
                }
            }
            info!(
                "Image clipboard copy consumed {}ms",
                fallback_start.elapsed().as_millis()
            );
        }
    } else if item_type == "File" {
        #[cfg(target_os = "windows")]
        {
            use clipboard_win::{formats::FileList, Clipboard, Setter};

            let files = parse_file_clipboard_content(&item)?;
            let missing_paths: Vec<String> = files
                .iter()
                .filter(|path| !PathBuf::from(path).exists())
                .cloned()
                .collect();
            if !missing_paths.is_empty() {
                return Err(format!("源文件不存在：{}", missing_paths.join(", ")));
            }
            mark_internal();
            let _access = clipboard::windows::lock_clipboard_access();
            let _clipboard = Clipboard::new_attempts(10).map_err(|e| format!("{:?}", e))?;
            FileList.write_clipboard(&files).map_err(|e| {
                error!("Failed to set file list: {:?}", e);
                format!("{:?}", e)
            })?;
            write_internal_clipboard_marker_without_open();
        }
        #[cfg(target_os = "macos")]
        {
            let files = normalize_macos_file_clipboard_paths(parse_file_clipboard_content(&item)?);
            let missing_paths: Vec<String> = files
                .iter()
                .filter(|path| !PathBuf::from(path).exists())
                .cloned()
                .collect();
            if !missing_paths.is_empty() {
                return Err(format!("源文件不存在：{}", missing_paths.join(", ")));
            }

            mark_internal();
            copy_files_to_macos_pasteboard(&files)?;
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            return Err(
                "file clipboard restore is only implemented on Windows and macOS".to_string(),
            );
        }
    } else {
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if let Some(meta) = rich_meta.as_ref() {
            validate_rich_restore_budget(&item, meta)?;
            info!("Copying rich text formats");
            mark_internal();
            copy_rich_to_clipboard(&item, meta)?;
            #[cfg(target_os = "macos")]
            return finish_macos_write(write, target_pid);
            #[cfg(target_os = "windows")]
            return Ok(());
        }
        if item.len() > clipboard_budget::TEXT_CAPTURE_BYTES {
            return Err(clipboard_budget::limit_error());
        }
        info!("Copying text payload: {} bytes", item.len());
        mark_internal();
        #[cfg(target_os = "windows")]
        copy_text_to_windows_clipboard(&item)?;
        #[cfg(not(target_os = "windows"))]
        app.clipboard().write_text(item).map_err(|e| {
            error!("Failed to set text: {}", e);
            e.to_string()
        })?;
    }
    info!("Copy successful");
    #[cfg(target_os = "macos")]
    return finish_macos_write(write, target_pid);
    #[cfg(not(target_os = "macos"))]
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoryActionInfo {
    item_type: String,
    missing_paths: Vec<String>,
}

#[tauri::command]
async fn history_item_action_info(hash: String) -> Result<HistoryActionInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let item = clipboard::history_action_item(&hash)?;
        let missing_paths = if item.item_type == clipboard::item::ItemType::File {
            validate_file_item(item.content)?
        } else {
            Vec::new()
        };
        Ok(HistoryActionInfo {
            item_type: item.item_type.to_string(),
            missing_paths,
        })
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn copy_history_record(
    app: tauri::AppHandle,
    hash: String,
    plain_text: bool,
) -> Result<CopyReceipt, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _cleanup = auto_cleanup::pause();
        let item = clipboard::history_action_item(&hash)?;
        let should_touch = !plain_text || item.item_type == clipboard::item::ItemType::TextFile;
        let mut item_type = item.item_type.to_string();
        let content = if item.item_type == clipboard::item::ItemType::TextFile {
            item_type = "Text".into();
            clipboard::plain_text_content(&hash)?
        } else if plain_text && !item.text_content.is_empty() {
            item_type = "Text".into();
            item.text_content
        } else if item.item_type == clipboard::item::ItemType::Link {
            item_type = "Text".into();
            item.content
                .split("|||")
                .next()
                .unwrap_or_default()
                .to_string()
        } else {
            item.content
        };
        let rich = if plain_text {
            None
        } else {
            clipboard::rich_clipboard_meta(&hash)
        };
        let receipt = copy_with_rich_meta(app, content, item_type, rich)?;
        if should_touch {
            if let Err(err) = clipboard::touch(&hash) {
                error!("Failed to update clipboard item recency: {err}");
            }
        }
        Ok(receipt)
    })
    .await
    .map_err(|err| err.to_string())?
}

fn history_drag_paths(hash: &str) -> Result<Vec<String>, String> {
    let item = clipboard::history_action_item(hash)?;
    match item.item_type {
        clipboard::item::ItemType::File => parse_file_clipboard_content(&item.content),
        clipboard::item::ItemType::Image => Ok(vec![item.preview_content]),
        _ => Err("history record is not a file drag source".into()),
    }
}

#[cfg(target_os = "windows")]
#[tauri::command]
fn native_drag_history_file(hash: String, is_image: bool) -> Result<bool, String> {
    native_drag_file(history_drag_paths(&hash)?, is_image)
}

#[cfg(target_os = "macos")]
#[tauri::command]
async fn native_drag_history_file(
    window: tauri::WebviewWindow,
    hash: String,
    is_image: bool,
    preview_png: Option<Vec<u8>>,
) -> Result<bool, String> {
    let paths = tauri::async_runtime::spawn_blocking(move || history_drag_paths(&hash))
        .await
        .map_err(|err| err.to_string())??;
    native_drag_file(window, paths, is_image, preview_png).await
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[tauri::command]
fn native_drag_history_file(_hash: String, _is_image: bool) -> Result<bool, String> {
    Err("native drag is unavailable".into())
}

#[tauri::command]
async fn copy_history_item(
    app: tauri::AppHandle,
    hash: String,
    plain_text: bool,
) -> Result<CopyReceipt, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _cleanup = auto_cleanup::pause();
        let text = clipboard::plain_text_content(&hash)?;
        let rich_meta = if plain_text {
            None
        } else {
            clipboard::rich_clipboard_meta(&hash)
        };
        let receipt = copy_with_rich_meta(app, text, "Text".to_string(), rich_meta)?;
        if let Err(err) = clipboard::touch(&hash) {
            error!("Failed to update clipboard item recency: {err}");
        }
        Ok(receipt)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[cfg(target_os = "macos")]
fn simulate_paste_shortcut(
    target_pid: Option<i32>,
    change_count: isize,
    session: Option<u64>,
) -> Result<(), String> {
    use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation, EventField};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

    const V_KEY_CODE: u16 = 0x09;

    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|_| "failed to create CGEventSource".to_string())?;
    let flags = CGEventFlags::CGEventFlagCommand;
    let key_down = CGEvent::new_keyboard_event(source.clone(), V_KEY_CODE, true)
        .map_err(|_| "failed to create paste key down event".to_string())?;
    key_down.set_flags(flags);
    key_down.set_integer_value_field(
        EventField::EVENT_SOURCE_USER_DATA,
        PASTE_QUEUE_MAC_EVENT_MARKER,
    );

    let key_up = CGEvent::new_keyboard_event(source, V_KEY_CODE, false)
        .map_err(|_| "failed to create paste key up event".to_string())?;
    key_up.set_flags(flags);
    key_up.set_integer_value_field(
        EventField::EVENT_SOURCE_USER_DATA,
        PASTE_QUEUE_MAC_EVENT_MARKER,
    );
    // Serialize with local writers before checking focus, through HID delivery.
    use clipboard::macos::listen::{pasteboard_change_count, INTERNAL_WRITE};
    let internal = INTERNAL_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    dispatch_macos_paste_events(
        target_pid,
        |pid| {
            require_macos_paste_target(pid, false)?;
            if let Some(session) = session {
                native_panel::require_closed_session(session)?;
            }
            require_macos_write(change_count, *internal, pasteboard_change_count())
        },
        || key_down.post(CGEventTapLocation::HID),
        std::thread::sleep,
        || key_up.post(CGEventTapLocation::HID),
    )
}

#[cfg(target_os = "macos")]
const MACOS_PASTE_TARGET_LOST: &str =
    "The original paste app is no longer active / 原粘贴应用已不在前台";

#[cfg(target_os = "macos")]
fn macos_paste_target_matches(
    target_pid: i32,
    foreground_pid: Option<i32>,
    allow_own_app: bool,
) -> bool {
    foreground_pid == Some(target_pid)
        || (allow_own_app && foreground_pid == Some(std::process::id() as i32))
}

#[cfg(target_os = "macos")]
fn require_macos_paste_target(target_pid: i32, allow_own_app: bool) -> Result<(), String> {
    if macos_paste_target_matches(target_pid, macos_foreground_app_pid(), allow_own_app) {
        Ok(())
    } else {
        Err(MACOS_PASTE_TARGET_LOST.into())
    }
}

#[cfg(target_os = "macos")]
const MACOS_PASTE_KEY_HOLD_MS: u64 = 15;

#[cfg(target_os = "macos")]
fn dispatch_macos_paste_events(
    target_pid: Option<i32>,
    verify_target: impl FnOnce(i32) -> Result<(), String>,
    post_key_down: impl FnOnce(),
    wait_hold: impl FnOnce(std::time::Duration),
    post_key_up: impl FnOnce(),
) -> Result<(), String> {
    verify_target(target_pid.ok_or(MACOS_PASTE_TARGET_LOST)?)?;
    post_key_down();
    wait_hold(std::time::Duration::from_millis(MACOS_PASTE_KEY_HOLD_MS));
    post_key_up();
    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_paste_pre_restore_delay_ms(session: Option<u64>) -> u64 {
    if session.is_some() {
        0
    } else {
        120
    }
}

#[cfg(target_os = "macos")]
fn macos_paste_target_should_activate(
    target_pid: i32,
    foreground_pid: Option<i32>,
    own_pid: i32,
) -> Result<bool, String> {
    match foreground_pid {
        Some(pid) if pid == target_pid || pid == own_pid => Ok(true),
        _ => Err(MACOS_PASTE_TARGET_LOST.into()),
    }
}

#[cfg(target_os = "macos")]
fn restore_macos_paste_target(target_pid: i32) -> Result<(), String> {
    if macos_paste_target_should_activate(
        target_pid,
        macos_foreground_app_pid(),
        std::process::id() as i32,
    )? {
        activate_macos_app(target_pid);
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_paste_rejects_overwritten_payload_and_queue_close_timeout() {
    assert!(require_macos_write(10, Some(10), 10).is_ok());
    for (internal, current) in [(Some(10), 11), (Some(11), 11), (None, 10)] {
        assert!(dispatch_macos_paste_events(
            Some(123),
            |_| require_macos_write(10, internal, current),
            || panic!("stale paste key down"),
            |_| panic!("stale paste hold"),
            || panic!("stale paste key up"),
        )
        .is_err());
    }
    assert!(require_macos_queue_closed(true).is_err());
    assert!(require_macos_queue_closed(false).is_ok());
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_paste_rejects_a_different_frontmost_app_at_either_stage() {
    let own_pid = std::process::id() as i32;
    let target = own_pid + 1;
    let other = own_pid + 2;
    assert!(macos_paste_target_matches(target, Some(target), false));
    assert!(macos_paste_target_matches(target, Some(own_pid), true));
    assert!(!macos_paste_target_matches(target, Some(own_pid), false));
    for foreground in [Some(other), None] {
        assert!(!macos_paste_target_matches(target, foreground, true));
        assert!(!macos_paste_target_matches(target, foreground, false));
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_paste_target_restore_activates_even_when_target_is_already_frontmost() {
    let own_pid = 100;
    let target = 200;
    let other = 300;
    // Non-activating panels keep target frontmost while stealing key-window focus;
    // restoring must still activate target so WindowServer returns key focus.
    assert_eq!(
        macos_paste_target_should_activate(target, Some(target), own_pid),
        Ok(true)
    );
    assert_eq!(
        macos_paste_target_should_activate(target, Some(own_pid), own_pid),
        Ok(true)
    );
    assert_eq!(
        macos_paste_target_should_activate(target, Some(other), own_pid),
        Err(MACOS_PASTE_TARGET_LOST.to_string())
    );
    assert_eq!(
        macos_paste_target_should_activate(target, None, own_pid),
        Err(MACOS_PASTE_TARGET_LOST.to_string())
    );
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_paste_pre_restore_delay_skips_redundant_wait_for_closed_native_panel() {
    assert_eq!(macos_paste_pre_restore_delay_ms(Some(200)), 0);
    assert_eq!(macos_paste_pre_restore_delay_ms(None), 120);
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_paste_hid_dispatch_verifies_target_and_holds_key_between_down_and_up() {
    assert!((10..=20).contains(&MACOS_PASTE_KEY_HOLD_MS));
    let events = std::cell::RefCell::new(Vec::new());
    let result = dispatch_macos_paste_events(
        Some(200),
        |pid| {
            events.borrow_mut().push(format!("verify:{pid}"));
            Ok(())
        },
        || events.borrow_mut().push("down".to_string()),
        |duration| {
            events
                .borrow_mut()
                .push(format!("hold:{}ms", duration.as_millis()))
        },
        || events.borrow_mut().push("up".to_string()),
    );
    assert_eq!(result, Ok(()));
    assert_eq!(
        *events.borrow(),
        vec![
            "verify:200".to_string(),
            "down".to_string(),
            format!("hold:{MACOS_PASTE_KEY_HOLD_MS}ms"),
            "up".to_string(),
        ]
    );

    assert!(dispatch_macos_paste_events(None, |_| Ok(()), || {}, |_| {}, || {}).is_err());
    let aborted = std::cell::RefCell::new(Vec::new());
    let lost = dispatch_macos_paste_events(
        Some(200),
        |_| Err(MACOS_PASTE_TARGET_LOST.to_string()),
        || aborted.borrow_mut().push("down"),
        |_| aborted.borrow_mut().push("hold"),
        || aborted.borrow_mut().push("up"),
    );
    assert_eq!(lost, Err(MACOS_PASTE_TARGET_LOST.to_string()));
    assert!(aborted.borrow().is_empty());
}

#[cfg(target_os = "windows")]
fn paste_shortcut_inputs(
    control_held: bool,
) -> Vec<windows::Win32::UI::Input::KeyboardAndMouse::INPUT> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        VIRTUAL_KEY, VK_CONTROL, VK_V,
    };

    fn keyboard_input(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: PASTE_QUEUE_WINDOWS_EVENT_MARKER,
                },
            },
        }
    }

    let mut inputs = Vec::with_capacity(4);
    if !control_held {
        inputs.push(keyboard_input(VK_CONTROL, KEYBD_EVENT_FLAGS(0)));
    }
    inputs.extend([
        keyboard_input(VK_V, KEYBD_EVENT_FLAGS(0)),
        keyboard_input(VK_V, KEYEVENTF_KEYUP),
    ]);
    if !control_held {
        inputs.push(keyboard_input(VK_CONTROL, KEYEVENTF_KEYUP));
    }
    inputs
}

#[cfg(target_os = "windows")]
fn simulate_paste_shortcut() -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};

    let inputs = paste_shortcut_inputs(virtual_key_pressed(
        windows::Win32::UI::Input::KeyboardAndMouse::VK_CONTROL.0 as i32,
    ));
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(format!(
            "SendInput sent {} of {} paste events",
            sent,
            inputs.len()
        ));
    }
    Ok(())
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn simulate_paste_shortcut() -> Result<(), String> {
    use rdev::{simulate, EventType, Key};

    simulate(&EventType::KeyPress(Key::ControlLeft)).map_err(|e| e.to_string())?;
    simulate(&EventType::KeyPress(Key::KeyV)).map_err(|e| e.to_string())?;
    simulate(&EventType::KeyRelease(Key::KeyV)).map_err(|e| e.to_string())?;
    simulate(&EventType::KeyRelease(Key::ControlLeft)).map_err(|e| e.to_string())?;
    Ok(())
}

fn restore_paste_queue_item(app: tauri::AppHandle, hash: &str) -> Result<CopyReceipt, String> {
    let item = paste_queue::item(hash)?.ok_or_else(|| "粘贴项不存在".to_string())?;
    let rich_meta = paste_queue::rich_clipboard_meta(hash);
    let (content, item_type) = match item.item_type {
        clipboard::item::ItemType::TextFile => {
            (paste_queue::plain_text_content(hash)?, "Text".to_string())
        }
        clipboard::item::ItemType::Link => (
            item.content.split("|||").next().unwrap_or("").to_string(),
            "Link".to_string(),
        ),
        _ => (item.content, item.item_type.to_string()),
    };
    copy_with_rich_meta(app, content, item_type, rich_meta)
}

fn should_prepare_paste_queue_click_target(
    origin: PasteQueueRequestOrigin,
    _clipboard_visible: bool,
) -> bool {
    origin == PasteQueueRequestOrigin::QueueWindow
}

fn should_refresh_paste_queue_click_target(
    origin: PasteQueueRequestOrigin,
    clipboard_visible: bool,
) -> bool {
    origin == PasteQueueRequestOrigin::QueueWindow && !clipboard_visible
}

#[cfg(target_os = "macos")]
fn require_macos_queue_closed(visible: bool) -> Result<(), String> {
    if visible {
        return Err("面板关闭超时，粘贴项已保留，请重试".into());
    }
    Ok(())
}

fn prepare_paste_queue_click_target(
    app: &tauri::AppHandle,
    origin: PasteQueueRequestOrigin,
    #[cfg(target_os = "windows")] target: windows_paste_focus::Target,
    #[cfg(target_os = "macos")] target_pid: i32,
) -> Result<(), String> {
    if !should_prepare_paste_queue_click_target(origin, main_surface_visible()) {
        return Ok(());
    }
    if winui_queue_ui_enabled() {
        #[cfg(all(target_os = "windows", feature = "winui"))]
        {
            if CLIPBOARD_VISIBLE.load(Ordering::SeqCst) {
                winui_panel::hide_for_queue_paste()?;
                let started = Instant::now();
                while CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
                    && started.elapsed() < std::time::Duration::from_millis(400)
                {
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
            }
        }
        restore_foreground_app_before_paste();
        std::thread::sleep(std::time::Duration::from_millis(40));
        #[cfg(target_os = "windows")]
        if should_capture_paste_queue_uia_focus(origin) {
            windows_paste_focus::restore_before_paste(target)?;
        }
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    require_macos_paste_target(target_pid, true)?;
    if main_surface_visible() {
        #[cfg(target_os = "macos")]
        if native_panel::preview::active() {
            native_panel::preview::hide(app);
        }
        if let Some(window) = app.get_webview_window("clipboard") {
            hide_clipboard_window(&window);
        }
        let started = Instant::now();
        while main_surface_visible() && started.elapsed() < std::time::Duration::from_millis(400) {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    #[cfg(target_os = "macos")]
    {
        require_macos_queue_closed(main_surface_visible())?;
        restore_macos_paste_target(target_pid)?;
    }
    #[cfg(not(target_os = "macos"))]
    restore_foreground_app_before_paste();
    std::thread::sleep(std::time::Duration::from_millis(40));
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
fn wait_for_empty_paste_queue_capture(
    origin: PasteQueueRequestOrigin,
    requested_hash: Option<&str>,
    current_target: impl FnOnce() -> Result<Option<String>, String>,
    wait_for_capture: impl FnOnce() -> Result<Option<String>, String>,
) -> Result<(), String> {
    if origin == PasteQueueRequestOrigin::Shortcut
        && requested_hash.is_none()
        && current_target()?.is_none()
    {
        let _ = wait_for_capture()?;
    }
    Ok(())
}

fn process_paste_queue_request_inner(app: &tauri::AppHandle, request: PasteQueueRequest) {
    if !paste_queue::is_active() || request.activation_epoch != paste_queue::activation_epoch() {
        return;
    }
    let hash = match paste_queue::paste_target(request.hash.as_deref()) {
        Ok(Some(hash)) => hash,
        Ok(None) => {
            paste_queue::emit_state(app);
            return;
        }
        Err(err) => {
            paste_queue::set_error(request.hash, err);
            paste_queue::emit_state(app);
            return;
        }
    };
    paste_queue::clear_error();
    paste_queue::set_busy(true);
    paste_queue::emit_state(app);
    let result = (|| {
        #[cfg(target_os = "windows")]
        let target = {
            use windows_paste_focus::{Target, PASTE_TARGET_LOST};
            let target = request
                .target
                .ok_or_else(|| PASTE_TARGET_LOST.to_string())?;
            if request.origin == PasteQueueRequestOrigin::QueueWindow {
                if Target::recorded() != Some(target)
                    || Target::external_foreground().is_some_and(|current| current != target)
                {
                    return Err(PASTE_TARGET_LOST.into());
                }
                prepare_paste_queue_click_target(app, request.origin, target)?;
            }
            target.require_foreground()?;
            target
        };
        #[cfg(target_os = "macos")]
        let target_pid = {
            let target_pid = request
                .target_pid
                .ok_or_else(|| MACOS_PASTE_TARGET_LOST.to_string())?;
            require_macos_paste_target(
                target_pid,
                request.origin == PasteQueueRequestOrigin::QueueWindow,
            )?;
            target_pid
        };
        let _receipt = restore_paste_queue_item(app.clone(), &hash)?;
        #[cfg(target_os = "macos")]
        prepare_paste_queue_click_target(app, request.origin, target_pid)?;
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        prepare_paste_queue_click_target(app, request.origin)?;
        // Restoring a rich payload or a file can take time. A focus change in
        // that interval must not deliver the paste to another application.
        #[cfg(target_os = "windows")]
        target.require_foreground()?;
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        PASTE_QUEUE_INTERNAL_PASTE.store(true, Ordering::SeqCst);
        let result = simulate_paste_shortcut(
            #[cfg(target_os = "macos")]
            Some(target_pid),
            #[cfg(target_os = "macos")]
            _receipt.change_count,
            #[cfg(target_os = "macos")]
            None,
        );
        // Let the target read this clipboard payload before restoring the next item.
        #[cfg(target_os = "macos")]
        if result.is_ok() {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        #[cfg(not(target_os = "macos"))]
        std::thread::sleep(std::time::Duration::from_millis(24));
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        PASTE_QUEUE_INTERNAL_PASTE.store(false, Ordering::SeqCst);
        result
    })();
    match result {
        Ok(()) => {
            if let Err(err) = paste_queue::touch(&hash) {
                error!("failed to touch paste queue item: {err}");
            }
            if let Err(err) = paste_queue::consume(&hash) {
                paste_queue::set_error(Some(hash), err);
            } else if !paste_queue::is_active()
                || request.activation_epoch != paste_queue::activation_epoch()
            {
                // An in-flight paste still commits after exit, but its undo entry
                // belongs to the activation that just ended.
                paste_queue::clear_undo();
            }
        }
        Err(err) => paste_queue::set_error(Some(hash), err),
    }
    paste_queue::set_busy(false);
    paste_queue::emit_state(app);
}

fn process_paste_queue_request(app: &tauri::AppHandle, request: PasteQueueRequest) {
    #[cfg(target_os = "windows")]
    if paste_queue::is_active() && request.activation_epoch == paste_queue::activation_epoch() {
        // Capture needs the queue operation lock, so settle it before acquiring that lock.
        if let Err(err) = wait_for_empty_paste_queue_capture(
            request.origin,
            request.hash.as_deref(),
            || paste_queue::paste_target(None),
            clipboard::windows::listen::wait_for_capture,
        ) {
            if paste_queue::is_active()
                && request.activation_epoch == paste_queue::activation_epoch()
            {
                paste_queue::set_error(request.hash.clone(), err);
                paste_queue::emit_state(app);
            }
            return;
        }
    }
    paste_queue::run_paste_operation(|| process_paste_queue_request_inner(app, request));
}

fn initialize_paste_queue_worker(app: &tauri::AppHandle) {
    let (sender, receiver) = std::sync::mpsc::channel::<PasteQueueRequest>();
    *PASTE_QUEUE_REQUEST_SENDER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sender);
    let app = app.clone();
    std::thread::spawn(move || {
        while let Ok(request) = receiver.recv() {
            process_paste_queue_request(&app, request);
        }
    });
}

fn enqueue_paste_queue_request(
    hash: Option<String>,
    origin: PasteQueueRequestOrigin,
    #[cfg(target_os = "windows")] target: Option<windows_paste_focus::Target>,
    #[cfg(target_os = "macos")] target_pid: Option<i32>,
) -> Result<(), String> {
    let sender = PASTE_QUEUE_REQUEST_SENDER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .ok_or_else(|| "粘贴队列执行器尚未就绪".to_string())?;
    sender
        .send(PasteQueueRequest {
            hash,
            activation_epoch: paste_queue::activation_epoch(),
            origin,
            #[cfg(target_os = "windows")]
            target,
            #[cfg(target_os = "macos")]
            target_pid,
        })
        .map_err(|err| err.to_string())
}

#[cfg(any(not(target_os = "macos"), test))]
#[derive(Default)]
struct PasteQueueInputState {
    #[cfg(any(test, not(target_os = "windows")))]
    control: bool,
    #[cfg(any(test, not(target_os = "windows")))]
    meta: bool,
    #[cfg(any(test, not(target_os = "windows")))]
    shift: bool,
    #[cfg(any(test, not(target_os = "windows")))]
    alt: bool,
    v_down: bool,
    swallow_v: bool,
}

#[cfg(any(test, not(any(target_os = "windows", target_os = "macos"))))]
fn update_paste_queue_modifier(state: &mut PasteQueueInputState, key: rdev::Key, down: bool) {
    match key {
        rdev::Key::ControlLeft | rdev::Key::ControlRight => state.control = down,
        rdev::Key::MetaLeft | rdev::Key::MetaRight => state.meta = down,
        rdev::Key::ShiftLeft | rdev::Key::ShiftRight => state.shift = down,
        rdev::Key::Alt | rdev::Key::AltGr => state.alt = down,
        _ => {}
    }
}

#[cfg(any(test, not(any(target_os = "windows", target_os = "macos"))))]
fn exact_paste_queue_modifier(state: &PasteQueueInputState) -> bool {
    #[cfg(target_os = "macos")]
    {
        exact_paste_queue_modifier_for_platform(state, true)
    }
    #[cfg(not(target_os = "macos"))]
    {
        exact_paste_queue_modifier_for_platform(state, false)
    }
}

#[cfg(any(test, not(any(target_os = "windows", target_os = "macos"))))]
fn exact_paste_queue_modifier_for_platform(state: &PasteQueueInputState, macos: bool) -> bool {
    if macos {
        state.meta && !state.control && !state.shift && !state.alt
    } else {
        state.control && !state.meta && !state.shift && !state.alt
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn begin_paste_queue_v_press(state: &mut PasteQueueInputState, intercept: bool) -> (bool, bool) {
    let trigger = intercept && !state.v_down;
    state.v_down = true;
    if intercept {
        state.swallow_v = true;
    }
    (intercept, trigger)
}

#[cfg(test)]
fn handle_paste_queue_key_event(
    state: &mut PasteQueueInputState,
    key: rdev::Key,
    down: bool,
    active: bool,
    internal_event: bool,
) -> (bool, bool) {
    if internal_event {
        return (false, false);
    }
    if down {
        update_paste_queue_modifier(state, key, true);
        if key == rdev::Key::KeyV {
            let intercept = active && exact_paste_queue_modifier(state);
            return begin_paste_queue_v_press(state, intercept);
        }
    } else {
        if key == rdev::Key::KeyV {
            state.v_down = false;
            let swallow = std::mem::take(&mut state.swallow_v);
            return (swallow, false);
        }
        update_paste_queue_modifier(state, key, false);
    }
    (false, false)
}

#[cfg(all(test, target_os = "windows"))]
mod paste_queue_keyboard_regression_tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, VK_CONTROL, VK_V};

    #[test]
    fn internal_paste_input_builder_tags_every_key() {
        for held in [false, true] {
            for input in paste_shortcut_inputs(held) {
                assert_eq!(
                    unsafe { input.Anonymous.ki.dwExtraInfo },
                    PASTE_QUEUE_WINDOWS_EVENT_MARKER,
                    "the actual SendInput payload must identify every internal key event"
                );
            }
        }
    }

    #[test]
    fn internal_paste_does_not_inject_or_release_a_held_ctrl() {
        let held = paste_shortcut_inputs(true);
        assert_eq!(held.len(), 2);
        assert_eq!(unsafe { held[0].Anonymous.ki.wVk }, VK_V);
        assert_eq!(unsafe { held[1].Anonymous.ki.wVk }, VK_V);
        assert!(unsafe { held[1].Anonymous.ki.dwFlags }.contains(KEYEVENTF_KEYUP));
        let released = paste_shortcut_inputs(false);
        assert_eq!(released.len(), 4);
        assert_eq!(unsafe { released[0].Anonymous.ki.wVk }, VK_CONTROL);
        assert_eq!(unsafe { released[3].Anonymous.ki.wVk }, VK_CONTROL);
        assert!(unsafe { released[3].Anonymous.ki.dwFlags }.contains(KEYEVENTF_KEYUP));
    }

    #[test]
    fn v_press_uses_current_modifiers_instead_of_a_stale_toggle_snapshot() {
        let mut state = PasteQueueInputState {
            control: false,
            shift: true,
            alt: true,
            ..Default::default()
        };
        let handle_v = |state: &mut PasteQueueInputState, down, exact_ctrl_v, active| {
            handle_paste_queue_windows_key_event(state, VK_V.0 as u32, down, 0, active, || {
                exact_ctrl_v
            })
        };
        assert_eq!(handle_v(&mut state, true, true, true), (true, true));
        assert_eq!(handle_v(&mut state, true, true, true), (true, false));
        assert_eq!(handle_v(&mut state, false, false, true), (true, false));
        assert_eq!(handle_v(&mut state, true, false, true), (false, false));
        assert_eq!(handle_v(&mut state, false, false, true), (false, false));
        assert_eq!(handle_v(&mut state, true, true, false), (false, false));
    }

    #[test]
    fn real_paste_press_between_internal_events_still_enters_queue() {
        let mut state = PasteQueueInputState {
            control: true,
            ..Default::default()
        };
        assert_eq!(
            handle_paste_queue_windows_key_event(
                &mut state,
                VK_CONTROL.0 as u32,
                true,
                PASTE_QUEUE_WINDOWS_EVENT_MARKER,
                true,
                || panic!("owned input never samples modifier state"),
            ),
            (false, false)
        );

        assert_eq!(
            handle_paste_queue_windows_key_event(&mut state, VK_V.0 as u32, true, 0, true, || true),
            (true, true),
            "a real press must not bypass the serial paste worker during injection"
        );
    }

    #[test]
    fn internal_paste_events_do_not_release_the_users_held_keys() {
        let mut state = PasteQueueInputState {
            control: true,
            ..Default::default()
        };
        assert_eq!(
            handle_paste_queue_windows_key_event(&mut state, VK_V.0 as u32, true, 0, true, || true),
            (true, true)
        );
        for input in paste_shortcut_inputs(true) {
            let key = unsafe { input.Anonymous.ki };
            assert_eq!(
                handle_paste_queue_windows_key_event(
                    &mut state,
                    key.wVk.0 as u32,
                    !key.dwFlags.contains(KEYEVENTF_KEYUP),
                    key.dwExtraInfo,
                    true,
                    || panic!("owned input never samples modifier state"),
                ),
                (false, false)
            );
        }
        assert!(state.control);
        assert!(state.v_down);
        assert!(state.swallow_v);
        assert_eq!(
            handle_paste_queue_windows_key_event(&mut state, VK_V.0 as u32, true, 0, true, || true),
            (true, false),
            "holding V must still enqueue only one request"
        );
        assert_eq!(
            handle_paste_queue_windows_key_event(&mut state, VK_V.0 as u32, false, 0, true, || {
                true
            }),
            (true, false)
        );
        assert_eq!(
            handle_paste_queue_windows_key_event(&mut state, VK_V.0 as u32, true, 0, true, || true),
            (true, true),
            "the next real V press must enqueue the next item while Ctrl stays held"
        );
    }

    #[test]
    fn windows_queue_hook_can_be_installed_and_removed() {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
        };

        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        unsafe {
            let hook = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(paste_queue_windows_keyboard_callback),
                None,
                0,
            )
            .expect("the Windows queue interceptor must install on this desktop");
            UnhookWindowsHookEx(hook).unwrap();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PasteQueueInterceptorBackend {
    RawMacEventTap,
    RawWindowsKeyboardHook,
    RdevGrab,
}

fn paste_queue_interceptor_backend_for_platform(
    macos: bool,
    windows: bool,
) -> PasteQueueInterceptorBackend {
    if macos {
        PasteQueueInterceptorBackend::RawMacEventTap
    } else if windows {
        PasteQueueInterceptorBackend::RawWindowsKeyboardHook
    } else {
        PasteQueueInterceptorBackend::RdevGrab
    }
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct PasteQueueMacInputState {
    v_down: bool,
    swallow_v: bool,
}

#[cfg(target_os = "macos")]
static PASTE_QUEUE_MAC_INPUT_STATE: Mutex<PasteQueueMacInputState> =
    Mutex::new(PasteQueueMacInputState {
        v_down: false,
        swallow_v: false,
    });

#[cfg(target_os = "macos")]
type PasteQueueMacEventTapCallback = unsafe extern "C" fn(
    proxy: *mut std::ffi::c_void,
    event_type: u32,
    event: *mut std::ffi::c_void,
    user_info: *mut std::ffi::c_void,
) -> *mut std::ffi::c_void;

#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: PasteQueueMacEventTapCallback,
        user_info: *mut std::ffi::c_void,
    ) -> *mut std::ffi::c_void;
    fn CGEventTapIsEnabled(tap: *mut std::ffi::c_void) -> bool;
    fn CGEventTapEnable(tap: *mut std::ffi::c_void, enable: bool);
    fn CGEventGetIntegerValueField(event: *mut std::ffi::c_void, field: u32) -> i64;
    fn CGEventGetFlags(event: *mut std::ffi::c_void) -> u64;
    fn CGEventSetType(event: *mut std::ffi::c_void, event_type: u32);
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFMachPortCreateRunLoopSource(
        allocator: *const std::ffi::c_void,
        tap: *mut std::ffi::c_void,
        order: i64,
    ) -> *mut std::ffi::c_void;
    fn CFRunLoopGetCurrent() -> *mut std::ffi::c_void;
    fn CFRunLoopAddSource(
        run_loop: *mut std::ffi::c_void,
        source: *mut std::ffi::c_void,
        mode: *const std::ffi::c_void,
    );
    fn CFRunLoopRun();
    fn CFRunLoopStop(loop_ref: *mut std::ffi::c_void);
    fn CFRelease(object: *mut std::ffi::c_void);
    static kCFRunLoopCommonModes: *const std::ffi::c_void;
}

#[cfg(target_os = "macos")]
fn handle_paste_queue_macos_key_event(
    state: &mut PasteQueueMacInputState,
    down: bool,
    exact_command: bool,
    active: bool,
    editor_focused: bool,
    native_panel_key: bool,
    foreground_pid: impl FnOnce() -> Option<i32>,
    enqueue: impl FnOnce(i32) -> Result<(), String>,
) -> bool {
    if down {
        if !state.v_down {
            let target_pid = (exact_command
                && !native_panel_key
                && paste_queue_shortcut_allowed(active, editor_focused))
            .then(foreground_pid)
            .flatten()
            .filter(|&pid| pid != std::process::id() as i32);
            state.swallow_v = target_pid.is_some_and(|pid| match enqueue(pid) {
                Ok(()) => true,
                Err(err) => {
                    error!("Failed to enqueue macOS paste, passing Cmd+V through: {err}");
                    false
                }
            });
        }
        state.v_down = true;
        state.swallow_v
    } else {
        state.v_down = false;
        std::mem::take(&mut state.swallow_v)
    }
}

#[cfg(target_os = "macos")]
fn recover_queue_tap(state: &mut PasteQueueMacInputState, enable: impl FnOnce() -> bool) -> bool {
    *state = PasteQueueMacInputState::default();
    enable()
}

#[cfg(target_os = "macos")]
fn check_queue_tap(reset: bool) -> bool {
    // Keep the owning loop alive until the last concurrent wake check finishes.
    let slot = PASTE_QUEUE_MAC_EVENT_TAP.lock().unwrap();
    let Some((tap, run_loop)) = *slot else {
        return false;
    };
    let tap = tap as *mut std::ffi::c_void;
    unsafe {
        if !reset && CGEventTapIsEnabled(tap) {
            return true;
        }
        let mut state = PASTE_QUEUE_MAC_INPUT_STATE
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if recover_queue_tap(&mut state, || {
            CGEventTapEnable(tap, true);
            CGEventTapIsEnabled(tap)
        }) {
            return true;
        }
        error!("Cannot re-enable the paste queue Event Tap, stopping its run loop");
        CFRunLoopStop(run_loop as *mut _);
        false
    }
}

#[cfg(target_os = "macos")]
fn observe_queue_wake() {
    use cocoa::base::{id, nil};
    use objc::{class, msg_send, sel, sel_impl};
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        static NSWorkspaceDidWakeNotification: id;
    }
    // NSWorkspace retains this observer for the application lifetime.
    unsafe {
        let workspace: id = msg_send![class!(NSWorkspace), sharedWorkspace];
        let center: id = msg_send![workspace, notificationCenter];
        let wake = block::ConcreteBlock::new(|_: id| {
            check_queue_tap(true);
        })
        .copy();
        let _: id = msg_send![center, addObserverForName:NSWorkspaceDidWakeNotification object:nil queue:nil usingBlock:&*wake];
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" fn paste_queue_macos_event_callback(
    _proxy: *mut std::ffi::c_void,
    event_type: u32,
    event: *mut std::ffi::c_void,
    _user_info: *mut std::ffi::c_void,
) -> *mut std::ffi::c_void {
    const KEY_DOWN: u32 = 10;
    const KEY_UP: u32 = 11;
    const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
    const NULL_EVENT: u32 = 0;
    const V_KEY_CODE: i64 = 0x09;
    const KEYBOARD_EVENT_KEYCODE: u32 = 9;
    const EVENT_SOURCE_USER_DATA: u32 = 42;
    const FLAG_SHIFT: u64 = 0x0002_0000;
    const FLAG_CONTROL: u64 = 0x0004_0000;
    const FLAG_ALTERNATE: u64 = 0x0008_0000;
    const FLAG_COMMAND: u64 = 0x0010_0000;
    const FLAG_SECONDARY_FN: u64 = 0x0080_0000;

    if event_type == TAP_DISABLED_BY_TIMEOUT || event_type == TAP_DISABLED_BY_USER_INPUT {
        check_queue_tap(true);
        return event;
    }
    if event_type != KEY_DOWN && event_type != KEY_UP {
        return event;
    }
    if CGEventGetIntegerValueField(event, KEYBOARD_EVENT_KEYCODE) != V_KEY_CODE {
        return event;
    }
    if CGEventGetIntegerValueField(event, EVENT_SOURCE_USER_DATA) == PASTE_QUEUE_MAC_EVENT_MARKER {
        return event;
    }

    let mut state = PASTE_QUEUE_MAC_INPUT_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let exact_command = event_type == KEY_DOWN && {
        let flags = CGEventGetFlags(event);
        flags & FLAG_COMMAND != 0
            && flags & (FLAG_SHIFT | FLAG_CONTROL | FLAG_ALTERNATE | FLAG_SECONDARY_FN) == 0
    };
    let intercept = handle_paste_queue_macos_key_event(
        &mut state,
        event_type == KEY_DOWN,
        exact_command,
        paste_queue::is_active(),
        TEXT_EDITOR_FOCUSED.load(Ordering::SeqCst),
        native_panel::is_key_window(),
        || macos_foreground_app_pid(),
        |target_pid| {
            enqueue_paste_queue_request(None, PasteQueueRequestOrigin::Shortcut, Some(target_pid))
        },
    );
    if intercept {
        CGEventSetType(event, NULL_EVENT);
    }
    event
}

#[cfg(all(test, target_os = "macos"))]
mod paste_queue_macos_keyboard_regression_tests {
    use super::{handle_paste_queue_macos_key_event, PasteQueueMacInputState};

    fn key_event(
        state: &mut PasteQueueMacInputState,
        down: bool,
        native_panel_key: bool,
        requests: &mut Vec<i32>,
    ) -> bool {
        handle_paste_queue_macos_key_event(
            state,
            down,
            true,
            true,
            false,
            native_panel_key,
            || Some(4242),
            |pid| {
                requests.push(pid);
                Ok(())
            },
        )
    }

    #[test]
    fn tap_recovery_forgets_a_missing_key_up() {
        let mut state = PasteQueueMacInputState::default();
        let mut requests = Vec::new();
        assert!(key_event(&mut state, true, false, &mut requests));
        assert!(!super::recover_queue_tap(&mut state, || false));
        assert!(!key_event(&mut state, false, false, &mut requests));
        assert!(key_event(&mut state, true, false, &mut requests));
        assert!(super::recover_queue_tap(&mut state, || true));
        assert!(key_event(&mut state, true, false, &mut requests));
        assert_eq!(requests.len(), 3);
    }

    #[test]
    fn failed_enqueue_passes_down_repeat_and_up_through() {
        let mut state = PasteQueueMacInputState::default();
        let mut attempts = 0;
        for down in [true, true, false] {
            assert!(!handle_paste_queue_macos_key_event(
                &mut state,
                down,
                true,
                true,
                false,
                false,
                || Some(4242),
                |_| {
                    attempts += 1;
                    Err("disconnected".into())
                }
            ));
        }
        assert_eq!(attempts, 1);
    }

    #[test]
    fn native_panel_focus_passes_paste_through_then_restores_external_queue_shortcut() {
        let mut state = PasteQueueMacInputState::default();
        let mut requests = Vec::new();

        assert!(!key_event(&mut state, true, true, &mut requests));
        assert!(requests.is_empty());
        assert!(!key_event(&mut state, false, true, &mut requests));

        assert!(key_event(&mut state, true, false, &mut requests));
        assert_eq!(requests, [4242]);
        assert!(key_event(&mut state, false, true, &mut requests));
        assert_eq!(requests, [4242]);
    }
}

#[cfg(target_os = "macos")]
fn run_paste_queue_interceptor() -> Result<(), String> {
    const HID_EVENT_TAP: u32 = 0;
    const HEAD_INSERT_EVENT_TAP: u32 = 0;
    const DEFAULT_EVENT_TAP: u32 = 0;
    const KEY_DOWN: u32 = 10;
    const KEY_UP: u32 = 11;
    let event_mask = (1_u64 << KEY_DOWN) | (1_u64 << KEY_UP);

    unsafe {
        let tap = CGEventTapCreate(
            HID_EVENT_TAP,
            HEAD_INSERT_EVENT_TAP,
            DEFAULT_EVENT_TAP,
            event_mask,
            paste_queue_macos_event_callback,
            std::ptr::null_mut(),
        );
        if tap.is_null() {
            return Err("macOS Event Tap 创建失败".to_string());
        }
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        if source.is_null() {
            CFRelease(tap);
            return Err("macOS Event Tap RunLoop Source 创建失败".to_string());
        }
        let run_loop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(run_loop, source, kCFRunLoopCommonModes);
        *PASTE_QUEUE_MAC_EVENT_TAP.lock().unwrap() = Some((tap as usize, run_loop as usize));
        if check_queue_tap(true) {
            PASTE_QUEUE_INTERCEPTOR_READY.store(true, Ordering::SeqCst);
            CFRunLoopRun();
        }
        *PASTE_QUEUE_MAC_EVENT_TAP.lock().unwrap() = None;
        CFRelease(source);
        CFRelease(tap);
    }
    Err("macOS Event Tap 已停止或无法恢复".into())
}

#[cfg(target_os = "windows")]
static PASTE_QUEUE_WINDOWS_INPUT_STATE: Mutex<PasteQueueInputState> =
    Mutex::new(PasteQueueInputState {
        #[cfg(test)]
        control: false,
        #[cfg(test)]
        meta: false,
        #[cfg(test)]
        shift: false,
        #[cfg(test)]
        alt: false,
        v_down: false,
        swallow_v: false,
    });

#[cfg(target_os = "windows")]
fn handle_paste_queue_windows_key_event(
    state: &mut PasteQueueInputState,
    virtual_key: u32,
    down: bool,
    extra_info: usize,
    active: bool,
    exact_ctrl_v: impl FnOnce() -> bool,
) -> (bool, bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_V;
    if extra_info == PASTE_QUEUE_WINDOWS_EVENT_MARKER || virtual_key != u32::from(VK_V.0) {
        return (false, false);
    }
    if down {
        begin_paste_queue_v_press(state, active && exact_ctrl_v())
    } else {
        state.v_down = false;
        (std::mem::take(&mut state.swallow_v), false)
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn paste_queue_windows_keyboard_callback(
    code: i32,
    message: windows::Win32::Foundation::WPARAM,
    data: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
        WM_SYSKEYUP,
    };

    if code == HC_ACTION as i32 {
        let down = match message.0 as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
            WM_KEYUP | WM_SYSKEYUP => Some(false),
            _ => None,
        };
        if let Some(down) = down {
            let event = &*(data.0 as *const KBDLLHOOKSTRUCT);
            if event.vkCode != u32::from(VK_V.0)
                || event.dwExtraInfo == PASTE_QUEUE_WINDOWS_EVENT_MARKER
            {
                return CallNextHookEx(None, code, message, data);
            }
            let mut state = PASTE_QUEUE_WINDOWS_INPUT_STATE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let target = if down
                && paste_queue_shortcut_allowed(
                    paste_queue::is_active(),
                    TEXT_EDITOR_FOCUSED.load(Ordering::SeqCst),
                ) {
                windows_paste_focus::Target::external_foreground()
            } else {
                None
            };
            let (intercept, trigger) = handle_paste_queue_windows_key_event(
                &mut state,
                event.vkCode,
                down,
                event.dwExtraInfo,
                target.is_some(),
                || {
                    // The current V event has not updated async state yet.
                    // Sample only the other keys; do not carry Alt/Shift state
                    // over from before the queue hook started.
                    virtual_key_pressed(i32::from(VK_CONTROL.0))
                        && ![VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                            .into_iter()
                            .any(|key| virtual_key_pressed(i32::from(key.0)))
                },
            );
            if trigger {
                let _ =
                    enqueue_paste_queue_request(None, PasteQueueRequestOrigin::Shortcut, target);
            }
            if intercept {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, message, data)
}

#[cfg(target_os = "windows")]
fn run_paste_queue_interceptor() -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
        MSG, WH_KEYBOARD_LL,
    };

    unsafe {
        *PASTE_QUEUE_WINDOWS_INPUT_STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = PasteQueueInputState::default();
        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(paste_queue_windows_keyboard_callback),
            None,
            0,
        )
        .map_err(|err| err.to_string())?;
        PASTE_QUEUE_INTERCEPTOR_READY.store(true, Ordering::SeqCst);
        let mut message = MSG::default();
        loop {
            let status = GetMessageW(&mut message, None, 0, 0).0;
            if status <= 0 {
                let error = if status < 0 {
                    windows::core::Error::from_win32().to_string()
                } else {
                    "Windows keyboard hook stopped".to_string()
                };
                let _ = UnhookWindowsHookEx(hook);
                return Err(error);
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn run_paste_queue_interceptor() -> Result<(), String> {
    let input_state = Mutex::new(PasteQueueInputState::default());
    PASTE_QUEUE_INTERCEPTOR_READY.store(true, Ordering::SeqCst);
    rdev::grab(move |event| {
        let mut state = input_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match event.event_type {
            rdev::EventType::KeyPress(key) => {
                update_paste_queue_modifier(&mut state, key, true);
                if key == rdev::Key::KeyV {
                    let intercept = exact_paste_queue_modifier(&state)
                        && paste_queue_shortcut_allowed(
                            paste_queue::is_active(),
                            TEXT_EDITOR_FOCUSED.load(Ordering::SeqCst),
                        )
                        && !PASTE_QUEUE_INTERNAL_PASTE.load(Ordering::SeqCst);
                    let (intercept, trigger) = begin_paste_queue_v_press(&mut state, intercept);
                    if intercept {
                        if trigger {
                            let _ = enqueue_paste_queue_request(
                                None,
                                PasteQueueRequestOrigin::Shortcut,
                            );
                        }
                        return None;
                    }
                }
            }
            rdev::EventType::KeyRelease(key) => {
                if key == rdev::Key::KeyV {
                    state.v_down = false;
                    if state.swallow_v {
                        state.swallow_v = false;
                        return None;
                    }
                }
                update_paste_queue_modifier(&mut state, key, false);
            }
            _ => {}
        }
        Some(event)
    })
    .map_err(|err| format!("{err:?}"))
}

fn ensure_paste_queue_interceptor(app: &tauri::AppHandle) -> Result<(), String> {
    if PASTE_QUEUE_INTERCEPTOR_READY.load(Ordering::SeqCst) {
        #[cfg(target_os = "macos")]
        if !check_queue_tap(false) {
            return Err("macOS Event Tap 无法恢复，请重新开启粘贴队列".into());
        }
        return Ok(());
    }
    if !PASTE_QUEUE_INTERCEPTOR_STARTING.swap(true, Ordering::SeqCst) {
        #[cfg(target_os = "macos")]
        PASTE_QUEUE_TAP_ERROR.lock().unwrap().take();
        let app = app.clone();
        std::thread::spawn(move || {
            info!(
                "starting paste queue interceptor: {:?}",
                paste_queue_interceptor_backend_for_platform(
                    cfg!(target_os = "macos"),
                    cfg!(target_os = "windows")
                )
            );
            let result = run_paste_queue_interceptor();
            let was_ready = PASTE_QUEUE_INTERCEPTOR_READY.swap(false, Ordering::SeqCst);
            #[cfg(target_os = "macos")]
            let result = result.map_err(|reason| {
                error!("Paste queue interceptor failure: {reason}");
                let message = format!("{reason}。请重新开启粘贴队列，若仍失败请重启 vPaste。");
                *PASTE_QUEUE_TAP_ERROR.lock().unwrap() = Some(message.clone());
                if was_ready && paste_queue::is_active() {
                    app.dialog()
                        .message(&message)
                        .title("vPaste")
                        .kind(MessageDialogKind::Error)
                        .show(|_| {});
                }
                message
            });
            PASTE_QUEUE_INTERCEPTOR_STARTING.store(false, Ordering::SeqCst);
            if let Err(err) = result {
                if cfg!(target_os = "macos") && main_panel_mode::native() && !was_ready {
                    // The opening request owns startup failure, including whether it is still current.
                    error!("Failed to start the paste queue interceptor: {err}");
                    return;
                }
                let _ = deactivate_paste_queue_window(&app);
                paste_queue::set_error(None, format!("无法接管系统粘贴快捷键：{err}"));
                paste_queue::emit_state(&app);
            }
        });
    }
    for _ in 0..25 {
        if PASTE_QUEUE_INTERCEPTOR_READY.load(Ordering::SeqCst) {
            return Ok(());
        }
        if !PASTE_QUEUE_INTERCEPTOR_STARTING.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    #[cfg(target_os = "macos")]
    if let Some(err) = PASTE_QUEUE_TAP_ERROR.lock().unwrap().clone() {
        return Err(err);
    }
    Err("无法启动系统粘贴快捷键拦截".to_string())
}

fn paste_queue_geometry(bounds: ScreenBounds) -> (f64, f64, f64, f64) {
    let size = ui_text_scale::logical_size(PASTE_QUEUE_WINDOW_WIDTH, PASTE_QUEUE_WINDOW_HEIGHT);
    let x = bounds.x + bounds.width - size.width - 24.0;
    let y = bounds.y + (bounds.height - size.height) / 2.0;
    (x, y, size.width, size.height)
}

fn show_paste_queue_window(
    app: &tauri::AppHandle,
    window: &tauri::WebviewWindow,
) -> Result<(), String> {
    let bounds = app
        .get_webview_window("clipboard")
        .map(|clipboard_window| target_clipboard_screen_bounds(&clipboard_window))
        .unwrap_or_else(|| screen_bounds(&window));
    #[cfg(target_os = "macos")]
    let bounds = native_panel::preview::surface()
        .map(|surface| surface.bounds)
        .unwrap_or(bounds);
    let (x, y, width, height) = paste_queue_geometry(bounds);
    #[cfg(target_os = "macos")]
    if native_panel::preview::active() {
        return native_panel::order_queue(window, x, y, width, height);
    }
    set_window_size_for_scale(&window, width, height, bounds.scale_factor)?;
    set_window_position_for_scale(&window, x, y, bounds.scale_factor)?;
    ui_text_scale::remember(window, ui_text_scale::current());
    #[cfg(target_os = "windows")]
    if ui_text_scale::current() > 1.0 {
        fit_content_window_to_work_area(window)?;
    }
    window.show().map_err(|err| err.to_string())?;
    #[cfg(target_os = "macos")]
    set_macos_window_level(window, 102);
    Ok(())
}

fn schedule_paste_queue_cleanup(cleanup: paste_queue::DeferredCleanup) {
    if cleanup.is_empty() {
        return;
    }
    drop(tauri::async_runtime::spawn_blocking(move || {
        paste_queue::run_deferred_cleanup(cleanup);
    }));
}

fn winui_queue_ui_enabled() -> bool {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    {
        main_panel_mode::winui()
    }
    #[cfg(not(all(target_os = "windows", feature = "winui")))]
    false
}

fn deactivate_paste_queue_window(app: &tauri::AppHandle) -> Result<(), String> {
    let mut requests = PASTE_QUEUE_ACTIVATION.lock().unwrap();
    let request = requests.request(false);
    let result = deactivate_paste_queue_window_inner(app);
    requests.finish(request);
    result
}

fn deactivate_paste_queue_window_inner(app: &tauri::AppHandle) -> Result<(), String> {
    let hide_result = hide_paste_queue_window(app);
    let cleanup = paste_queue::deactivate_with_deferred_cleanup()?;
    schedule_paste_queue_cleanup(cleanup);
    hide_result
}

fn hide_paste_queue_window(app: &tauri::AppHandle) -> Result<(), String> {
    PASTE_QUEUE_POINTER_GENERATION.fetch_add(1, Ordering::SeqCst);
    PASTE_QUEUE_MENU_GENERATION.fetch_add(1, Ordering::SeqCst);
    PASTE_QUEUE_MENU_OPEN.store(false, Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() {
        return native_panel::queue_window::hide(app);
    }
    if winui_queue_ui_enabled() {
        #[cfg(all(target_os = "windows", feature = "winui"))]
        {
            winui_panel::set_queue_view(false)
        }
        #[cfg(not(all(target_os = "windows", feature = "winui")))]
        {
            Ok(())
        }
    } else {
        paste_queue::destroy_window(app);
        Ok(())
    }
}

async fn set_paste_queue_active_impl(app: &tauri::AppHandle, active: bool) -> Result<(), String> {
    let request = PASTE_QUEUE_ACTIVATION.lock().unwrap().request(active);
    apply_paste_queue_activation(app, request).await
}

async fn apply_paste_queue_activation(
    app: &tauri::AppHandle,
    request: paste_queue_activation::Request,
) -> Result<(), String> {
    let result = apply_paste_queue_activation_inner(app, request).await;
    if result.is_err() {
        let mut requests = PASTE_QUEUE_ACTIVATION.lock().unwrap();
        if !requests.current(request) {
            return Ok(());
        }
        if request.active {
            let _ = deactivate_paste_queue_window_inner(app);
        }
        requests.finish(request);
    }
    result
}

async fn apply_paste_queue_activation_inner(
    app: &tauri::AppHandle,
    request: paste_queue_activation::Request,
) -> Result<(), String> {
    if !PASTE_QUEUE_ACTIVATION.lock().unwrap().current(request) {
        return Ok(());
    }
    if request.active {
        if !local_acceptance_no_capture() && !is_process_trusted_with_prompt(false) {
            let source_window = app.get_webview_window("clipboard");
            #[cfg(target_os = "macos")]
            let source_window = match source_window {
                None if native_panel::preview::active() || main_panel_mode::native() => Some(
                    auxiliary_windows::ensure(
                        app,
                        auxiliary_windows::WindowKind::OnboardingPermission,
                    )
                    .await?,
                ),
                other => other,
            };
            if !PASTE_QUEUE_ACTIVATION.lock().unwrap().current(request) {
                return Ok(());
            }
            if let Some(source_window) = source_window {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = open_onboarding_permission_window(
                        app,
                        source_window,
                        "paste".to_string(),
                        None,
                        None,
                    )
                    .await
                    {
                        error!("Failed to open paste queue permission guide: {err}");
                    }
                });
            }
            return Err("需要辅助功能权限才能启用粘贴队列".to_string());
        }
        if !local_acceptance_no_capture() {
            ensure_paste_queue_interceptor(app)?;
        }
        if winui_queue_ui_enabled() {
            let app_for_main = app.clone();
            return auxiliary_windows::on_main_thread(app.clone(), move || {
                {
                    let requests = PASTE_QUEUE_ACTIVATION.lock().unwrap();
                    if !requests.current(request) {
                        return Ok(());
                    }
                }
                let clipboard_visible = CLIPBOARD_VISIBLE.load(Ordering::SeqCst);
                if !clipboard_visible {
                    #[cfg(target_os = "windows")]
                    windows_paste_focus::capture_foreground();
                    record_foreground_app_before_clipboard();
                    #[cfg(all(target_os = "windows", feature = "winui"))]
                    if winui_panel::should_realign_hidden_panel_before_queue(clipboard_visible) {
                        winui_panel::prepare_monitor_for_hidden_panel(&app_for_main)?;
                    }
                }
                #[cfg(all(target_os = "windows", feature = "winui"))]
                winui_panel::set_queue_view(true)?;
                let mut requests = PASTE_QUEUE_ACTIVATION.lock().unwrap();
                if !requests.current(request) {
                    drop(requests);
                    let _ = deactivate_paste_queue_window_inner(&app_for_main);
                    return Ok(());
                }
                paste_queue::set_active(true);
                paste_queue::clear_error();
                requests.finish(request);
                paste_queue::emit_state(&app_for_main);
                Ok(())
            })
            .await;
        }
        #[cfg(target_os = "macos")]
        if main_panel_mode::native() {
            let app = app.clone();
            return auxiliary_windows::on_main_thread(app.clone(), move || {
                let mut requests = PASTE_QUEUE_ACTIVATION.lock().unwrap();
                if !requests.current(request) {
                    return Ok(());
                }
                if !paste_queue::is_active() {
                    if !main_surface_visible() {
                        record_foreground_app_before_clipboard();
                    }
                    let bounds = native_panel::preview::surface()
                        .map(|surface| surface.bounds)
                        .or_else(|| {
                            target_main_monitor(&app)
                                .as_ref()
                                .map(screen_bounds_from_monitor)
                        })
                        .unwrap_or_else(default_screen_bounds);
                    native_panel::queue_window::initialize(&app);
                    paste_queue::set_active(true);
                    paste_queue::clear_error();
                    paste_queue::emit_state(&app);
                    native_panel::queue_window::order(bounds)?;
                }
                requests.finish(request);
                Ok(())
            })
            .await;
        }
        let window =
            auxiliary_windows::ensure(app, auxiliary_windows::WindowKind::PasteQueue).await?;
        let app = app.clone();
        auxiliary_windows::on_main_thread(app.clone(), move || {
            let mut requests = PASTE_QUEUE_ACTIVATION.lock().unwrap();
            if !requests.current(request) {
                if requests.discard_window(request, paste_queue::is_active()) {
                    let _ = auxiliary_windows::destroy(&window);
                }
                return Ok(());
            }
            if !auxiliary_windows::is_open(&window) {
                return Err("paste queue window closed while opening".into());
            }
            if !paste_queue::is_active() && !main_surface_visible() {
                record_foreground_app_before_clipboard();
            }
            show_paste_queue_window(&app, &window)?;
            paste_queue::set_active(true);
            paste_queue::clear_error();
            let generation = PASTE_QUEUE_POINTER_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
            watch_paste_queue_pointer(app.clone(), generation);
            requests.finish(request);
            paste_queue::emit_state(&app);
            Ok(())
        })
        .await?;
    } else {
        let app = app.clone();
        auxiliary_windows::on_main_thread(app.clone(), move || {
            let mut requests = PASTE_QUEUE_ACTIVATION.lock().unwrap();
            if !requests.current(request) {
                return Ok(());
            }
            #[cfg(target_os = "macos")]
            {
                let restore_focus = if paste_queue::is_active() {
                    paste_queue::ensure_can_exit()?;
                    if main_panel_mode::native() {
                        native_panel::queue_window::confirming()
                            && macos_foreground_app_pid() == Some(std::process::id() as i32)
                    } else {
                        app.get_webview_window("pasteQueue")
                            .is_some_and(|window| window.is_focused().unwrap_or(false))
                    }
                } else {
                    false
                };
                let result = deactivate_paste_queue_window_inner(&app);
                requests.finish(request);
                drop(requests);
                paste_queue::emit_state(&app);
                if restore_focus {
                    if native_panel::preview::active() {
                        let _ = native_panel::preview::focus(&app);
                    } else if let Some(main) = app
                        .get_webview_window("clipboard")
                        .filter(|main| main_surface_visible() && main.is_visible().unwrap_or(false))
                    {
                        let _ = main.set_focus();
                    } else {
                        restore_foreground_app_before_paste();
                    }
                }
                result
            }
            #[cfg(not(target_os = "macos"))]
            {
                paste_queue::ensure_can_exit()?;
                let result = deactivate_paste_queue_window_inner(&app);
                requests.finish(request);
                drop(requests);
                paste_queue::emit_state(&app);
                result
            }
        })
        .await?;
    }
    Ok(())
}

#[tauri::command]
fn get_paste_queue_state() -> Result<paste_queue::PasteQueueState, String> {
    paste_queue::state()
}

#[tauri::command]
fn set_paste_queue_menu_open(app: tauri::AppHandle, open: bool) {
    let generation = PASTE_QUEUE_MENU_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    PASTE_QUEUE_MENU_OPEN.store(open, Ordering::SeqCst);
    if open {
        watch_paste_queue_menu_outside_click(app, generation);
    }
}

#[tauri::command]
async fn set_paste_queue_active(
    app: tauri::AppHandle,
    active: bool,
) -> Result<paste_queue::PasteQueueState, String> {
    set_paste_queue_active_impl(&app, active).await?;
    paste_queue::state()
}

#[tauri::command]
fn add_paste_queue_items(
    app: tauri::AppHandle,
    hashes: Vec<String>,
) -> Result<paste_queue::PasteQueueState, String> {
    paste_queue::run_user_operation(|| paste_queue::add_items(&hashes))?;
    paste_queue::emit_state(&app);
    paste_queue::state()
}

#[tauri::command]
fn reorder_paste_queue(
    app: tauri::AppHandle,
    hashes: Vec<String>,
) -> Result<paste_queue::PasteQueueState, String> {
    paste_queue::run_user_operation(|| paste_queue::reorder(&hashes))?;
    paste_queue::emit_state(&app);
    paste_queue::state()
}

#[tauri::command]
fn reverse_paste_queue(app: tauri::AppHandle) -> Result<paste_queue::PasteQueueState, String> {
    paste_queue::run_user_operation(paste_queue::reverse)?;
    paste_queue::emit_state(&app);
    paste_queue::state()
}

#[tauri::command]
fn remove_paste_queue_item(
    app: tauri::AppHandle,
    hash: String,
) -> Result<paste_queue::PasteQueueState, String> {
    let cleanup =
        paste_queue::run_user_operation(|| paste_queue::remove_item_with_deferred_cleanup(&hash))?;
    paste_queue::emit_state(&app);
    let state = paste_queue::state()?;
    schedule_paste_queue_cleanup(cleanup);
    Ok(state)
}

#[tauri::command]
fn clear_paste_queue(app: tauri::AppHandle) -> Result<paste_queue::PasteQueueState, String> {
    let cleanup = paste_queue::run_user_operation(paste_queue::clear_with_deferred_cleanup)?;
    paste_queue::emit_state(&app);
    let state = paste_queue::state()?;
    schedule_paste_queue_cleanup(cleanup);
    Ok(state)
}

#[tauri::command]
fn paste_queue_item(app: tauri::AppHandle, hash: Option<String>) -> Result<(), String> {
    if !paste_queue::is_active() {
        return Err("粘贴队列尚未激活".to_string());
    }
    #[cfg(target_os = "macos")]
    let target_pid = match macos_foreground_app_pid() {
        Some(pid) if pid == std::process::id() as i32 => {
            LAST_FOREGROUND_APP_PID.lock().ok().and_then(|pid| *pid)
        }
        foreground => foreground,
    };
    #[cfg(not(target_os = "macos"))]
    if should_refresh_paste_queue_click_target(
        PasteQueueRequestOrigin::QueueWindow,
        main_surface_visible(),
    ) || winui_queue_ui_enabled()
    {
        // Bind editable focus to the click before the serial worker starts.
        // Both capture helpers ignore foreground windows that vPaste owns.
        #[cfg(target_os = "windows")]
        windows_paste_focus::capture_foreground();
        record_foreground_app_before_clipboard();
    }
    enqueue_paste_queue_request(
        hash,
        PasteQueueRequestOrigin::QueueWindow,
        #[cfg(target_os = "windows")]
        windows_paste_focus::Target::recorded(),
        #[cfg(target_os = "macos")]
        target_pid,
    )?;
    paste_queue::emit_state(&app);
    Ok(())
}

#[tauri::command]
fn undo_paste_queue_consume(app: tauri::AppHandle) -> Result<paste_queue::PasteQueueState, String> {
    let _ = paste_queue::run_user_operation(paste_queue::undo_consume)?;
    paste_queue::emit_state(&app);
    paste_queue::state()
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
fn paste(
    _hash: &str,
    restore_alt: Option<bool>,
    trigger_key: Option<String>,
) -> Result<(), String> {
    paste_to_target(_hash, restore_alt, trigger_key)
}

fn paste_to_target(
    hash: &str,
    restore_alt: Option<bool>,
    trigger_key: Option<String>,
    #[cfg(target_os = "macos")] receipt: CopyReceipt,
    #[cfg(target_os = "macos")] session: Option<u64>,
) -> Result<(), String> {
    let _cleanup = auto_cleanup::pause();
    #[cfg(target_os = "windows")]
    let target =
        windows_paste_focus::Target::recorded().ok_or(windows_paste_focus::PASTE_TARGET_LOST)?;
    let restore_alt = restore_alt.unwrap_or(false);
    let trigger_key = trigger_key.as_deref();
    if !hash.is_empty() {
        if let Err(err) = clipboard::touch(hash) {
            error!("Failed to update clipboard item recency: {:?}", err);
        }
    }

    // Wait for window to hide and focus to restore
    #[cfg(target_os = "macos")]
    let pre_restore_delay_ms = macos_paste_pre_restore_delay_ms(session);
    #[cfg(not(target_os = "macos"))]
    let pre_restore_delay_ms = 120;
    if pre_restore_delay_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(pre_restore_delay_ms));
    }

    let alt_released = if restore_alt {
        // Alt quick input is triggered while the user is often still holding Alt
        // after Alt+V and a digit. A synthetic Alt key-up does not reliably clear
        // the physical key state, and sending Ctrl+V while Alt is still down turns
        // into Ctrl+Alt+V for many web inputs. Wait for the real key release.
        wait_for_quick_input_release(trigger_key, 3000, false)
    } else {
        wait_for_quick_input_release(None, 450, true)
    };
    if !alt_released {
        release_quick_input_keys(trigger_key);
        std::thread::sleep(std::time::Duration::from_millis(30));
    }

    #[cfg(target_os = "windows")]
    if windows_paste_focus::Target::recorded() != Some(target) {
        return Err(windows_paste_focus::PASTE_TARGET_LOST.into());
    }
    #[cfg(target_os = "macos")]
    {
        let pid = receipt.target_pid.ok_or(MACOS_PASTE_TARGET_LOST)?;
        if let Some(session) = session {
            native_panel::require_closed_session(session)?;
        }
        if macos_recorded_paste_target() != Some(pid) {
            return Err(MACOS_PASTE_TARGET_LOST.into());
        }
        restore_macos_paste_target(pid)?;
    }
    #[cfg(not(target_os = "macos"))]
    restore_foreground_app_before_paste();
    if restore_alt {
        release_quick_input_keys(trigger_key);
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    std::thread::sleep(std::time::Duration::from_millis(40));

    #[cfg(target_os = "windows")]
    {
        windows_paste_focus::restore_before_paste(target)?;
        target.require_foreground()?;
    }

    if let Err(err) = simulate_paste_shortcut(
        #[cfg(target_os = "macos")]
        receipt.target_pid,
        #[cfg(target_os = "macos")]
        receipt.change_count,
        #[cfg(target_os = "macos")]
        session,
    ) {
        error!("Failed to simulate paste shortcut: {}", err);
        return Err(err);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[tauri::command]
fn paste(
    _hash: &str,
    restore_alt: Option<bool>,
    trigger_key: Option<String>,
    receipt: CopyReceipt,
) -> Result<(), String> {
    paste_to_target(_hash, restore_alt, trigger_key, receipt, None)
}

#[tauri::command]
fn record_text_history(content: String) {
    let Some(content) =
        recordable_text_history_content(content, CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst))
    else {
        return;
    };
    let icon = clipboard::vpaste_source_icon_path().unwrap_or_default();
    let _ = clipboard::insert_text_from_app(content, "vPaste", &icon);
}

fn recordable_text_history_content(content: String, paused: bool) -> Option<String> {
    (!paused).then_some(content)
}

#[cfg(test)]
mod record_text_history_tests {
    use super::{clipboard, config, record_text_history, recordable_text_history_content};

    fn seed() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        config::save(config::Config::default());
        clipboard::db::init();
        root
    }

    fn assert_vpaste_source(hash: &String) {
        let (source, icon): (String, String) = clipboard::db::db()
            .query_row(
                "select app_source, app_icon_path from clipboard where hash = ?1",
                [hash],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(source, "vPaste");
        assert!(!icon.is_empty());
        assert!(std::path::Path::new(&icon).is_file());
        assert_eq!(Some(icon), clipboard::vpaste_source_icon_path());
    }

    #[test]
    fn app_generated_full_and_selected_text_have_vpaste_source_and_icon() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = seed();
        for content in ["图片中的全部文字\n第二行", "选中的文字 🖼️"] {
            record_text_history(content.to_string());
            let hash = clipboard::calculate_xxhash64(content.as_bytes());
            assert_vpaste_source(&hash);
        }
    }

    #[test]
    fn app_generated_recopy_updates_source_and_preserves_favorite_and_tags() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _root = seed();
        let content = "previously copied in browser";
        let hash =
            clipboard::insert_text_from_app(content.to_string(), "Chrome", "old-icon.png").unwrap();
        clipboard::set_favorite(&hash, true).unwrap();
        let tag = clipboard::create_tag("Keep").unwrap();
        clipboard::assign_tag(&hash, tag.id).unwrap();

        record_text_history(content.to_string());

        assert_vpaste_source(&hash);
        assert_eq!(clipboard::count_by_hash(&hash), 1);
        let item = clipboard::try_get_by_hash(&hash).unwrap();
        assert_eq!(item.label, 1);
        assert_eq!(item.tags.len(), 1);
        assert_eq!(item.tags[0].id, tag.id);
    }

    #[test]
    fn explicit_copy_only_records_while_history_is_active() {
        assert_eq!(
            recordable_text_history_content("copied path".to_string(), false),
            Some("copied path".to_string())
        );
        assert_eq!(
            recordable_text_history_content("copied path".to_string(), true),
            None
        );
    }
}

#[tauri::command]
fn set_window_size(
    window: tauri::Window,
    width: u32,
    height: u32,
    preserve_bottom: Option<bool>,
) -> Result<(), ()> {
    let previous_position = if preserve_bottom.unwrap_or(false) {
        window
            .outer_position()
            .ok()
            .zip(window.inner_size().ok())
            .zip(window.scale_factor().ok())
    } else {
        None
    };
    let text_scale = ui_text_scale::current();
    let (scaled_width, scaled_height) =
        ui_text_scale::content_size(width as f64, height as f64, text_scale);
    window
        .set_size(tauri::LogicalSize::new(scaled_width, scaled_height))
        .map_err(|_| ())?;
    ui_text_scale::remember_native(&window, text_scale);
    if let Some(((position, size), scale_factor)) = previous_position {
        let previous_height = size.height as f64 / scale_factor;
        let next_y = position.y as f64 / scale_factor - (scaled_height - previous_height);
        let _ = window.set_position(LogicalPosition {
            x: position.x as f64 / scale_factor,
            y: next_y,
        });
    }
    Ok(())
}

#[tauri::command]
fn set_position(window: tauri::Window, position: LogicalPosition<u32>) -> Result<(), ()> {
    match window.set_position(position) {
        Ok(_) => Ok(()),
        Err(_) => Err(()),
    }
}

#[tauri::command]
async fn search(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    keywords: String,
    last_id: u64,
    last_time: Option<u64>,
    last_pinned: Option<bool>,
    last_pinned_at: Option<u64>,
    limit: usize,
    label: String,
    background: Option<bool>,
) -> Result<String, String> {
    let last_time = last_time.unwrap_or(0);
    let last_pinned = last_pinned.unwrap_or(false);
    let last_pinned_at = if last_pinned {
        last_pinned_at.unwrap_or(0)
    } else {
        0
    };
    let cursor = clipboard::item::HistoryCursor {
        pinned: last_pinned,
        pinned_at: last_pinned_at,
        time: last_time,
        id: last_id,
    };
    let resources = app
        .state::<background_resources::BackgroundResources>()
        .inner()
        .clone();
    let resource_epoch = resources.epoch();
    let is_main = window.label() == "clipboard";
    let generation = SEARCH_COMMAND_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = SEARCH_COMMAND_LOCK
            .lock()
            .map_err(|_| "search command lock is poisoned".to_string())?;
        let is_current = || {
            SEARCH_COMMAND_GENERATION.load(Ordering::SeqCst) == generation
                && (!is_main || resources.epoch() == resource_epoch)
        };
        if !is_current() {
            return Err("search superseded".to_string());
        }
        info!(
            "begin clipboard search {} {} {} {}",
            last_id, last_time, last_pinned, last_pinned_at
        );
        let start = Instant::now();
        let Some(mut page) = clipboard::search_with_cursor_and_cancellation(
            &keywords, cursor, limit, &label, is_current,
        )
        .map_err(|error_msg| {
            error!("{:?}", &error_msg);
            error_msg
        })?
        else {
            return Err("search superseded".to_string());
        };
        page.consumed = start.elapsed().as_millis();
        info!(
            "clipboard search completed consumed_ms={} results={} has_more={}",
            page.consumed,
            page.list.len(),
            page.has_more
        );
        if !is_current() {
            return Err("search superseded".into());
        }
        #[derive(Serialize)]
        struct Response<'a> {
            #[serde(flatten)]
            page: &'a clipboard::item::Page<clipboard::item::Item>,
            #[serde(rename = "resourceEpoch")]
            resource_epoch: u64,
        }
        let response = serde_json::to_string(&Response {
            page: &page,
            resource_epoch,
        })
        .map_err(|err| err.to_string())?;
        if is_main && !background.unwrap_or(false) && is_current() {
            resources.submit(app, &page.list, resource_epoch, last_id == 0);
        }
        Ok(response)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
fn clear_history(app: tauri::AppHandle, clear_type: String) -> Result<(), String> {
    let _cleanup = auto_cleanup::pause();
    let _storage = image_ocr::storage_guard();
    if clear_type == "all" {
        clipboard::db::clear_all().map_err(|e| e.to_string())?;
    } else if clear_type == "images" {
        clipboard::db::clear_images().map_err(|e| e.to_string())?;
    }
    if matches!(clear_type.as_str(), "all" | "images") {
        discard_native_history_removal();
    }
    paste_queue::emit_state(&app);
    let _ = app.emit("history-reset", ());
    Ok(())
}

#[tauri::command]
fn simulate_cmd_c() -> Result<(), String> {
    use rdev::{simulate, EventType, Key};

    #[cfg(target_os = "macos")]
    let modifier = Key::MetaLeft;
    #[cfg(not(target_os = "macos"))]
    let modifier = Key::ControlLeft;

    simulate(&EventType::KeyPress(modifier)).map_err(|e| e.to_string())?;
    simulate(&EventType::KeyPress(Key::KeyC)).map_err(|e| e.to_string())?;
    simulate(&EventType::KeyRelease(Key::KeyC)).map_err(|e| e.to_string())?;
    simulate(&EventType::KeyRelease(modifier)).map_err(|e| e.to_string())?;

    Ok(())
}

const TRAY_ICON_SIZE: u32 = 128;
#[cfg(target_os = "windows")]
const TRAY_ACCENT_RGBA: [u8; 4] = [11, 134, 255, 255];
#[cfg(target_os = "linux")]
const TRAY_ACCENT_RGBA: [u8; 4] = [30, 146, 238, 255];
#[cfg(target_os = "macos")]
const TRAY_TEMPLATE_RGBA: [u8; 4] = [255, 255, 255, 255];
const TRAY_ICON_MASK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vpaste-tray.rgba"));

fn colorize_tray_mask(mask: &[u8], color: [u8; 4]) -> Vec<u8> {
    mask.chunks_exact(4)
        .flat_map(|pixel| {
            let alpha = (u16::from(pixel[3]) * u16::from(color[3]) / 255) as u8;
            [color[0], color[1], color[2], alpha]
        })
        .collect()
}

fn build_tray_icon(paused: bool) -> TauriImage<'static> {
    #[cfg(target_os = "macos")]
    let color = TRAY_TEMPLATE_RGBA;
    #[cfg(not(target_os = "macos"))]
    let color = TRAY_ACCENT_RGBA;
    let pixels = colorize_tray_mask(TRAY_ICON_MASK, color);
    let mut image =
        ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(TRAY_ICON_SIZE, TRAY_ICON_SIZE, pixels)
            .unwrap_or_else(|| ImageBuffer::from_pixel(1, 1, Rgba([0, 0, 0, 0])));
    if paused {
        draw_pause_badge(&mut image);
    }
    let (width, height) = image.dimensions();
    TauriImage::new_owned(image.into_raw(), width, height)
}

#[cfg(test)]
mod tray_icon_tests {
    use super::{colorize_tray_mask, TRAY_ICON_MASK, TRAY_ICON_SIZE};

    #[test]
    fn generated_tray_mask_matches_the_declared_dimensions() {
        assert_eq!(
            TRAY_ICON_MASK.len(),
            (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize
        );
        assert!(TRAY_ICON_MASK.chunks_exact(4).any(|pixel| pixel[3] > 0));

        let mut bounds = (TRAY_ICON_SIZE, TRAY_ICON_SIZE, 0, 0);
        for (index, pixel) in TRAY_ICON_MASK.chunks_exact(4).enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            let x = index as u32 % TRAY_ICON_SIZE;
            let y = index as u32 / TRAY_ICON_SIZE;
            bounds.0 = bounds.0.min(x);
            bounds.1 = bounds.1.min(y);
            bounds.2 = bounds.2.max(x);
            bounds.3 = bounds.3.max(y);
        }
        assert_eq!(bounds, (21, 5, 105, 122));
    }

    #[test]
    fn tray_mask_accepts_a_runtime_color() {
        let pixels = colorize_tray_mask(&[0, 0, 0, 0, 0, 0, 0, 128], [11, 134, 255, 255]);

        assert_eq!(pixels, [11, 134, 255, 0, 11, 134, 255, 128]);
    }
}

fn draw_pause_badge(image: &mut ImageBuffer<Rgba<u8>, Vec<u8>>) {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return;
    }

    let size = width.min(height);
    let radius = (size as f32 * 0.18).max(10.0);
    let center_x = width as f32 - radius - size as f32 * 0.04;
    let center_y = height as f32 - radius - size as f32 * 0.04;
    let shadow_radius = radius + 2.0;
    let red = Rgba([229, 57, 53, 245]);
    let shadow = Rgba([120, 20, 20, 120]);
    let white = Rgba([255, 255, 255, 255]);

    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 + 0.5 - center_x;
            let dy = y as f32 + 0.5 - center_y;
            let distance = (dx * dx + dy * dy).sqrt();
            if distance <= radius {
                image.put_pixel(x, y, red);
            } else if distance <= shadow_radius {
                image.put_pixel(x, y, shadow);
            }
        }
    }

    let bar_width = (radius * 0.28).round().max(3.0) as i32;
    let bar_height = (radius * 1.18).round().max(10.0) as i32;
    let gap = (radius * 0.22).round().max(2.0) as i32;
    let top = center_y.round() as i32 - bar_height / 2;
    let left_bar = center_x.round() as i32 - gap / 2 - bar_width;
    let right_bar = center_x.round() as i32 + gap / 2;

    for bar_left in [left_bar, right_bar] {
        for y in top..top + bar_height {
            for x in bar_left..bar_left + bar_width {
                if x >= 0 && y >= 0 && (x as u32) < width && (y as u32) < height {
                    image.put_pixel(x as u32, y as u32, white);
                }
            }
        }
    }
}

fn update_tray_appearance(app: &tauri::AppHandle, paused: bool) {
    if let Some(tray) = app.tray_by_id(TRAY_ICON_ID) {
        let icon = build_tray_icon(paused);
        #[cfg(target_os = "macos")]
        let icon_result = tray.set_icon_with_as_template(Some(icon), true);
        #[cfg(not(target_os = "macos"))]
        let icon_result = tray.set_icon(Some(icon));
        if let Err(err) = icon_result {
            error!("failed to update tray icon: {:?}", err);
        }
        let tooltip = if paused { "vPaste - Paused" } else { "vPaste" };
        if let Err(err) = tray.set_tooltip(Some(tooltip)) {
            error!("failed to update tray tooltip: {:?}", err);
        }
    }
}

fn sync_tray_theme_for_mode(_app: &tauri::AppHandle, _theme_mode: &str) {}

fn set_clipboard_history_paused_state(app: &tauri::AppHandle, paused: bool) -> bool {
    CLIPBOARD_HISTORY_PAUSED.store(paused, Ordering::SeqCst);
    update_tray_appearance(app, paused);
    let _ = app.emit(
        "clipboard-history-pause-changed",
        ClipboardHistoryPausePayload { paused },
    );
    paused
}

#[tauri::command]
fn get_clipboard_history_paused() -> bool {
    CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst)
}

#[tauri::command]
fn set_clipboard_history_paused(app: tauri::AppHandle, paused: bool) -> Result<bool, String> {
    Ok(set_clipboard_history_paused_state(&app, paused))
}

#[tauri::command]
fn toggle_clipboard_history_paused(app: tauri::AppHandle) -> Result<bool, String> {
    let paused = !CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst);
    Ok(set_clipboard_history_paused_state(&app, paused))
}

#[cfg(not(target_os = "macos"))]
async fn show_vpaste_tray_menu(
    app: &tauri::AppHandle,
    rect: tauri::Rect,
    _click: tauri::PhysicalPosition<f64>,
) {
    let started = Instant::now();
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        if let Err(err) = winui_panel::tray::open(app, rect, _click.cast()).await {
            error!("Failed to show the WinUI tray menu: {err}");
        }
        return;
    }
    let cursor = cursor_physical_position();
    match auxiliary_windows::ensure(app, auxiliary_windows::WindowKind::TrayMenu).await {
        Err(err) => error!("Failed to open tray menu: {err}"),
        Ok(window) => {
            let app = app.clone();
            if let Err(err) = auxiliary_windows::on_main_thread(app.clone(), move || {
                let scale_factor = window.scale_factor().unwrap_or(1.0);
                let icon_position = rect.position.to_physical::<i32>(scale_factor);
                let icon_size = rect.size.to_physical::<u32>(scale_factor);
                let icon_center_x = icon_position.x + icon_size.width as i32 / 2;
                let icon_bottom_y = icon_position.y + icon_size.height as i32;
                let monitor = cursor
                    .and_then(|position| {
                        app.monitor_from_point(position.x as f64, position.y as f64)
                            .ok()
                            .flatten()
                    })
                    .or_else(|| window.current_monitor().ok().flatten())
                    .or_else(|| window.primary_monitor().ok().flatten());
                #[cfg(target_os = "windows")]
                if ui_text_scale::current() > 1.0 {
                    if let Some(target) = monitor.as_ref() {
                        let logical_size = window
                            .inner_size()
                            .map_err(|error| error.to_string())?
                            .to_logical::<f64>(scale_factor);
                        // Move before the physical resize so mixed-DPI creation cannot
                        // apply the primary monitor's size to the target monitor.
                        window
                            .set_position(target.work_area().position)
                            .map_err(|error| error.to_string())?;
                        window
                            .set_size(logical_size.to_physical::<u32>(target.scale_factor()))
                            .map_err(|error| error.to_string())?;
                        fit_content_window_to_monitor(&window, target)?;
                    }
                }
                let menu_size = window.outer_size().unwrap_or(tauri::PhysicalSize {
                    width: TRAY_MENU_WIDTH as u32,
                    height: TRAY_MENU_HEIGHT as u32,
                });
                let (min_x, min_y, max_x, max_y) = monitor
                    .map(|monitor| {
                        let pos = monitor.position();
                        let size = monitor.size();
                        (
                            pos.x,
                            pos.y,
                            (pos.x + size.width as i32 - menu_size.width as i32).max(pos.x),
                            (pos.y + size.height as i32 - menu_size.height as i32).max(pos.y),
                        )
                    })
                    .unwrap_or((0, 0, i32::MAX, i32::MAX));
                let (target_x, target_y) = (
                    cursor
                        .map(|position| position.x + TRAY_MENU_CURSOR_GAP)
                        .unwrap_or_else(|| icon_center_x - menu_size.width as i32 / 2)
                        .clamp(min_x, max_x),
                    cursor
                        .map(|position| position.y - menu_size.height as i32 - TRAY_MENU_CURSOR_GAP)
                        .unwrap_or(icon_bottom_y)
                        .clamp(min_y, max_y),
                );
                let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition {
                    x: target_x,
                    y: target_y,
                }));
                let _ = window.show();
                let _ = window.set_focus();
                watch_tray_menu_outside_click(window.clone());
                info!(
                    "WebView tray menu shown: elapsed_ms={}",
                    started.elapsed().as_millis()
                );
                Ok(())
            })
            .await
            {
                error!("Failed to show tray menu: {err}");
            }
        }
    }
}

fn install_vpaste_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    let tray_icon = build_tray_icon(CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst));

    let tray_builder = tauri::tray::TrayIconBuilder::with_id(TRAY_ICON_ID)
        .icon(tray_icon)
        .tooltip("vPaste");
    #[cfg(target_os = "macos")]
    let tray_builder = tray_builder
        .icon_as_template(true)
        .on_tray_icon_event(macos_tray::handle_event);
    #[cfg(not(target_os = "macos"))]
    let tray_builder = tray_builder.on_tray_icon_event(|tray, event| {
        if let TrayIconEvent::Click {
            rect,
            position,
            button,
            button_state,
            ..
        } = event
        {
            if matches!(button, MouseButton::Left | MouseButton::Right)
                && button_state == MouseButtonState::Up
            {
                let app = tray.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    show_vpaste_tray_menu(&app, rect, position).await;
                });
            }
        }
    });
    let _tray = tray_builder.build(app)?;

    TRAY_ICON_VISIBLE.store(true, Ordering::SeqCst);
    Ok(())
}

fn sync_tray_visibility(app: &tauri::AppHandle, visible: bool) -> Result<bool, String> {
    let Some(tray) = app.tray_by_id(TRAY_ICON_ID) else {
        TRAY_ICON_VISIBLE.store(false, Ordering::SeqCst);
        return Err("tray icon is not installed".to_string());
    };

    tray.set_visible(visible)
        .map_err(|err| format!("failed to set tray visibility: {}", err))?;
    TRAY_ICON_VISIBLE.store(visible, Ordering::SeqCst);
    Ok(TRAY_ICON_VISIBLE.load(Ordering::SeqCst))
}

fn build_test_room_window(handle: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let text_scale = ui_text_scale::current();
    let window = WebviewWindowBuilder::new(handle, "testRoom", App("__test-room".into()))
        .title("vPaste 测试间")
        .visible(false)
        .focused(false)
        .inner_size(1080.0 * text_scale, 760.0 * text_scale)
        .min_inner_size(860.0 * text_scale, 620.0 * text_scale)
        .resizable(true)
        .maximizable(true)
        .closable(true)
        .decorations(true)
        .center()
        .build()?;
    ui_text_scale::remember(&window, text_scale);
    apply_vpaste_window_icon(&window);
    Ok(window)
}

fn build_paste_fallback_notice_window(
    handle: &tauri::AppHandle,
) -> tauri::Result<tauri::WebviewWindow> {
    let text_scale = ui_text_scale::current();
    #[cfg(target_os = "macos")]
    let route = "paste-fallback-notice";
    #[cfg(not(target_os = "macos"))]
    let route = "paste-failure-notice";

    let window = WebviewWindowBuilder::new(handle, "pasteFallbackNotice", App(route.into()))
        .title("vPaste")
        .visible(false)
        .focused(false)
        .focusable(false)
        .decorations(false)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .skip_taskbar(true)
        .always_on_top(true)
        .accept_first_mouse(true)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .shadow(false)
        .inner_size(
            PASTE_FALLBACK_NOTICE_WIDTH * text_scale,
            PASTE_FALLBACK_NOTICE_HEIGHT * text_scale,
        )
        .build()?;
    ui_text_scale::remember(&window, text_scale);
    let _ = window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
    let _ = window.set_shadow(false);
    #[cfg(target_os = "macos")]
    {
        set_macos_window_level(&window, 102);
        configure_macos_transparent_window(&window);
    }
    Ok(window)
}

fn build_auxiliary_window(
    handle: &tauri::AppHandle,
    kind: auxiliary_windows::WindowKind,
) -> tauri::Result<tauri::WebviewWindow> {
    use auxiliary_windows::WindowKind;

    let text_scale = ui_text_scale::current();
    let builder = match kind {
        #[cfg(debug_assertions)]
        WindowKind::DevMemory => {
            let window = dev_memory::build_window(handle, App("__dev-memory".into()), text_scale)?;
            ui_text_scale::remember(&window, text_scale);
            return Ok(window);
        }
        #[cfg(debug_assertions)]
        WindowKind::DevTutorial => return build_dev_tutorial_window(handle),
        WindowKind::ClipboardPreview => return build_preview_window(handle),
        WindowKind::PasteQueue => return build_paste_queue_window(handle),
        WindowKind::Config => return build_config_window(handle),
        WindowKind::Changelog => {
            let url = App("changelog".into());
            #[cfg(debug_assertions)]
            let url = if memory_profile_active() {
                memory_profile::webview_url("changelog")
            } else {
                url
            };
            WebviewWindowBuilder::new(handle, kind.label(), url)
                .title("vPaste Release Notes")
                .visible(false)
                .focused(false)
                .decorations(false)
                .transparent(true)
                .background_color(tauri::window::Color(0, 0, 0, 0))
                .resizable(false)
                .minimizable(false)
                .maximizable(false)
                .shadow(false)
                .inner_size(520.0 * text_scale, 600.0 * text_scale)
        }
        WindowKind::TextEditor => return build_text_editor_window(handle),
        WindowKind::PasteFallbackNotice => return build_paste_fallback_notice_window(handle),
        WindowKind::TestRoom => return build_test_room_window(handle),
        WindowKind::NativeOnboarding => {
            WebviewWindowBuilder::new(handle, "nativeOnboarding", App("native-onboarding".into()))
                .title("vPaste")
                .skip_taskbar(true)
                .visible(false)
                .focused(false)
                .decorations(false)
                .transparent(true)
                .background_color(tauri::window::Color(0, 0, 0, 0))
                .resizable(false)
                .minimizable(false)
                .maximizable(false)
                .always_on_top(true)
                .shadow(false)
                .inner_size(1000.0 * text_scale, 360.0 * text_scale)
        }
        WindowKind::OnboardingPermission => WebviewWindowBuilder::new(
            handle,
            "onboardingPermission",
            App("onboarding-permission".into()),
        )
        .title("vPaste Permission Guide")
        .visible(false)
        .focused(false)
        .decorations(false)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .always_on_top(true)
        .shadow(false)
        .inner_size(940.0 * text_scale, 430.0 * text_scale),
        #[cfg(not(target_os = "macos"))]
        WindowKind::TrayMenu => {
            WebviewWindowBuilder::new(handle, "trayMenu", App("tray-menu".into()))
                .title("vPaste Tray")
                .visible(false)
                .focused(false)
                .decorations(false)
                .transparent(true)
                .background_color(tauri::window::Color(0, 0, 0, 0))
                .skip_taskbar(true)
                .always_on_top(true)
                .visible_on_all_workspaces(true)
                .resizable(false)
                .shadow(false)
                .inner_size(
                    TRAY_MENU_WIDTH as f64 * text_scale,
                    TRAY_MENU_HEIGHT as f64 * text_scale,
                )
        }
        WindowKind::EmojiPicker => {
            WebviewWindowBuilder::new(handle, "emojiPicker", App("emoji-picker".into()))
                .title("vPaste Emoji Picker")
                .visible(false)
                .focused(false)
                .decorations(false)
                .transparent(true)
                .background_color(tauri::window::Color(0, 0, 0, 0))
                .skip_taskbar(true)
                .always_on_top(true)
                .resizable(false)
                .shadow(false)
                .inner_size(
                    (EMOJI_PICKER_CONTENT_WIDTH + AUXILIARY_WINDOW_GUTTER * 2.0) * text_scale,
                    (EMOJI_PICKER_CONTENT_HEIGHT + AUXILIARY_WINDOW_GUTTER * 2.0) * text_scale,
                )
        }
        WindowKind::TabEditor => {
            WebviewWindowBuilder::new(handle, "tabEditor", App("tab-editor".into()))
                .title("vPaste Tabs")
                .visible(false)
                .focused(false)
                .decorations(false)
                .transparent(true)
                .background_color(tauri::window::Color(0, 0, 0, 0))
                .skip_taskbar(true)
                .always_on_top(true)
                .resizable(false)
                .shadow(false)
                .inner_size(
                    (TAB_EDITOR_CONTENT_WIDTH + AUXILIARY_WINDOW_GUTTER * 2.0) * text_scale,
                    (TAB_EDITOR_DEFAULT_CONTENT_HEIGHT + AUXILIARY_WINDOW_GUTTER * 2.0)
                        * text_scale,
                )
        }
    };
    let window = builder.build()?;
    ui_text_scale::remember(&window, text_scale);
    let _ = window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
    let _ = window.set_shadow(false);
    apply_vpaste_window_icon(&window);
    if matches!(kind, WindowKind::OnboardingPermission) {
        let _ = window.center();
    }
    #[cfg(target_os = "macos")]
    {
        set_macos_window_level(
            &window,
            if matches!(kind, WindowKind::OnboardingPermission) {
                102
            } else {
                101
            },
        );
        if matches!(
            kind,
            WindowKind::OnboardingPermission | WindowKind::Changelog
        ) {
            configure_macos_transparent_window(&window);
        }
    }
    Ok(window)
}

fn build_config_window(handle: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let text_scale = ui_text_scale::current();
    let url = App("config".into());
    #[cfg(debug_assertions)]
    let url = if memory_profile_active() {
        memory_profile::webview_url("config")
    } else {
        url
    };
    let builder = WebviewWindowBuilder::new(handle, "config", url)
        .title("vPaste设置")
        .visible(false)
        .fullscreen(false)
        .focused(false)
        .resizable(true)
        .minimizable(false)
        .maximizable(false)
        .decorations(false)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .inner_size(720.0 * text_scale, 700.0 * text_scale)
        .min_inner_size(640.0 * text_scale, 520.0 * text_scale)
        .always_on_top(false);
    #[cfg(target_os = "windows")]
    let builder = builder.shadow(false);
    #[cfg(target_os = "macos")]
    let builder = builder
        .hidden_title(true)
        .title_bar_style(TitleBarStyle::Overlay);
    let window = builder.build()?;
    ui_text_scale::remember(&window, text_scale);
    let _ = window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
    apply_vpaste_window_icon(&window);
    #[cfg(target_os = "windows")]
    let _ = window.set_shadow(false);
    #[cfg(target_os = "macos")]
    {
        let window_clone = window.clone();
        let _ = window.run_on_main_thread(move || {
            use cocoa::base::id;
            use objc::{msg_send, sel, sel_impl};
            use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
            if let Err(err) = apply_vibrancy(
                &window_clone,
                NSVisualEffectMaterial::Sidebar,
                Some(NSVisualEffectState::Active),
                Some(ROUNDED_WINDOW_RADIUS),
            ) {
                error!("apply_vibrancy error for config: {err:?}");
            }
            if let Ok(ns_window) = window_clone.ns_window() {
                unsafe {
                    if !ns_window.is_null() {
                        let ns_window = ns_window as id;
                        let _: () = msg_send![ns_window, invalidateShadow];
                    }
                }
            }
        });
    }
    Ok(window)
}

#[cfg(target_os = "windows")]
fn refresh_clipboard_window_frame(window: &tauri::Window) -> tauri::Result<()> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    };

    // Settle the hidden caption/shadow insets before Tao measures them for set_size.
    // Without this, its first resize includes the old caption height in the client area.
    let hwnd = window.hwnd()?;
    unsafe {
        SetWindowPos(
            HWND(hwnd.0 as isize),
            HWND::default(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        )
    }
    .map_err(io::Error::other)?;
    Ok(())
}

fn build_clipboard_window(handle: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    if !main_panel_mode::allows_main_webview() {
        return Err(io::Error::other("The main WebView is disabled in native panel mode").into());
    }
    let monitor = handle.primary_monitor().ok().flatten();
    panel_size::use_configured_size(monitor.as_ref());
    let (screen_x, screen_y, screen_width, screen_height) = if let Some(monitor) = monitor {
        let scale_factor = monitor.scale_factor();
        let size = monitor.size();
        let position = monitor.position();
        (
            position.x as f64 / scale_factor,
            position.y as f64 / scale_factor,
            size.width as f64 / scale_factor,
            size.height as f64 / scale_factor,
        )
    } else {
        (0.0, 0.0, DEFAULT_SCREEN_WIDTH, DEFAULT_SCREEN_HEIGHT)
    };

    let text_scale = ui_text_scale::current();
    #[cfg(target_os = "windows")]
    let window_height =
        ui_text_scale::clipboard_height(panel_size::scale(), text_scale, screen_height);
    #[cfg(not(target_os = "windows"))]
    let window_height = CLIPBOARD_WINDOW_HEIGHT * panel_size::scale();
    let url = App("clipboard".into());
    #[cfg(debug_assertions)]
    let url = if memory_profile_active() {
        memory_profile::webview_url("clipboard")
    } else {
        url
    };
    let clipboard_window = WebviewWindowBuilder::new(handle, "clipboard", url)
        .title("vPaste")
        .visible(false)
        .focused(false)
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .shadow(CLIPBOARD_WINDOW_SHADOW)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .skip_taskbar(true)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .accept_first_mouse(true)
        .disable_drag_drop_handler()
        .inner_size(screen_width, window_height)
        .position(screen_x, screen_y + screen_height - window_height);

    #[cfg(debug_assertions)]
    let clipboard_window = if memory_profile_active() {
        clipboard_window
            .incognito(true)
            .initialization_script(memory_profile::driver_script())
    } else {
        clipboard_window
    };

    #[cfg(target_os = "macos")]
    let clipboard_window = clipboard_window
        .hidden_title(true)
        .title_bar_style(TitleBarStyle::Overlay);

    let clipboard_window = clipboard_window.build()?;
    ui_text_scale::remember(&clipboard_window, text_scale);
    clipboard_window.set_zoom(panel_size::scale())?;
    media_resources::set_capture_scale_factor(clipboard_window.scale_factor().unwrap_or(1.0));
    let _ = clipboard_window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
    let _ = clipboard_window.set_shadow(CLIPBOARD_WINDOW_SHADOW);
    apply_vpaste_window_icon(&clipboard_window);

    #[cfg(target_os = "macos")]
    {
        set_macos_window_level(&clipboard_window, 101);
        configure_macos_overlay_window(&clipboard_window);
        enable_macos_mouse_moved_events(&clipboard_window);
        let window_clone = clipboard_window.clone();
        let _ = clipboard_window.run_on_main_thread(move || {
            use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
            if let Err(e) = apply_vibrancy(
                &window_clone,
                NSVisualEffectMaterial::HudWindow,
                Some(NSVisualEffectState::Active),
                None,
            ) {
                error!("apply_vibrancy error for clipboard: {:?}", e);
            }
        });
    }

    #[cfg(target_os = "windows")]
    {
        use window_vibrancy::apply_acrylic;
        let _ = apply_acrylic(&clipboard_window, Some((232, 235, 229, 30)));
        refresh_clipboard_window_frame(&clipboard_window.as_ref().window())?;
    }

    Ok(clipboard_window)
}

#[cfg(all(test, target_os = "windows"))]
mod clipboard_native_frame_tests {
    #[test]
    #[ignore = "requires an interactive Windows desktop; run locally with --ignored"]
    fn first_show_keeps_the_same_client_height_as_later_shows() {
        let mut context = tauri::generate_context!();
        context.config_mut().app.windows.clear();
        context.config_mut().identifier = "com.loxonl.vpaste.frame-test".into();
        let app = tauri::Builder::default()
            .any_thread()
            .build(context)
            .unwrap();
        let window = tauri::window::WindowBuilder::new(app.handle(), "frame-test")
            .visible(false)
            .focused(false)
            .decorations(false)
            .resizable(false)
            .shadow(super::CLIPBOARD_WINDOW_SHADOW)
            .inner_size(800.0, super::CLIPBOARD_WINDOW_HEIGHT)
            .build()
            .unwrap();
        window.set_shadow(super::CLIPBOARD_WINDOW_SHADOW).unwrap();
        let _ = window_vibrancy::apply_acrylic(&window, Some((232, 235, 229, 30)));
        super::refresh_clipboard_window_frame(&window).unwrap();

        let scale = window.scale_factor().unwrap();
        let expected = (super::CLIPBOARD_WINDOW_HEIGHT * scale).round() as u32;
        window
            .set_size(tauri::PhysicalSize::new(1200, expected))
            .unwrap();
        window.show().unwrap();
        let first_height = window.inner_size().unwrap().height;
        window.hide().unwrap();
        window
            .set_size(tauri::PhysicalSize::new(1200, expected))
            .unwrap();
        window.show().unwrap();
        let second_height = window.inner_size().unwrap().height;
        window.destroy().unwrap();

        assert_eq!(
            first_height, expected,
            "the first show must not include the old caption inset"
        );
        assert_eq!(second_height, expected);
    }
}

#[cfg(test)]
mod ui_text_scale_regression_tests {
    #[test]
    fn text_scale_is_added_to_content_size_not_screen_coordinates() {
        let (width, height) = crate::ui_text_scale::content_size(216.0, 170.0, 1.25);
        assert_eq!((width * 2.0, height * 2.0), (540.0, 425.0));
        assert_eq!(
            crate::ui_text_scale::content_size(216.0, 170.0, 1.0),
            (216.0, 170.0)
        );
    }

    #[test]
    fn enlarged_panel_has_room_for_the_original_css_height_and_padding() {
        let native_height = crate::ui_text_scale::clipboard_height(1.0, 1.25, 1200.0);
        let physical_height = native_height * 2.0;
        assert_eq!(physical_height, 755.0);
        assert_eq!(
            physical_height / (2.0 * 1.25),
            super::CLIPBOARD_WINDOW_HEIGHT
        );
        assert_eq!(2400.0 - physical_height, 1645.0);
    }

    #[test]
    fn oversized_panel_is_bounded_by_its_monitor_without_disabling_text_scaling() {
        assert_eq!(
            crate::ui_text_scale::clipboard_height(1.0, 2.0, 500.0),
            500.0
        );
        assert_eq!(
            crate::ui_text_scale::clipboard_height(1.0, 1.0, 1200.0),
            super::CLIPBOARD_WINDOW_HEIGHT
        );
    }
}

fn build_paste_queue_window(handle: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    #[cfg(target_os = "macos")]
    if main_panel_mode::native() {
        return Err(io::Error::other("Native paste queue mode does not create a WebView").into());
    }

    let text_scale = ui_text_scale::current();
    let window = WebviewWindowBuilder::new(handle, "pasteQueue", App("paste-queue".into()))
        .title("Paste Queue")
        .visible(false)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .fullscreen(false)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .decorations(false)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .inner_size(
            PASTE_QUEUE_WINDOW_WIDTH * text_scale,
            PASTE_QUEUE_WINDOW_HEIGHT * text_scale,
        )
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true);
    #[cfg(target_os = "windows")]
    let window = window.shadow(false);
    #[cfg(target_os = "macos")]
    let window = window
        .hidden_title(true)
        .title_bar_style(TitleBarStyle::Overlay);
    let window = window.build()?;
    ui_text_scale::remember(&window, text_scale);
    let _ = window.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
    let _ = window.set_shadow(false);
    apply_vpaste_window_icon(&window);
    #[cfg(target_os = "macos")]
    {
        set_macos_window_level(&window, 102);
        configure_macos_overlay_window(&window);
        enable_macos_mouse_moved_events(&window);
        configure_macos_transparent_window(&window);
    }
    Ok(window)
}

#[cfg(target_os = "windows")]
fn show_startup_error(message: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let message = message
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let title = "vPaste\0".encode_utf16().collect::<Vec<_>>();
    unsafe {
        MessageBoxW(
            HWND(0),
            PCWSTR(message.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(any(all(target_os = "windows", feature = "winui"), test))]
fn winui_explicit_startup_error_message(error: &str) -> String {
    format!(
        "vPaste could not start in WinUI 3 mode (--main-ui=winui):\n\n{error}\n\nInstall Microsoft Windows App Runtime 2.6.5 (x64) and retry, or launch with --main-ui=webview."
    )
}

#[cfg(any(all(target_os = "windows", feature = "winui"), test))]
fn winui_fallback_notification_copy(language: &str) -> (&'static str, &'static str) {
    let language = config::resolve_language(language);
    let labels = language::labels(&language);
    if let (Some(title), Some(body)) = (
        labels["WebView mode"].as_str(),
        labels["WebView fallback"].as_str(),
    ) {
        return (title, body);
    }
    (
        "vPaste switched to WebView mode",
        "Compatible Windows App Runtime 2.6.5 (x64) is unavailable, so vPaste fell back to WebView mode. Install Windows App Runtime 2.6.5 (x64) and restart to use the native UI.",
    )
}

/// 单份应用运行日志的大小上限（2 MiB），避免沿用 tauri-plugin-log 默认 40 KB 频繁清空历史日志。
const APP_LOG_MAX_FILE_SIZE: u128 = 2 * 1024 * 1024;
/// 轮转保留的日志文件总数（含当前活跃文件），确保崩溃重启后仍可追溯上次会话日志。
const APP_LOG_ROTATION_KEEP_FILES: usize = 5;
/// Panic 同步落盘的崩溃日志文件名与大小上限，确保在 tauri_plugin_log 尚未加载或异常退出前也能留存现场。
const CRASH_LOG_FILE: &str = "crash.log";
const CRASH_LOG_PREV_FILE: &str = "crash.prev.log";
const CRASH_LOG_MAX_BYTES: u64 = 1024 * 1024;
/// WinUI 轻量脱敏诊断日志文件名，与早期启动诊断共用同一 logs 目录约定。
#[cfg(any(all(target_os = "windows", feature = "winui"), test))]
pub(crate) const WINUI_DIAGNOSTICS_LOG_FILE: &str = "winui-diagnostics.log";

fn app_log_rotation_strategy() -> RotationStrategy {
    RotationStrategy::KeepSome(APP_LOG_ROTATION_KEEP_FILES)
}

/// 从 panic payload 中安全提取文本消息（同时支持 `&str` 与 `String`）。
fn extract_panic_payload(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

/// 同步向 `<app_data_dir>/logs/crash.log` 追加 panic 现场并带大小轮转，全程容错绝不二次 panic。
fn append_panic_crash_log(app_data_dir: &Path, entry: &str) -> Option<PathBuf> {
    let logs_dir = app_data_dir.join("logs");
    if fs::create_dir_all(&logs_dir).is_err() {
        return None;
    }
    let log_path = logs_dir.join(CRASH_LOG_FILE);
    if let Ok(meta) = fs::metadata(&log_path) {
        if meta.len() >= CRASH_LOG_MAX_BYTES {
            let prev_path = logs_dir.join(CRASH_LOG_PREV_FILE);
            let _ = fs::remove_file(&prev_path);
            let _ = fs::rename(&log_path, &prev_path);
        }
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok()?;
    file.write_all(entry.as_bytes()).ok()?;
    let _ = file.flush();
    Some(log_path)
}

/// 尽早以容错方式注册应用日志插件；日志目录被占用或只读时降级到标准错误而不中止启动。
fn register_app_log_plugin(handle: &tauri::AppHandle, app_data_dir: &Path) {
    let logs_dir = app_data_dir.join("logs");
    if let Err(err) = fs::create_dir_all(&logs_dir) {
        eprintln!(
            "Failed to create logs directory {}: {err}",
            logs_dir.display()
        );
    }
    if let Err(err) = handle.plugin(
        tauri_plugin_log::Builder::new()
            .targets([
                Target::new(TargetKind::Folder {
                    path: logs_dir,
                    file_name: None,
                }),
                Target::new(TargetKind::Stdout),
            ])
            .max_file_size(APP_LOG_MAX_FILE_SIZE)
            .rotation_strategy(app_log_rotation_strategy())
            .level(LevelFilter::Info)
            .level_for("tantivy", LevelFilter::Error)
            .build(),
    ) {
        eprintln!("Failed to load log plugin (continuing without file logger): {err}");
    }
}

/// 解析 WinUI 诊断日志完整路径，自动跟随安装版与便携版的运行数据目录约定。
#[cfg(any(all(target_os = "windows", feature = "winui"), test))]
pub(crate) fn winui_diagnostics_log_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("logs").join(WINUI_DIAGNOSTICS_LOG_FILE)
}

/// 在 tauri_plugin_log 尚未注册的启动早期落盘显式 WinUI 失败诊断，避免无控制台启动无迹可寻。
#[cfg(any(all(target_os = "windows", feature = "winui"), test))]
fn write_early_startup_diagnostic(app_data_dir: &Path, message: &str) -> Option<PathBuf> {
    let logs_dir = app_data_dir.join("logs");
    if fs::create_dir_all(&logs_dir).is_err() {
        return None;
    }
    let log_path = logs_dir.join("winui-startup-error.log");
    let timestamp = chrono::Utc::now().to_rfc3339();
    let entry = format!("[{timestamp}] {message}\n\n");
    let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    else {
        return None;
    };
    file.write_all(entry.as_bytes()).ok()?;
    Some(log_path)
}

#[cfg(all(target_os = "windows", feature = "winui"))]
fn stderr_is_redirected_or_console() -> bool {
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;
    const FILE_TYPE_UNKNOWN: u32 = 0;
    const INVALID_HANDLE_VALUE: isize = -1;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(std_handle: u32) -> isize;
        fn GetFileType(file: isize) -> u32;
    }

    // SAFETY: 仅查询当前进程标准错误句柄类型，无所有权转移或外部副作用。
    let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    if handle == 0 || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    unsafe { GetFileType(handle) != FILE_TYPE_UNKNOWN }
}

#[cfg(all(target_os = "windows", feature = "winui"))]
fn report_explicit_winui_startup_error(message: &str) {
    eprintln!("{message}");
    if std::env::var_os("VPASTE_NO_STARTUP_DIALOG").is_none()
        && !local_acceptance_no_capture()
        && !stderr_is_redirected_or_console()
    {
        show_startup_error(message);
    }
}

#[cfg(all(target_os = "windows", feature = "winui"))]
fn notify_winui_fallback(app: &tauri::AppHandle, language: &str) {
    use tauri_plugin_notification::NotificationExt;

    let (title, body) = winui_fallback_notification_copy(language);
    if let Err(err) = app.notification().builder().title(title).body(body).show() {
        log::warn!("Failed to show WinUI fallback notification: {err}");
    }
}

fn should_show_panel_on_startup(
    local_acceptance: bool,
    macos: bool,
    explicit_winui: bool,
    update_restart: bool,
) -> bool {
    local_acceptance || macos || explicit_winui || update_restart
}

#[cfg(test)]
mod winui_default_startup_tests {
    use super::{
        app_log_rotation_strategy, append_panic_crash_log, extract_panic_payload,
        prepare_startup_history_storage, rollback_storage_dir_after_db_failure,
        should_show_panel_on_startup, validate_writable_history_storage_dir,
        winui_diagnostics_log_path, winui_explicit_startup_error_message,
        winui_fallback_notification_copy, write_early_startup_diagnostic, APP_LOG_MAX_FILE_SIZE,
        APP_LOG_ROTATION_KEEP_FILES, CRASH_LOG_FILE, CRASH_LOG_MAX_BYTES, CRASH_LOG_PREV_FILE,
        WINUI_DIAGNOSTICS_LOG_FILE,
    };
    use tauri_plugin_log::RotationStrategy;

    #[test]
    fn panic_crash_log_appends_and_rotates_and_extracts_both_string_payloads() {
        let str_payload: Box<dyn std::any::Any + Send> = Box::new("static panic");
        let owned_payload: Box<dyn std::any::Any + Send> = Box::new(String::from("owned panic"));
        assert_eq!(extract_panic_payload(&*str_payload), "static panic");
        assert_eq!(extract_panic_payload(&*owned_payload), "owned panic");

        let root = tempfile::tempdir().unwrap();
        let path = append_panic_crash_log(root.path(), "entry-1\n").unwrap();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(CRASH_LOG_FILE)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "entry-1\n");

        // 超过上限后自动轮转至 crash.prev.log，不触发二次 panic。
        let oversized = "x".repeat(CRASH_LOG_MAX_BYTES as usize);
        std::fs::write(&path, oversized).unwrap();
        let rotated = append_panic_crash_log(root.path(), "entry-after-rotate\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&rotated).unwrap(),
            "entry-after-rotate\n"
        );
        assert!(root.path().join("logs").join(CRASH_LOG_PREV_FILE).exists());
    }

    #[test]
    fn startup_history_storage_falls_back_and_save_config_validates_and_rolls_back() {
        let _guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let default_dir = dir.path().to_string_lossy().into_owned();
        *crate::GLOBAL_APP_DATA_DIR
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(default_dir.clone());

        // 构造一个同名普通文件作为无效自定义存储目录，验证校验拦截与启动自动回退。
        let blocker_file = dir.path().join("blocked-storage-target");
        std::fs::write(&blocker_file, b"not-a-directory").unwrap();
        let blocked_str = blocker_file.to_string_lossy().into_owned();
        assert!(validate_writable_history_storage_dir(&blocked_str).is_err());

        let mut bad_cfg = crate::config::Config::default();
        bad_cfg.storage_dir = blocked_str.clone();
        crate::config::save(bad_cfg);

        let fallback_notice = prepare_startup_history_storage(&default_dir).unwrap();
        assert!(fallback_notice.is_some());
        assert_eq!(crate::config::get().storage_dir, "");

        // 模拟切换到一个目录内 vpaste.db 被目录占位导致 try_init 失败的场景，验证回滚恢复旧库。
        let good_dir = dir.path().join("good-history");
        validate_writable_history_storage_dir(&good_dir.to_string_lossy()).unwrap();
        let mut good_cfg = crate::config::Config::default();
        good_cfg.storage_dir = good_dir.to_string_lossy().into_owned();
        crate::config::save(good_cfg);
        crate::clipboard::db::try_init().unwrap();

        let broken_db_dir = dir.path().join("broken-db-history");
        validate_writable_history_storage_dir(&broken_db_dir.to_string_lossy()).unwrap();
        std::fs::create_dir(broken_db_dir.join("vpaste.db")).unwrap();
        crate::config::update(|cfg| cfg.storage_dir = broken_db_dir.to_string_lossy().into_owned());
        assert!(crate::clipboard::db::try_init().is_err());

        rollback_storage_dir_after_db_failure(&good_dir.to_string_lossy()).unwrap();
        assert_eq!(
            crate::config::get().storage_dir,
            good_dir.to_string_lossy().as_ref()
        );

        crate::config::save(crate::config::Config::default());
    }

    #[test]
    fn startup_registers_log_plugin_early_and_initializes_db_before_winui_tray_and_updater() {
        let source = include_str!("main.rs");
        let setup_start = source.find(".setup(move |app| {").unwrap();
        let setup_body = &source[setup_start..];
        assert!(
            !source.contains(concat!(".expect(\"", "load log plugin error\")")),
            "日志插件注册不得再使用 .expect() 触发启动闪退"
        );
        let log_pos = setup_body
            .find("register_app_log_plugin(app.handle(), &app_local_data_dir)")
            .unwrap();
        let db_pos = setup_body.find("clipboard::db::try_init()").unwrap();
        let winui_pos = setup_body
            .find("main_panel_mode::initialize_winui_or_fallback")
            .unwrap();
        let updater_pos = setup_body
            .find("app_updater::start_background_checks")
            .unwrap();
        let tray_pos = setup_body.find("install_vpaste_tray").unwrap();

        assert!(log_pos < db_pos, "日志插件必须在 db::try_init 之前注册");
        assert!(
            db_pos < winui_pos && db_pos < updater_pos && db_pos < tray_pos,
            "db::try_init 必须在 WinUI、自动更新和托盘启动之前完成"
        );
    }

    #[test]
    fn app_log_rotation_retains_history_and_winui_diagnostics_shares_logs_dir() {
        assert_eq!(APP_LOG_MAX_FILE_SIZE, 2 * 1024 * 1024);
        assert_eq!(APP_LOG_ROTATION_KEEP_FILES, 5);
        assert!(matches!(
            app_log_rotation_strategy(),
            RotationStrategy::KeepSome(5)
        ));

        // 安装版与便携版目录均共用 <app_data_dir>/logs/ 目录约定。
        let installed_root = tempfile::tempdir().unwrap();
        let portable_root = tempfile::tempdir().unwrap();
        let portable_data = portable_root.path().join("data");
        std::fs::create_dir_all(&portable_data).unwrap();

        let installed_diag = winui_diagnostics_log_path(installed_root.path());
        let installed_startup =
            write_early_startup_diagnostic(installed_root.path(), "startup check").unwrap();
        assert_eq!(installed_diag.parent(), installed_startup.parent());
        assert_eq!(
            installed_diag.file_name().and_then(|name| name.to_str()),
            Some(WINUI_DIAGNOSTICS_LOG_FILE)
        );

        let portable_diag = winui_diagnostics_log_path(&portable_data);
        assert_eq!(
            portable_diag,
            portable_data.join("logs").join(WINUI_DIAGNOSTICS_LOG_FILE)
        );

        // 确认 main.rs 的日志插件显式绑定了自定义上限与轮转保留策略，而非回退到 40 KB KeepOne。
        let source = include_str!("main.rs");
        assert!(source.contains(".max_file_size(APP_LOG_MAX_FILE_SIZE)"));
        assert!(source.contains(".rotation_strategy(app_log_rotation_strategy())"));
    }

    #[test]
    fn default_windows_startup_stays_quiet_while_explicit_or_update_restart_opens_panel() {
        assert!(!should_show_panel_on_startup(false, false, false, false));
        assert!(should_show_panel_on_startup(false, false, true, false));
        assert!(should_show_panel_on_startup(false, false, false, true));
        assert!(should_show_panel_on_startup(true, false, false, false));
        assert!(should_show_panel_on_startup(false, true, false, false));
    }

    #[test]
    fn explicit_winui_error_early_diagnostic_and_fallback_notices_are_actionable() {
        let message = winui_explicit_startup_error_message("HRESULT 0x80040010");
        assert!(message.contains("--main-ui=winui"));
        assert!(message.contains("Windows App Runtime 2.6.5 (x64)"));
        assert!(message.contains("--main-ui=webview"));

        let temp = tempfile::tempdir().unwrap();
        let log_path = write_early_startup_diagnostic(temp.path(), &message)
            .expect("early diagnostic log should be written");
        let saved = std::fs::read_to_string(&log_path).unwrap();
        assert!(saved.contains("HRESULT 0x80040010"));
        assert!(saved.contains("--main-ui=webview"));

        for language in ["zh-TW", "ja-JP", "pt-BR", "es-ES"] {
            let (title, body) = winui_fallback_notification_copy(language);
            assert!(title.contains("WebView"));
            assert!(body.contains("Windows App Runtime 2.6.5 (x64)"));
            assert_ne!(title, winui_fallback_notification_copy("English").0);
        }
        let (zh_title, zh_body) = winui_fallback_notification_copy("Chinese");
        assert!(zh_title.contains("WebView"));
        assert!(zh_body.contains("Windows App Runtime 2.6.5 (x64)"));

        let (en_title, en_body) = winui_fallback_notification_copy("English");
        assert!(en_title.contains("WebView"));
        assert!(en_body.contains("Windows App Runtime 2.6.5 (x64)"));
    }

    #[test]
    fn single_instance_plugin_is_registered_before_winui_runtime_initialization() {
        let source = include_str!("main.rs");
        let main_fn = source
            .find("\nfn main() {")
            .expect("main entry point must exist");
        let body = &source[main_fn..];
        let configure_pos = body
            .rfind("main_panel_mode::configure()")
            .expect("mode configure must exist");
        let single_instance_pos = body
            .find("tauri_plugin_single_instance::init")
            .expect("single-instance plugin must exist");
        let setup_pos = body
            .find(".setup(move |app|")
            .expect("setup hook must exist");
        let coordinator_pos = setup_pos
            + body[setup_pos..]
                .find("main_panel_mode::initialize_winui_or_fallback(")
                .expect("production winui startup coordinator must exist");
        let winui_init_pos = body
            .find("winui_panel::initialize(")
            .expect("winui initialization must exist");

        // 不支持的 --main-ui 参数必须在单实例路由前被拒绝，避免干扰已有主实例；
        // WinUI Runtime 初始化必须位于单实例之后（setup 内），确保第二实例先被路由退出。
        assert!(configure_pos < single_instance_pos);
        assert!(single_instance_pos < setup_pos);
        assert!(setup_pos < coordinator_pos);
        assert!(coordinator_pos < winui_init_pos);
    }

    #[test]
    fn build_clipboard_window_blocks_main_webview_in_winui_and_native_modes() {
        let source = include_str!("main.rs");
        let builder_fn = source
            .find("fn build_clipboard_window(")
            .expect("build_clipboard_window must exist");
        let guard_slice = &source[builder_fn..builder_fn + 260];
        assert!(guard_slice.contains("!main_panel_mode::allows_main_webview()"));
    }
}

fn local_acceptance_no_capture() -> bool {
    #[cfg(all(target_os = "windows", feature = "winui-acceptance"))]
    {
        return LOCAL_ACCEPTANCE_NO_CAPTURE.load(Ordering::SeqCst);
    }
    #[cfg(not(all(target_os = "windows", feature = "winui-acceptance")))]
    false
}

#[cfg(all(target_os = "windows", feature = "winui-acceptance"))]
fn local_acceptance_fixture_is_marked(executable_dir: &Path) -> bool {
    executable_dir.join("portable.flag").is_file()
        && fs::read(executable_dir.join("data/.vpaste-memory-profile"))
            .is_ok_and(|marker| marker == b"vpaste-memory-v1\n")
}

#[cfg(all(test, target_os = "windows", feature = "winui-acceptance"))]
mod local_acceptance_tests {
    use super::local_acceptance_fixture_is_marked;

    #[test]
    fn acceptance_mode_requires_the_marked_portable_fixture() {
        let fixture = tempfile::tempdir().unwrap();
        assert!(!local_acceptance_fixture_is_marked(fixture.path()));

        std::fs::write(fixture.path().join("portable.flag"), "portable").unwrap();
        std::fs::create_dir_all(fixture.path().join("data")).unwrap();
        std::fs::write(
            fixture.path().join("data/.vpaste-memory-profile"),
            b"vpaste-memory-v1\n",
        )
        .unwrap();
        assert!(local_acceptance_fixture_is_marked(fixture.path()));

        std::fs::write(
            fixture.path().join("data/.vpaste-memory-profile"),
            b"not a fixture\n",
        )
        .unwrap();
        assert!(!local_acceptance_fixture_is_marked(fixture.path()));
    }
}

fn configure_local_acceptance_mode() -> Result<(), String> {
    let requested = std::env::args().any(|argument| argument == "--local-acceptance-no-capture");
    if !requested {
        return Ok(());
    }

    #[cfg(all(target_os = "windows", feature = "winui-acceptance"))]
    {
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let executable_dir = executable.parent().ok_or("missing executable directory")?;
        if !local_acceptance_fixture_is_marked(executable_dir) {
            return Err(
                "Local acceptance mode requires an explicitly marked portable fixture".into(),
            );
        }
        LOCAL_ACCEPTANCE_NO_CAPTURE.store(true, Ordering::SeqCst);
        return Ok(());
    }

    #[cfg(not(all(target_os = "windows", feature = "winui-acceptance")))]
    Err("Local acceptance mode is available only in the Windows acceptance build".into())
}

#[cfg(not(target_os = "windows"))]
fn show_startup_error(message: &str) {
    eprintln!("{message}");
}

fn memory_profile_active() -> bool {
    #[cfg(debug_assertions)]
    {
        memory_profile::directory().is_some()
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

fn application_context() -> tauri::Context<tauri::Wry> {
    let context = tauri::generate_context!();
    #[cfg(all(target_os = "windows", feature = "winui-rc"))]
    if context.config().identifier != "com.loxonl.vpaste"
        || context.package_info().name != "vPaste Internal RC"
        || context.package_info().version.to_string() != APP_VERSION
        || context.config().plugins.0.contains_key("updater")
    {
        eprintln!("WinUI RC requires its internal product label, version and offline update configuration.");
        std::process::exit(2);
    }
    context
}

fn main() {
    if std::env::args().any(|argument| argument == "--winui-build-info") {
        let info = serde_json::json!({
            "version": APP_VERSION,
            "winui": cfg!(all(target_os = "windows", feature = "winui")),
            "localAcceptance": cfg!(feature = "winui-acceptance"),
            "debug": cfg!(debug_assertions),
            "arch": std::env::consts::ARCH,
        });
        #[cfg(target_os = "windows")]
        let info = {
            if let Err(error) = main_panel_mode::configure() {
                eprintln!("{error}");
                std::process::exit(2);
            }
            let mut info = info;
            // Test renderer selection and DLL loading before starting Tauri or
            // creating a panel, so the diagnostic never touches app data.
            #[cfg(feature = "winui")]
            match main_panel_mode::initialize_winui_or_fallback(winui_panel::check_runtime) {
                Ok(main_panel_mode::WinUiStartupOutcome::FallbackToWebview { reason }) => {
                    info["fallbackReason"] = serde_json::json!(reason);
                }
                Ok(_) => {}
                Err(error) => {
                    eprintln!("{}", winui_explicit_startup_error_message(&error));
                    std::process::exit(1);
                }
            }
            let context = application_context();
            info["buildId"] = serde_json::json!(APP_VERSION);
            info["internalRc"] = serde_json::json!(main_panel_mode::WINDOWS_INTERNAL_RC);
            info["appIdentifier"] = serde_json::json!(context.config().identifier);
            info["appName"] = serde_json::json!(context.package_info().name);
            info["defaultMainUi"] = serde_json::json!(main_panel_mode::default_main_ui_name());
            info["updaterConfigured"] =
                serde_json::json!(context.config().plugins.0.contains_key("updater"));
            info["updateFeedEnabled"] = serde_json::json!(app_updater::update_feed_enabled());
            info["autostartSupported"] = serde_json::json!(!main_panel_mode::WINDOWS_INTERNAL_RC);
            if main_panel_mode::WINDOWS_INTERNAL_RC {
                info["internalProfileReady"] =
                    serde_json::json!(runtime_mode::portable_data_directory().is_ok());
            }
            info["updateRestart"] = serde_json::json!(startup_panel::is_update_restart(
                std::env::args_os(),
                APP_VERSION
            ));
            info["winuiDebug"] = serde_json::json!(cfg!(feature = "winui-debug"));
            info["mainUi"] = serde_json::json!(if main_panel_mode::winui() {
                "winui"
            } else {
                "webview"
            });
            info
        };
        println!("{info}");
        return;
    }
    if image_ocr::worker::run_if_requested() {
        return;
    }
    if let Err(error) = main_panel_mode::configure() {
        eprintln!("{error}");
        std::process::exit(2);
    }
    if let Err(error) = configure_local_acceptance_mode() {
        eprintln!("Local acceptance startup failed: {error}");
        std::process::exit(2);
    }
    #[cfg(debug_assertions)]
    match memory_profile::configure() {
        Ok(true) => return,
        Ok(false) => {}
        Err(error) => {
            eprintln!("Memory profile startup failed: {error}");
            std::process::exit(2);
        }
    }
    #[cfg(not(debug_assertions))]
    if std::env::args().any(|arg| arg == "--memory-profile-dir") {
        eprintln!("Isolated memory profiling requires a Debug build");
        std::process::exit(2);
    }
    #[cfg(target_os = "windows")]
    if windows_main_shortcut::run_if_requested() {
        return;
    }

    match maintenance::try_handle_maintenance_command() {
        Ok(true) => return,
        Ok(false) => {}
        Err(err) => {
            eprintln!("vPaste maintenance command failed: {err}");
            std::process::exit(1);
        }
    }
    let installer_exit_requested = maintenance::installer_exit_requested();
    if main_panel_mode::WINDOWS_INTERNAL_RC && installer_exit_requested {
        eprintln!("The internal portable RC does not accept installer exit requests.");
        std::process::exit(2);
    }
    let update_restart = startup_panel::is_update_restart(std::env::args_os(), APP_VERSION);

    if !memory_profile_active() {
        if let Err(err) = runtime_mode::configure_webview_data_directory() {
            let message = format!("vPaste portable mode could not start:\n\n{err}");
            show_startup_error(&message);
            std::process::exit(1);
        }
    }

    // The single-instance plugin may terminate this process before Tauri setup.
    // Refresh an opted-in portable path first so moving the folder still works.
    #[cfg(target_os = "windows")]
    if !main_panel_mode::WINDOWS_INTERNAL_RC
        && !memory_profile_active()
        && !local_acceptance_no_capture()
    {
        if let Err(err) = portable_autostart::reconcile_before_single_instance() {
            eprintln!("Failed to reconcile portable autostart before single-instance setup: {err}");
        }
    }

    // env_logger::Builder::new()
    //     .filter_level(LevelFilter::Info) // 设置全局最小日志级别为 Info
    //     .init();
    std::panic::set_hook(Box::new(|panic_info| {
        let timestamp = chrono::Utc::now().to_rfc3339();
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_string();
        let location = panic_info
            .location()
            .map(|loc| loc.to_string())
            .unwrap_or_else(|| "<unknown location>".to_string());
        let message = extract_panic_payload(panic_info.payload());
        let bt = backtrace::Backtrace::new();
        let entry = format!(
            "[{timestamp}] vPaste panic on thread `{thread_name}` at {location}: {message}\n{bt:?}\n\n"
        );
        // 使用 try_lock 避免主线程持锁期间 panic 死锁；若数据目录尚未就绪则退回临时目录留痕。
        let crash_root = GLOBAL_APP_DATA_DIR
            .try_lock()
            .ok()
            .and_then(|guard| guard.clone())
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("vPaste"));
        let _ = append_panic_crash_log(&crash_root, &entry);
        eprintln!("{entry}");
        error!("vpaste panic occurred on `{thread_name}` at {location}: {message}");
        error!("{bt:?}");
    }));

    let mut context = application_context();
    #[cfg(debug_assertions)]
    if memory_profile_active() {
        context.config_mut().build.dev_url = Some(memory_profile::dev_origin());
    }
    info!("running vPaste");
    let builder = tauri::Builder::default()
        .manage(auxiliary_windows::Readiness::default())
        .manage(release_changelog::ChangelogWindow::default())
        .manage(background_resources::BackgroundResources::default());
    #[cfg(target_os = "windows")]
    let builder = builder.plugin(ui_text_scale::plugin());
    let builder = if memory_profile_active() {
        builder
    } else {
        builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if maintenance::installer_exit_requested_for_args(&args) {
                app.exit(0);
                return;
            }
            if let Some(window) = app.get_webview_window("onboardingPermission") {
                let _ = auxiliary_windows::destroy(&window);
            }
            if let Err(error) = show_main_panel_for_app(app) {
                error!("Failed to show main panel on second instance launch: {error}");
            }
            if let Some(window) = app.get_webview_window("clipboard") {
                focus_clipboard_window(&window, "second instance launch");
            }
        }))
    };
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init());
    #[cfg(debug_assertions)]
    let builder = builder.manage(dev_memory::Monitor::default());
    #[cfg(not(any(
        all(target_os = "macos", feature = "mac-app-store"),
        all(target_os = "windows", feature = "winui-rc")
    )))]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let builder = if main_panel_mode::WINDOWS_INTERNAL_RC {
        builder
    } else {
        builder.plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(main_panel_mode::autostart_arguments()),
        ))
    };
    builder
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        let config = config::get();
                        let [main, queue, _] = shortcut_bindings(&config.shortcut_keys);
                        if main == Ok(Some(*shortcut)) {
                            toggle_clipboard_window(&app);
                        } else if queue == Ok(Some(*shortcut)) {
                            let request = PASTE_QUEUE_ACTIVATION
                                .lock()
                                .unwrap()
                                .toggle(paste_queue::is_active());
                            let app = app.clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(err) =
                                    apply_paste_queue_activation(&app, request).await
                                {
                                    paste_queue::set_error(None, err);
                                    paste_queue::emit_state(&app);
                                }
                            });
                        }
                    }
                })
                .build(),
        )
        .on_window_event(|window, event| {
            #[cfg(all(target_os = "windows", feature = "winui"))]
            if main_panel_mode::winui()
                && matches!(event, tauri::WindowEvent::ThemeChanged(_))
                && matches!(window.label(), "textEditor" | "clipboardPreview")
            {
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    apply_winui_auxiliary_frame(&webview);
                }
            }
            if window.label() == "clipboardPreview"
                && matches!(event, tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_))
            {
                if let Err(error) = browser_preview::follow_parent(window.app_handle()) {
                    log::warn!("Failed to follow preview content bounds: {error}");
                }
            }
            if window.label() == "config" && matches!(event,
                tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) | tauri::WindowEvent::ScaleFactorChanged { .. }) {
                if panel_size::settings_display_changed(window) {
                    let _ = window.emit("panel-size-display-changed", ());
                }
            }
            if window.label() == "config"
                && matches!(event, tauri::WindowEvent::Focused(false) | tauri::WindowEvent::Destroyed)
            {
                panel_size::cancel(window.app_handle());
                panel_transparency::cancel(window.app_handle());
            }
            if let tauri::WindowEvent::ScaleFactorChanged { scale_factor, .. } = event {
                if window.label() == "clipboard" {
                    media_resources::set_capture_scale_factor(*scale_factor);
                }
            }
            #[cfg(target_os = "windows")]
            if let tauri::WindowEvent::ScaleFactorChanged { scale_factor, .. } = event {
                if should_reapply_clipboard_size_after_scale_change(
                    window.label(),
                    CLIPBOARD_VISIBLE.load(Ordering::SeqCst),
                ) {
                    if let Some(webview_window) =
                        window.app_handle().get_webview_window(window.label())
                    {
                        reapply_clipboard_size_after_scale_change(&webview_window, *scale_factor);
                    }
                }
                if window.label() != "clipboard" && window.label() != "clipboardPreview"
                    && window.label() != browser_preview::LABEL
                    && ui_text_scale::current() > 1.0 && window.is_visible().unwrap_or(false)
                {
                    if let Some(webview_window) = window.app_handle().get_webview_window(window.label()) {
                        if let Err(error) = fit_content_window_to_work_area(&webview_window) {
                            error!("Failed to fit scaled window after DPI change: {error}");
                        }
                    }
                }
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == auxiliary_windows::WindowKind::Changelog.label() {
                    api.prevent_close();
                    if let Err(error) = release_changelog::close_requested(window) {
                        log::warn!("Could not close release notes: {error}");
                    }
                    return;
                }
                #[cfg(target_os = "windows")]
                if window.label() == "trayMenu" {
                    api.prevent_close();
                    let _ = window.hide();
                }
                if matches!(window.label(), "trayMenu" | "pasteFallbackNotice" | "devMemory" | "devTutorial") {
                    api.prevent_close();
                    #[cfg(target_os = "windows")]
                    if window.label() == "trayMenu" { return; }
                    #[cfg(all(debug_assertions, target_os = "windows", feature = "winui"))]
                    if window.label() == "devTutorial" && main_panel_mode::winui() {
                        let _ = close_dev_tutorial_window(window.app_handle().clone());
                        return;
                    }
                    #[cfg(debug_assertions)]
                    if window.label() == "devMemory" {
                        dev_memory::stop_monitoring_sync(window.app_handle());
                    }
                    let _ = auxiliary_windows::destroy_native(window);
                }
                if window.label() == "textEditor" {
                    api.prevent_close();
                    let _ = window.emit("text-editor-close-requested", ());
                }
                if window.label() == "pasteQueue" {
                    api.prevent_close();
                    #[cfg(target_os = "macos")]
                    {
                        let app = window.app_handle().clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(err) = set_paste_queue_active_impl(&app, false).await {
                                paste_queue::set_error(None, err);
                                paste_queue::emit_state(&app);
                            }
                        });
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        if let Err(err) = deactivate_paste_queue_window(window.app_handle()) {
                            paste_queue::set_error(None, err);
                        }
                        paste_queue::emit_state(window.app_handle());
                    }
                }
                if window.label() == "config" {
                    api.prevent_close();
                    let _ = close_config_window(window.app_handle().clone());
                }
                #[cfg(all(target_os = "windows", feature = "winui"))]
                if window.label() == "nativeOnboarding" {
                    api.prevent_close();
                    let _ = winui_panel::onboarding::close(window.app_handle());
                }
                if window.label() == "testRoom" {
                    api.prevent_close();
                    let _ = auxiliary_windows::destroy_native(window);
                }
                if matches!(window.label(), "clipboardPreview" | browser_preview::LABEL) {
                    api.prevent_close();
                    if window.label() == "clipboardPreview" && MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst) {
                        let _ = window.emit("preview-close-requested", ());
                    } else {
                        let _ = retain_preview_window(window.app_handle());
                        move_focus_to_clipboard(window.app_handle(), "preview close requested");
                    }
                }
                if window.label() == "tabEditor" {
                    api.prevent_close();
                    let _ = auxiliary_windows::destroy_native(window);
                    #[cfg(target_os = "macos")]
                    native_panel::tab_editor_closed(window.app_handle());
                }
                if window.label() == "emojiPicker" {
                    api.prevent_close();
                    let _ = auxiliary_windows::destroy_native(window);
                }
                if window.label() == "onboardingPermission" {
                    api.prevent_close();
                    let _ = auxiliary_windows::destroy_native(window);
                    restore_parent_after_permission_guide(window.app_handle());
                }
            }
            if let tauri::WindowEvent::Focused(focused) = event {
                #[cfg(target_os = "macos")]
                if *focused && matches!(window.label(), "clipboardPreview" | browser_preview::LABEL) {
                    // A focusable Tao window also becomes AppKit's main window.
                    // Keep the native panel's glass active without reclaiming key focus.
                    if let Ok(native) = window.ns_window() {
                        use cocoa::base::id;
                        use objc::{msg_send, sel, sel_impl};
                        // SAFETY: AppKit window event; Tauri owns this live NSWindow.
                        let number: isize = unsafe { msg_send![native as id, windowNumber] };
                        native_panel::preview::route(serde_json::json!({
                            "event":"preview-focused", "windowNumber":number
                        }));
                    }
                }
                #[cfg(debug_assertions)]
                if *focused && window.label() != "devMemory" {
                    if let Some(monitor) = window.app_handle().get_webview_window("devMemory") {
                        if monitor.is_visible().unwrap_or(false) {
                            let _ = dev_memory::keep_on_top(&monitor);
                        }
                    }
                }
                if window.label() == "textEditor" {
                    TEXT_EDITOR_FOCUSED.store(*focused, Ordering::SeqCst);
                }
            }
            if let tauri::WindowEvent::Focused(false) = event {
                if window.label() == "config" {
                    #[cfg(target_os = "windows")]
                    finish_windows_recording(window.app_handle());
                    handle_config_focus_lost(window.app_handle().clone());
                }
            }
            if let tauri::WindowEvent::Focused(false) = event {
                if matches!(window.label(), "clipboardPreview" | browser_preview::LABEL) {
                    handle_preview_focus_lost(window.app_handle().clone());
                }
            }
            if let tauri::WindowEvent::Focused(false) = event {
                if window.label() == "trayMenu" {
                    #[cfg(target_os = "windows")]
                    { let _ = window.hide(); }
                    #[cfg(not(target_os = "windows"))]
                    let _ = auxiliary_windows::destroy_native(window);
                }
            }
            if let tauri::WindowEvent::Focused(false) = event {
                if window.label() == "emojiPicker" {
                    let _ = auxiliary_windows::destroy_native(window);
                }
            }
            if let tauri::WindowEvent::Focused(false) = event {
                if window.label() == "clipboard"
                    && !memory_profile_active()
                    && CLIPBOARD_VISIBLE.load(Ordering::SeqCst)
                    && !clipboard_blur_hide_suppressed()
                {
                    handle_main_panel_focus_lost(window.app_handle().clone());
                }
            }
        })
        .setup(move |app| {
            if installer_exit_requested {
                app.handle().exit(0);
                return Ok(());
            }
            let default_app_data_dir: PathBuf = {
                #[cfg(debug_assertions)]
                if let Some(root) = memory_profile::directory() {
                    root.to_path_buf()
                } else {
                    app.path().app_local_data_dir().map_err(|err| {
                        let msg = format!("无法定位应用数据目录：{err}");
                        eprintln!("{msg}");
                        io::Error::new(io::ErrorKind::NotFound, msg)
                    })?
                }
                #[cfg(not(debug_assertions))]
                {
                    app.path().app_local_data_dir().map_err(|err| {
                        let msg = format!("无法定位应用数据目录：{err}");
                        eprintln!("{msg}");
                        io::Error::new(io::ErrorKind::NotFound, msg)
                    })?
                }
            };
            let app_local_data_dir = if memory_profile_active() {
                default_app_data_dir
            } else {
                runtime_mode::initialize(default_app_data_dir)
                    .map_err(|err| io::Error::new(io::ErrorKind::PermissionDenied, err))?
            };
            if !app_local_data_dir.exists() {
                if let Err(e) = fs::create_dir_all(&app_local_data_dir) {
                    let message = format!(
                        "无法创建应用数据目录 {}：{e}",
                        app_local_data_dir.display()
                    );
                    eprintln!("{message}");
                    if !local_acceptance_no_capture() && !memory_profile_active() {
                        show_startup_error(&message);
                    }
                    return Err(Box::new(e));
                }
            }
            let app_data_dir_str = app_local_data_dir.to_string_lossy().into_owned();
            *GLOBAL_APP_DATA_DIR
                .lock()
                .unwrap_or_else(|err| err.into_inner()) = Some(app_data_dir_str.clone());
            #[cfg(debug_assertions)]
            if memory_profile_active() {
                memory_profile::setup(app.handle()).map_err(|error| {
                    eprintln!("Isolated App setup failed: {error}");
                    io::Error::other(error)
                })?;
                if std::env::args().any(|argument| argument == "--changelog-preview") {
                    release_changelog::start(app.handle().clone());
                }
                #[cfg(target_os = "macos")]
                panel_size::layout_check::start(app.handle().clone());
                panel_animation::probe::start(app.handle().clone());
                return Ok(());
            }
            // 在数据目录就绪后第一时间容错注册日志插件，确保启动期全链路（DB/WinUI/托盘/索引）均可落盘日志。
            register_app_log_plugin(app.handle(), &app_local_data_dir);
            info!("app_path: {:?}", &app_data_dir_str);

            let config = config::get();
            #[cfg(not(target_os = "windows"))]
            let config = {
                let mut config = config;
                if runtime_mode::is_portable() && config.startup {
                    config.startup = false;
                    config::save(config.clone());
                }
                config
            };
            let storage_fallback_notice = match prepare_startup_history_storage(&app_data_dir_str) {
                Ok(notice) => notice,
                Err(err) => {
                    error!("Failed to prepare history storage directories at startup: {err}");
                    let handle = app.handle().clone();
                    app.dialog()
                        .message(format!(
                            "无法创建或访问 vPaste 历史存储目录：\n{err}\n\n请检查磁盘权限后重试，原数据未被修改。"
                        ))
                        .title("vPaste")
                        .kind(MessageDialogKind::Error)
                        .show(move |_| handle.exit(1));
                    return Ok(());
                }
            };
            // 先确保历史数据库初始化成功，再启动 WinUI / 托盘 / 自动更新，避免失败弹窗期间回调触碰未初始化的 db()。
            if let Err(err) = clipboard::db::try_init() {
                error!("Failed to open history database: {err}");
                let handle = app.handle().clone();
                app.dialog()
                    .message(format!("Cannot open vPaste history:\n{err}\nYour history files have been kept unchanged."))
                    .title("vPaste")
                    .kind(MessageDialogKind::Error)
                    .show(move |_| handle.exit(1));
                return Ok(());
            }

            #[cfg(all(target_os = "windows", feature = "winui"))]
            let mut winui_fallback_reason: Option<String> = None;
            #[cfg(all(target_os = "windows", feature = "winui"))]
            match main_panel_mode::initialize_winui_or_fallback(|| {
                winui_panel::initialize(app.handle().clone())
            }) {
                Ok(main_panel_mode::WinUiStartupOutcome::Webview) => {}
                Ok(main_panel_mode::WinUiStartupOutcome::WinUiReady) => {
                    info!("WinUI 3 main panel initialized; no main WebView will be created");
                }
                Ok(main_panel_mode::WinUiStartupOutcome::FallbackToWebview { reason }) => {
                    eprintln!("WinUI 3 unavailable ({reason}); falling back to WebView main panel.");
                    winui_fallback_reason = Some(reason);
                }
                Err(error) => {
                    let message = winui_explicit_startup_error_message(&error);
                    let _ = write_early_startup_diagnostic(&app_local_data_dir, &message);
                    report_explicit_winui_startup_error(&message);
                    std::process::exit(1);
                }
            }
            if !local_acceptance_no_capture() {
                app_updater::start_background_checks(app.handle().clone());
            }
            install_vpaste_tray(app.handle())?;
            #[cfg(target_os = "windows")]
            if !memory_profile_active() && !main_panel_mode::winui() {
                let tray_owner = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    // Readiness includes the first measured content resize.
                    // This stays hidden and never creates a main WebView.
                    if let Err(error) = auxiliary_windows::ensure(&tray_owner,
                        auxiliary_windows::WindowKind::TrayMenu).await {
                        log::warn!("Tray menu warmup failed: {error}");
                    }
                });
            }

            // Register user-facing entry points before heavier startup maintenance.
            #[cfg(target_os = "macos")]
            if let Err(err) = refresh_stored_autostart_from_system(app.handle()) {
                error!("Failed to refresh autostart status at startup: {}", err);
            }
            #[cfg(target_os = "windows")]
            if !main_panel_mode::WINDOWS_INTERNAL_RC
                && runtime_mode::is_portable()
                && !local_acceptance_no_capture()
            {
                if let Err(err) = portable_autostart::reconcile(config.startup) {
                    error!("Failed to reconcile portable autostart at startup: {}", err);
                }
            }
            #[cfg(not(target_os = "macos"))]
            if !runtime_mode::is_portable() && !local_acceptance_no_capture() {
                if let Err(err) = sync_autostart(app.handle(), config.startup) {
                    error!("Failed to sync autostart at startup: {}", err);
                }
            }
            if let Err(err) = sync_tray_visibility(app.handle(), config.display_tray_icon) {
                error!("Failed to sync tray visibility at startup: {}", err);
            }
            // 启动期索引重建/恢复移出 setup 主线程，避免大历史库升级索引时卡死窗口与托盘初始化。
            spawn_startup_search_index_maintenance();
            if !main_panel_mode::native() && !main_panel_mode::winui() {
                let _ = build_clipboard_window(app.handle())?;
            }
            #[cfg(target_os = "macos")]
            hide_macos_dock_icon();
            initialize_paste_queue_worker(app.handle());
            #[cfg(target_os = "macos")]
            observe_queue_wake();
            get_app_data_dir();
            let handle = app.handle().clone();
            if let Some(notice) = storage_fallback_notice {
                log::warn!("Startup history storage fallback active: {notice}");
                if !local_acceptance_no_capture() && !memory_profile_active() {
                    app.dialog()
                        .message(notice)
                        .title("vPaste")
                        .kind(MessageDialogKind::Warning)
                        .show(|_| {});
                }
            }
            if !local_acceptance_no_capture() {
                let [main, queue, plain] = shortcut_bindings(&config.shortcut_keys);
                if let Err(err) = plain {
                    error!("Invalid plain text shortcut: {err}");
                }
                for (label, binding) in [("main", main), ("paste queue", queue)] {
                    match binding.and_then(|key| register_main_window_shortcut(&handle, key)) {
                        Ok(info) if info.registered => info!("Registered {label} shortcut"),
                        Ok(info) if info.conflict => error!("Startup {label} shortcut conflict"),
                        Ok(_) => info!("No {label} shortcut configured"),
                        Err(err) => error!("Cannot register {label} shortcut: {err}"),
                    }
                }
            }
            #[cfg(all(target_os = "windows", feature = "winui"))]
            if main_panel_mode::winui() {
                winui_panel::push_initial_app_state(&handle);
            }
            #[cfg(all(target_os = "windows", feature = "winui"))]
            if let Some(reason) = winui_fallback_reason.as_deref() {
                log::warn!(
                    "WinUI 3 startup failed ({reason}); running in WebView fallback mode"
                );
                if !local_acceptance_no_capture() && !memory_profile_active() {
                    notify_winui_fallback(&handle, &config.multilingual);
                }
            }
            #[cfg(target_os = "windows")]
            if !local_acceptance_no_capture() {
                windows_paste_focus::initialize();
            }
            #[cfg(target_os = "windows")]
            windows_main_shortcut::log_status();
            let show_panel_on_startup = should_show_panel_on_startup(
                local_acceptance_no_capture(),
                cfg!(target_os = "macos"),
                main_panel_mode::explicit_winui(),
                update_restart,
            );
            std::thread::spawn(move || {
                if !config.onboarding_completed {
                    if let Err(err) = show_onboarding_window(&handle) {
                        error!("Failed to show onboarding window: {}", err);
                    }
                }

                if local_acceptance_no_capture() {
                    info!("Local acceptance mode: clipboard capture, startup reconciliation and updater checks are disabled");
                } else {
                    info!("Starting clipboard listener");
                    image_ocr::start(handle.clone());
                    #[cfg(target_os = "macos")]
                    listen::start(handle.clone());
                    #[cfg(target_os = "windows")]
                    listen::start(handle.clone());
                    info!("Clipboard listener started");
                }
                if config.onboarding_completed && show_panel_on_startup {
                    if let Err(err) = startup_panel::request_show(&handle) {
                        error!("Failed to show main panel after startup: {}", err);
                    }
                }
                if !local_acceptance_no_capture() {
                    release_changelog::start(handle.clone());
                    auto_cleanup::start(handle.clone());
                    std::thread::spawn(|| {
                        cleanup_runtime_caches();
                        cleanup_legacy_autostart_entries();
                    });
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            #[cfg(debug_assertions)]
            memory_profile::memory_profile_record,
            #[cfg(debug_assertions)]
            memory_profile::memory_profile_trim_cache,
            #[cfg(debug_assertions)]
            memory_profile::memory_profile_parking_state,
            open_dev_memory_window,
            close_dev_memory_window,
            close_dev_tutorial_window,
            update_dev_tutorial_filters,
            open_native_main_panel,
            get_dev_memory_report,
            set_dev_memory_monitoring,
            auxiliary_window_ready,
            close_config_window,
            panel_size::get_clipboard_panel_size_state,
            panel_size::reset_clipboard_panel_size,
            panel_size::begin_clipboard_size_preview,
            panel_size::update_clipboard_size_preview,
            panel_size::finish_clipboard_size_preview,
            panel_transparency::get_winui_panel_transparency_state,
            panel_transparency::begin_winui_panel_transparency_preview,
            panel_transparency::update_winui_panel_transparency_preview,
            panel_transparency::finish_winui_panel_transparency_preview,
            startup_panel::clipboard_window_ready,
            wait_for_clipboard_capture,
            copy,
            copy_history_item,
            copy_history_record,
            #[cfg(any(windows, target_os = "macos"))]
            image_ocr::models::ocr_model_status,
            #[cfg(any(windows, target_os = "macos"))]
            image_ocr::models::download_ocr_model,
            #[cfg(any(windows, target_os = "macos"))]
            image_ocr::models::cancel_ocr_model,
            #[cfg(any(windows, target_os = "macos"))]
            image_ocr::models::delete_ocr_model,
            image_ocr::get_image_ocr,
            image_ocr::recognize_image_text,
            show_image_text_window,
            history_item_action_info,
            native_drag_history_file,
            record_text_history,
            search,
            paste,
            get_paste_queue_state,
            set_paste_queue_menu_open,
            set_paste_queue_active,
            add_paste_queue_items,
            reorder_paste_queue,
            reverse_paste_queue,
            remove_paste_queue_item,
            clear_paste_queue,
            paste_queue_item,
            undo_paste_queue_consume,
            set_window_size,
            set_position,
            get_app_data_dir,
            get_storage_paths,
            export_history_archive,
            import_history_archive,
            estimate_storage_cleanup,
            estimate_auto_cleanup,
            cleanup_storage_history,
            list_language_packs,
            get_custom_tabs,
            save_custom_tabs,
            list_recent_app_sources,
            list_recent_app_source_options,
            refresh_link_previews,
            get_config,
            get_developer_mode,
            open_test_room_window,
            close_test_room_window,
            test_room::get_test_room_config,
            test_room::save_test_room_config,
            test_room::write_test_room_groups,
            test_room::copy_test_room_item_to_clipboard,
            test_room::cleanup_test_room_groups,
            test_room::cleanup_today_test_room_case_history,
            test_room::cleanup_test_room_history,
            test_room::run_test_room_case,
            test_room::open_test_room_office_fixtures,
            get_onboarding_permission_status,
            enable_onboarding_background_service,
            get_clipboard_history_paused,
            set_clipboard_history_paused,
            toggle_clipboard_history_paused,
            app_updater::get_update_state,
            app_updater::check_for_app_update,
            app_updater::prepare_app_update,
            app_updater::restart_and_install_app_update,
            app_updater::open_app_store_update,
            release_changelog::open_changelog_window,
            release_changelog::get_changelog,
            release_changelog::close_changelog_window,
            get_app_version,
            begin_main_shortcut_recording,
            end_main_shortcut_recording,
            check_main_shortcut_registration,
            begin_paste_queue_shortcut_recording,
            end_paste_queue_shortcut_recording,
            check_paste_queue_shortcut_registration,
            save_config,
            clear_history,
            simulate_cmd_c,
            finish_hide_clipboard_window,
            begin_hide_clipboard_window,
            hide_clipboard_if_inactive,
            set_clipboard_blur_hide_suppressed,
            set_onboarding_shortcut_demo_enabled,
            begin_onboarding,
            minimize_current_window,
            open_config_window,
            open_onboarding_window,
            open_onboarding_permission_window,
            hide_onboarding_permission_window,
            show_paste_fallback_notice,
            hide_paste_fallback_notice,
            restore_foreground_app,
            notify_onboarding_permission_status_changed,
            complete_onboarding,
            is_alt_key_pressed,
            is_quick_input_modifier_pressed,
            show_preview_window,
            pending_preview_item,
            commit_preview_window,
            dismiss_hover_preview_window,
            is_preview_window_visible,
            preview_navigate_selection,
            preview_pointer_changed,
            set_preview_pinned,
            hide_preview_window,
            resize_preview_image_window,
            prewarm_image_clipboard_cache,
            prewarm_image_preview_cache,
            browser_preview::sync_preview_browser,
            browser_preview::hide_preview_browser,
            show_main_panel,
            hide_tray_menu,
            resize_tray_menu,
            open_tab_editor_window,
            open_emoji_picker_window,
            hide_emoji_picker_window,
            hide_tab_editor_window,
            apply_custom_tabs_from_editor,
            quit_app,
            native_drag_file,
            capture_native_drag_preview,
            validate_file_item,
            file_preview_info,
            containing_folder_path,
            open_containing_folder,
            reveal_file_in_folder,
            open_url_in_browser,
            ensure_paste_accessibility_permission,
            check_paste_accessibility_permission,
            open_accessibility_settings,
            set_item_favorite,
            set_item_pin,
            get_tab_order,
            save_tab_order,
            reorder_tab,
            list_item_tags,
            create_item_tag,
            rename_item_tag,
            delete_item_tag,
            assign_item_tag,
            remove_item_tag,
            delete_clipboard_item,
            plain_text_content,
            plain_text_preview,
            open_text_editor_window,
            get_text_editor_document,
            save_clipboard_text,
            hide_text_editor_window,
            color_conversion_options,
            export_image_item,
            read_preview_text_file,
            resolve_history_media,
            read_history_rich_render,
            open_history_view,
            read_history_view_page,
            read_history_card_payloads,
            set_history_viewport,
            close_history_view,
            show_history_preview,
            history_file_preview_asset_path,
            history_image_card_preview_asset_path,
            history_image_metadata,
            history_image_dimensions,
            history_image_is_gif,
            history_file_data_url
        ])
        .build(context)
        .expect("build vpaste failed")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if matches!(&event, tauri::RunEvent::Resumed) {
                check_queue_tap(true);
            }
            if let tauri::RunEvent::ExitRequested { code, api, .. } = &event {
                // With no main WebView, the last auxiliary window can be Tauri's
                // last window. Closing it must not stop the clipboard service.
                // Explicit Quit/restart requests carry a code and still proceed.
                if main_panel_mode::keeps_background_alive(*code) {
                    api.prevent_exit();
                }
            }
            if matches!(&event, tauri::RunEvent::Exit) {
                image_ocr::stop();
                {
                    let (_activity, _storage) = (auto_cleanup::pause(), image_ocr::storage_guard());
                    discard_native_history_removal();
                }
                #[cfg(all(target_os = "windows", feature = "winui"))]
                if main_panel_mode::winui() {
                    winui_panel::shutdown();
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);

            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                if let Err(err) = show_main_panel_for_app(app) {
                    error!("Failed to show main panel on macOS reopen: {}", err);
                }
            }
        });
    #[cfg(target_os = "windows")]
    windows_main_shortcut::shutdown();
}
