//! Observe the executor reported by our own helper while it is still running.
//! No termination rights: only the spawning host may interrupt its Child.
use std::time::{Duration, Instant};
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

pub struct Executor {
    #[cfg(windows)]
    handle: OwnedHandle,
    #[cfg(not(windows))]
    pid: u32,
}

impl Executor {
    pub fn watch(pid: u32) -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
            // SAFETY: OpenProcess returns a new owned handle or null.
            let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
            if raw.is_null() { return Err(std::io::Error::last_os_error()); }
            Ok(Self { handle: unsafe { OwnedHandle::from_raw_handle(raw) } })
        }
        #[cfg(not(windows))]
        {
            std::fs::metadata("/proc/self/stat").map_err(|_| std::io::Error::new(
                std::io::ErrorKind::Unsupported, "process observation requires procfs",
            ))?;
            std::fs::metadata(format!("/proc/{pid}/stat"))?;
            Ok(Self { pid })
        }
    }

    #[cfg(windows)]
    pub fn exited(&self) -> bool {
        use windows_sys::Win32::{Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT}, System::Threading::WaitForSingleObject};
        // SAFETY: the owned process handle stays alive throughout the wait.
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => true,
            WAIT_TIMEOUT => false,
            _ => panic!("cannot observe executor: {}", std::io::Error::last_os_error()),
        }
    }

    #[cfg(not(windows))]
    pub fn exited(&self) -> bool {
        match std::fs::read_to_string(format!("/proc/{}/stat", self.pid)) {
            Ok(s) => s.rsplit(')').next().and_then(|r| r.split_whitespace().next()) == Some("Z"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::metadata("/proc/self/stat").expect("unsupported: procfs disappeared");
                true
            }
            Err(e) => panic!("cannot observe executor: {e}"),
        }
    }

    #[allow(dead_code)]
    pub fn wait_ms(&self, start: Instant) -> Option<u128> {
        while !self.exited() {
            if start.elapsed() >= Duration::from_secs(10) { return None; }
            std::thread::sleep(Duration::from_millis(5));
        }
        Some(start.elapsed().as_millis())
    }
}
