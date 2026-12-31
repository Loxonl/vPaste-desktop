//! Windows WinUI 3 host. The XAML bridge is loaded on demand
//! so the ordinary WebView backend does not load Windows App SDK runtime.

use std::{
    ffi::{c_char, c_void, OsStr},
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    sync::{atomic::AtomicBool, Mutex, OnceLock},
};

use serde_json::json;
use tauri::{AppHandle, Emitter, Listener, Manager};

mod actions;
mod app_actions;
mod behavior;
pub(crate) mod bridge;
use bridge::response as response_bytes;
mod drag;
mod editor;
mod file_icons;
mod filters;
mod focus;
mod layout;
mod ocr;
pub(crate) mod onboarding;
mod presentation;
pub(crate) mod preview;
mod reader;
mod search;
mod tab_order;
pub(crate) mod tray;
// This projection has no AppKit dependency. Keep the macOS importer unchanged.
#[path = "native_panel/rich_text.rs"]
mod rich_text;

type PanelCall = unsafe extern "C" fn() -> i32;
type PanelWindowHandle = unsafe extern "C" fn() -> usize;
type PanelSetTheme = unsafe extern "C" fn(u32) -> i32;
type PanelSetLayout = unsafe extern "C" fn(*const layout::PanelLayout) -> i32;
type PanelGetLayout = unsafe extern "C" fn(*mut layout::PanelLayout) -> i32;
type PanelSetPreviewLayout = unsafe extern "C" fn(*const layout::PanelLayout) -> i32;
type PanelSizePreview = unsafe extern "C" fn(bool, bool) -> i32;
type PanelSetTransparency = unsafe extern "C" fn(u32) -> i32;
type PanelTransparencyPreview = unsafe extern "C" fn(bool, u32, bool) -> i32;
type PanelGetTransparencyCapabilities = unsafe extern "C" fn(*mut bool, *mut bool) -> i32;
type PanelSetLanguage = unsafe extern "C" fn(bool) -> i32;
type PanelShutdown = unsafe extern "C" fn();
type PanelRequest = unsafe extern "C" fn(*const u8, usize);
type PanelReceive = unsafe extern "C" fn(*const u8, usize);
type PanelSetBehavior = unsafe extern "C" fn(*const u8, usize) -> i32;
type PanelSetClickMode = unsafe extern "C" fn(bool) -> i32;
type PanelSetCaptureHidden = unsafe extern "C" fn(bool) -> i32;
type PanelSetQueueView = unsafe extern "C" fn(bool) -> i32;
type PanelSetDiagnosticsLogPath = unsafe extern "C" fn(*const u16) -> i32;
type PanelUiThreadDetached = unsafe extern "C" fn() -> bool;
type PanelInitialize = unsafe extern "C" fn(extern "C" fn(bool), PanelRequest, bool, bool) -> i32;
type BootstrapInitialize = unsafe extern "system" fn(u32, *const u16, u64, u32) -> i32;
type BootstrapShutdown = unsafe extern "system" fn();

struct PanelApi {
    _module: LoadedModule,
    initialize: PanelInitialize,
    show: PanelCall,
    toggle: PanelCall,
    hide: PanelCall,
    refresh: PanelCall,
    receive: PanelReceive,
    set_theme: PanelSetTheme,
    set_layout: PanelSetLayout,
    get_layout: PanelGetLayout,
    set_preview_layout: PanelSetPreviewLayout,
    size_preview: PanelSizePreview,
    set_transparency: PanelSetTransparency,
    transparency_preview: PanelTransparencyPreview,
    get_transparency_capabilities: PanelGetTransparencyCapabilities,
    set_language: PanelSetLanguage,
    set_click_mode: PanelSetClickMode,
    set_behavior: PanelSetBehavior,
    set_capture_hidden: PanelSetCaptureHidden,
    set_queue_view: PanelSetQueueView,
    hide_for_queue_paste: PanelCall,
    refresh_tags: PanelCall,
    window_handle: PanelWindowHandle,
    reader_handle: PanelWindowHandle,
    queue_handle: Option<PanelWindowHandle>,
    focus_history: PanelCall,
    set_diagnostics_log_path: Option<PanelSetDiagnosticsLogPath>,
    ui_thread_detached: Option<PanelUiThreadDetached>,
    shutdown: PanelShutdown,
}

struct BootstrapApi {
    _module: LoadedModule,
    shutdown: BootstrapShutdown,
    skip_shutdown: AtomicBool,
}

impl Drop for BootstrapApi {
    fn drop(&mut self) {
        if self
            .skip_shutdown
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        // SAFETY: the bootstrap is initialized and its module is still loaded.
        unsafe { (self.shutdown)() };
    }
}

struct NativeLibraries {
    // Drop the panel module before disconnecting the runtime dependency.
    panel: PanelApi,
    bootstrap: BootstrapApi,
}

static NATIVE_LIBRARIES: OnceLock<Result<NativeLibraries, String>> = OnceLock::new();
static NATIVE_SHUTDOWN_DONE: AtomicBool = AtomicBool::new(false);
static INITIALIZE_TIMED_OUT: AtomicBool = AtomicBool::new(false);
const HRESULT_ERROR_TIMEOUT: i32 = 0x8007_05B4_u32 as i32;
static APP: OnceLock<AppHandle> = OnceLock::new();
static MAIN_THREAD_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const WINUI_HISTORY_REMOVAL: &str = "winui-history-removal";
static ACTION_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static DRAG_ACTIVE: AtomicBool = AtomicBool::new(false);
static MODAL_ACTIVE: AtomicBool = AtomicBool::new(false);
#[cfg(debug_assertions)]
static TUNER_LOCK_ACTIVE: AtomicBool = AtomicBool::new(false);
static SIZE_PREVIEW: Mutex<Option<SizePreviewSnapshot>> = Mutex::new(None);

// 锁定与 WindowsAppSDK 2.6.5 构建一致的运行时版本下限 (2.6.5.0 = 0x0002_0006_0005_0000)。
const RUNTIME_MAJOR_MINOR: u32 = 0x0002_0006;
const RUNTIME_MIN_VERSION: u64 = package_version(2, 6, 5, 0);

const fn package_version(major: u16, minor: u16, build: u16, revision: u16) -> u64 {
    ((major as u64) << 48) | ((minor as u64) << 32) | ((build as u64) << 16) | (revision as u64)
}

fn format_bootstrap_error(error: &str) -> String {
    format!(
        "{error}. Windows App Runtime 2.6.5 (x64) or newer compatible 2.6 runtime is missing or incompatible. Install Windows App Runtime 2.6.5 (x64) and restart vPaste, or launch with --main-ui=webview."
    )
}

/// Owns the module reference returned by LoadLibraryW.
struct LoadedModule(usize);

impl LoadedModule {
    fn as_ptr(&self) -> *mut c_void {
        self.0 as *mut c_void
    }
}

impl Drop for LoadedModule {
    fn drop(&mut self) {
        // SAFETY: this reference came from a successful LoadLibraryW call.
        unsafe { FreeLibrary(self.as_ptr()) };
    }
}

#[derive(Clone, Copy)]
struct SizePreviewSnapshot {
    layout: layout::PanelLayout,
    was_visible: bool,
}

pub(crate) fn modal_active() -> bool {
    MODAL_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) fn dragging() -> bool {
    DRAG_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
}

pub(super) fn tuner_lock_active() -> bool {
    #[cfg(debug_assertions)]
    {
        crate::get_developer_mode() && TUNER_LOCK_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(file_name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

fn wide_null(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn runtime_directory() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let directory = executable
        .parent()
        .ok_or_else(|| "vPaste executable has no parent directory".to_string())?
        .to_path_buf();
    // Cargo's native smoke test runs from debug/deps; build.rs copies the DLLs
    // beside the normal executable one directory above it.
    #[cfg(test)]
    if directory.ends_with("deps") {
        return directory
            .parent()
            .map(PathBuf::from)
            .ok_or_else(|| "native test has no profile output directory".to_string());
    }
    Ok(directory)
}

fn load_bootstrap() -> Result<BootstrapApi, String> {
    let directory = runtime_directory()?;
    let library_path = directory.join("Microsoft.WindowsAppRuntime.Bootstrap.dll");
    let library_name = wide_null(library_path.as_os_str());
    // SAFETY: the path is a NUL-terminated UTF-16 string valid through the call.
    let module = unsafe { LoadLibraryW(library_name.as_ptr()) };
    if module.is_null() {
        return Err(format!(
            "failed to load Windows App SDK bootstrap {}: {}",
            library_path.display(),
            std::io::Error::last_os_error()
        ));
    }
    let module = LoadedModule(module as usize);
    // SAFETY: export names are NUL-terminated ASCII strings.
    let initialize = unsafe {
        GetProcAddress(
            module.as_ptr(),
            b"MddBootstrapInitialize2\0".as_ptr().cast(),
        )
    };
    let shutdown =
        unsafe { GetProcAddress(module.as_ptr(), b"MddBootstrapShutdown\0".as_ptr().cast()) };
    if initialize.is_null() || shutdown.is_null() {
        return Err("Windows App SDK bootstrap exports are missing".into());
    }
    // SAFETY: signatures match MddBootstrapInitialize2 and MddBootstrapShutdown.
    let initialize: BootstrapInitialize = unsafe { std::mem::transmute(initialize) };
    let shutdown: BootstrapShutdown = unsafe { std::mem::transmute(shutdown) };
    // Bind to compatible 2.6 runtime with minimum version floor 2.6.5.0.
    check_hresult("runtime initialization", unsafe {
        initialize(
            RUNTIME_MAJOR_MINOR,
            std::ptr::null(),
            RUNTIME_MIN_VERSION,
            0,
        )
    })
    .map_err(|error| {
        let mut message = format_bootstrap_error(&error);
        if directory.join("Install-WinUiRuntime.ps1").is_file() {
            message.push_str(" This portable bundle includes Install-WinUiRuntime.ps1.");
        }
        message
    })?;
    Ok(BootstrapApi {
        _module: module,
        shutdown,
        skip_shutdown: AtomicBool::new(false),
    })
}

fn load_panel_api() -> Result<PanelApi, String> {
    let library_path = runtime_directory()?.join("VPasteWinUiPanel.dll");
    let library_name = wide_null(library_path.as_os_str());

    // SAFETY: `library_name` is NUL-terminated and remains valid for the call.
    let raw_module = unsafe { LoadLibraryW(library_name.as_ptr()) };
    if raw_module.is_null() {
        return Err(format!(
            "failed to load WinUI panel library {} (Windows error {})",
            library_path.display(),
            std::io::Error::last_os_error()
        ));
    }
    let guard = LoadedModule(raw_module as usize);
    let module = guard.as_ptr();

    // SAFETY: the version export has a no-argument C ABI and no UI side effects.
    let version =
        unsafe { GetProcAddress(module, b"vpaste_winui_protocol_version\0".as_ptr().cast()) };
    if version.is_null() {
        return Err("WinUI bridge version is missing; rebuild the native app".into());
    }
    let version: unsafe extern "C" fn() -> u32 = unsafe { std::mem::transmute(version) };
    bridge::check_version(unsafe { version() })?;

    // SAFETY: every symbol below has the matching no-argument C ABI declared
    // in WinUiPanel.cpp and the API owns the module reference.
    unsafe fn symbol(module: *mut c_void, name: &'static [u8]) -> Result<PanelCall, String> {
        // SAFETY: symbol names are NUL-terminated byte strings.
        let address = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
        if address.is_null() {
            return Err(format!("WinUI panel export {} is missing", name[0] as char));
        }
        // SAFETY: the exported function uses the `PanelCall` signature.
        Ok(unsafe { std::mem::transmute::<*mut c_void, PanelCall>(address) })
    }
    unsafe fn shutdown_symbol(module: *mut c_void) -> Result<PanelShutdown, String> {
        // SAFETY: the symbol name is NUL-terminated.
        let address = unsafe { GetProcAddress(module, b"vpaste_winui_shutdown\0".as_ptr().cast()) };
        if address.is_null() {
            return Err("WinUI panel shutdown export is missing".into());
        }
        // SAFETY: the exported function has the matching no-argument C ABI.
        Ok(unsafe { std::mem::transmute::<*mut c_void, PanelShutdown>(address) })
    }
    unsafe fn initialize_symbol(module: *mut c_void) -> Result<PanelInitialize, String> {
        // SAFETY: the symbol name is NUL-terminated.
        let address =
            unsafe { GetProcAddress(module, b"vpaste_winui_initialize\0".as_ptr().cast()) };
        if address.is_null() {
            return Err("WinUI panel initialization export is missing".into());
        }
        // SAFETY: the export takes C callbacks for visibility and text reversal.
        Ok(unsafe { std::mem::transmute::<*mut c_void, PanelInitialize>(address) })
    }
    unsafe fn receive_symbol(module: *mut c_void) -> Result<PanelReceive, String> {
        let address = unsafe { GetProcAddress(module, b"vpaste_winui_receive\0".as_ptr().cast()) };
        if address.is_null() {
            return Err("WinUI panel response export is missing".into());
        }
        // SAFETY: the export copies the borrowed response bytes before returning.
        Ok(unsafe { std::mem::transmute::<*mut c_void, PanelReceive>(address) })
    }
    unsafe fn set_theme_symbol(module: *mut c_void) -> Result<PanelSetTheme, String> {
        let address =
            unsafe { GetProcAddress(module, b"vpaste_winui_set_theme\0".as_ptr().cast()) };
        if address.is_null() {
            return Err("WinUI panel theme export is missing".into());
        }
        // SAFETY: the export accepts the documented theme enum value.
        Ok(unsafe { std::mem::transmute::<*mut c_void, PanelSetTheme>(address) })
    }
    unsafe fn set_language_symbol(module: *mut c_void) -> Result<PanelSetLanguage, String> {
        let address =
            unsafe { GetProcAddress(module, b"vpaste_winui_set_language\0".as_ptr().cast()) };
        if address.is_null() {
            return Err("WinUI panel language export is missing".into());
        }
        // SAFETY: the export accepts the documented English-language flag.
        Ok(unsafe { std::mem::transmute::<*mut c_void, PanelSetLanguage>(address) })
    }
    unsafe fn set_click_mode_symbol(module: *mut c_void) -> Result<PanelSetClickMode, String> {
        let address =
            unsafe { GetProcAddress(module, b"vpaste_winui_set_click_mode\0".as_ptr().cast()) };
        if address.is_null() {
            return Err("WinUI panel click-mode export is missing".into());
        }
        // SAFETY: the export accepts the documented single-click mode flag.
        Ok(unsafe { std::mem::transmute::<*mut c_void, PanelSetClickMode>(address) })
    }
    unsafe fn set_queue_view_symbol(module: *mut c_void) -> Result<PanelSetQueueView, String> {
        let address =
            unsafe { GetProcAddress(module, b"vpaste_winui_set_queue_view\0".as_ptr().cast()) };
        if address.is_null() {
            return Err("WinUI panel queue-view export is missing".into());
        }
        // SAFETY: the exported function accepts the queue-view visibility flag.
        Ok(unsafe { std::mem::transmute::<*mut c_void, PanelSetQueueView>(address) })
    }
    // SAFETY: the matching C++ export snapshots an HWND as uintptr_t.
    let window_handle =
        unsafe { GetProcAddress(module, b"vpaste_winui_window_handle\0".as_ptr().cast()) };
    if window_handle.is_null() {
        return Err("WinUI window-handle export is missing".into());
    }
    // SAFETY: matching export reads only the native reader's atomic HWND.
    let reader_handle =
        unsafe { GetProcAddress(module, b"vpaste_winui_reader_handle\0".as_ptr().cast()) };
    if reader_handle.is_null() {
        return Err("WinUI reader-handle export is missing".into());
    }
    // SAFETY: the export takes a borrowed repr(C) PanelLayout and returns HRESULT.
    let set_layout =
        unsafe { GetProcAddress(module, b"vpaste_winui_set_layout\0".as_ptr().cast()) };
    if set_layout.is_null() {
        return Err("WinUI docking-layout export is missing".into());
    }
    // SAFETY: the matching export synchronously fills a caller-owned repr(C) layout.
    let get_layout =
        unsafe { GetProcAddress(module, b"vpaste_winui_get_layout\0".as_ptr().cast()) };
    if get_layout.is_null() {
        return Err("WinUI stable-layout export is missing; rebuild the native app".into());
    }
    // SAFETY: the export borrows a repr(C) preview layout for the synchronous STA message.
    let set_preview_layout =
        unsafe { GetProcAddress(module, b"vpaste_winui_set_preview_layout\0".as_ptr().cast()) };
    if set_preview_layout.is_null() {
        return Err("WinUI preview-layout export is missing; rebuild the native app".into());
    }
    let size_preview =
        unsafe { GetProcAddress(module, b"vpaste_winui_size_preview\0".as_ptr().cast()) };
    if size_preview.is_null() {
        return Err("WinUI size-preview export is missing; rebuild the native app".into());
    }
    let set_transparency =
        unsafe { GetProcAddress(module, b"vpaste_winui_set_transparency\0".as_ptr().cast()) };
    if set_transparency.is_null() {
        return Err("WinUI transparency export is missing; rebuild the native app".into());
    }
    let transparency_preview = unsafe {
        GetProcAddress(
            module,
            b"vpaste_winui_transparency_preview\0".as_ptr().cast(),
        )
    };
    if transparency_preview.is_null() {
        return Err("WinUI transparency-preview export is missing; rebuild the native app".into());
    }
    let get_transparency_capabilities = unsafe {
        GetProcAddress(
            module,
            b"vpaste_winui_get_transparency_capabilities\0"
                .as_ptr()
                .cast(),
        )
    };
    if get_transparency_capabilities.is_null() {
        return Err(
            "WinUI transparency-capabilities export is missing; rebuild the native app".into(),
        );
    }
    // SAFETY: the symbol name is NUL-terminated; the module stays loaded.
    let set_behavior =
        unsafe { GetProcAddress(module, b"vpaste_winui_set_behavior\0".as_ptr().cast()) };
    if set_behavior.is_null() {
        return Err("WinUI behavior export is missing".into());
    }
    // SAFETY: the symbol name is NUL-terminated; the module stays loaded.
    let set_capture_hidden =
        unsafe { GetProcAddress(module, b"vpaste_winui_set_capture_hidden\0".as_ptr().cast()) };
    if set_capture_hidden.is_null() {
        return Err("WinUI capture-setting export is missing".into());
    }
    // 队列窗口句柄导出为可选绑定，保持与既有协议版本 8 兼容。
    let queue_handle =
        unsafe { GetProcAddress(module, b"vpaste_winui_queue_handle\0".as_ptr().cast()) };
    let queue_handle = if queue_handle.is_null() {
        None
    } else {
        // SAFETY: 导出函数仅原子读取队列窗口 HWND 快照，无参数、无副作用。
        Some(unsafe { std::mem::transmute::<*mut c_void, PanelWindowHandle>(queue_handle) })
    };
    // 诊断日志路径导出为可选绑定，保持与既有协议版本 8 兼容。
    let set_diagnostics_log_path = unsafe {
        GetProcAddress(
            module,
            b"vpaste_winui_set_diagnostics_log_path\0".as_ptr().cast(),
        )
    };
    let set_diagnostics_log_path = if set_diagnostics_log_path.is_null() {
        None
    } else {
        // SAFETY: 导出函数签名接收只读 NUL 结尾 UTF-16 路径并返回 HRESULT。
        Some(unsafe {
            std::mem::transmute::<*mut c_void, PanelSetDiagnosticsLogPath>(set_diagnostics_log_path)
        })
    };
    // 可选导出：查询 UI 线程是否因超时卡死已被 detach，保持既有协议版本兼容。
    let ui_thread_detached =
        unsafe { GetProcAddress(module, b"vpaste_winui_ui_thread_detached\0".as_ptr().cast()) };
    let ui_thread_detached = if ui_thread_detached.is_null() {
        None
    } else {
        // SAFETY: 导出函数无参数、仅原子读取布尔标志。
        Some(unsafe {
            std::mem::transmute::<*mut c_void, PanelUiThreadDetached>(ui_thread_detached)
        })
    };
    Ok(PanelApi {
        initialize: unsafe { initialize_symbol(module)? },
        show: unsafe { symbol(module, b"vpaste_winui_show\0")? },
        toggle: unsafe { symbol(module, b"vpaste_winui_toggle\0")? },
        hide: unsafe { symbol(module, b"vpaste_winui_hide\0")? },
        refresh: unsafe { symbol(module, b"vpaste_winui_refresh\0")? },
        receive: unsafe { receive_symbol(module)? },
        set_theme: unsafe { set_theme_symbol(module)? },
        set_layout: unsafe { std::mem::transmute::<*mut c_void, PanelSetLayout>(set_layout) },
        get_layout: unsafe { std::mem::transmute::<*mut c_void, PanelGetLayout>(get_layout) },
        set_preview_layout: unsafe {
            std::mem::transmute::<*mut c_void, PanelSetPreviewLayout>(set_preview_layout)
        },
        size_preview: unsafe { std::mem::transmute::<*mut c_void, PanelSizePreview>(size_preview) },
        set_transparency: unsafe {
            std::mem::transmute::<*mut c_void, PanelSetTransparency>(set_transparency)
        },
        transparency_preview: unsafe {
            std::mem::transmute::<*mut c_void, PanelTransparencyPreview>(transparency_preview)
        },
        get_transparency_capabilities: unsafe {
            std::mem::transmute::<*mut c_void, PanelGetTransparencyCapabilities>(
                get_transparency_capabilities,
            )
        },
        set_language: unsafe { set_language_symbol(module)? },
        set_click_mode: unsafe { set_click_mode_symbol(module)? },
        // SAFETY: matches the synchronous byte-buffer C ABI in WinUiPanel.cpp.
        set_behavior: unsafe { std::mem::transmute::<*mut c_void, PanelSetBehavior>(set_behavior) },
        // SAFETY: the export accepts the documented capture setting flag.
        set_capture_hidden: unsafe {
            std::mem::transmute::<*mut c_void, PanelSetCaptureHidden>(set_capture_hidden)
        },
        set_queue_view: unsafe { set_queue_view_symbol(module)? },
        hide_for_queue_paste: unsafe { symbol(module, b"vpaste_winui_hide_for_queue_paste\0")? },
        refresh_tags: unsafe { symbol(module, b"vpaste_winui_refresh_tags\0")? },
        window_handle: unsafe {
            std::mem::transmute::<*mut c_void, PanelWindowHandle>(window_handle)
        },
        reader_handle: unsafe {
            std::mem::transmute::<*mut c_void, PanelWindowHandle>(reader_handle)
        },
        queue_handle,
        focus_history: unsafe { symbol(module, b"vpaste_winui_focus_history\0")? },
        set_diagnostics_log_path,
        ui_thread_detached,
        shutdown: unsafe { shutdown_symbol(module)? },
        _module: guard,
    })
}

fn load_native_libraries() -> Result<NativeLibraries, String> {
    let bootstrap = load_bootstrap()?;
    let panel = load_panel_api()?;
    Ok(NativeLibraries { panel, bootstrap })
}

fn api() -> Result<&'static PanelApi, String> {
    if NATIVE_SHUTDOWN_DONE.load(std::sync::atomic::Ordering::Acquire) {
        return Err("The WinUI panel has shut down".into());
    }
    NATIVE_LIBRARIES
        .get()
        .ok_or_else(|| "The WinUI panel has not started".to_string())?
        .as_ref()
        .map(|libraries| &libraries.panel)
        .map_err(Clone::clone)
}

pub(crate) fn check_runtime() -> Result<(), String> {
    let _libraries = load_native_libraries()?;
    Ok(())
}

fn check_hresult(operation: &str, result: i32) -> Result<(), String> {
    if result >= 0 {
        Ok(())
    } else {
        Err(format!(
            "WinUI {operation} failed (HRESULT 0x{:08X})",
            result as u32
        ))
    }
}

/// Initializes Windows App SDK and starts the island's dedicated STA UI thread.
/// 先完成原生运行时与面板初始化，再注册 Tauri 事件监听器；若中途失败则立即清理，
/// 确保默认回退到 WebView 后不会残留半初始化句柄或无效事件监听。
pub(crate) fn initialize(app: AppHandle) -> Result<(), String> {
    MAIN_THREAD_ID.store(current_thread_id(), std::sync::atomic::Ordering::Release);
    let language = crate::config::get().multilingual;
    let english = crate::config::resolve_language(&language) != "Chinese";
    let single_click_paste =
        crate::config::get().mouse_paste_mode == crate::config::MousePasteMode::Single;
    let diagnostics_log_path =
        crate::winui_diagnostics_log_path(std::path::Path::new(&crate::get_app_data_dir()));
    if let Err(error) =
        initialize_native_with_diagnostics(english, single_click_paste, Some(&diagnostics_log_path))
            .and_then(|()| apply_language())
            .and_then(|()| apply_behavior())
            .and_then(|()| apply_transparency())
            .and_then(|()| layout::before_show(&app))
    {
        shutdown();
        return Err(error);
    }
    // Before the first show. The panel still works without it, so a failure is only logged.
    if let Err(error) = set_capture_hidden(crate::config::get().hide_in_screen_capture) {
        log::warn!("Failed to apply the capture setting to the WinUI windows: {error}");
    }
    let _ = APP.set(app.clone());
    app.listen_any("listen_new_clipboard", |event| {
        // The native panel reconciles its own removals after draining the FIFO.
        if serde_json::from_str::<&str>(event.payload()).ok() != Some(WINUI_HISTORY_REMOVAL) {
            refresh();
        }
    });
    // Resource notifications may explicitly target the clipboard WebView,
    // which does not exist in this backend.
    app.listen_any("clipboard-resources-updated", |_| refresh());
    app.listen_any("clipboard-item-edited", move |event| {
        if let Ok(payload) = serde_json::from_str::<serde_json::Value>(event.payload()) {
            send_response(0, "clipboardItemEdited", Ok(payload));
        }
        refresh();
    });
    app.listen_any("image-ocr-updated", move |_| {
        send_response(0, "imageOcrUpdated", Ok(json!({})));
        if crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst) {
            refresh();
        }
    });
    app.listen_any("ocr-model-progress", move |event| {
        if let Ok(progress) = serde_json::from_str::<serde_json::Value>(event.payload()) {
            send_response(0, "nativeOcrModelProgress", Ok(progress));
        }
    });
    app.listen_any("ocr-engine-changed", move |event| {
        if let Ok(engine) = serde_json::from_str::<serde_json::Value>(event.payload()) {
            send_response(
                0,
                "nativeOcrEngineChanged",
                Ok(json!({
                    "engine": engine,
                    "localSupported": crate::image_ocr::models::supported(),
                    "hintDismissed": crate::config::get().ocr_upgrade_hint_dismissed,
                })),
            );
        }
    });
    app.listen_any("ocr-upgrade-hint-dismissed", move |_| {
        send_response(
            0,
            "nativeOcrHintDismissed",
            Ok(json!({"hintDismissed": true})),
        );
    });
    // 后端所有 history-reset 均通过全局 app.emit 广播，沿用 app.listen 以匹配呈现契约
    app.listen("history-reset", move |_| {
        preview::owner_hidden();
        send_response(0, "historyReset", Ok(json!({})));
    });
    app.listen_any("custom-tabs-changed", move |_| {
        send_response(0, "filtersChanged", Ok(json!({})));
    });
    app.listen_any("item-tags-changed", move |_| {
        refresh_tags();
    });
    app.listen_any("clipboard-item-pinned", move |event| {
        let from_winui = serde_json::from_str::<serde_json::Value>(event.payload())
            .ok()
            .and_then(|value| {
                value
                    .get("source")
                    .and_then(|s| s.as_str())
                    .map(str::to_string)
            })
            .as_deref()
            == Some("winui");
        if !from_winui {
            refresh();
        }
    });
    app.listen_any("tab-order-changed", move |event| {
        if let Ok(order) = serde_json::from_str::<serde_json::Value>(event.payload()) {
            send_response(0, "tabOrderChanged", Ok(order));
        }
    });
    app.listen_any("paste-queue-state-changed", move |_event| {
        if let Ok(state) = crate::paste_queue::winui_state_value() {
            send_response(0, "queueStateUpdate", Ok(state));
        }
    });
    app.listen_any("app-update-state-changed", move |event| {
        if let Ok(state) = serde_json::from_str::<serde_json::Value>(event.payload()) {
            send_response(0, "updateStateChanged", Ok(state));
        }
        if let Some(app) = APP.get() {
            tray::refresh(app);
        }
    });
    app.listen_any("clipboard-history-pause-changed", move |_| {
        if let Some(app) = APP.get() {
            tray::refresh(app);
        }
    });
    app.listen_any("clipboard-capture-rejected", move |_| {
        send_response(0, "captureRejected", Ok(json!({})));
    });
    app.listen_any("clipboard-behavior-config-changed", move |_| {
        if let Some(app) = APP.get() {
            app.state::<crate::background_resources::BackgroundResources>()
                .update_link_preview_preference(crate::config::get().link_auto_preview);
        }
        app_actions::reset_preview();
        if let Err(error) = apply_behavior() {
            log::error!("Failed to update WinUI input preferences: {error}");
        }
        if let Err(error) = apply_theme() {
            log::debug!("WinUI theme update deferred: {error}");
        }
        if let Err(error) = apply_transparency() {
            log::debug!("WinUI transparency update deferred: {error}");
        }
        if let Err(error) = apply_click_mode() {
            log::debug!("WinUI click-mode update deferred: {error}");
        }
        if let Some(app) = APP.get() {
            tray::refresh(app);
            let owned = app.clone();
            if let Err(error) = app.run_on_main_thread(move || {
                if let Err(error) = layout::refresh(&owned) {
                    log::error!("Failed to update WinUI panel layout: {error}");
                }
            }) {
                log::error!("Failed to schedule WinUI panel layout: {error}");
            }
        }
        refresh();
    });
    app.listen_any("language-changed", move |_| {
        app_actions::reset_preview();
        if let Err(error) = apply_language() {
            log::debug!("WinUI language update deferred: {error}");
        }
        if let Some(app) = APP.get() {
            let language = crate::language::native_code(&crate::config::get().multilingual);
            onboarding::refresh_language(app, language);
            tray::refresh(app);
        }
    });
    // CreatePanel() 在 initialize_native_with_diagnostics 返回前发出的 appState 请求
    // 会因 APP 尚未就绪被丢弃；此处在 APP 与监听注册完成后主动推送一次权威初始快照。
    push_initial_app_state(&app);
    Ok(())
}

/// 主动向 WinUI 原生面板推送一次权威 appState 快照，供 initialize 及日志插件就绪后同步。
pub(crate) fn push_initial_app_state(app: &AppHandle) {
    match app_actions::snapshot(app.clone()) {
        Ok(state) => {
            let developer_mode = state
                .get("developerMode")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            send_response(0, "appState", Ok(state));
            log::info!("WinUI initial appState pushed: developer_mode={developer_mode}");
        }
        Err(error) => {
            log::warn!("Failed to build initial WinUI appState snapshot: {error}");
        }
    }
}

fn configure_diagnostics_log_path(panel: &PanelApi, log_path: &std::path::Path) {
    let Some(set_path) = panel.set_diagnostics_log_path else {
        return;
    };
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let wide = wide_null(log_path.as_os_str());
    // SAFETY: wide 为 NUL 结尾的 UTF-16 路径字符串，调用期间保持有效，DLL 会同步拷贝路径。
    let _ = unsafe { set_path(wide.as_ptr()) };
}

fn initialize_native_with_diagnostics(
    english: bool,
    single_click_paste: bool,
    diagnostics_log_path: Option<&std::path::Path>,
) -> Result<(), String> {
    let _ = NATIVE_LIBRARIES.get_or_init(load_native_libraries);
    let panel = api()?;
    if let Some(path) = diagnostics_log_path {
        configure_diagnostics_log_path(panel, path);
    }
    // SAFETY: the native side stores these process-lifetime callbacks and calls
    // them from its UI thread with valid arguments. The callback never waits
    // for database work; it schedules that work on the shared Tokio runtime.
    let hr = unsafe {
        (panel.initialize)(
            visibility_changed,
            panel_request,
            english,
            single_click_paste,
        )
    };
    if hr == HRESULT_ERROR_TIMEOUT {
        INITIALIZE_TIMED_OUT.store(true, std::sync::atomic::Ordering::Release);
    }
    check_hresult("initialization", hr)
}

#[cfg(test)]
fn initialize_native(english: bool, single_click_paste: bool) -> Result<(), String> {
    initialize_native_with_diagnostics(english, single_click_paste, None)
}

extern "C" fn visibility_changed(visible: bool) {
    focus::visibility_changed();
    crate::CLIPBOARD_VISIBLE.store(visible, std::sync::atomic::Ordering::SeqCst);
    if let Some(app) = APP.get() {
        crate::background_resources::set_visible(app, visible);
    }
    if visible {
        crate::CLIPBOARD_HIDING.store(false, std::sync::atomic::Ordering::SeqCst);
        if let Some(app) = APP.get() {
            crate::ensure_focus_watch(app);
        }
    } else {
        preview::owner_hidden();
    }
}

fn current_thread_id() -> u32 {
    // SAFETY: 只读查询当前线程 Win32 ID，无副作用。
    unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
}

fn allow_self_set_foreground() {
    // SAFETY: 仅向当前进程 PID 授予前台激活许可，不改变当前前台窗口。
    unsafe {
        let _ =
            windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(std::process::id());
    }
}

fn should_dispatch_synchronously_on_main_thread(
    recorded_main_thread_id: u32,
    current_thread_id: u32,
) -> bool {
    recorded_main_thread_id != 0 && recorded_main_thread_id == current_thread_id
}

fn dispatch_on_main_or_defer<E>(
    recorded_main_thread_id: u32,
    caller_thread_id: u32,
    action: impl FnOnce() + Send + 'static,
    defer: impl FnOnce(Box<dyn FnOnce() + Send>) -> Result<(), E>,
) -> Result<(), E> {
    if should_dispatch_synchronously_on_main_thread(recorded_main_thread_id, caller_thread_id) {
        action();
        Ok(())
    } else {
        defer(Box::new(action))
    }
}

fn run_on_tauri_main_thread(
    app: AppHandle,
    action: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    let recorded = MAIN_THREAD_ID.load(std::sync::atomic::Ordering::Acquire);
    dispatch_on_main_or_defer(recorded, current_thread_id(), action, |deferred| {
        app.run_on_main_thread(deferred)
            .map_err(|error| error.to_string())
    })
}

pub(crate) fn show(app: AppHandle) -> Result<(), String> {
    run_on_tauri_main_thread(app, || {
        if !crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst) {
            allow_self_set_foreground();
            crate::windows_paste_focus::capture_foreground();
            crate::record_foreground_app_before_clipboard();
        }
        if let Err(error) = show_on_ui_thread() {
            log::error!("Failed to show WinUI main panel: {error}");
        }
    })
}

pub(crate) fn toggle(app: AppHandle) -> Result<(), String> {
    run_on_tauri_main_thread(app, || {
        if let Err(error) = toggle_on_ui_thread() {
            log::error!("Failed to toggle WinUI main panel: {error}");
        }
    })
}

pub(crate) fn hide() -> Result<(), String> {
    hide_on_ui_thread()
}

fn editor_closed_event_bytes(hash: Option<&str>) -> Vec<u8> {
    let data = match hash.filter(|value| !value.is_empty()) {
        Some(hash) => json!({ "hash": hash }),
        None => json!({}),
    };
    serde_json::to_vec(&json!({ "op": "editorClosed", "data": data }))
        .unwrap_or_else(|_| br#"{"op":"editorClosed","data":{}}"#.to_vec())
}

pub(crate) fn restore_after_editor(hash: Option<String>) -> Result<(), String> {
    let panel = api()?;
    let event = editor_closed_event_bytes(hash.as_deref());
    // SAFETY: receive copies the bytes and posts restoration to the native STA.
    unsafe { (panel.receive)(event.as_ptr(), event.len()) };
    Ok(())
}

pub(super) fn queue_window_handle() -> usize {
    let Ok(panel) = api() else {
        return 0;
    };
    let Some(queue_handle) = panel.queue_handle else {
        return 0;
    };
    // SAFETY: 导出仅原子读取队列窗口 HWND 快照，不触碰 UI 线程。
    unsafe { queue_handle() }
}

pub(crate) fn text_editor_focused() -> bool {
    editor::focused()
}

pub(crate) fn editor_open() -> bool {
    editor::is_open()
}

pub(crate) fn raise_editor_if_open() {
    editor::raise_if_open();
}

pub(crate) fn refresh_layout(app: &AppHandle) -> Result<(), String> {
    layout::refresh(app)
}

/// 主面板处于隐藏状态（含开机静默自启后首次）时，开启粘贴队列前需先将隐藏主面板同步到当前目标屏幕与 DPI。
pub(crate) fn should_realign_hidden_panel_before_queue(panel_visible: bool) -> bool {
    !panel_visible
}

pub(crate) fn prepare_monitor_for_hidden_panel(app: &AppHandle) -> Result<(), String> {
    layout::before_show(app)
}

/// 当 WinUI 原生编辑器、托盘菜单或非普通预览的原生子窗获得前台焦点时，阻止 focus_watch 将焦点强拉回主列表。
pub(crate) fn other_native_window_foreground() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    if editor::focused() || modal_active() {
        return true;
    }
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0 == 0 {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(foreground, Some(&mut pid)) };
    if pid != std::process::id() {
        return false;
    }
    let Ok(panel) = api() else {
        return false;
    };
    let hwnd = foreground.0 as usize;
    let main_hwnd = unsafe { (panel.window_handle)() };
    if hwnd == main_hwnd {
        return false;
    }
    let reader_hwnd = unsafe { (panel.reader_handle)() };
    // 当 reader 作为普通预览（非编辑器且非 OCR 工具栏文本预览）时，交由 preview_foreground 处理。
    if hwnd == reader_hwnd
        && !editor::is_open()
        && !crate::WINUI_IMAGE_TEXT_PREVIEW.load(std::sync::atomic::Ordering::SeqCst)
    {
        return false;
    }
    true
}

pub(crate) fn set_queue_view(active: bool) -> Result<(), String> {
    let panel = api()?;
    // SAFETY: the DLL marshals the view switch to its dedicated WinUI thread.
    check_hresult("queue-view update", unsafe {
        (panel.set_queue_view)(active)
    })
}

pub(crate) fn ready() -> bool {
    api().is_ok()
}

/// Applies to the open native windows and to those opened later.
pub(crate) fn set_capture_hidden(hidden: bool) -> Result<(), String> {
    let panel = api()?;
    // SAFETY: the DLL marshals the setting to its dedicated WinUI thread.
    check_hresult("capture-setting update", unsafe {
        (panel.set_capture_hidden)(hidden)
    })
}

pub(crate) fn show_size_preview(
    source: &tauri::WebviewWindow,
    panel_scale: f64,
) -> Result<(), String> {
    let panel = api()?;
    let mut original = layout::PanelLayout::default();
    check_hresult("size preview layout snapshot", unsafe {
        (panel.get_layout)(&mut original)
    })?;
    let mut preview = SIZE_PREVIEW
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if preview.is_none() {
        *preview = Some(SizePreviewSnapshot {
            layout: original,
            was_visible: crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst),
        });
    }
    drop(preview);

    layout::apply_size_preview(source, panel_scale)?;
    check_hresult("size preview show", unsafe {
        (panel.size_preview)(true, false)
    })
}

pub(crate) fn finish_size_preview() -> Result<bool, String> {
    let panel = api()?;
    let Some(snapshot) = SIZE_PREVIEW
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    else {
        return Ok(crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst));
    };
    let layout_result = check_hresult("size preview layout restore", unsafe {
        (panel.set_preview_layout)(&snapshot.layout)
    });
    let visibility_result = check_hresult("size preview restore", unsafe {
        (panel.size_preview)(false, snapshot.was_visible)
    });
    layout_result?;
    visibility_result?;
    Ok(snapshot.was_visible)
}

pub(crate) fn show_transparency_preview(
    source: &tauri::WebviewWindow,
    panel_scale: f64,
    transparency: u8,
) -> Result<(), String> {
    let panel = api()?;
    let mut original = layout::PanelLayout::default();
    check_hresult("transparency preview layout snapshot", unsafe {
        (panel.get_layout)(&mut original)
    })?;
    let mut preview = SIZE_PREVIEW
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if preview.is_none() {
        *preview = Some(SizePreviewSnapshot {
            layout: original,
            was_visible: crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst),
        });
    }
    drop(preview);

    layout::apply_size_preview(source, panel_scale)?;
    apply_theme()?;
    check_hresult("transparency preview apply", unsafe {
        (panel.transparency_preview)(true, u32::from(transparency.min(100)), true)
    })?;
    check_hresult("transparency preview show", unsafe {
        (panel.size_preview)(true, false)
    })
}

pub(crate) fn update_transparency_preview(transparency: u8) -> Result<(), String> {
    let panel = api()?;
    check_hresult("transparency preview update", unsafe {
        (panel.transparency_preview)(true, u32::from(transparency.min(100)), true)
    })
}

pub(crate) fn finish_transparency_preview(configured: u8) -> Result<bool, String> {
    let panel = api()?;
    let snapshot = SIZE_PREVIEW
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    let (was_visible, layout_result, visibility_result) = match snapshot {
        Some(snapshot) => {
            let layout_result = check_hresult("transparency preview layout restore", unsafe {
                (panel.set_preview_layout)(&snapshot.layout)
            });
            let visibility_result = check_hresult("transparency preview restore", unsafe {
                (panel.size_preview)(false, snapshot.was_visible)
            });
            (snapshot.was_visible, layout_result, visibility_result)
        }
        None => (
            crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst),
            Ok(()),
            Ok(()),
        ),
    };
    let transparency_result = check_hresult("transparency preview end", unsafe {
        (panel.transparency_preview)(false, u32::from(configured.min(100)), false)
    });
    layout_result?;
    visibility_result?;
    transparency_result?;
    Ok(was_visible)
}

pub(crate) fn transparency_capabilities() -> Result<(bool, bool), String> {
    let panel = api()?;
    let mut high_contrast = false;
    let mut transparency_supported = false;
    check_hresult("transparency capabilities", unsafe {
        (panel.get_transparency_capabilities)(&mut high_contrast, &mut transparency_supported)
    })?;
    Ok((high_contrast, transparency_supported))
}

pub(crate) fn hide_for_queue_paste() -> Result<(), String> {
    let panel = api()?;
    // SAFETY: the DLL hides the panel without discarding its queue return state.
    check_hresult("hide for queue paste", unsafe {
        (panel.hide_for_queue_paste)()
    })
}

fn should_skip_bootstrap_shutdown(ui_thread_detached: bool, initialize_timed_out: bool) -> bool {
    ui_thread_detached || initialize_timed_out
}

pub(crate) fn shutdown() {
    MAIN_THREAD_ID.store(0, std::sync::atomic::Ordering::Release);
    DRAG_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
    MODAL_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
    if !NATIVE_SHUTDOWN_DONE.swap(true, std::sync::atomic::Ordering::AcqRel) {
        if let Some(Ok(libraries)) = NATIVE_LIBRARIES.get() {
            // SAFETY: called during Tauri shutdown or failed init cleanup;
            // the bridge stops and joins (or times out and detaches) its UI thread before returning.
            unsafe {
                (libraries.panel.shutdown)();
            }
            let detached = libraries
                .panel
                .ui_thread_detached
                .is_some_and(|check| unsafe { check() });
            let timed_out = INITIALIZE_TIMED_OUT.load(std::sync::atomic::Ordering::Acquire);
            if should_skip_bootstrap_shutdown(detached, timed_out) {
                libraries
                    .bootstrap
                    .skip_shutdown
                    .store(true, std::sync::atomic::Ordering::Release);
                log::warn!(
                    "WinUI UI thread timed out or detached (detached={detached}, timed_out={timed_out}); skipping MddBootstrapShutdown so WebView fallback can continue safely"
                );
            } else {
                // SAFETY: UI 线程已干净同步退出，此时卸载 Windows App Runtime bootstrap 安全。
                unsafe {
                    (libraries.bootstrap.shutdown)();
                }
            }
        }
    }
}

static PENDING_CAPTURE_SYNC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static LATEST_QUERY_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// The callback is on the WinUI thread; cache the resolved query so card
// requests do not read custom-filter storage or resend large search strings.
static NATIVE_LINK_QUERY: std::sync::Mutex<Option<(u64, crate::history_views::HistoryQuery)>> =
    std::sync::Mutex::new(None);

fn next_query_generation() -> u64 {
    LATEST_QUERY_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

fn current_query_generation() -> u64 {
    LATEST_QUERY_GENERATION.load(std::sync::atomic::Ordering::SeqCst)
}

fn is_query_generation_current(generation: u64) -> bool {
    LATEST_QUERY_GENERATION.load(std::sync::atomic::Ordering::Acquire) == generation
}

/// 历史卡片拖出主面板自动隐藏期间（拖拽仍活跃且主面板已隐藏），
/// 吞掉全局 show/toggle 呼出命令，避免覆盖前景应用快照、重排布局或打断拖拽会话。
fn should_ignore_visibility_command_during_hidden_drag(dragging: bool, visible: bool) -> bool {
    dragging && !visible
}

fn show_on_ui_thread() -> Result<(), String> {
    if should_ignore_visibility_command_during_hidden_drag(
        dragging(),
        crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst),
    ) {
        return Ok(());
    }
    let panel = api()?;
    if let Some(app) = APP.get() {
        layout::before_show(app)?;
    }
    apply_behavior()?;
    apply_theme()?;
    apply_transparency()?;
    PENDING_CAPTURE_SYNC.store(true, std::sync::atomic::Ordering::SeqCst);
    // SAFETY: the DLL marshals this call to its dedicated UI thread.
    check_hresult("show", unsafe { (panel.show)() })?;
    check_hresult("history refresh", unsafe { (panel.refresh)() })?;
    check_hresult("tag refresh", unsafe { (panel.refresh_tags)() })
}

pub(crate) fn current_monitor(app: &AppHandle) -> Option<tauri::Monitor> {
    let (info, _, _) = layout::panel_geometry()?;
    let rect = info.rcMonitor;
    app.monitor_from_point(
        f64::from(rect.left + (rect.right - rect.left) / 2),
        f64::from(rect.top + (rect.bottom - rect.top) / 2),
    )
    .ok()
    .flatten()
}

fn toggle_on_ui_thread() -> Result<(), String> {
    if should_ignore_visibility_command_during_hidden_drag(
        dragging(),
        crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst),
    ) {
        return Ok(());
    }
    let showing = !crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst);
    if showing {
        allow_self_set_foreground();
    }
    let panel = api()?;
    apply_behavior()?;
    apply_theme()?;
    apply_transparency()?;
    // SAFETY: the DLL marshals this call to its dedicated UI thread.
    if showing {
        crate::windows_paste_focus::capture_foreground();
        crate::record_foreground_app_before_clipboard();
        PENDING_CAPTURE_SYNC.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(app) = APP.get() {
            layout::before_show(app)?;
        }
    }
    check_hresult("toggle", unsafe { (panel.toggle)() })?;
    if !should_refresh_after_toggle(
        crate::CLIPBOARD_VISIBLE.load(std::sync::atomic::Ordering::SeqCst),
    ) {
        PENDING_CAPTURE_SYNC.store(false, std::sync::atomic::Ordering::SeqCst);
        return Ok(());
    }
    check_hresult("history refresh", unsafe { (panel.refresh)() })?;
    check_hresult("tag refresh", unsafe { (panel.refresh_tags)() })
}

fn hide_on_ui_thread() -> Result<(), String> {
    let panel = api()?;
    // SAFETY: the DLL marshals the hide operation to its dedicated UI thread.
    check_hresult("hide", unsafe { (panel.hide)() })
}

fn apply_behavior() -> Result<(), String> {
    let bytes = serde_json::to_vec(&behavior::from_config(&crate::config::get()))
        .map_err(|error| error.to_string())?;
    let panel = api()?;
    // SAFETY: synchronous send; the native handler consumes this buffer before
    // returning, so showing cannot overtake a queued preferences update.
    check_hresult("input preferences", unsafe {
        (panel.set_behavior)(bytes.as_ptr(), bytes.len())
    })
}

fn apply_theme() -> Result<(), String> {
    let config = crate::config::get();
    let (_, theme) = app_actions::appearance(config.multilingual, config.theme_mode);
    let theme = match theme.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    };
    let panel = api()?;
    // SAFETY: the DLL synchronously applies the theme on the WinUI UI thread.
    check_hresult("theme update", unsafe { (panel.set_theme)(theme) })
}

pub(crate) fn apply_transparency() -> Result<(), String> {
    let transparency = crate::panel_transparency::effective_transparency(
        crate::config::get().winui_panel_transparency,
    );
    let panel = api()?;
    // SAFETY: the DLL synchronously applies the configured panel transparency on the WinUI UI thread.
    check_hresult("transparency update", unsafe {
        (panel.set_transparency)(u32::from(transparency))
    })
}

fn apply_language() -> Result<(), String> {
    let config = crate::config::get();
    let (language, _) = app_actions::appearance(config.multilingual, config.theme_mode);
    let panel = api()?;
    let language = crate::config::resolve_language(&language);
    if let Some(english) = bilingual_flag(&language) {
        // SAFETY: the DLL synchronously applies the language on the WinUI UI thread.
        check_hresult("language update", unsafe { (panel.set_language)(english) })?;
    }
    send_response(
        0,
        "languageLabels",
        Ok(json!({"labels": crate::language::labels(&language)})),
    );
    Ok(())
}

// English/Chinese keep the synchronous switch. A pack skips it: changed labels
// refresh the DLL once, so it never shows a stale pack or English first.
fn bilingual_flag(language: &str) -> Option<bool> {
    (language == "Chinese" || crate::language::labels(language).is_null())
        .then_some(language != "Chinese")
}

fn apply_click_mode() -> Result<(), String> {
    let single_click_paste =
        crate::config::get().mouse_paste_mode == crate::config::MousePasteMode::Single;
    let panel = api()?;
    // SAFETY: the DLL synchronously applies the click mode on the WinUI UI thread.
    check_hresult("click-mode update", unsafe {
        (panel.set_click_mode)(single_click_paste)
    })
}

fn send_response(id: u64, op: &str, result: Result<serde_json::Value, String>) {
    let Some(bytes) = response_bytes(id, op, result) else {
        return;
    };
    if let Ok(panel) = api() {
        // SAFETY: the native export copies these bytes before it returns.
        unsafe { (panel.receive)(bytes.as_ptr(), bytes.len()) };
    }
}

pub(crate) fn history_removal_discarded() {
    send_response(0, "historyRemovalDiscarded", Ok(json!({})));
}

unsafe extern "C" fn panel_request(input: *const u8, length: usize) {
    if input.is_null() || length == 0 || length > bridge::MAX_DOCUMENT_BYTES {
        return;
    }
    // SAFETY: the C++ caller keeps the JSON buffer alive for this callback.
    let Ok((mut request, payload)) =
        bridge::request(unsafe { std::slice::from_raw_parts(input, length) })
    else {
        return;
    };
    let Some(app) = APP.get().cloned() else {
        return;
    };
    let replace_reader = if request.op == "nativeReaderImageText" {
        let Some((generation, hash)) = reader::image_ocr_target(&request.argument) else {
            return;
        };
        request.op = "imageText".into();
        request.hash = hash;
        Some(generation)
    } else {
        None
    };
    let id = request.id;
    let op = request.op.clone();
    let query_generation = match op.as_str() {
        "query" => next_query_generation(),
        "queryMore" => current_query_generation(),
        _ => 0,
    };
    // Capture the native view before spawning work. Same-query refreshes keep
    // the resource revision; a different query or reopen retires old lookups.
    let (resource_epoch, link_scope) =
        if matches!(op.as_str(), "query" | "card" | "syncLinkPreviews") {
            let resources = app.state::<crate::background_resources::BackgroundResources>();
            let epoch = resources.epoch();
            let mut active = NATIVE_LINK_QUERY
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if op == "query" {
                *active = sync_link_preview_view(
                    &resources,
                    epoch,
                    query_generation,
                    &request.query,
                    &request.filter,
                    &request.tag_name,
                )
                .map(|query| (id, query));
            }
            let scope = active
                .as_ref()
                .filter(|(view_id, _)| Some(*view_id) == request.link_view_id)
                .and_then(|(_, query)| resources.history_link_scope(query.clone()));
            (epoch, scope)
        } else {
            (0, None)
        };
    if op == "panelBlur" {
        if !tuner_lock_active() {
            focus::lost(app);
        }
        return;
    }
    if op == "transparencyCapabilitiesChanged" {
        let capabilities_app = app.clone();
        tauri::async_runtime::spawn(async move {
            crate::panel_transparency::handle_capabilities_changed(&capabilities_app);
        });
        return;
    }
    #[cfg(debug_assertions)]
    if op == "tunerLock" {
        if crate::get_developer_mode() {
            TUNER_LOCK_ACTIVE.store(true, std::sync::atomic::Ordering::Release);
        }
        return;
    }
    #[cfg(debug_assertions)]
    if op == "tunerUnlock" {
        TUNER_LOCK_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
        return;
    }
    #[cfg(debug_assertions)]
    if op == "tunerShowPanel" {
        if crate::get_developer_mode() {
            let _ = show(app);
        }
        return;
    }
    #[cfg(debug_assertions)]
    if op == "tunerSetTheme" {
        if crate::get_developer_mode() {
            let _ = app_actions::set_theme_preview(&request.argument);
        }
        return;
    }
    if reader::handle(&app, &op, &request.argument) {
        return;
    }
    if editor::focus_changed(&op, &request.argument) {
        return;
    }
    if onboarding::handle(&app, id, &op, &payload) {
        return;
    }
    if matches!(op.as_str(), "dragBegin" | "dragEnd") {
        DRAG_ACTIVE.store(op == "dragBegin", std::sync::atomic::Ordering::Release);
        log::info!("[winui-drag] stage={op}");
        if op == "dragEnd" {
            focus::lost(app);
        }
        return;
    }
    if matches!(op.as_str(), "modalBegin" | "modalEnd") {
        MODAL_ACTIVE.store(op == "modalBegin", std::sync::atomic::Ordering::Release);
        if op == "modalEnd" {
            focus::lost(app);
        }
        return;
    }
    if op == "dismiss" && preview::open() {
        preview::close(&app);
        send_response(id, &op, Ok(json!({})));
        return;
    }
    if op == "hoverDismiss" {
        preview::cancel_hover(&app);
        return;
    }
    // Reserve on the native callback, before spawning: a slow old worker must
    // never supersede a newer selection or reopen a preview closed with Space.
    let preview_mode = if op == "hoverPreview" {
        crate::PreviewMode::Hover
    } else if op == "previewToggle" {
        crate::PreviewMode::Manual
    } else {
        crate::PreviewMode::Selection
    };
    if op == "previewDismiss" {
        if !crate::preview_protected_from_replacement() {
            preview::dismiss(&app);
            send_response(id, &op, Ok(serde_json::Value::Null));
        }
        return;
    }
    if op == "previewClose" || (op == "previewToggle" && preview::open()) {
        preview::close(&app);
        send_response(id, &op, Ok(serde_json::Value::Null));
        return;
    }
    let preview_request = if op == "imageText" {
        preview::reserve(request.id, crate::PreviewMode::Manual, replace_reader)
    } else if matches!(
        op.as_str(),
        "previewToggle" | "previewSelect" | "hoverPreview"
    ) {
        if op == "hoverPreview"
            && (!crate::config::get().hover_preview_enabled || dragging() || modal_active())
        {
            return;
        }
        if !preview_mode.allows(
            preview::open(),
            crate::PREVIEW_HOVER.load(std::sync::atomic::Ordering::SeqCst),
            crate::preview_protected_from_replacement(),
        ) {
            return;
        }
        preview::reserve(request.id, preview_mode, None)
    } else {
        None
    };
    if replace_reader.is_some() && preview_request.is_none() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let result = match request.op.as_str() {
            "nativeTrayAction" => tray::dispatch(app.clone(), &request.argument, &payload).await,
            "appState" => app_actions::snapshot(app.clone()),
            "appTool" => app_actions::open_tool(app.clone(), &request.argument).await,
            "updateInstall" => app_actions::install(app.clone(), &request.argument).await,
            "tabOrderLoad" => tab_order::load(),
            "tabOrderSave" => tab_order::reorder(app.clone(), payload),
            "layout" => {
                let owned = app.clone();
                crate::auxiliary_windows::on_main_thread(app.clone(), move || {
                    layout::refresh(&owned)
                })
                .await
                .map(|_| json!({}))
            }
            "settings" => crate::open_config_window_from_source(app.clone(), None, None)
                .await
                .map(|_| json!({})),
            "dismiss" => hide_on_ui_thread().map(|_| json!({})),
            "previewToggle" | "previewSelect" | "hoverPreview" => {
                preview::show(
                    app.clone(),
                    request.hash,
                    preview_mode,
                    request.navigation_direction,
                    preview_request.expect("preview request reserved before spawning"),
                )
                .await
            }
            "queueOpen" => crate::set_paste_queue_active_impl(&app, true)
                .await
                .map(|_| json!({})),
            "queueClose" => crate::set_paste_queue_active_impl(&app, false)
                .await
                .map(|_| json!({})),
            "queueAdd" => {
                async {
                    if !crate::paste_queue::is_active() {
                        crate::set_paste_queue_active_impl(&app, true).await?;
                    }
                    crate::winui_queue::dispatch(app.clone(), op.clone(), payload).await
                }
                .await
            }
            queue_operation if queue_operation.starts_with("queue") => {
                crate::winui_queue::dispatch(app.clone(), op.clone(), payload).await
            }
            "tagsList" | "tagsCreate" | "tagsRename" | "tagsDelete" => {
                crate::winui_tags::dispatch(app.clone(), op.clone(), payload).await
            }
            "recordTagCreate" | "recordTagRename" | "recordTagDelete" => {
                crate::winui_tags::dispatch_editor(app.clone(), op.clone(), payload).await
            }
            "query" => {
                query_history(
                    request.query,
                    request.filter,
                    request.tag_name,
                    crate::clipboard::item::HistoryCursor::default(),
                    request.limit,
                    query_generation,
                )
                .await
            }
            "queryMore" => {
                query_history(
                    request.query,
                    request.filter,
                    request.tag_name,
                    crate::clipboard::item::HistoryCursor {
                        pinned: request.last_pinned,
                        pinned_at: if request.last_pinned {
                            request.last_pinned_at
                        } else {
                            0
                        },
                        time: request.last_time,
                        id: request.last_id,
                    },
                    36,
                    query_generation,
                )
                .await
            }
            "tags" => query_tags().await,
            "filtersList" | "filtersSave" | "filtersDelete" | "filterSources" => {
                filters::dispatch(op.clone(), payload).await
            }
            "copy" | "copyPlain" => {
                run_history_action(app.clone(), request.hash, false, op == "copyPlain", None).await
            }
            "paste" | "pastePlain" => {
                run_history_action(app.clone(), request.hash, true, op == "pastePlain", None).await
            }
            "quickPaste" => {
                if request.argument.len() == 1
                    && matches!(request.argument.as_bytes()[0], b'1'..=b'9')
                {
                    run_history_action(
                        app.clone(),
                        request.hash,
                        true,
                        false,
                        Some(request.argument),
                    )
                    .await
                } else {
                    Err("Invalid quick-input key".into())
                }
            }
            "imageText" => ocr::open(app.clone(), request.hash, preview_request.unwrap()).await,
            "nativeOcrRetry" => ocr::retry(app.clone(), &request.argument),
            "nativeOcrSwitchLocal" => ocr::switch_local(app.clone(), &request.argument).await,
            "nativeOcrCancelDownload" => ocr::cancel_download(),
            "nativeOcrDismissHint" => ocr::dismiss_hint(app.clone()),
            "nativeOcrCopy" => ocr::copy(app.clone(), payload).await,
            "nativeReaderCopy" => reader::copy_image(app.clone(), &request.argument).await,
            "openFolder" | "copyFolder" | "copyColor" | "clearTags" | "exportPrepare"
            | "exportImage" => {
                actions::dispatch(app.clone(), op.clone(), request.hash, request.argument).await
            }
            "favorite" => update_favorite(app.clone(), request.hash, request.favorite).await,
            "pin" => update_pin(app.clone(), request.hash, request.pinned).await,
            "delete" => delete_history_item(request.hash, request.record_id).await,
            "undoDelete" => undo_history_removal(request.removal_undo).await,
            "edit" => editor::open(app.clone(), request.hash).await,
            "nativeEditorSave" => editor::save(app.clone(), payload).await,
            "nativeEditorClose" => editor::close(&request.argument).await,
            "assignTag" | "recordTagAssign" => {
                update_item_tag(request.hash, request.tag_id, true).await
            }
            "removeTag" => update_item_tag(request.hash, request.tag_id, false).await,
            "card" => {
                query_card(
                    app.clone(),
                    request.hash,
                    request.argument == "refresh",
                    request.card_scale,
                    resource_epoch,
                    link_scope,
                )
                .await
            }
            "cardAnimated" => query_card_animated(request.hash, request.card_scale).await,
            "syncLinkPreviews" => match link_scope {
                Some(scope) => {
                    sync_link_previews(app.clone(), request.hashes, request.card_scale, scope).await
                }
                None => Err("Link preview view expired".into()),
            },
            "dragPrepare" => drag::prepare(request.hash).await,
            _ => Err("Unknown WinUI panel request".to_string()),
        };
        if (result.is_ok() && matches!(op.as_str(), "assignTag" | "recordTagAssign" | "removeTag"))
            || op == "clearTags"
        {
            let _ = app.emit("item-tags-changed", json!({}));
        }
        if result.is_err() && should_reopen_panel_after_action_error(&op) {
            let _ = show_on_ui_thread();
        }
        if op == "dragPrepare" {
            match &result {
                Ok(data) => log::info!(
                    "[winui-drag] stage=data-ready files={} text_bytes={} html_bytes={}",
                    data["files"].as_array().map_or(0, Vec::len),
                    data["text"].as_str().map_or(0, str::len),
                    data["html"].as_str().map_or(0, str::len)
                ),
                Err(_) => log::warn!("[winui-drag] stage=prepare-failed"),
            }
        }
        let query_current = !matches!(op.as_str(), "query" | "queryMore")
            || is_query_generation_current(query_generation);
        if matches!(op.as_str(), "query" | "queryMore") {
            if let Err(err) = &result {
                // 正常防抖淘汰的旧查询取消不计作错误；仅记录真实错误或当前有效查询失败（严禁记录搜索词或剪贴板正文）。
                let is_stale_cancel =
                    !query_current && err == "Clipboard history query was cancelled";
                if !is_stale_cancel {
                    log::error!(
                        "WinUI history {} failed: id={} current={} err={}",
                        op,
                        id,
                        query_current,
                        err
                    );
                }
            }
        }
        let history_changed = result
            .as_ref()
            .is_ok_and(|data| op == "delete" || (op == "undoDelete" && data["restored"] == true));
        if preview_request.is_none_or(preview::current) && query_current {
            // 复用阅读器现有的复制回包出口，两种复制动作都通过请求 ID 认领结果。
            let reply = if op == "nativeReaderCopy" {
                "nativeOcrCopy"
            } else {
                &op
            };
            send_response(id, reply, result);
        }
        if history_changed {
            crate::paste_queue::emit_state(&app);
            let _ = app.emit("listen_new_clipboard", WINUI_HISTORY_REMOVAL);
        }
    });
}

fn history_summary(item: crate::history_views::HistoryRef) -> serde_json::Value {
    json!({
        "id": item.id,
        "hash": item.hash,
        "itemType": item.item_type.to_string(),
        "previewText": item.preview_text,
        "appSource": item.app_source,
        "time": item.time,
        "favorite": item.label & 1 != 0,
        "pinned": item.pinned,
        "pinnedAt": item.pinned_at,
        "tags": item.tags,
        "isRichText": item.is_rich_text,
        "linkResource": item.link_resource,
        "hasOcrText": item.has_ocr_text,
    })
}

fn resolve_history_query(
    query: String,
    filter: &str,
    tag_name: String,
) -> Result<crate::history_views::HistoryQuery, String> {
    let label = if let Some(id) = filter.strip_prefix("custom:") {
        filters::history_label(id, &tag_name)?
    } else {
        history_filter_label(filter, &tag_name)
    };
    let (keywords, label) = search::resolve(&query, label);
    Ok(crate::history_views::HistoryQuery { keywords, label })
}

/// 仅当查询词或筛选视图真正变化时重置后台链接预览队列；
/// 同一视图下的增量刷新（如首条链接预览完成触发的重载）保留进行中的其余链接抓取。
fn sync_link_preview_view(
    resources: &crate::background_resources::BackgroundResources,
    epoch: u64,
    generation: u64,
    query: &str,
    filter: &str,
    tag_name: &str,
) -> Option<crate::history_views::HistoryQuery> {
    let history_query =
        resolve_history_query(query.to_string(), filter, tag_name.to_string()).ok()?;
    resources.select_history_link_view(epoch, generation, history_query.clone());
    Some(history_query)
}

async fn query_history(
    query: String,
    filter: String,
    tag_name: String,
    cursor: crate::clipboard::item::HistoryCursor,
    limit: usize,
    query_generation: u64,
) -> Result<serde_json::Value, String> {
    let is_first_page = cursor.is_start();
    let sync_pending_capture = is_first_page
        && PENDING_CAPTURE_SYNC.swap(false, std::sync::atomic::Ordering::SeqCst)
        && !crate::local_acceptance_no_capture();
    let limit = query_page_size(limit)?;
    let (page, highlight_terms) = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(all(target_os = "windows", not(test)))]
        if sync_pending_capture && !crate::memory_profile_active() {
            // 与 React ShowGate 对齐：首次呼出若正在异步捕获剪贴板/富文本延迟渲染，先等落库再返回首屏。
            let _ = crate::clipboard::windows::listen::wait_for_capture();
        }
        #[cfg(not(all(target_os = "windows", not(test))))]
        let _ = sync_pending_capture;
        let resolved = resolve_history_query(query, &filter, tag_name)?;
        let page = crate::clipboard::history_ref_page_for_winui(
            &resolved.keywords,
            cursor,
            limit,
            &resolved.label,
            move || is_query_generation_current(query_generation),
        )?;
        Ok::<_, String>((page, search::highlight_terms(&resolved.keywords)))
    })
    .await
    .map_err(|error| error.to_string())??;
    let page = page.ok_or_else(|| "Clipboard history query was cancelled".to_string())?;
    let next_cursor = crate::clipboard::item::HistoryCursor {
        pinned: page.next_pinned,
        pinned_at: page.next_pinned_at,
        time: page.next_time,
        id: page.next_id,
    };
    let mut payload = pack_history_query_page(
        page.list,
        page.has_more,
        next_cursor,
        highlight_terms,
        MAX_QUERY_PAYLOAD_BYTES,
    );
    if is_first_page {
        set_history_removal_state(&mut payload);
    }
    Ok(payload)
}

const MAX_QUERY_PAYLOAD_BYTES: usize = 3 * 1024 * 1024 + 512 * 1024;

fn pack_history_query_page(
    list: Vec<crate::history_views::HistoryRef>,
    has_more: bool,
    next_cursor: crate::clipboard::item::HistoryCursor,
    highlight_terms: Vec<String>,
    max_payload_bytes: usize,
) -> serde_json::Value {
    let overhead = 512
        + serde_json::to_vec(&highlight_terms)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
    let mut used = overhead;
    let mut items = Vec::with_capacity(list.len());
    let mut effective_has_more = has_more;
    let mut effective_next = next_cursor;
    let mut last_cursor: Option<crate::clipboard::item::HistoryCursor> = None;

    for item in list {
        let item_cursor = crate::clipboard::item::HistoryCursor {
            pinned: item.pinned,
            pinned_at: if item.pinned { item.pinned_at } else { 0 },
            time: item.time,
            id: item.id as u64,
        };
        let mut summary = history_summary(item);
        let mut item_bytes = serde_json::to_vec(&summary)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        // 首条记录若极端超限则先裁剪文本字段，确保永远不会因单条过大让整页查询触发 "Native result is too large"。
        if items.is_empty() && used.saturating_add(item_bytes) > max_payload_bytes {
            let allow_text = max_payload_bytes.saturating_sub(used + 512).min(4096);
            if let Some(obj) = summary.as_object_mut() {
                for key in ["preview", "displayText", "linkResource", "appSource"] {
                    if let Some(serde_json::Value::String(text)) = obj.get_mut(key) {
                        if text.len() > allow_text {
                            let mut end = allow_text;
                            while end > 0 && !text.is_char_boundary(end) {
                                end -= 1;
                            }
                            text.truncate(end);
                        }
                    }
                }
            }
            item_bytes = serde_json::to_vec(&summary)
                .map(|bytes| bytes.len())
                .unwrap_or(0);
        }
        if !items.is_empty() && used.saturating_add(item_bytes + 1) > max_payload_bytes {
            effective_has_more = true;
            if let Some(cursor) = last_cursor {
                effective_next = cursor;
            }
            break;
        }
        used = used.saturating_add(item_bytes + 1);
        items.push(summary);
        last_cursor = Some(item_cursor);
    }

    let count = items.len();
    json!({
        "items": items,
        "knownCount": count,
        "hasMore": effective_has_more,
        "nextId": effective_next.id,
        "nextTime": effective_next.time,
        "nextPinned": effective_next.pinned,
        "nextPinnedAt": effective_next.pinned_at,
        "highlightTerms": highlight_terms,
    })
}

fn query_page_size(requested: usize) -> Result<usize, String> {
    if requested > 10_000 {
        return Err("History window is too large; reopen without position retention".into());
    }
    Ok(requested.max(36))
}

async fn query_tags() -> Result<serde_json::Value, String> {
    let tags = tauri::async_runtime::spawn_blocking(crate::clipboard::list_tags)
        .await
        .map_err(|error| error.to_string())??;
    Ok(json!({ "items": tags }))
}

fn history_filter_label(filter: &str, tag_name: &str) -> String {
    if !tag_name.is_empty() {
        let mut values = serde_json::Map::new();
        values.insert("mode".to_string(), json!("all"));
        values.insert("tag_name".to_string(), json!(tag_name));
        match filter {
            "favorite" => {
                values.insert("favorite".to_string(), json!(true));
            }
            "Text" | "Image" | "Link" | "Color" | "File" => {
                values.insert("item_type".to_string(), json!(filter));
            }
            _ => {}
        }
        return format!("__filter:{}", serde_json::Value::Object(values));
    }

    match filter {
        "favorite" => "__favorite".to_string(),
        "Text" | "Image" | "Link" | "Color" | "File" => {
            format!(r#"__filter:{{"mode":"all","item_type":"{filter}"}}"#)
        }
        _ => "__all".to_string(),
    }
}

async fn update_favorite(
    _app: AppHandle,
    hash: String,
    favorite: bool,
) -> Result<serde_json::Value, String> {
    let affected = tauri::async_runtime::spawn_blocking(move || {
        crate::clipboard::set_favorite(&hash, favorite).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())??;
    if affected == 0 {
        return Err("Clipboard item was not found".to_string());
    }
    Ok(json!({ "favorite": favorite }))
}

async fn update_pin(
    app: AppHandle,
    hash: String,
    pinned: bool,
) -> Result<serde_json::Value, String> {
    let target_hash = hash.clone();
    let pinned_at = tauri::async_runtime::spawn_blocking(move || {
        crate::clipboard::set_pin(&target_hash, pinned)
    })
    .await
    .map_err(|error| error.to_string())??;
    let _ = app.emit(
        "clipboard-item-pinned",
        json!({
            "hash": hash,
            "pinned": pinned,
            "pinnedAt": pinned_at,
            "source": "winui",
        }),
    );
    Ok(json!({ "pinned": pinned, "pinnedAt": pinned_at }))
}

async fn update_item_tag(
    hash: String,
    tag_id: i64,
    assign: bool,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if assign {
            crate::clipboard::assign_tag(&hash, tag_id)?;
        } else {
            crate::clipboard::remove_tag(&hash, tag_id)?;
        }
        Ok::<_, String>(())
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(json!({ "tagId": tag_id, "assigned": assign }))
}

fn set_history_removal_state(payload: &mut serde_json::Value) {
    let pending = crate::clipboard::native_removal::pending();
    payload["removalUndo"] = json!(pending.as_ref().map(|entry| entry.0));
    payload["removedHash"] = json!(pending.map(|entry| entry.1));
}

async fn delete_history_item(
    hash: String,
    record_id: Option<i64>,
) -> Result<serde_json::Value, String> {
    let record_id = record_id
        .filter(|&id| id > 0)
        .ok_or("Invalid history record ID")?;
    tauri::async_runtime::spawn_blocking(move || {
        // The shared mutation holds storage and snapshot guards for its transaction.
        let token = crate::clipboard::native_removal::remove(&hash, Some(record_id))?;
        Ok(json!({ "removalUndo": token, "removedHash": hash }))
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn undo_history_removal(token: Option<u64>) -> Result<serde_json::Value, String> {
    let token = token
        .filter(|&token| token > 0)
        .ok_or("Invalid history undo token")?;
    tauri::async_runtime::spawn_blocking(move || {
        let restored = crate::clipboard::native_removal::restore(token)?;
        let mut payload = json!({ "restored": restored });
        set_history_removal_state(&mut payload);
        Ok(payload)
    })
    .await
    .map_err(|error| error.to_string())?
}

struct LinkCardFields {
    media_path: Option<String>,
    display_title: String,
    display_subtitle: String,
    image_kind: String,
    display_text: String,
}

fn parse_link_card_fields(content: &str, link_auto_preview: bool) -> LinkCardFields {
    let link = crate::clipboard::item::LinkContent::parse(content);
    let media_path = if link_auto_preview {
        Some(link.image_path)
            .filter(|path| std::path::Path::new(path).is_absolute())
            .map(str::to_string)
    } else {
        None
    };
    let title = Some(link.title).filter(|title| !title.is_empty());
    let display_subtitle = link.url.to_string();
    let display_title = title.map(str::to_string).unwrap_or_else(|| {
        reqwest::Url::parse(&display_subtitle)
            .ok()
            .and_then(|url| {
                url.host_str().map(|host| match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_string(),
                })
            })
            .filter(|host| !host.is_empty())
            .unwrap_or_else(|| display_subtitle.clone())
    });
    let image_kind = link.image_kind.to_string();
    let display_text = format!("{}\n{}", link.title_or_url(), link.url);
    LinkCardFields {
        media_path,
        display_title,
        display_subtitle,
        image_kind,
        display_text,
    }
}

fn apply_resolved_media_metadata(
    card: &mut serde_json::Value,
    resource: Result<(crate::media_resources::MediaResource, String), String>,
    record_error: bool,
) {
    match resource {
        Ok((media, path)) => {
            card["assetPath"] = json!(media.asset_path);
            if media.metadata.width > 0 && media.metadata.height > 0 {
                card["dimensions"] = json!(format!(
                    "{} × {}",
                    media.metadata.width, media.metadata.height
                ));
            }
            card["media"] = presentation::media_details(&media.metadata, &path);
            // 仅对真多帧动图展示动图 GIF 角标，单帧静态 GIF 不再误导用户。
            if card["itemType"].as_str() != Some("Link") {
                card["isGif"] = json!(media.metadata.has_gif_animation());
            }
        }
        Err(error) => {
            if record_error {
                card["mediaError"] = json!(error);
            }
        }
    }
}

/// 查库提取待同步的链接历史记录（去重并限制批大小），仅包含真实存在且类型为 Link 的卡片。
fn collect_sync_link_preview_records(hashes: &[String]) -> Vec<crate::clipboard::item::Item> {
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();
    for hash in hashes {
        if hash.is_empty() || !seen.insert(hash.clone()) {
            continue;
        }
        if let Some(item) = crate::clipboard::try_get_by_hash(hash) {
            if item.item_type == crate::clipboard::item::ItemType::Link {
                items.push(item);
                if items.len() >= 36 {
                    break;
                }
            }
        }
    }
    items
}

/// 在面板可见时补入队缺失预览的链接卡片，并将后台已落库的最新标题与缩略图无闪烁同步回 WinUI。
async fn sync_link_previews(
    app: AppHandle,
    hashes: Vec<String>,
    scale: f64,
    scope: crate::background_resources::HistoryLinkScope,
) -> Result<serde_json::Value, String> {
    if hashes.is_empty() {
        return Ok(json!({ "items": [] }));
    }
    let resources = app
        .state::<crate::background_resources::BackgroundResources>()
        .inner()
        .clone();
    let entries = tauri::async_runtime::spawn_blocking(move || {
        let items = collect_sync_link_preview_records(&hashes);
        let refs: Vec<_> = items.iter().collect();
        if !resources.submit_scoped_link_refs(app, &refs, scope) {
            return Err("Link preview view expired".to_string());
        }
        Ok(items
            .into_iter()
            .map(|item| (item.hash, parse_link_card_fields(&item.content, true)))
            .collect::<Vec<_>>())
    })
    .await
    .map_err(|error| error.to_string())??;

    let width =
        crate::media_resources::card_width_for_scale_factor(if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        });
    let mut synced = Vec::with_capacity(entries.len());
    for (hash, fields) in entries {
        let mut entry = json!({
            "hash": hash,
            "displayText": fields.display_text,
            "displayTitle": fields.display_title,
            "displaySubtitle": fields.display_subtitle,
            "imageKind": fields.image_kind,
            "cardPixelWidth": width,
            "assetPath": "",
            "dimensions": "",
        });
        if let Some(path) = fields.media_path {
            let resource = crate::media_resources::resolve_for_card_width(
                path.clone(),
                crate::media_resources::MediaIntent::Card,
                false,
                width,
            )
            .await
            .map(|media| (media, path));
            apply_resolved_media_metadata(&mut entry, resource, false);
        }
        synced.push(entry);
    }
    Ok(json!({ "items": synced }))
}

async fn query_card(
    app: AppHandle,
    hash: String,
    refresh: bool,
    scale: f64,
    resource_epoch: u64,
    link_scope: Option<crate::background_resources::HistoryLinkScope>,
) -> Result<serde_json::Value, String> {
    let resources = app
        .state::<crate::background_resources::BackgroundResources>()
        .inner()
        .clone();
    let summary_hash = hash.clone();
    let (mut card, media_path, original_image) = tauri::async_runtime::spawn_blocking(move || {
        let payload = crate::clipboard::history_card_payload(&summary_hash, false)?;
        let is_rich_text = presentation::is_rich_format(&payload);
        let item = payload.item;
        let link_scheduled = if item.item_type == crate::clipboard::item::ItemType::Link {
            link_scope.is_some_and(|scope| resources.submit_scoped_link_refs(app, &[&item], scope))
        } else {
            resources.submit_refs(app, &[&item], resource_epoch, false);
            false
        };
        let actions = actions::metadata(&item);
        let tags = item.tags.clone();
        let title_color = item.title_color.clone();
        let mut media_path = None;
        let mut display_title = String::new();
        let mut original_image = None;
        let mut display_subtitle = String::new();
        let mut file_count = 0;
        let mut file_format = String::new();
        let mut file_kind = String::new();
        let mut file_presentation = serde_json::Value::Null;
        let mut image_kind = String::new();
        let display_text = match item.item_type {
            crate::clipboard::item::ItemType::Image => {
                media_path = Some(item.preview_content.clone());
                original_image = Some(item.content.clone());
                item.text_content.clone()
            }
            crate::clipboard::item::ItemType::File => {
                let info = crate::build_file_preview_info(item.content.clone()).ok();
                if let Some(info) = info {
                    file_presentation = file_icons::presentation(
                        &info,
                        crate::language::native_code(&crate::config::get().multilingual),
                    );
                    file_count = info.paths.len();
                    file_format = info.extension.to_uppercase();
                    file_kind = info.kind.clone();
                    display_subtitle = if file_count > 1 {
                        info.paths
                            .iter()
                            .filter_map(|path| std::path::Path::new(path).file_name())
                            .map(|name| name.to_string_lossy().into_owned())
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        info.display_path.clone()
                    };
                    if file_count == 1 {
                        display_title = std::path::Path::new(&info.display_path)
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default();
                    }
                    if info.kind == "single-preview" && !info.preview_path.is_empty() {
                        media_path = Some(info.preview_path.clone());
                    } else if !info.exists
                        && file_count == 1
                        && crate::is_image_preview_extension(&info.extension)
                        && !info.display_path.is_empty()
                    {
                        // 缺失单图 File 同样走受控媒体通道，统一产出 Level 2 SourceMissing 占位（禁 Retry）。
                        media_path = Some(info.display_path.clone());
                    }
                    info.paths
                        .iter()
                        .filter_map(|path| std::path::Path::new(path).file_name())
                        .map(|name| name.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("\n")
                } else {
                    item.content.clone()
                }
            }
            crate::clipboard::item::ItemType::Link => {
                let parsed =
                    parse_link_card_fields(&item.content, crate::config::get().link_auto_preview);
                media_path = parsed.media_path;
                display_subtitle = parsed.display_subtitle;
                display_title = parsed.display_title;
                image_kind = parsed.image_kind;
                parsed.display_text
            }
            crate::clipboard::item::ItemType::TextFile => {
                crate::clipboard::plain_text_preview(&item.hash)
                    .map(|preview| preview.text)
                    .unwrap_or_default()
            }
            _ => bounded_card_display_text(&item.item_type, &item.content, &item.text_content),
        };
        let is_gif = presentation::is_gif_format(
            &item.item_type.to_string(),
            &item.content,
            &item.preview_content,
        );
        let source_icon = item.app_icon_path;
        let swatch_color = (item.item_type == crate::clipboard::item::ItemType::Color)
            .then(|| native_color(&display_text))
            .flatten();
        Ok::<_, String>((
            json!({
                "hash": summary_hash,
                "itemType": item.item_type.to_string(),
                "linkScheduled": link_scheduled,
                "displayText": display_text,
                "visualType": presentation::visual_type(&item.item_type.to_string(), &item.content),
                "displayTitle": display_title,
                "displaySubtitle": display_subtitle,
                "fileCount": file_count,
                "fileFormat": file_format,
                "fileKind": file_kind,
                "filePresentation": file_presentation,
                "imageKind": image_kind,
                "tags": tags,
                "titleColor": title_color,
                "headerColor": native_color(&title_color),
                "appIconPath": source_icon,
                "swatchColor": swatch_color,
                "actions": actions,
                "isRichText": is_rich_text,
                "isGif": is_gif,
                "rich": if item.item_type == crate::clipboard::item::ItemType::Text {
                    presentation::rich_content(payload.rich_render.as_ref())
                } else { serde_json::Value::Null },
            }),
            media_path,
            original_image,
        ))
    })
    .await
    .map_err(|error| error.to_string())??;

    let width =
        crate::media_resources::card_width_for_scale_factor(if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        });
    card["cardPixelWidth"] = json!(width);
    card["assetPath"] = json!("");
    card["dimensions"] = json!("");
    if let Some(path) = media_path {
        let resource = if let Some(original) = original_image {
            presentation::resolve_image_card(path, original, refresh, width).await
        } else {
            crate::media_resources::resolve_for_card_width(
                path.clone(),
                crate::media_resources::MediaIntent::Card,
                refresh,
                width,
            )
            .await
            .map(|media| (media, path))
        };
        apply_resolved_media_metadata(&mut card, resource, true);
    }
    Ok(card)
}

/// 按需为 WinUI 单活跃焦点卡片解析受控 GIF 动图副本路径（仅 Level 0 AutoPlayOnFocus 返回非空 animationPath）。
async fn resolve_card_animated_for_item(
    item: crate::clipboard::item::Item,
    width: u32,
) -> Result<serde_json::Value, String> {
    let hash = item.hash.clone();
    let item_type = item.item_type.to_string();
    let source_path = match item.item_type {
        crate::clipboard::item::ItemType::Image => {
            if !item.content.is_empty() {
                Some(item.content.clone())
            } else if !item.preview_content.is_empty() {
                Some(item.preview_content.clone())
            } else {
                None
            }
        }
        crate::clipboard::item::ItemType::File => {
            let content = item.content.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let info = crate::build_file_preview_info(content).ok()?;
                if info.kind == "single-preview" && !info.preview_path.is_empty() {
                    Some(info.preview_path)
                } else if !info.exists
                    && info.paths.len() == 1
                    && crate::is_image_preview_extension(&info.extension)
                    && !info.display_path.is_empty()
                {
                    Some(info.display_path)
                } else {
                    None
                }
            })
            .await
            .map_err(|error| error.to_string())?
        }
        _ => None,
    };

    let mut reply = json!({
        "hash": hash,
        "itemType": item_type,
        "assetPath": "",
        "cardPixelWidth": width,
        "animationPath": "",
        "animationSha256": "",
        "dimensions": "",
        "isGif": false,
        "media": serde_json::Value::Null,
    });
    let Some(path) = source_path else {
        return Ok(reply);
    };

    // 先解析当前卡片快照，再调用同快照协调入口 reconcile_display_card_with_animation：
    // 保证同路径原位换源（含同长同 mtime 替换为 201 帧 L1 或损坏 L2）时，静态海报 assetPath、
    // 受控动画副本 animationPath、内容摘要 animationSha256 与 media 元数据严格同源一致。
    let initial_card = crate::media_resources::resolve_for_card_width(
        path.clone(),
        crate::media_resources::MediaIntent::Card,
        false,
        width,
    )
    .await?;
    let (final_card, animation_path) = if initial_card.metadata.allows_gif_autoplay() {
        crate::media_resources::reconcile_display_card_with_animation(
            path.clone(),
            initial_card,
            width,
        )
        .await
    } else {
        (initial_card, String::new())
    };

    if final_card.metadata.width > 0 && final_card.metadata.height > 0 {
        reply["dimensions"] = json!(format!(
            "{} × {}",
            final_card.metadata.width, final_card.metadata.height
        ));
    }
    reply["isGif"] = json!(final_card.metadata.has_gif_animation());
    reply["media"] = presentation::media_details(&final_card.metadata, &path);
    if !final_card.metadata.preview_limited && !final_card.asset_path.is_empty() {
        reply["assetPath"] = json!(final_card.asset_path);
    }

    // 绝对守卫：仅当源字节真值确认 Level 0（AutoPlayOnFocus）且返回独立受控预览副本路径（绝非原盘路径）时下发，
    // 并同步附带受控副本内容的 64 位小写 hex SHA-256 供 WinUI 后台读盘后逐字节校验。
    if final_card.metadata.allows_gif_autoplay()
        && !animation_path.is_empty()
        && animation_path != path
    {
        let digest = match final_card.content_digest.filter(|value| value.len() == 64) {
            Some(value) => Some(value),
            None => {
                let copy_path = animation_path.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    use sha2::{Digest, Sha256};
                    let bytes = std::fs::read(&copy_path).ok()?;
                    Some(hex::encode(Sha256::digest(&bytes)))
                })
                .await
                .ok()
                .flatten()
            }
        };
        if let Some(sha256) = digest {
            reply["animationPath"] = json!(animation_path);
            reply["animationSha256"] = json!(sha256);
        }
    }
    Ok(reply)
}

async fn query_card_animated(hash: String, scale: f64) -> Result<serde_json::Value, String> {
    if hash.is_empty() {
        return Ok(json!({
            "hash": hash,
            "assetPath": "",
            "cardPixelWidth": 480,
            "animationPath": "",
            "animationSha256": "",
            "dimensions": "",
            "isGif": false,
            "media": serde_json::Value::Null,
        }));
    }
    let lookup_hash = hash.clone();
    let item = tauri::async_runtime::spawn_blocking(move || {
        crate::clipboard::try_get_by_hash(&lookup_hash)
    })
    .await
    .map_err(|error| error.to_string())?;
    let Some(item) = item else {
        // 卡片可能刚被删除或已被刷新淘汰：按安全空路径返回，令 WinUI 静默停播不弹误导报错。
        return Ok(json!({
            "hash": hash,
            "assetPath": "",
            "cardPixelWidth": 480,
            "animationPath": "",
            "animationSha256": "",
            "dimensions": "",
            "isGif": false,
            "media": serde_json::Value::Null,
        }));
    };

    let width =
        crate::media_resources::card_width_for_scale_factor(if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        });
    resolve_card_animated_for_item(item, width).await
}

fn native_color(input: &str) -> Option<serde_json::Value> {
    crate::clipboard::color::parse_color(input).map(|color| {
        json!({ "r": color.r, "g": color.g, "b": color.b,
            "a": (color.a * 255.0).round() as u8 })
    })
}

struct ClipboardActionGuard;

impl ClipboardActionGuard {
    fn acquire() -> Result<Self, String> {
        if ACTION_IN_FLIGHT.swap(true, std::sync::atomic::Ordering::AcqRel) {
            Err("Another clipboard action is already running".to_string())
        } else {
            Ok(Self)
        }
    }
}

impl Drop for ClipboardActionGuard {
    fn drop(&mut self) {
        ACTION_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
    }
}

fn should_show_paste_fallback_notice_for_error(error: &str) -> bool {
    // 剪贴板已被外部替换导致粘贴中止时，副本已不在剪贴板上，严禁弹出“请手动粘贴”误导用户误贴外部内容。
    !crate::is_paste_clipboard_changed_error(error)
}

fn format_winui_paste_error(error: &str) -> String {
    crate::strip_paste_error_code(error).to_string()
}

fn should_show_fallback_notice_without_auto_paste(
    receipt_check: Result<(), String>,
) -> Result<bool, String> {
    match receipt_check {
        Ok(()) => Ok(true),
        Err(err) => Err(format_winui_paste_error(&err)),
    }
}

async fn run_history_action(
    app: AppHandle,
    hash: String,
    paste: bool,
    plain_text: bool,
    quick_trigger: Option<String>,
) -> Result<serde_json::Value, String> {
    let _action = ClipboardActionGuard::acquire()?;
    let info = crate::history_item_action_info(hash.clone()).await?;
    if plain_text && !["Text", "TextFile", "Link"].contains(&info.item_type.as_str()) {
        return Err("This record is not text".into());
    }
    if let Some(path) = info.missing_paths.first() {
        return Err(format!("Source file is missing: {path}"));
    }
    let permission_flow = paste.then(|| {
        winui_paste_permission_flow(crate::check_paste_accessibility_permission().granted)
    });
    // 写板前先锁定已核实意图与目标进程，确保真多帧 GIF 仅在自动粘贴至 EXCEL.EXE 时走首帧静态兼容。
    let write_intent = match permission_flow {
        Some(WinUiPastePermissionFlow::AutoPaste) => {
            if let Some(target) = crate::windows_paste_focus::Target::recorded() {
                crate::ImageWriteIntent::AutoPaste { target }
            } else {
                crate::ImageWriteIntent::CopyOnly
            }
        }
        _ => crate::ImageWriteIntent::CopyOnly,
    };
    let receipt =
        crate::copy_history_record_with_intent(app.clone(), hash.clone(), plain_text, write_intent)
            .await
            .map_err(|err| format_winui_paste_error(&err))?;
    if let Some(flow) = permission_flow {
        match flow {
            WinUiPastePermissionFlow::FallbackCopyWithNotice => {
                hide_for_queue_paste()?;
                crate::restore_foreground_app_before_paste();
                // 无自动粘贴权限回退前也须复核回执：若剪贴板已变或不可验，绝不弹出手动粘贴提示。
                should_show_fallback_notice_without_auto_paste(receipt.require_current())?;
                let notice_app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::show_paste_fallback_notice(notice_app).await;
                });
                Ok(json!({ "message": "Copied" }))
            }
            WinUiPastePermissionFlow::AutoPaste => {
                // 粘贴隐藏必须立即退出屏幕并释放 WS_EX_TOPMOST，避免与 120ms 后的 Ctrl+V 发生动画竞争。
                hide_for_queue_paste()?;
                let result = tauri::async_runtime::spawn_blocking(move || {
                    crate::paste(
                        &hash,
                        quick_trigger.as_ref().map(|_| true),
                        quick_trigger,
                        receipt,
                    )
                })
                .await
                .map_err(|error| error.to_string())?;
                if let Err(error) = result {
                    if should_show_paste_fallback_notice_for_error(&error) {
                        let notice_app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = crate::show_paste_fallback_notice(notice_app).await;
                        });
                    }
                    return Err(format_winui_paste_error(&error));
                }
                Ok(json!({ "message": "Pasted" }))
            }
        }
    } else {
        Ok(json!({ "message": "Copied" }))
    }
}

fn refresh() {
    if let Ok(panel) = api() {
        // SAFETY: this export only posts a refresh message to the native UI thread.
        let result = unsafe { (panel.refresh)() };
        if result < 0 {
            log::debug!(
                "WinUI history refresh was deferred (HRESULT 0x{:08X})",
                result as u32
            );
        }
    }
}

fn refresh_tags() {
    if let Ok(panel) = api() {
        // SAFETY: this export only posts a tag-list refresh message to the native UI thread.
        let result = unsafe { (panel.refresh_tags)() };
        if result < 0 {
            log::debug!(
                "WinUI tag refresh was deferred (HRESULT 0x{:08X})",
                result as u32
            );
        }
    }
}

fn should_reopen_panel_after_action_error(_op: &str) -> bool {
    false
}

fn should_refresh_after_toggle(visible_after_toggle: bool) -> bool {
    visible_after_toggle
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WinUiPastePermissionFlow {
    AutoPaste,
    FallbackCopyWithNotice,
}

fn winui_paste_permission_flow(has_permission: bool) -> WinUiPastePermissionFlow {
    if has_permission {
        WinUiPastePermissionFlow::AutoPaste
    } else {
        WinUiPastePermissionFlow::FallbackCopyWithNotice
    }
}

fn bounded_card_display_text(
    item_type: &crate::clipboard::item::ItemType,
    content: &str,
    text_content: &str,
) -> String {
    let raw = if text_content.is_empty() {
        content
    } else {
        text_content
    };
    if *item_type == crate::clipboard::item::ItemType::Text
        && raw.len() > crate::clipboard_budget::TEXT_PREVIEW_BYTES
    {
        crate::clipboard_budget::text_preview(raw.as_bytes().to_vec())
            .map(|preview| preview.text)
            .unwrap_or_else(|_| crate::clipboard_budget::limit_error())
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pack_languages_refresh_once_through_labels() {
        for code in ["zh-Hant", "ja", "ko", "fr", "de", "es", "pt"] {
            assert_eq!(super::bilingual_flag(code), None, "{code}");
        }
        assert_eq!(super::bilingual_flag("English"), Some(true));
        assert_eq!(super::bilingual_flag("Chinese"), Some(false));
    }

    #[test]
    fn history_summary_keeps_record_identity_when_editing_changes_its_hash() {
        let summary = |hash: &str| {
            super::history_summary(crate::history_views::HistoryRef {
                id: 42,
                hash: hash.into(),
                item_type: crate::clipboard::item::ItemType::Text,
                time: 123,
                label: 1,
                pinned: false,
                pinned_at: 0,
                tags: vec![crate::clipboard::item::ItemTag {
                    id: 7,
                    name: "Work".into(),
                }],
                app_source: "Notepad".into(),
                app_icon_path: String::new(),
                source_metadata: Default::default(),
                title_color: String::new(),
                preview_text: "Full preview".into(),
                is_rich_text: false,
                link_resource: String::new(),
                has_ocr_text: false,
            })
        };
        let before = summary("old-hash");
        let after = summary("new-hash");
        assert_eq!(before["id"], 42);
        assert_eq!(before["id"], after["id"]);
        assert_ne!(before["hash"], after["hash"]);
        assert_eq!(after["previewText"], "Full preview");
        assert_eq!(after["tags"][0]["id"], 7);
        assert_eq!(after["favorite"], true);
    }

    #[test]
    fn oversized_results_return_a_small_error_with_the_same_request_identity() {
        let data = serde_json::json!({"preview":"x".repeat(4 * 1024 * 1024)});
        let bytes = super::response_bytes(123, "query", Ok(data)).unwrap();
        assert!(bytes.len() < 4 * 1024 * 1024);
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["id"], 123);
        assert_eq!(value["op"], "query");
        assert!(value["error"].is_string());
        assert!(value.get("data").is_none());
        let small =
            super::response_bytes(124, "query", Ok(serde_json::json!({"text":"中文😀"}))).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&small).unwrap();
        assert_eq!(value["data"]["text"], "中文😀");
    }

    #[test]
    fn history_refresh_keeps_loaded_pages_with_a_bounded_request() {
        assert_eq!(super::query_page_size(0).unwrap(), 36);
        assert_eq!(super::query_page_size(72).unwrap(), 72);
        assert_eq!(super::query_page_size(10_000).unwrap(), 10_000);
        assert!(super::query_page_size(usize::MAX).is_err());
    }
    #[test]
    fn clipboard_action_guard_rejects_duplicates_and_releases_on_drop() {
        let first = super::ClipboardActionGuard::acquire().unwrap();
        assert!(super::ClipboardActionGuard::acquire().is_err());
        drop(first);
        assert!(super::ClipboardActionGuard::acquire().is_ok());
    }

    #[test]
    fn native_colors_reuse_the_existing_css_color_parser() {
        for value in ["#0B86FF", "rgb(11, 134, 255)"] {
            assert_eq!(
                super::native_color(value),
                Some(serde_json::json!({"r":11,"g":134,"b":255,"a":255}))
            );
        }
        assert_eq!(
            super::native_color("rgba(11, 134, 255, 0.5)").unwrap()["a"],
            128
        );
        assert!(super::native_color("hsl(0, 100%, 50%)").is_some());
        assert!(super::native_color("invalid").is_none());
    }

    #[test]
    fn native_filter_tabs_map_to_the_existing_history_filters() {
        for (selected, expected) in [
            ("all", "__all"),
            ("favorite", "__favorite"),
            ("Text", r#"__filter:{"mode":"all","item_type":"Text"}"#),
            ("Image", r#"__filter:{"mode":"all","item_type":"Image"}"#),
            ("Link", r#"__filter:{"mode":"all","item_type":"Link"}"#),
            ("Color", r#"__filter:{"mode":"all","item_type":"Color"}"#),
            ("File", r#"__filter:{"mode":"all","item_type":"File"}"#),
        ] {
            assert_eq!(super::history_filter_label(selected, ""), expected);
        }
        assert_eq!(super::history_filter_label("unexpected", ""), "__all");
    }

    #[test]
    fn tag_filter_composes_with_favorites_and_content_types() {
        for (filter, expected) in [
            ("all", serde_json::json!({"mode":"all", "tag_name":"Work"})),
            (
                "favorite",
                serde_json::json!({"mode":"all", "favorite":true, "tag_name":"Work"}),
            ),
            (
                "Image",
                serde_json::json!({"mode":"all", "item_type":"Image", "tag_name":"Work"}),
            ),
        ] {
            let label = super::history_filter_label(filter, "Work");
            let payload = label.strip_prefix("__filter:").expect("filter prefix");
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(payload).unwrap(),
                expected
            );
        }
    }

    #[test]
    #[ignore = "requires the Windows App SDK runtime and an interactive desktop"]
    fn native_shell_parity() {
        let _app_data_guard = crate::TEST_APP_DATA_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let poster_root = tempfile::tempdir().expect("create isolated tempdir for GIF poster");
        let previous_app_data = {
            let mut slot = crate::GLOBAL_APP_DATA_DIR
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            slot.replace(poster_root.path().to_string_lossy().into_owned())
        };
        struct RestorePosterEnv {
            previous_app_data: Option<String>,
        }
        impl Drop for RestorePosterEnv {
            fn drop(&mut self) {
                std::env::remove_var("VPASTE_WINUI_PR1_GIF_POSTER_PATH");
                let mut slot = crate::GLOBAL_APP_DATA_DIR
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *slot = self.previous_app_data.take();
            }
        }
        let _restore_poster_env = RestorePosterEnv { previous_app_data };

        // 在隔离目录构造双帧红/蓝不透明 GIF，经真实 Rust media_resources 生成静态 PNG 海报传给 WinUI 自测 3405。
        let gif_path = poster_root.path().join("isolated-red-blue.gif");
        {
            let file = std::fs::File::create(&gif_path).expect("create isolated red/blue GIF");
            let mut encoder = image::codecs::gif::GifEncoder::new(file);
            for rgba in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        4,
                        4,
                        image::Rgba(rgba),
                    )))
                    .expect("encode isolated GIF frame");
            }
        }
        let poster =
            tauri::async_runtime::block_on(crate::media_resources::resolve_for_card_width(
                gif_path.to_string_lossy().into_owned(),
                crate::media_resources::MediaIntent::Card,
                false,
                240,
            ))
            .expect("resolve isolated GIF card poster via media_resources");
        assert!(poster.metadata.has_gif_animation());
        assert!(!poster.asset_path.is_empty());
        assert!(crate::valid_png_cache_file(std::path::Path::new(
            &poster.asset_path
        )));
        std::env::set_var("VPASTE_WINUI_PR1_GIF_POSTER_PATH", &poster.asset_path);

        let result = (|| {
            super::initialize_native(false, true)?;
            let panel = super::api()?;
            let preferences = serde_json::to_vec(&super::behavior::from_config(
                &crate::config::Config::default(),
            ))
            .unwrap();
            super::check_hresult("test preferences", unsafe {
                (panel.set_behavior)(preferences.as_ptr(), preferences.len())
            })?;
            // SAFETY: the native exports marshal show and synthetic control
            // assertions to the owning STA. No AppHandle or user data is used.
            if std::env::var_os("VPASTE_WINUI_TRAY_CHECK").is_none() {
                super::check_hresult("show", unsafe { (panel.show)() })?;
            }
            let test = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_shell_parity\0".as_ptr().cast(),
                )
            };
            if test.is_null() {
                return Err("WinUI shell regression export is missing".to_string());
            }
            // SAFETY: Debug test ABI; stage is written before the call returns.
            let test: unsafe extern "C" fn(*mut u32) -> i32 = unsafe { std::mem::transmute(test) };
            let mut stage = 0;
            let result = unsafe { test(&mut stage) };
            eprintln!(
                "WinUI shell parity: stage={stage}, HRESULT=0x{:08X}",
                result as u32
            );
            super::check_hresult(&format!("shell parity stage {stage}"), result)
        })();
        super::shutdown();
        assert!(result.is_ok(), "native shell failed: {result:?}");
    }

    #[test]
    #[ignore = "requires the Windows App SDK runtime and an interactive desktop"]
    fn native_batch2_regressions() {
        let result = (|| -> Result<(), String> {
            super::initialize_native(false, false)?;
            let panel = super::api()?;
            // SAFETY: Debug 测试导出在同一 STA 上验证 Batch 2 所有交互/焦点/同步/渲染修复回归。
            let test = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_batch2_regressions\0".as_ptr().cast(),
                )
            };
            if test.is_null() {
                return Err("WinUI batch2 regression export is missing".to_string());
            }
            let test: unsafe extern "C" fn(*mut u32) -> i32 = unsafe { std::mem::transmute(test) };
            let mut stage = 0;
            let status = unsafe { test(&mut stage) };
            eprintln!(
                "WinUI batch2 regressions: stage={stage}, HRESULT=0x{:08X}",
                status as u32
            );
            super::check_hresult(&format!("batch2 regressions stage {stage}"), status)
        })();
        super::shutdown();
        assert!(
            result.is_ok(),
            "native batch2 regressions failed: {result:?}"
        );
    }

    #[test]
    #[ignore = "requires the Windows App SDK runtime and an interactive desktop"]
    fn native_stage1_diagnostics_and_erase_bkgnd() {
        let temp = tempfile::tempdir().unwrap();
        let diag_path = temp
            .path()
            .join("logs")
            .join(crate::WINUI_DIAGNOSTICS_LOG_FILE);
        let result = (|| -> Result<(), String> {
            super::initialize_native_with_diagnostics(false, true, Some(&diag_path))?;
            let panel = super::api()?;
            let test = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_stage1_diagnostics\0".as_ptr().cast(),
                )
            };
            if test.is_null() {
                return Err("WinUI stage1 diagnostics test export is missing".to_string());
            }
            let wide_path = super::wide_null(diag_path.as_os_str());
            // SAFETY: Debug 测试导出在同一 STA 上验证 WM_POWERBROADCAST、WM_ERASEBKGND、
            // 去白框画刷与脱敏诊断日志轮转，且只操作隔离临时目录。
            let test: unsafe extern "C" fn(*const u16, *mut u32) -> i32 =
                unsafe { std::mem::transmute(test) };
            let mut stage = 0;
            let status = unsafe { test(wide_path.as_ptr(), &mut stage) };
            eprintln!(
                "WinUI stage1 diagnostics probe: stage={stage}, HRESULT=0x{:08X}",
                status as u32
            );
            super::check_hresult(&format!("stage1 diagnostics probe stage {stage}"), status)?;
            let saved = std::fs::read_to_string(&diag_path)
                .map_err(|err| format!("read diagnostics log failed: {err}"))?;
            let resume_entries = saved.matches("event=power_resume_first_show").count();
            if resume_entries != 1 {
                return Err(format!(
                    "expected exactly 1 power_resume_first_show entry in diagnostics log, got {resume_entries}: {saved}"
                ));
            }
            Ok(())
        })();
        super::shutdown();
        assert!(
            result.is_ok(),
            "native stage1 diagnostics probe failed: {result:?}"
        );
    }

    #[test]
    #[ignore = "requires the Windows App SDK runtime and an interactive desktop"]
    fn native_history_queue_refresh_and_shutdown() {
        let result = super::initialize_native(false, true);
        let shown = result.as_ref().map(|_| {
            let panel = super::api()?;
            // SAFETY: the test uses the live panel export and checks its HRESULT.
            super::check_hresult("show", unsafe { (panel.show)() })?;
            super::check_hresult("single-click mode", unsafe { (panel.set_click_mode)(true) })?;
            super::check_hresult("double-click mode", unsafe {
                (panel.set_click_mode)(false)
            })?;
            // SAFETY: Debug-only test export runs synthetic rendering/selection
            // cases on the native STA. No AppHandle or user database is used.
            let test = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_history_and_queue\0".as_ptr().cast(),
                )
            };
            if test.is_null() {
                return Err("WinUI regression test export is missing".to_string());
            }
            let fixtures = [
                ("C:/docs/report.pdf", "single-icon", false),
                ("C:/notes.txt", "single-icon", false),
                ("C:/project/package.json", "single-icon", false),
                ("C:/project/example.toml", "single-icon", false),
                ("C:/unknown.something-vpaste", "single-icon", false),
                ("C:/documents", "single-folder", false),
                ("C:/notes.txt", "multiple", true),
                ("C:/notes.txt", "multiple", false),
            ].map(|(path, kind, mixed)| {
                let info = crate::FilePreviewInfo {
                    kind: kind.into(), paths: if kind == "multiple" {
                        vec![path.into(), "C:/report.pdf".into(), "C:/README.md".into()]
                    } else { vec![path.into()] },
                    exists: true, missing_paths: vec![], display_path: path.into(),
                    secondary_text: String::new(), extension: path.rsplit('.').next().unwrap().into(),
                    preview_path: String::new(), contains_directories: mixed,
                    image_width: None, image_height: None,
                };
                super::file_icons::presentation(&info, "English")
            });
            let fixtures = serde_json::to_vec(&fixtures).map_err(|error| error.to_string())?;
            // SAFETY: Debug-only ABI copies fixture bytes before returning.
            let test: unsafe extern "C" fn(*const u8, usize, *mut u32) -> i32 = unsafe { std::mem::transmute(test) };
            let mut stage = 0;
            // SAFETY: stage lives for the whole call; the DLL writes it only
            // before returning, never from its asynchronous UI callback.
            let result = unsafe { test(fixtures.as_ptr(), fixtures.len(), &mut stage) };
            eprintln!(
                "WinUI native history/queue regression: stage={stage}, HRESULT=0x{:08X}",
                result as u32
            );
            super::check_hresult(&format!("history/queue regression stage {stage}"), result)?;
            // Exercise real window key messages, not only the handler helper.
            let route = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_preview_key_route\0".as_ptr().cast(),
                )
            };
            if route.is_null() {
                return Err("WinUI key-route test export is missing".into());
            }
            // SAFETY: same Debug test ABI as above; it targets synthetic controls only.
            let route: unsafe extern "C" fn(*mut u32) -> i32 =
                unsafe { std::mem::transmute(route) };
            let routed = unsafe { route(&mut stage) };
            eprintln!(
                "WinUI posted Space regression: stage={stage}, HRESULT=0x{:08X}",
                routed as u32
            );
            if routed == 1 {
                eprintln!("SKIPPED posted Space: Windows did not grant foreground focus to the test window; manual keyboard verification is still required.");
            } else {
                super::check_hresult(&format!("posted Space regression stage {stage}"), routed)?;
            }
            super::check_hresult("tag refresh", unsafe { (panel.refresh_tags)() })
        });
        super::shutdown();
        assert!(result.is_ok(), "native initialization failed: {result:?}");
        assert!(matches!(shown, Ok(Ok(()))), "native show failed: {shown:?}");
    }

    #[test]
    fn winui_regression_paste_action_error_and_toggle_hide_policy() {
        assert!(!super::should_reopen_panel_after_action_error("paste"));
        assert!(!super::should_reopen_panel_after_action_error("pastePlain"));
        assert!(!super::should_reopen_panel_after_action_error("quickPaste"));
        assert!(!super::should_refresh_after_toggle(false));
        assert!(super::should_refresh_after_toggle(true));
        // 拖拽且面板已因拖出自动隐藏时，忽略中途 show/toggle；其余状态均正常放行。
        assert!(super::should_ignore_visibility_command_during_hidden_drag(
            true, false
        ));
        assert!(!super::should_ignore_visibility_command_during_hidden_drag(
            true, true
        ));
        assert!(!super::should_ignore_visibility_command_during_hidden_drag(
            false, false
        ));
        assert!(!super::should_ignore_visibility_command_during_hidden_drag(
            false, true
        ));
        assert_eq!(
            super::winui_paste_permission_flow(false),
            super::WinUiPastePermissionFlow::FallbackCopyWithNotice
        );
        assert_eq!(
            super::winui_paste_permission_flow(true),
            super::WinUiPastePermissionFlow::AutoPaste
        );
    }

    #[test]
    fn winui_regression_large_text_card_query_is_bounded_and_summary_tracks_resources() {
        let oversized_text = "A".repeat(5 * 1024 * 1024);
        let display_text = super::bounded_card_display_text(
            &crate::clipboard::item::ItemType::Text,
            &oversized_text,
            "",
        );
        let encoded = super::bridge::response(
            1,
            "card",
            Ok(serde_json::json!({ "displayText": display_text })),
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        assert!(
            parsed.get("error").is_none(),
            "oversized Text card exceeded bridge budget: {}",
            parsed["error"]
        );

        let base_ref = || crate::history_views::HistoryRef {
            id: 10,
            hash: "hash-res".into(),
            item_type: crate::clipboard::item::ItemType::Link,
            time: 99,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: vec![],
            app_source: "Browser".into(),
            app_icon_path: String::new(),
            source_metadata: Default::default(),
            title_color: String::new(),
            preview_text: "Example".into(),
            is_rich_text: true,
            link_resource: "C:\\cache\\icon.png:favicon".into(),
            has_ocr_text: true,
        };
        let without_resource = super::history_summary(crate::history_views::HistoryRef {
            is_rich_text: false,
            link_resource: String::new(),
            has_ocr_text: false,
            ..base_ref()
        });
        let with_resource = super::history_summary(base_ref());
        assert_ne!(without_resource, with_resource);
        assert_eq!(with_resource["isRichText"], true);
        assert_eq!(with_resource["linkResource"], "C:\\cache\\icon.png:favicon");
        assert_eq!(with_resource["hasOcrText"], true);
    }

    #[test]
    fn winui_regression_query_history_respects_bridge_budget() {
        // 模拟全量刷新携带数百条含超长字段的历史摘要时，不应触发 4 MiB bridge 溢出错误，
        // 而是按预算截断并保持正确的 hasMore / nextId / nextTime 分页游标。
        let large_preview = "P".repeat(24 * 1024);
        let refs = (0..220_usize)
            .map(|idx| crate::history_views::HistoryRef {
                id: 1000 - idx,
                hash: format!("hash-{idx}"),
                item_type: crate::clipboard::item::ItemType::Text,
                time: (5000 - idx) as u64,
                label: 0,
                pinned: false,
                pinned_at: 0,
                tags: vec![],
                app_source: "Code.exe".into(),
                app_icon_path: String::new(),
                source_metadata: Default::default(),
                title_color: String::new(),
                preview_text: large_preview.clone(),
                is_rich_text: false,
                link_resource: String::new(),
                has_ocr_text: false,
            })
            .collect::<Vec<_>>();
        let payload = super::pack_history_query_page(
            refs,
            false,
            crate::clipboard::item::HistoryCursor {
                pinned: false,
                pinned_at: 0,
                time: 4781,
                id: 781,
            },
            vec!["alpha".into()],
            super::MAX_QUERY_PAYLOAD_BYTES,
        );
        let kept_count = payload["items"].as_array().unwrap().len();
        assert!(kept_count > 0 && kept_count < 220);
        assert_eq!(payload["knownCount"], kept_count);
        assert_eq!(payload["hasMore"], true);
        assert_eq!(payload["nextId"], 1000 - (kept_count - 1));
        assert_eq!(payload["nextTime"], 5000 - (kept_count as u64 - 1));
        let encoded = super::bridge::response(77, "query", Ok(payload)).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        assert!(
            parsed.get("error").is_none(),
            "packed history query exceeded bridge limit: {:?}",
            parsed.get("error")
        );
    }

    #[test]
    fn winui_regression_query_generation_cancels_superseded_search() {
        let older = super::next_query_generation();
        assert_eq!(super::current_query_generation(), older);
        assert!(super::is_query_generation_current(older));

        let newer = super::next_query_generation();
        assert!(!super::is_query_generation_current(older));
        assert!(super::is_query_generation_current(newer));
    }

    #[test]
    fn winui_startup_coordinator_and_runtime_floor_match_2_6_5_0() {
        // The startup state machine itself is covered by
        // main_panel_mode::tests::production_state_machine_coordinates_default_fallback_explicit_failure_and_webview_guard.
        // This keeps the WinUI-specific runtime floor and bootstrap error text.
        assert_eq!(super::RUNTIME_MAJOR_MINOR, 0x0002_0006);
        assert_eq!(super::RUNTIME_MIN_VERSION, 0x0002_0006_0005_0000);
        assert_eq!(super::package_version(2, 6, 5, 0), 562_975_723_552_768);

        // 显式 --main-ui=winui 在 Runtime 缺失时必须返回清晰可操作的错误。
        let runtime_error = super::format_bootstrap_error(
            "WinUI runtime initialization failed (HRESULT 0x80070490)",
        );
        assert!(runtime_error.contains("Windows App Runtime 2.6.5 (x64)"));
        assert!(runtime_error.contains("--main-ui=webview"));
    }

    #[test]
    fn winui_same_view_query_preserves_pending_link_previews_and_view_change_cancels_them() {
        let resources = crate::background_resources::BackgroundResources::default();
        resources.set_visible(true);
        let epoch = resources.epoch();

        // 首次查询链接视图并入队两条待抓取链接。
        super::sync_link_preview_view(&resources, epoch, 1, "", "Link", "").unwrap();
        let make_link = |id: usize| crate::clipboard::item::Item {
            id,
            hash: format!("winui-link-{id}"),
            content: format!("https://example.com/winui/{id}"),
            item_type: crate::clipboard::item::ItemType::Link,
            preview_content: String::new(),
            text_content: String::new(),
            rich_html: String::new(),
            app_source: String::new(),
            source_metadata: Default::default(),
            app_icon_path: String::new(),
            title_color: String::new(),
            time: id as u64,
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        };
        resources.test_enqueue_links(&[make_link(1), make_link(2)]);
        assert_eq!(resources.test_pending_link_count(), 2);

        // 模拟首条链接预览完成触发 clipboard-resources-updated -> refresh() -> 同条件 query：
        // 队列中剩余的链接预览任务不得被清空。
        super::sync_link_preview_view(&resources, epoch, 2, "", "Link", "").unwrap();
        assert_eq!(resources.test_pending_link_count(), 2);

        // 切换搜索词或筛选视图后，旧视图的待抓取链接队列应被立即清空。
        super::sync_link_preview_view(&resources, epoch, 3, "rust", "Link", "").unwrap();
        assert_eq!(resources.test_pending_link_count(), 0);
    }

    #[test]
    fn winui_restore_after_editor_payload_includes_updated_hash_when_present() {
        let with_hash: serde_json::Value =
            serde_json::from_slice(&super::editor_closed_event_bytes(Some("saved-hash"))).unwrap();
        assert_eq!(with_hash["op"], "editorClosed");
        assert_eq!(with_hash["data"]["hash"], "saved-hash");

        let empty: serde_json::Value =
            serde_json::from_slice(&super::editor_closed_event_bytes(Some(""))).unwrap();
        assert_eq!(empty["op"], "editorClosed");
        assert!(empty["data"].get("hash").is_none());

        let none: serde_json::Value =
            serde_json::from_slice(&super::editor_closed_event_bytes(None)).unwrap();
        assert_eq!(none["op"], "editorClosed");
        assert!(none["data"].get("hash").is_none());
    }

    #[test]
    fn winui_link_card_fields_respect_link_auto_preview_and_url_fallbacks() {
        let cached_path = if cfg!(windows) {
            r"C:\cache\link-preview.png"
        } else {
            "/cache/link-preview.png"
        };
        let cached_content =
            format!("https://example.com:8080/docs|||{cached_path}|||Example Docs|||image");

        let enabled = super::parse_link_card_fields(&cached_content, true);
        assert_eq!(enabled.media_path.as_deref(), Some(cached_path));
        assert_eq!(enabled.display_title, "Example Docs");
        assert_eq!(enabled.display_subtitle, "https://example.com:8080/docs");
        assert_eq!(enabled.image_kind, "image");

        let disabled = super::parse_link_card_fields(&cached_content, false);
        assert_eq!(disabled.media_path, None);
        assert_eq!(disabled.display_title, "Example Docs");
        assert_eq!(disabled.display_subtitle, "https://example.com:8080/docs");

        let port_url = super::parse_link_card_fields("https://example.com:8080/preview", false);
        assert_eq!(port_url.display_title, "example.com:8080");
        assert_eq!(
            port_url.display_subtitle,
            "https://example.com:8080/preview"
        );

        let no_scheme = super::parse_link_card_fields("example.com/docs", false);
        assert_eq!(no_scheme.display_title, "example.com/docs");
        assert_eq!(no_scheme.display_subtitle, "example.com/docs");

        let malformed = super::parse_link_card_fields("http://[::1", false);
        assert_eq!(malformed.display_title, "http://[::1");
        assert_eq!(malformed.display_subtitle, "http://[::1");

        let mailto = super::parse_link_card_fields("mailto:support@example.com", false);
        assert_eq!(mailto.display_title, "mailto:support@example.com");
        assert_eq!(mailto.display_subtitle, "mailto:support@example.com");
    }

    #[test]
    fn winui_sync_link_view_keeps_pending_links_regardless_of_generation_order() {
        let resources = crate::background_resources::BackgroundResources::default();
        let make_link = |id: usize| crate::clipboard::item::Item {
            id,
            hash: format!("sync-link-{id}"),
            content: format!("https://example.com/sync/{id}"),
            item_type: crate::clipboard::item::ItemType::Link,
            preview_content: String::new(),
            text_content: String::new(),
            rich_html: String::new(),
            app_source: String::new(),
            source_metadata: Default::default(),
            app_icon_path: String::new(),
            title_color: String::new(),
            time: id as u64,
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        };

        // 隐藏态即便被调用 enqueue/同步，也不会放行进入后台抓取队列。
        let hidden_epoch = resources.epoch();
        super::sync_link_preview_view(&resources, hidden_epoch, 1, "", "", "").unwrap();
        resources.test_enqueue_links(&[make_link(1)]);
        assert_eq!(resources.test_pending_link_count(), 0);

        // 面板显示后，即便 syncLinkPreviews（使用 current_query_generation=1）早于随后的同视图 query（next_query_generation=2）到达，
        // 也绝不会让新入队的待抓链接被空刷清掉。
        resources.set_visible(true);
        let visible_epoch = resources.epoch();
        super::sync_link_preview_view(&resources, visible_epoch, 1, "", "", "").unwrap();
        resources.test_enqueue_links(&[make_link(1), make_link(2)]);
        assert_eq!(resources.test_pending_link_count(), 2);

        super::sync_link_preview_view(&resources, visible_epoch, 2, "", "", "").unwrap();
        assert_eq!(
            resources.test_pending_link_count(),
            2,
            "syncLinkPreviews 与随后的同视图 query 不得互相抵消清空队列"
        );
    }

    #[test]
    fn winui_collect_sync_link_preview_records_filters_dedups_and_bounds() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        });
        crate::clipboard::db::init();

        let mut hashes = Vec::new();
        for idx in 1..=40 {
            let hash = format!("sync-db-link-{idx}");
            crate::clipboard::db::db()
                .execute(
                    "insert into clipboard(hash,time,content,preview_content,item_type,search_index,source,title_color,icon) values(?1,?2,?3,?3,'Link',1,'','','')",
                    rusqlite::params![hash, 1000 + idx, format!("https://example.com/{idx}")],
                )
                .unwrap();
            hashes.push(hash);
        }
        crate::clipboard::db::db()
            .execute(
                "insert into clipboard(hash,time,content,preview_content,item_type,search_index,source,title_color,icon) values('sync-db-text',2000,'plain text','plain text','Text',1,'','','')",
                [],
            )
            .unwrap();

        let mut query_hashes = vec![
            "sync-db-text".to_string(),
            "missing-hash".to_string(),
            hashes[0].clone(),
        ];
        query_hashes.extend(hashes.iter().cloned());
        let collected = super::collect_sync_link_preview_records(&query_hashes);
        assert_eq!(collected.len(), 36);
        assert_eq!(collected[0].hash, hashes[0]);
        assert!(collected
            .iter()
            .all(|item| item.item_type == crate::clipboard::item::ItemType::Link));

        crate::search::engine::shutdown_runtime_for_tests();
        crate::config::save(crate::config::Config::default());
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "requires the Windows App SDK runtime and an interactive desktop"]
    fn native_material_tuner_dev_probe() {
        let artifact_dir = std::env::var_os("VPASTE_WINUI_TUNER_ARTIFACT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let result = (|| -> Result<(), String> {
            super::initialize_native(false, true)?;
            let panel = super::api()?;
            let test = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_material_tuner\0".as_ptr().cast(),
                )
            };
            if test.is_null() {
                return Err("WinUI material tuner probe export is missing".to_string());
            }
            let wide_dir = super::wide_null(artifact_dir.as_os_str());
            let test: unsafe extern "C" fn(*const u16, *mut u32) -> i32 =
                unsafe { std::mem::transmute(test) };
            let mut stage = 0;
            let status = unsafe { test(wide_dir.as_ptr(), &mut stage) };
            eprintln!(
                "WinUI material tuner probe: stage={stage}, HRESULT=0x{:08X}",
                status as u32
            );
            super::check_hresult(&format!("material tuner probe stage {stage}"), status)
        })();
        super::shutdown();
        assert!(
            result.is_ok(),
            "native material tuner dev probe failed: {result:?}"
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "requires the Windows App SDK runtime and an interactive desktop"]
    fn native_transparency_slider_probe() {
        let result = (|| -> Result<(), String> {
            super::initialize_native(false, true)?;
            let panel = super::api()?;
            let test = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_transparency_slider\0".as_ptr().cast(),
                )
            };
            if test.is_null() {
                return Err("WinUI transparency slider probe export is missing".to_string());
            }
            let test: unsafe extern "C" fn(*mut u32) -> i32 = unsafe { std::mem::transmute(test) };
            let mut stage = 0;
            let status = unsafe { test(&mut stage) };
            eprintln!(
                "WinUI transparency slider probe: stage={stage}, HRESULT=0x{:08X}",
                status as u32
            );
            super::check_hresult(&format!("transparency slider probe stage {stage}"), status)
        })();
        super::shutdown();
        assert!(
            result.is_ok(),
            "native transparency slider probe failed: {result:?}"
        );
    }

    #[test]
    fn winui_bridge_pin_summary_and_ocr_inline_switch() {
        assert_eq!(super::bridge::PROTOCOL_VERSION, 17);
        let parsed: super::bridge::Request = serde_json::from_str(
            r#"{"id":9,"op":"pin","hash":"pin-h","pinned":true,"lastPinned":true,"lastPinnedAt":4444,"lastTime":3333,"lastId":22}"#,
        )
        .unwrap();
        assert_eq!(parsed.op, "pin");
        assert!(parsed.pinned);
        assert!(parsed.last_pinned);
        assert_eq!(parsed.last_pinned_at, 4444);
        assert_eq!(parsed.last_time, 3333);
        assert_eq!(parsed.last_id, 22);

        for op in [
            "nativeOcrSwitchLocal",
            "nativeOcrCancelDownload",
            "nativeOcrDismissHint",
        ] {
            let ocr_req: super::bridge::Request =
                serde_json::from_str(&format!(r#"{{"id":10,"op":"{op}","argument":"42"}}"#))
                    .unwrap();
            assert_eq!(ocr_req.op, op);
            assert_eq!(ocr_req.argument, "42");
        }

        let pinned_ref = crate::history_views::HistoryRef {
            id: 50,
            hash: "pin-h".into(),
            item_type: crate::clipboard::item::ItemType::Text,
            time: 1000,
            label: 0,
            pinned: true,
            pinned_at: 9999,
            tags: vec![],
            app_source: "Notes".into(),
            app_icon_path: String::new(),
            source_metadata: Default::default(),
            title_color: String::new(),
            preview_text: "pinned card".into(),
            is_rich_text: false,
            link_resource: String::new(),
            has_ocr_text: false,
        };
        let summary = super::history_summary(pinned_ref.clone());
        assert_eq!(summary["pinned"], true);
        assert_eq!(summary["pinnedAt"], 9999);

        let page = super::pack_history_query_page(
            vec![pinned_ref],
            true,
            crate::clipboard::item::HistoryCursor {
                pinned: true,
                pinned_at: 9999,
                time: 1000,
                id: 50,
            },
            vec![],
            super::MAX_QUERY_PAYLOAD_BYTES,
        );
        assert_eq!(page["nextPinned"], true);
        assert_eq!(page["nextPinnedAt"], 9999);
        assert_eq!(page["nextTime"], 1000);
        assert_eq!(page["nextId"], 50);
        assert_eq!(page["hasMore"], true);
    }

    #[test]
    fn winui_bootstrap_shutdown_is_skipped_when_ui_thread_detached_or_timed_out() {
        assert!(!super::should_skip_bootstrap_shutdown(false, false));
        assert!(super::should_skip_bootstrap_shutdown(true, false));
        assert!(super::should_skip_bootstrap_shutdown(false, true));
        assert!(super::should_skip_bootstrap_shutdown(true, true));
        assert_eq!(super::HRESULT_ERROR_TIMEOUT as u32, 0x8007_05B4);
    }

    #[test]
    fn winui_main_thread_hotkey_dispatches_synchronously_without_requeueing() {
        assert!(!super::should_dispatch_synchronously_on_main_thread(0, 42));
        assert!(!super::should_dispatch_synchronously_on_main_thread(42, 99));
        assert!(super::should_dispatch_synchronously_on_main_thread(42, 42));

        let sync_ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sync_flag = sync_ran.clone();
        let mut deferred_called = false;
        super::dispatch_on_main_or_defer::<()>(
            42,
            42,
            move || {
                sync_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            },
            |_task| {
                deferred_called = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(sync_ran.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!deferred_called);

        let async_ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let async_flag = async_ran.clone();
        let mut deferred_box: Option<Box<dyn FnOnce() + Send>> = None;
        super::dispatch_on_main_or_defer::<()>(
            42,
            99,
            move || {
                async_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            },
            |task| {
                deferred_box = Some(task);
                Ok(())
            },
        )
        .unwrap();
        assert!(!async_ran.load(std::sync::atomic::Ordering::SeqCst));
        deferred_box.expect("worker thread call must defer")();
        assert!(async_ran.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn clipboard_changed_paste_failure_does_not_show_manual_paste_fallback_notice() {
        let changed = crate::paste_clipboard_changed_error();
        assert!(!super::should_show_paste_fallback_notice_for_error(
            &changed
        ));
        let display = super::format_winui_paste_error(&changed);
        assert!(!display.starts_with(crate::PASTE_CLIPBOARD_CHANGED_ERROR_CODE));
        assert!(!display.is_empty());

        // 权限不足、SendInput 失败或目标失焦但副本仍在板时，仍正常弹出手动粘贴提示。
        for intact_err in [
            "SendInput sent 0 of 4 paste events",
            "The original paste window is no longer active",
            "accessibility permission denied",
        ] {
            assert!(super::should_show_paste_fallback_notice_for_error(
                intact_err
            ));
            assert_eq!(super::format_winui_paste_error(intact_err), intact_err);
        }

        // 无自动粘贴权限回退分支同样按回执分流：副本在板允许提示，已换板则拒弹并去前缀。
        assert_eq!(
            super::should_show_fallback_notice_without_auto_paste(Ok(())),
            Ok(true)
        );
        let fallback_err =
            super::should_show_fallback_notice_without_auto_paste(Err(changed)).unwrap_err();
        assert!(!fallback_err.starts_with(crate::PASTE_CLIPBOARD_CHANGED_ERROR_CODE));
        assert!(!fallback_err.is_empty());
    }

    #[test]
    fn winui_card_animated_returns_controlled_copy_only_for_level0_and_empty_for_degraded() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _cleanup = crate::auto_cleanup::pause();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config {
            storage_dir: root.path().to_string_lossy().into_owned(),
            ..Default::default()
        });

        let make_item = |id: usize,
                         hash: &str,
                         item_type: crate::clipboard::item::ItemType,
                         content: String| crate::clipboard::item::Item {
            id,
            hash: hash.to_string(),
            content,
            item_type,
            preview_content: String::new(),
            text_content: String::new(),
            rich_html: String::new(),
            app_source: "Test".to_string(),
            source_metadata: Default::default(),
            app_icon_path: String::new(),
            title_color: String::new(),
            time: 1000 + id as u64,
            search_index: 1,
            label: 0,
            pinned: false,
            pinned_at: 0,
            tags: Vec::new(),
        };

        // 构造极简合法多帧 GIF（每帧 1x1 像素），用于验证 L0 / 单帧 / L1(201帧) / L2(4096x4096)。
        let make_gif = |width: u16, height: u16, frames: usize| -> Vec<u8> {
            let mut gif = b"GIF89a".to_vec();
            gif.extend(width.to_le_bytes());
            gif.extend(height.to_le_bytes());
            gif.extend([0x80, 0, 0, 255, 0, 0, 0, 0, 255]);
            for _ in 0..frames {
                gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
            }
            gif.push(0x3b);
            gif
        };

        // 1. Level 0（Image 与 File 单文件）：返回非空受控 SHA-256 预览副本（绝不等于原盘路径）。
        let l0_path = root.path().join("level0.gif");
        std::fs::write(&l0_path, make_gif(32, 32, 2)).unwrap();
        let l0_str = l0_path.to_string_lossy().into_owned();
        let l0_image = tauri::async_runtime::block_on(super::resolve_card_animated_for_item(
            make_item(
                1,
                "l0-img",
                crate::clipboard::item::ItemType::Image,
                l0_str.clone(),
            ),
            480,
        ))
        .unwrap();
        let l0_anim_path = l0_image["animationPath"].as_str().unwrap();
        assert!(!l0_anim_path.is_empty());
        assert_ne!(l0_anim_path, l0_str, "严禁直接下发原盘路径");
        assert!(std::path::Path::new(l0_anim_path).is_file());
        assert_eq!(l0_image["media"]["previewTier"], "autoPlayOnFocus");
        assert_eq!(l0_image["isGif"], true);

        let l0_file = tauri::async_runtime::block_on(super::resolve_card_animated_for_item(
            make_item(
                2,
                "l0-file",
                crate::clipboard::item::ItemType::File,
                serde_json::to_string(&vec![l0_str.clone()]).unwrap(),
            ),
            480,
        ))
        .unwrap();
        let l0_file_anim = l0_file["animationPath"].as_str().unwrap();
        assert!(!l0_file_anim.is_empty());
        assert_ne!(l0_file_anim, l0_str);
        assert_eq!(l0_file["media"]["previewTier"], "autoPlayOnFocus");

        // 2. 单帧静态 GIF（StaticImage）：animationPath 强制为空，isGif=false。
        let single_path = root.path().join("single.gif");
        std::fs::write(&single_path, make_gif(32, 32, 1)).unwrap();
        let single_reply = tauri::async_runtime::block_on(super::resolve_card_animated_for_item(
            make_item(
                3,
                "single-gif",
                crate::clipboard::item::ItemType::Image,
                single_path.to_string_lossy().into_owned(),
            ),
            480,
        ))
        .unwrap();
        assert_eq!(single_reply["animationPath"], "");
        assert_eq!(single_reply["media"]["previewTier"], "staticImage");
        assert_eq!(single_reply["isGif"], false);

        // 3. Level 1（201 帧超预算）：animationPath 强制为空，previewTier=staticPosterOnly，isGif=true。
        let l1_path = root.path().join("level1-201f.gif");
        std::fs::write(&l1_path, make_gif(16, 16, 201)).unwrap();
        let l1_reply = tauri::async_runtime::block_on(super::resolve_card_animated_for_item(
            make_item(
                4,
                "l1-gif",
                crate::clipboard::item::ItemType::Image,
                l1_path.to_string_lossy().into_owned(),
            ),
            480,
        ))
        .unwrap();
        assert_eq!(l1_reply["animationPath"], "");
        assert_eq!(l1_reply["media"]["previewTier"], "staticPosterOnly");
        assert_eq!(l1_reply["media"]["degradeReason"], "tooManyFrames");
        assert_eq!(l1_reply["isGif"], true);

        // 4. Level 2（4096x4096 超单帧像素预算与缺失文件）：animationPath 强制为空，previewTier=metadataPlaceholderOnly。
        let l2_path = root.path().join("level2-4096.gif");
        std::fs::write(&l2_path, make_gif(4096, 4096, 2)).unwrap();
        let l2_reply = tauri::async_runtime::block_on(super::resolve_card_animated_for_item(
            make_item(
                5,
                "l2-gif",
                crate::clipboard::item::ItemType::Image,
                l2_path.to_string_lossy().into_owned(),
            ),
            480,
        ))
        .unwrap();
        assert_eq!(l2_reply["animationPath"], "");
        assert_eq!(l2_reply["media"]["previewTier"], "metadataPlaceholderOnly");
        assert_eq!(l2_reply["media"]["degradeReason"], "resolutionTooLarge");

        let missing_path = root.path().join("missing-anim.gif");
        let missing_reply = tauri::async_runtime::block_on(super::resolve_card_animated_for_item(
            make_item(
                6,
                "missing-gif",
                crate::clipboard::item::ItemType::Image,
                missing_path.to_string_lossy().into_owned(),
            ),
            480,
        ))
        .unwrap();
        assert_eq!(missing_reply["animationPath"], "");
        assert_eq!(missing_reply["animationSha256"], "");
        assert_eq!(missing_reply["assetPath"], "");
        assert_eq!(
            missing_reply["media"]["previewTier"],
            "metadataPlaceholderOnly"
        );
        assert_eq!(missing_reply["media"]["degradeReason"], "sourceMissing");

        // 5. 同路径原位换源回归（红线 02/04）：A（L0 可播）被同路径 201 帧 L1 B 替换后，
        //    resolve_card_animated_for_item 必须返回空 animationPath/animationSha256、L1 元数据，
        //    并将同快照 assetPath 刷新为 B 的新静态海报（绝不残留 A 海报），且 L0 摘要严格等于受控副本 SHA-256。
        let inplace_path = root.path().join("inplace-swap.gif");
        let bytes_a = make_gif(16, 16, 3);
        std::fs::write(&inplace_path, &bytes_a).unwrap();
        let reply_a = tauri::async_runtime::block_on(super::resolve_card_animated_for_item(
            make_item(
                7,
                "inplace-swap",
                crate::clipboard::item::ItemType::Image,
                inplace_path.to_string_lossy().into_owned(),
            ),
            480,
        ))
        .unwrap();
        let anim_path_a = reply_a["animationPath"].as_str().unwrap().to_string();
        let anim_sha_a = reply_a["animationSha256"].as_str().unwrap().to_string();
        let poster_path_a = reply_a["assetPath"].as_str().unwrap().to_string();
        assert!(!anim_path_a.is_empty());
        assert_ne!(anim_path_a, inplace_path.to_string_lossy());
        assert_eq!(anim_sha_a.len(), 64);
        assert!(!poster_path_a.is_empty());
        {
            use sha2::{Digest, Sha256};
            let copy_bytes = std::fs::read(&anim_path_a).unwrap();
            assert_eq!(hex::encode(Sha256::digest(&copy_bytes)), anim_sha_a);
        }

        // 原位覆写为 201 帧 L1 B（不同尺寸/像素，强制刷新静态海报）。
        let bytes_b_l1 = make_gif(20, 20, 201);
        std::fs::write(&inplace_path, &bytes_b_l1).unwrap();
        let reply_b = tauri::async_runtime::block_on(super::resolve_card_animated_for_item(
            make_item(
                7,
                "inplace-swap",
                crate::clipboard::item::ItemType::Image,
                inplace_path.to_string_lossy().into_owned(),
            ),
            480,
        ))
        .unwrap();
        assert_eq!(reply_b["animationPath"], "");
        assert_eq!(reply_b["animationSha256"], "");
        assert_eq!(reply_b["media"]["previewTier"], "staticPosterOnly");
        assert_eq!(reply_b["media"]["degradeReason"], "tooManyFrames");
        let poster_path_b = reply_b["assetPath"].as_str().unwrap().to_string();
        assert!(!poster_path_b.is_empty());
        assert_ne!(
            poster_path_b, poster_path_a,
            "原位换源为 201 帧 L1 B 后必须返回新静态海报路径，绝不可残留旧 A 海报"
        );

        crate::config::save(crate::config::Config::default());
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "requires the Windows App SDK runtime and an interactive desktop"]
    fn native_focus_activation_and_outside_click_probe() {
        let result = (|| -> Result<(), String> {
            super::initialize_native(false, true)?;
            let panel = super::api()?;
            let test = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_focus_activation\0".as_ptr().cast(),
                )
            };
            if test.is_null() {
                return Err("WinUI focus activation probe export is missing".to_string());
            }
            let test: unsafe extern "C" fn(*mut u32) -> i32 = unsafe { std::mem::transmute(test) };
            let mut stage = 0;
            let status = unsafe { test(&mut stage) };
            eprintln!(
                "WinUI focus activation probe: stage={stage}, HRESULT=0x{:08X}",
                status as u32
            );
            super::check_hresult(&format!("focus activation probe stage {stage}"), status)
        })();
        super::shutdown();
        assert!(
            result.is_ok(),
            "native focus activation probe failed: {result:?}"
        );
    }

    // 极简无损 GIF LZW 编码器（固定 4 色全局调色板，min_code_size=2），保证每帧字节与 GCE Disposal=2 100% 精确可控。
    #[cfg(debug_assertions)]
    fn encode_gif_lzw_min2(indices: &[u8]) -> Vec<u8> {
        const MIN_CODE_SIZE: u8 = 2;
        const CLEAR_CODE: u16 = 4;
        const EOI_CODE: u16 = 5;
        const MAX_TABLE_SIZE: usize = 4096;

        let mut bit_buf: u32 = 0;
        let mut bit_count: u8 = 0;
        let mut stream: Vec<u8> = Vec::with_capacity(indices.len() / 2 + 16);

        let emit = |code: u16,
                    code_size: u8,
                    bit_buf: &mut u32,
                    bit_count: &mut u8,
                    stream: &mut Vec<u8>| {
            *bit_buf |= (code as u32) << *bit_count;
            *bit_count += code_size;
            while *bit_count >= 8 {
                stream.push((*bit_buf & 0xFF) as u8);
                *bit_buf >>= 8;
                *bit_count -= 8;
            }
        };

        let mut table: std::collections::HashMap<(u16, u8), u16> = std::collections::HashMap::new();
        let mut next_code: u16 = 6;
        let mut code_size: u8 = MIN_CODE_SIZE + 1;

        emit(
            CLEAR_CODE,
            code_size,
            &mut bit_buf,
            &mut bit_count,
            &mut stream,
        );
        if let Some((&first, rest)) = indices.split_first() {
            let mut prefix: u16 = first as u16;
            for &sym in rest {
                if let Some(&existing) = table.get(&(prefix, sym)) {
                    prefix = existing;
                } else {
                    emit(prefix, code_size, &mut bit_buf, &mut bit_count, &mut stream);
                    if (next_code as usize) < MAX_TABLE_SIZE {
                        // 解码器在读取下一个编码前已插入的条目比编码器少 1，因此需在当前编码刚达 2^code_size 时再升码宽。
                        if next_code == (1u16 << code_size) && code_size < 12 {
                            code_size += 1;
                        }
                        table.insert((prefix, sym), next_code);
                        next_code += 1;
                    } else {
                        emit(
                            CLEAR_CODE,
                            code_size,
                            &mut bit_buf,
                            &mut bit_count,
                            &mut stream,
                        );
                        table.clear();
                        next_code = 6;
                        code_size = MIN_CODE_SIZE + 1;
                    }
                    prefix = sym as u16;
                }
            }
            emit(prefix, code_size, &mut bit_buf, &mut bit_count, &mut stream);
        }
        emit(
            EOI_CODE,
            code_size,
            &mut bit_buf,
            &mut bit_count,
            &mut stream,
        );
        if bit_count > 0 {
            stream.push((bit_buf & 0xFF) as u8);
        }

        // 组装 GIF LZW 子块（每块至多 255 字节，以 0x00 结尾）。
        let mut out = Vec::with_capacity(stream.len() + stream.len() / 255 + 4);
        out.push(MIN_CODE_SIZE);
        for chunk in stream.chunks(255) {
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
        }
        out.push(0x00);
        out
    }

    // 构造精确 GIF89a 多帧动图（调色板：0=透明、1=纯红、2=纯蓝、3=纯绿；支持 Disposal=2、延迟与 loop=0）。
    #[cfg(debug_assertions)]
    fn build_probe_gif89a(width: u16, height: u16, delay_cs: u16, frames: &[Vec<u8>]) -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&width.to_le_bytes());
        gif.extend_from_slice(&height.to_le_bytes());
        // 全局调色板标志=1、色深=8bit、大小=4色 (0x91)，背景索引=0，宽高比=0。
        gif.extend_from_slice(&[0x91, 0x00, 0x00]);
        // 4 色全局调色板：0=(0,0,0)透明, 1=(255,0,0)纯红, 2=(0,0,255)纯蓝, 3=(0,255,0)纯绿。
        gif.extend_from_slice(&[
            0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00,
        ]);
        // NETSCAPE2.0 无限循环扩展（loop=0）。
        gif.extend_from_slice(&[
            0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0',
            0x03, 0x01, 0x00, 0x00, 0x00,
        ]);

        for frame_indices in frames {
            assert_eq!(frame_indices.len(), width as usize * height as usize);
            // Graphic Control Extension：Disposal=2（Restore to Background）+ Transparent Flag=1 => packed=0x09，透明索引=0。
            gif.extend_from_slice(&[
                0x21,
                0xF9,
                0x04,
                0x09,
                (delay_cs & 0xFF) as u8,
                (delay_cs >> 8) as u8,
                0x00,
                0x00,
            ]);
            // Image Descriptor：覆盖完整逻辑画布。
            gif.push(0x2C);
            gif.extend_from_slice(&0u16.to_le_bytes());
            gif.extend_from_slice(&0u16.to_le_bytes());
            gif.extend_from_slice(&width.to_le_bytes());
            gif.extend_from_slice(&height.to_le_bytes());
            gif.push(0x00);
            gif.extend_from_slice(&encode_gif_lzw_min2(frame_indices));
        }
        gif.push(0x3B);
        gif
    }

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "requires the Windows App SDK runtime and an interactive desktop"]
    fn native_gif_streaming_probe() {
        use image::AnimationDecoder;
        use std::io::Cursor;

        let temp_dir = tempfile::tempdir().expect("创建隔离探针临时目录失败");
        let dir_path = temp_dir.path();

        // 1. 构造 64x64 透明双帧 GIF（120ms/帧、loop=0、Disposal=2）：
        //    第 0 帧左半不透明纯红 / 右半全透明；第 1 帧清背景后右半不透明纯蓝 / 左半全透明。
        let mut frame0 = vec![0u8; 64 * 64];
        let mut frame1 = vec![0u8; 64 * 64];
        for y in 0..64usize {
            for x in 0..64usize {
                if x < 32 {
                    frame0[y * 64 + x] = 1; // 纯红
                    frame1[y * 64 + x] = 0; // 全透明
                } else {
                    frame0[y * 64 + x] = 0; // 全透明
                    frame1[y * 64 + x] = 2; // 纯蓝
                }
            }
        }
        let transparent_two_frame_bytes = build_probe_gif89a(64, 64, 12, &[frame0, frame1]);

        // 使用生产级 gif_inspect 与 image::GifDecoder 双重验证样本正确性（含 Disposal=2 清背景）。
        let inspect_two = crate::gif_inspect::inspect_gif(
            &transparent_two_frame_bytes,
            crate::clipboard_budget::ImageOperation::Automatic,
        )
        .expect("透明双帧 GIF 探测失败");
        assert_eq!(inspect_two.kind, crate::gif_inspect::GifKind::ValidAnimated);
        assert_eq!((inspect_two.width, inspect_two.height), (64, 64));
        assert_eq!(inspect_two.frame_count, 2);
        assert!(inspect_two.all_frames_verified);

        let decoded_frames: Vec<_> =
            image::codecs::gif::GifDecoder::new(Cursor::new(&transparent_two_frame_bytes))
                .expect("GifDecoder 初始化失败")
                .into_frames()
                .collect::<Result<Vec<_>, _>>()
                .expect("GifDecoder 帧解码失败");
        assert_eq!(decoded_frames.len(), 2);
        // 核验第 0 帧：左纯红、右全透明。
        assert_eq!(
            decoded_frames[0].buffer().get_pixel(8, 32).0,
            [255, 0, 0, 255]
        );
        assert_eq!(decoded_frames[0].buffer().get_pixel(48, 32).0, [0, 0, 0, 0]);
        // 核验第 1 帧：Disposal=2 清背景后左全透明、右纯蓝。
        assert_eq!(decoded_frames[1].buffer().get_pixel(8, 32).0, [0, 0, 0, 0]);
        assert_eq!(
            decoded_frames[1].buffer().get_pixel(48, 32).0,
            [0, 0, 255, 255]
        );

        // 生成第 0 帧静态 PNG 海报（严格复用生产 decode_gif_first_frame_rgba）。
        let poster_rgba = crate::gif_inspect::decode_gif_first_frame_rgba(
            &transparent_two_frame_bytes,
            crate::clipboard_budget::ImageOperation::Automatic,
        )
        .expect("生成第 0 帧静态 PNG 失败");
        let poster_path = dir_path.join("transparent_poster_frame0.png");
        poster_rgba
            .save(&poster_path)
            .expect("保存第 0 帧静态 PNG 失败");

        let two_frame_path = dir_path.join("transparent_two_frame.gif");
        let delete_target_path = dir_path.join("delete_lock_target.gif");
        std::fs::write(&two_frame_path, &transparent_two_frame_bytes).expect("写入双帧 GIF 失败");
        std::fs::write(&delete_target_path, &transparent_two_frame_bytes)
            .expect("写入删除测试 GIF 失败");

        // 2. 构造中等代表性多帧 GIF（320x240、20 帧、每帧变化色块）与小 GIF（64x64、4 帧）。
        let mut medium_frames = Vec::with_capacity(20);
        for f in 0..20usize {
            let mut pixels = vec![0u8; 320 * 240];
            for y in 0..240usize {
                for x in 0..320usize {
                    let stripe = ((x / 16) + (y / 16) + f) % 4;
                    pixels[y * 320 + x] = stripe as u8;
                }
            }
            medium_frames.push(pixels);
        }
        let medium_gif_bytes = build_probe_gif89a(320, 240, 8, &medium_frames);
        let inspect_med = crate::gif_inspect::inspect_gif(
            &medium_gif_bytes,
            crate::clipboard_budget::ImageOperation::Automatic,
        )
        .expect("中等 20 帧 GIF 探测失败");
        assert_eq!(inspect_med.kind, crate::gif_inspect::GifKind::ValidAnimated);
        assert_eq!(inspect_med.frame_count, 20);
        assert!(inspect_med.all_frames_verified);
        assert!(medium_gif_bytes.len() <= crate::clipboard_budget::ANIMATION_SOURCE_BYTES as usize);
        std::fs::write(dir_path.join("medium_320x240_20f.gif"), &medium_gif_bytes)
            .expect("写入中等 GIF 失败");

        let mut small_frames = Vec::with_capacity(4);
        for f in 0..4usize {
            let mut pixels = vec![0u8; 64 * 64];
            let color = ((f % 3) + 1) as u8;
            for y in 0..64usize {
                for x in 0..64usize {
                    if ((x / 8) + f) % 2 == 0 {
                        pixels[y * 64 + x] = color;
                    }
                }
            }
            small_frames.push(pixels);
        }
        let small_gif_bytes = build_probe_gif89a(64, 64, 8, &small_frames);
        let inspect_small = crate::gif_inspect::inspect_gif(
            &small_gif_bytes,
            crate::clipboard_budget::ImageOperation::Automatic,
        )
        .expect("小 4 帧 GIF 探测失败");
        assert_eq!(
            inspect_small.kind,
            crate::gif_inspect::GifKind::ValidAnimated
        );
        assert_eq!(inspect_small.frame_count, 4);
        assert!(inspect_small.all_frames_verified);
        std::fs::write(dir_path.join("small_64x64_4f.gif"), &small_gif_bytes)
            .expect("写入小 GIF 失败");

        eprintln!(
            "[GIF_PROBE][FIXTURES] twoFrame={}B posterPng={}B medium320x240x20={}B small64x64x4={}B",
            transparent_two_frame_bytes.len(),
            std::fs::metadata(&poster_path).map(|m| m.len()).unwrap_or(0),
            medium_gif_bytes.len(),
            small_gif_bytes.len(),
        );

        let result = (|| -> Result<(), String> {
            super::initialize_native(false, true)?;
            let panel = super::api()?;
            let test = unsafe {
                super::GetProcAddress(
                    panel._module.as_ptr(),
                    b"vpaste_winui_test_gif_streaming_probe\0".as_ptr().cast(),
                )
            };
            if test.is_null() {
                return Err("WinUI GIF streaming probe export is missing".to_string());
            }
            let wide_dir = super::wide_null(dir_path.as_os_str());
            let test: unsafe extern "C" fn(*const u16, *mut u32) -> i32 =
                unsafe { std::mem::transmute(test) };
            let mut stage = 0;
            let status = unsafe { test(wide_dir.as_ptr(), &mut stage) };
            eprintln!(
                "WinUI GIF streaming probe: stage={stage}, HRESULT=0x{:08X}",
                status as u32
            );
            super::check_hresult(&format!("GIF streaming probe stage {stage}"), status)
        })();
        super::shutdown();
        assert!(
            result.is_ok(),
            "native GIF streaming probe failed: {result:?}"
        );
    }
}
