//! Asks the system to leave the windows that show clipboard content out of screenshots,
//! recordings and screen shares.
//!
//! This is best effort. macOS honours the request only for some capture methods, and
//! ScreenCaptureKit on macOS 15 and later can record the windows anyway. Windows leaves the
//! windows out from Windows 10 2004 on and shows them black before that, without a guarantee
//! either. So nothing may rely on it to protect a secret.
//!
//! `set_content_protected` covers the Tauri windows on both systems; on Windows it maps to
//! `SetWindowDisplayAffinity`. The AppKit and WinUI windows need their own call.
use tauri::{AppHandle, Manager, WebviewWindow};

/// Settings, onboarding and release notes stay visible, so that they can be captured for
/// help requests and tutorials.
const CLIPBOARD_CONTENT_WINDOWS: &[&str] = &[
    "clipboard",
    "clipboardPreview",
    // The webpage shown inside the preview is a child window of its own.
    crate::browser_preview::LABEL,
    "textEditor",
    "pasteQueue",
];

#[cfg(target_os = "macos")]
extern "C" {
    fn vpaste_native_set_capture_hidden(hidden: bool);
}

const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "windows"));

pub(crate) fn covers(label: &str) -> bool {
    CLIPBOARD_CONTENT_WINDOWS.contains(&label)
}

#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsDisplayAffinityOutcome {
    /// 目标亲和性直接生效（关闭保护或 WDA_EXCLUDEFROMCAPTURE 成功）。
    Applied,
    /// WDA_EXCLUDEFROMCAPTURE 不可用，已显式回退为 WDA_MONITOR 黑框保护。
    DegradedToMonitor { exclude_error: u32 },
    /// 目标亲和性及回退均失败，返回 Win32 GetLastError 错误码。
    Failed { error: u32 },
}

#[cfg(any(test, target_os = "windows"))]
const WDA_NONE: u32 = 0x0000_0000;
#[cfg(any(test, target_os = "windows"))]
const WDA_MONITOR: u32 = 0x0000_0001;
#[cfg(any(test, target_os = "windows"))]
const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;

#[cfg(all(test, not(target_os = "windows")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsDisplayAffinityOutcome {
    Applied,
    DegradedToMonitor { exclude_error: u32 },
    Failed { error: u32 },
}

/// 统一的 Windows 窗口防截屏亲和性应用逻辑：开启时先尝试 WDA_EXCLUDEFROMCAPTURE，
/// 失败后显式回退 WDA_MONITOR，并准确区分直接成功、黑框降级与彻底失败。
#[cfg(any(test, target_os = "windows"))]
fn apply_windows_display_affinity_with(
    hidden: bool,
    mut set_affinity: impl FnMut(u32) -> Result<(), u32>,
) -> WindowsDisplayAffinityOutcome {
    if !hidden {
        return match set_affinity(WDA_NONE) {
            Ok(()) => WindowsDisplayAffinityOutcome::Applied,
            Err(error) => WindowsDisplayAffinityOutcome::Failed { error },
        };
    }
    match set_affinity(WDA_EXCLUDEFROMCAPTURE) {
        Ok(()) => WindowsDisplayAffinityOutcome::Applied,
        Err(exclude_error) => match set_affinity(WDA_MONITOR) {
            Ok(()) => WindowsDisplayAffinityOutcome::DegradedToMonitor { exclude_error },
            Err(error) => WindowsDisplayAffinityOutcome::Failed { error },
        },
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_hwnd_affinity(hwnd: isize, hidden: bool) -> WindowsDisplayAffinityOutcome {
    use windows::Win32::Foundation::{GetLastError, HWND};
    use windows::Win32::UI::WindowsAndMessaging::SetWindowDisplayAffinity;

    apply_windows_display_affinity_with(hidden, |affinity| {
        // SAFETY: hwnd 来自活着的 Tauri 顶级窗口，SetWindowDisplayAffinity 为同步只改窗口亲和性调用。
        if unsafe {
            SetWindowDisplayAffinity(
                HWND(hwnd),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_DISPLAY_AFFINITY(affinity),
            )
        }
        .is_ok()
        {
            Ok(())
        } else {
            Err(unsafe { GetLastError().0 })
        }
    })
}

/// Applies the setting to a window that was just built and is not shown yet. Reads the
/// setting only now that the window is registered, so a concurrent change reaches it too.
pub(crate) fn protect_new_window(window: &WebviewWindow) {
    if SUPPORTED && covers(window.label()) {
        set(window, crate::config::get().hide_in_screen_capture);
    }
}

/// 在窗口重显或 DWM/亚克力帧更新后复核防截屏亲和性，仅在开启保护时按需施加，避免遗漏。
pub(crate) fn reapply_on_show(window: &WebviewWindow) {
    if SUPPORTED && covers(window.label()) && crate::config::get().hide_in_screen_capture {
        set(window, true);
    }
}

/// Applies the setting to every open window, and to the native windows opened later.
pub(crate) fn apply(app: &AppHandle, hidden: bool) {
    if !SUPPORTED {
        return;
    }
    for (label, window) in app.webview_windows() {
        if covers(&label) {
            set(&window, hidden);
        }
    }
    #[cfg(target_os = "macos")]
    if let Err(error) = app.run_on_main_thread(move || {
        // SAFETY: AppKit main thread; Swift keeps the value and touches only its own windows.
        unsafe { vpaste_native_set_capture_hidden(hidden) };
    }) {
        log::warn!("Failed to update the capture setting of the native windows: {error}");
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if crate::winui_panel::ready() {
        if let Err(error) = crate::winui_panel::set_capture_hidden(hidden) {
            log::warn!("Failed to update the capture setting of the WinUI windows: {error}");
        }
    }
}

fn set(window: &WebviewWindow, hidden: bool) {
    #[cfg(target_os = "windows")]
    {
        match window.hwnd() {
            Ok(handle) => match apply_windows_hwnd_affinity(handle.0 as isize, hidden) {
                WindowsDisplayAffinityOutcome::Applied => {}
                WindowsDisplayAffinityOutcome::DegradedToMonitor { exclude_error } => {
                    log::warn!(
                        "Capture hiding for {} degraded to WDA_MONITOR (black box); WDA_EXCLUDEFROMCAPTURE error={exclude_error}",
                        window.label()
                    );
                }
                WindowsDisplayAffinityOutcome::Failed { error } => {
                    log::warn!(
                        "Failed to update the capture setting of {} (hidden={hidden}): Win32 error={error}",
                        window.label()
                    );
                }
            },
            Err(error) => {
                log::warn!(
                    "Failed to resolve HWND for capture setting of {}: {error}",
                    window.label()
                );
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    if let Err(error) = window.set_content_protected(hidden) {
        log::warn!(
            "Failed to update the capture setting of {}: {error}",
            window.label()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auxiliary_windows::WindowKind;

    #[test]
    fn only_windows_with_clipboard_content_are_hidden_from_capture() {
        for label in [
            "clipboard",
            crate::browser_preview::LABEL,
            WindowKind::ClipboardPreview.label(),
            WindowKind::TextEditor.label(),
            WindowKind::PasteQueue.label(),
        ] {
            assert!(covers(label), "{label}");
        }
        for label in [
            WindowKind::Config.label(),
            WindowKind::Changelog.label(),
            WindowKind::NativeOnboarding.label(),
            WindowKind::OnboardingPermission.label(),
            WindowKind::EmojiPicker.label(),
            WindowKind::TabEditor.label(),
            WindowKind::PasteFallbackNotice.label(),
            "trayMenu",
        ] {
            assert!(!covers(label), "{label}");
        }
    }

    #[test]
    fn windows_display_affinity_reports_direct_degraded_and_failed_outcomes() {
        let mut calls = Vec::new();
        assert_eq!(
            apply_windows_display_affinity_with(true, |affinity| {
                calls.push(affinity);
                Ok(())
            }),
            WindowsDisplayAffinityOutcome::Applied
        );
        assert_eq!(calls, [WDA_EXCLUDEFROMCAPTURE]);

        calls.clear();
        assert_eq!(
            apply_windows_display_affinity_with(true, |affinity| {
                calls.push(affinity);
                if affinity == WDA_EXCLUDEFROMCAPTURE {
                    Err(87)
                } else {
                    Ok(())
                }
            }),
            WindowsDisplayAffinityOutcome::DegradedToMonitor { exclude_error: 87 }
        );
        assert_eq!(calls, [WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR]);

        calls.clear();
        assert_eq!(
            apply_windows_display_affinity_with(true, |affinity| {
                calls.push(affinity);
                Err(if affinity == WDA_EXCLUDEFROMCAPTURE {
                    87
                } else {
                    5
                })
            }),
            WindowsDisplayAffinityOutcome::Failed { error: 5 }
        );
        assert_eq!(calls, [WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR]);

        calls.clear();
        assert_eq!(
            apply_windows_display_affinity_with(false, |affinity| {
                calls.push(affinity);
                Err(5)
            }),
            WindowsDisplayAffinityOutcome::Failed { error: 5 }
        );
        assert_eq!(calls, [WDA_NONE]);
    }
}
