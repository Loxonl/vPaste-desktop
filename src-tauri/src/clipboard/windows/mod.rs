#[cfg(target_os = "windows")]
mod capture_monitor;
#[cfg(target_os = "windows")]
mod diagnostics;
#[cfg(target_os = "windows")]
pub mod image_convert;
#[cfg(target_os = "windows")]
pub(crate) mod listen;
#[cfg(target_os = "windows")]
pub(crate) mod running_apps;
pub(crate) mod source_icons;
#[cfg(target_os = "windows")]
mod write_owner;

// OpenClipboard(NULL) is not a cross-thread lock inside our process. Serialize
// native access so the listener cannot read a partially restored payload or
// close another thread's clipboard handle.
static CLIPBOARD_ACCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn lock_clipboard_access() -> std::sync::MutexGuard<'static, ()> {
    CLIPBOARD_ACCESS
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

#[cfg(target_os = "windows")]
pub(crate) const DEFAULT_WRITE_OPEN_ATTEMPTS: usize = 8;
#[cfg(target_os = "windows")]
pub(crate) const DEFAULT_WRITE_OPEN_DELAY: std::time::Duration =
    std::time::Duration::from_millis(8);

#[cfg(target_os = "windows")]
pub(crate) fn open_clipboard_with_retry<T>(
    attempts: usize,
    delay: std::time::Duration,
    mut open: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    let max_attempts = attempts.max(1);
    let mut last_error = String::new();
    for attempt in 0..max_attempts {
        match open() {
            Ok(value) => return Ok(value),
            Err(err) => {
                last_error = err;
                if attempt + 1 < max_attempts && !delay.is_zero() {
                    std::thread::sleep(delay);
                }
            }
        }
    }
    Err(last_error)
}

#[cfg(target_os = "windows")]
pub(crate) fn require_write_owner_window() -> Result<usize, String> {
    write_owner::owner_window()
}

#[cfg(target_os = "windows")]
pub(crate) fn write_owner_window() -> usize {
    // 只读探活当前缓存句柄，绝不在写后校验中触发隐式重建。
    write_owner::current_cached_owner_window()
}

#[cfg(target_os = "windows")]
pub(crate) fn open_clipboard_for_write_with_delay(
    attempts: usize,
    delay: std::time::Duration,
) -> Result<clipboard_win::Clipboard, String> {
    // 严禁以 owner == 0 放行，始终绑定独立写板消息窗口。
    let owner = require_write_owner_window()?;
    open_clipboard_with_retry(attempts, delay, || {
        clipboard_win::Clipboard::new_for(owner as *mut std::ffi::c_void)
            .map_err(|err| err.to_string())
    })
}

#[cfg(target_os = "windows")]
pub(crate) fn open_clipboard_for_write() -> Result<clipboard_win::Clipboard, String> {
    open_clipboard_for_write_with_delay(DEFAULT_WRITE_OPEN_ATTEMPTS, DEFAULT_WRITE_OPEN_DELAY)
}

#[cfg(target_os = "windows")]
pub(crate) fn current_clipboard_owner() -> usize {
    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardOwner() -> *mut std::ffi::c_void;
    }

    // SAFETY: GetClipboardOwner 无前置参数约束，只读返回当前系统剪贴板所有者窗口句柄。
    unsafe { GetClipboardOwner() as usize }
}

#[cfg(all(test, target_os = "windows"))]
mod write_owner_tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;

    #[test]
    fn windows_write_owner_window_independent_of_capture_monitor() {
        // 1. 未启动 CaptureMonitor（capture_monitor 窗口为 0）时，独立写板窗口仍可用且非零。
        let before_monitor = capture_monitor::owner_window_for_test();
        let owner_without_monitor = require_write_owner_window().unwrap();
        assert_ne!(owner_without_monitor, 0);
        assert!(unsafe { IsWindow(HWND(owner_without_monitor as isize)) }.as_bool());
        if before_monitor == 0 {
            assert_eq!(capture_monitor::owner_window_for_test(), 0);
        }

        // 2. 模拟监听订阅失败（无活跃 CaptureMonitor 句柄）时，写板窗口独立保持有效。
        let simulated_subscribe_failed: Result<capture_monitor::CaptureMonitor, String> =
            Err("simulated listener subscribe failure".to_string());
        assert!(simulated_subscribe_failed.is_err());
        let owner_after_subscribe_fail = require_write_owner_window().unwrap();
        assert_eq!(owner_after_subscribe_fail, owner_without_monitor);

        // 3. 启动并退出 CaptureMonitor 后，写板窗口不随监听窗口销毁。
        let monitor = capture_monitor::CaptureMonitor::new().unwrap();
        let monitor_hwnd = capture_monitor::owner_window_for_test();
        assert_ne!(monitor_hwnd, 0);
        assert_ne!(monitor_hwnd as usize, owner_without_monitor);
        drop(monitor);
        assert_eq!(capture_monitor::owner_window_for_test(), 0);
        let owner_after_monitor_exit = require_write_owner_window().unwrap();
        assert_eq!(owner_after_monitor_exit, owner_without_monitor);
        assert!(unsafe { IsWindow(HWND(owner_after_monitor_exit as isize)) }.as_bool());

        // 4. 暂停剪贴板历史状态下，写板窗口仍保持有效非零 HWND。
        let previous_paused = crate::CLIPBOARD_HISTORY_PAUSED.swap(true, Ordering::SeqCst);
        let owner_while_paused = require_write_owner_window().unwrap();
        crate::CLIPBOARD_HISTORY_PAUSED.store(previous_paused, Ordering::SeqCst);
        assert_eq!(owner_while_paused, owner_without_monitor);
        assert!(unsafe { IsWindow(HWND(owner_while_paused as isize)) }.as_bool());
    }
}
