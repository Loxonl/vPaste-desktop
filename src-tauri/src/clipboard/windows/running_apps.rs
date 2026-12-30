//! The apps offered in the ignored-app setting: those with a window, and picked `.exe` files.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};

use super::listen;
use crate::clipboard::{windows_app_source, AppSourceOption};

/// Apps that own a window on the desktop, under the names and icons a copy would record.
pub(crate) fn running_app_options() -> Vec<AppSourceOption> {
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: the callback runs only during this call and receives the vector passed here.
    let result = unsafe {
        EnumWindows(
            Some(collect_window),
            LPARAM(&mut windows as *mut Vec<HWND> as isize),
        )
    };
    if let Err(error) = result {
        log::warn!("Failed to list the open windows: {error}");
    }
    let own = std::process::id();
    let processes: HashSet<u32> = windows
        .into_iter()
        .filter_map(app_process)
        .filter(|pid| *pid != 0 && *pid != own)
        .collect();
    windows_app_source::running_sources(processes.into_iter().filter_map(listen::process_exe_path))
        .into_iter()
        .map(|(source, exe)| option(source, exe))
        .collect()
}

/// `None` when the file is not a program that can be recognized when it copies.
pub(crate) fn app_option_for_file(path: &str) -> Option<AppSourceOption> {
    if !windows_app_source::is_executable_file_name(path) || !Path::new(path).is_file() {
        return None;
    }
    // A running process reports the real file, in the case it has on disk.
    let exe = std::fs::canonicalize(path)
        .ok()
        .and_then(|path| {
            path.to_str()
                .map(windows_app_source::without_verbatim_prefix)
        })
        .map_or_else(|| PathBuf::from(path), PathBuf::from);
    let source = windows_app_source::source_name_for_exe(&exe)
        .filter(|name| !windows_app_source::is_vpaste_app_source(name))?;
    Some(option(source, exe))
}

fn option(source: String, exe: PathBuf) -> AppSourceOption {
    AppSourceOption {
        icon_path: listen::icon_for_exe(&source, exe),
        source,
    }
}

unsafe extern "system" fn collect_window(window: HWND, windows: LPARAM) -> BOOL {
    // SAFETY: `running_app_options` passes a live vector and waits for the enumeration.
    unsafe { &mut *(windows.0 as *mut Vec<HWND>) }.push(window);
    BOOL(1)
}

/// The process of the app that a top-level window belongs to, if it is an app window.
fn app_process(window: HWND) -> Option<u32> {
    // SAFETY: these calls only read; for a window closed meanwhile they fail.
    unsafe {
        if !IsWindowVisible(window).as_bool() || GetWindowTextLengthW(window) == 0 {
            return None;
        }
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        if style & WS_EX_TOOLWINDOW.0 != 0 && style & WS_EX_APPWINDOW.0 == 0 {
            return None;
        }
        let mut bounds = RECT::default();
        GetWindowRect(window, &mut bounds).ok()?;
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            return None;
        }
    }
    let class = class_name(window);
    let store_frame = class == "ApplicationFrameWindow";
    // Windows on another virtual desktop are cloaked too, so this only rules out the store
    // apps that Windows keeps suspended in the background.
    if (store_frame || class == "Windows.UI.Core.CoreWindow") && cloaked(window) {
        return None;
    }
    let host = process_of(window);
    if store_frame {
        hosted_process(window, host)
    } else {
        Some(host)
    }
}

/// A store app draws in a child window of a frame that another process owns.
fn hosted_process(frame: HWND, host: u32) -> Option<u32> {
    struct Search {
        host: u32,
        found: u32,
    }
    unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `hosted_process` passes a live value and waits for the enumeration.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let pid = process_of(window);
        if pid == 0 || pid == search.host {
            return BOOL(1);
        }
        search.found = pid;
        BOOL(0)
    }
    let mut search = Search { host, found: 0 };
    // SAFETY: the callback runs only during this call and receives the value passed here.
    unsafe {
        let _ = EnumChildWindows(
            frame,
            Some(visit),
            LPARAM(&mut search as *mut Search as isize),
        );
    }
    (search.found != 0).then_some(search.found)
}

fn process_of(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: writes one integer; a closed window leaves it at zero.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

fn class_name(window: HWND) -> String {
    let mut buffer = [0_u16; 256];
    // SAFETY: the binding passes the buffer with its length.
    let length = unsafe { GetClassNameW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(length).unwrap_or(0)])
}

fn cloaked(window: HWND) -> bool {
    let mut value = 0_u32;
    // SAFETY: the attribute is one 32-bit value.
    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&mut value as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && value != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_program_gets_the_name_a_copy_would_record() {
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
        let picked = app_option_for_file(shell.to_str().unwrap()).expect("explorer is an app");
        assert!(picked.source.eq_ignore_ascii_case("explorer"));
        let upper = app_option_for_file(&shell.to_str().unwrap().to_uppercase()).unwrap();
        assert_eq!(upper.source, picked.source);

        let folder = shell.parent().unwrap().to_str().unwrap();
        assert_eq!(app_option_for_file(folder), None);
        assert_eq!(app_option_for_file(&format!("{folder}\\missing.exe")), None);
        assert_eq!(app_option_for_file(&format!("{folder}\\win.ini")), None);
    }

    #[test]
    fn listing_the_running_apps_leaves_this_process_out() {
        let own = std::env::current_exe().unwrap();
        let own = windows_app_source::source_name_for_exe(&own).unwrap();
        assert!(running_app_options()
            .iter()
            .all(|option| !option.source.is_empty() && option.source != own));
        assert_eq!(
            listen::process_exe_path(std::process::id())
                .and_then(|exe| windows_app_source::source_name_for_exe(&exe)),
            Some(own)
        );
    }
}
