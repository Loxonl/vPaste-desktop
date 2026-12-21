//! Process-wide counters for the resource tests. Never signal a PID from a snapshot.
#![allow(dead_code)]

#[cfg(windows)]
pub use win::*;
#[cfg(windows)]
mod win {
    use std::mem::size_of;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        System::{Diagnostics::ToolHelp::*, ProcessStatus::*, Threading::*},
    };

    pub fn handles() -> usize {
        let mut n = 0;
        // SAFETY: the pseudo-handle is for this process, and n is writable.
        assert_ne!(unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut n) }, 0);
        n as usize
    }

    pub fn rss_kb() -> u64 {
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        // SAFETY: the output buffer and its byte count refer to the same type.
        assert_ne!(unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size_of::<PROCESS_MEMORY_COUNTERS>() as u32) }, 0);
        counters.WorkingSetSize as u64 / 1024
    }

    fn snapshot() -> (usize, Vec<u32>) {
        let me = std::process::id();
        let mut threads = None;
        let mut children = Vec::new();
        // SAFETY: take ownership of the validated snapshot. Both calls write the
        // same initialized entry, with its size set before the first call.
        unsafe {
            let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            assert_ne!(raw, INVALID_HANDLE_VALUE, "cannot observe process resources");
            let snap = OwnedHandle::from_raw_handle(raw);
            let mut p = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            assert_ne!(Process32FirstW(snap.as_raw_handle(), &mut p), 0);
            loop {
                if p.th32ProcessID == me { threads = Some(p.cntThreads as usize); }
                if p.th32ParentProcessID == me { children.push(p.th32ProcessID); }
                if Process32NextW(snap.as_raw_handle(), &mut p) == 0 {
                    assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(ERROR_NO_MORE_FILES as i32));
                    break;
                }
            }
        }
        (threads.expect("missing test process"), children)
    }
    pub fn threads() -> usize { snapshot().0 }
    pub fn my_children() -> Vec<u32> { snapshot().1 }
}

#[cfg(not(windows))]
pub fn handles() -> usize { std::fs::read_dir("/proc/self/fd").expect("unsupported: procfs required").count() }
#[cfg(not(windows))]
pub fn threads() -> usize { std::fs::read_dir("/proc/self/task").expect("unsupported: procfs required").count() }
#[cfg(not(windows))]
pub fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1)?.parse().ok()).expect("missing VmRSS")
}
#[cfg(not(windows))]
pub fn my_children() -> Vec<u32> {
    let me = std::process::id();
    std::fs::read_dir("/proc").unwrap().filter_map(Result::ok).filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|p| std::fs::read_to_string(format!("/proc/{p}/stat")).ok().and_then(|s| s.rsplit(')').next()?.split_whitespace().nth(1)?.parse::<u32>().ok()) == Some(me))
        .collect()
}
