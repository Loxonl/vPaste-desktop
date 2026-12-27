//! Asks the system to leave the windows that show clipboard content out of screenshots,
//! recordings and screen shares.
//!
//! This is best effort. macOS honours the request only for some capture methods, and
//! ScreenCaptureKit on macOS 15 and later can record the windows anyway, so nothing may
//! rely on it to protect a secret.
//!
//! The setting and the list of windows are platform-neutral. Only macOS applies them today:
//! `set_content_protected` already maps to `SetWindowDisplayAffinity` for Tauri windows on
//! Windows, but the WinUI windows need their own call before the setting can be offered there.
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

pub(crate) fn covers(label: &str) -> bool {
    CLIPBOARD_CONTENT_WINDOWS.contains(&label)
}

/// Applies the setting to a window that was just built and is not shown yet. Reads the
/// setting only now that the window is registered, so a concurrent change reaches it too.
pub(crate) fn protect_new_window(window: &WebviewWindow) {
    if cfg!(target_os = "macos") && covers(window.label()) {
        set(window, crate::config::get().hide_in_screen_capture);
    }
}

/// Applies the setting to every open window, and to the native windows opened later.
pub(crate) fn apply(app: &AppHandle, hidden: bool) {
    if !cfg!(target_os = "macos") {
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
}

fn set(window: &WebviewWindow, hidden: bool) {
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
}
