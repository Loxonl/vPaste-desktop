use clipboard_win::ErrorCode;
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, IsWindow, TranslateMessage,
    HMENU, HWND_MESSAGE, MSG,
};

const WRITE_OWNER_INIT_TIMEOUT: Duration = Duration::from_secs(3);

// 独立剪贴板写板所有者消息窗口缓存，彻底脱离后台监听线程生命周期。
// 锁序：所有业务路径均为 CLIPBOARD_ACCESS -> WRITE_OWNER_WINDOW；消息泵线程不持有任何 Rust Mutex，零死锁。
static WRITE_OWNER_WINDOW: Mutex<Option<usize>> = Mutex::new(None);

fn is_valid_window(hwnd: usize) -> bool {
    hwnd != 0 && unsafe { IsWindow(HWND(hwnd as isize)) }.as_bool()
}

/// 使用零容量同步通道交接窗口句柄 + 显式接收 ACK 握手：
/// 只要主线程超时未接收、或未显式确认接管（`ack_rx.recv() != Ok(true)`），
/// 后台线程必然立即调用 `destroy_window(hwnd)` 并退出，彻底根除容量 1 缓冲超时交接导致的孤儿窗口与线程泄漏。
fn spawn_write_owner_window_with_hooks<C, D, R, H>(
    timeout: Duration,
    create_window: C,
    destroy_window: D,
    run_loop: R,
    after_recv_timeout_before_drop: H,
) -> (Result<usize, String>, Option<thread::JoinHandle<()>>)
where
    C: FnOnce() -> Result<usize, String> + Send + 'static,
    D: Fn(usize) + Send + 'static,
    R: FnOnce(usize) + Send + 'static,
    H: FnOnce(),
{
    let (hwnd_tx, hwnd_rx) = mpsc::sync_channel::<Result<usize, String>>(0);
    let (ack_tx, ack_rx) = mpsc::sync_channel::<bool>(1);

    let handle = match thread::Builder::new()
        .name("vpaste-clipboard-write-owner".to_string())
        .spawn(move || {
            let hwnd = match create_window() {
                Ok(hwnd) if hwnd != 0 => hwnd,
                Ok(_) => {
                    let _ = hwnd_tx.send(Err(
                        "Clipboard write owner window is unavailable".to_string()
                    ));
                    return;
                }
                Err(err) => {
                    let _ = hwnd_tx.send(Err(err));
                    return;
                }
            };

            // 零容量同步交接 + 显式 ACK：主线程超时丢弃 hwnd_rx 或未发送 ack(true) 时，立即销毁窗口退出。
            if hwnd_tx.send(Ok(hwnd)).is_err() || ack_rx.recv() != Ok(true) {
                destroy_window(hwnd);
                return;
            }

            run_loop(hwnd);
            // 消息循环退出后主动确保窗口销毁，让主线程下次探活立即发现失效并自动重建。
            destroy_window(hwnd);
        }) {
        Ok(handle) => handle,
        Err(err) => {
            return (
                Err(format!(
                    "Failed to spawn clipboard write owner thread: {err}"
                )),
                None,
            );
        }
    };

    match hwnd_rx.recv_timeout(timeout) {
        Ok(Ok(hwnd)) if hwnd != 0 => {
            if ack_tx.send(true).is_err() {
                return (
                    Err("Clipboard write owner thread exited before activation ACK".to_string()),
                    Some(handle),
                );
            }
            (Ok(hwnd), Some(handle))
        }
        Ok(Ok(_)) => {
            drop(hwnd_rx);
            drop(ack_tx);
            (
                Err("Clipboard write owner window is unavailable".to_string()),
                Some(handle),
            )
        }
        Ok(Err(err)) => {
            drop(hwnd_rx);
            drop(ack_tx);
            (Err(err), Some(handle))
        }
        Err(err) => {
            after_recv_timeout_before_drop();
            // 先丢弃接收端唤醒可能阻塞在零容量 send 的后台线程，再丢弃 ack_tx 拒绝接管。
            drop(hwnd_rx);
            drop(ack_tx);
            (
                Err(format!(
                    "Timed out waiting for clipboard write owner window initialization: {err}"
                )),
                Some(handle),
            )
        }
    }
}

fn spawn_write_owner_window_with<C, D, R>(
    timeout: Duration,
    create_window: C,
    destroy_window: D,
    run_loop: R,
) -> Result<usize, String>
where
    C: FnOnce() -> Result<usize, String> + Send + 'static,
    D: Fn(usize) + Send + 'static,
    R: FnOnce(usize) + Send + 'static,
{
    spawn_write_owner_window_with_hooks(timeout, create_window, destroy_window, run_loop, || {}).0
}

fn spawn_write_owner_window() -> Result<usize, String> {
    spawn_write_owner_window_with(
        WRITE_OWNER_INIT_TIMEOUT,
        || {
            // SAFETY: STATIC 是系统内置窗口类，仅创建不可见消息窗口作为写板 owner，不显示 UI。
            let window = unsafe {
                CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    w!("vPasteClipboardWriteOwner"),
                    Default::default(),
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    HMENU::default(),
                    HINSTANCE::default(),
                    None,
                )
            };
            if window.0 == 0 {
                return Err(format!(
                    "Failed to create clipboard write owner window: {}",
                    ErrorCode::last_system()
                ));
            }
            Ok(window.0 as usize)
        },
        |hwnd| {
            // SAFETY: 仅在写板线程自身销毁由其创建的窗口句柄。
            if is_valid_window(hwnd) {
                unsafe {
                    let _ = DestroyWindow(HWND(hwnd as isize));
                }
            }
        },
        |_hwnd| {
            let mut msg = MSG::default();
            // SAFETY: 运行标准 Win32 消息循环，及时响应系统派发给 owner 窗口的剪贴板消息（如 WM_DESTROYCLIPBOARD）。
            while unsafe { GetMessageW(&mut msg, HWND(0), 0, 0) }.0 > 0 {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        },
    )
}

fn resolve_owner_window_with(
    slot: &Mutex<Option<usize>>,
    is_alive: impl Fn(usize) -> bool,
    spawn: impl FnOnce() -> Result<usize, String>,
) -> Result<usize, String> {
    let mut guard = slot.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(hwnd) = *guard {
        if is_alive(hwnd) {
            return Ok(hwnd);
        }
        *guard = None;
    }
    // 永不缓存失败结果，仅在成功创建有效非零句柄时写入缓存。
    match spawn() {
        Ok(hwnd) if hwnd != 0 => {
            *guard = Some(hwnd);
            Ok(hwnd)
        }
        Ok(_) => Err("Clipboard write owner window is unavailable".to_string()),
        Err(err) => Err(err),
    }
}

fn read_cached_owner_window_with(
    slot: &Mutex<Option<usize>>,
    is_alive: impl Fn(usize) -> bool,
) -> usize {
    let guard = slot.lock().unwrap_or_else(|err| err.into_inner());
    guard.filter(|&hwnd| is_alive(hwnd)).unwrap_or(0)
}

pub(crate) fn owner_window() -> Result<usize, String> {
    resolve_owner_window_with(
        &WRITE_OWNER_WINDOW,
        is_valid_window,
        spawn_write_owner_window,
    )
}

pub(crate) fn current_cached_owner_window() -> usize {
    // 仅做只读探活（不隐式重建），供 finish_internal_clipboard_write 核对写后期望 owner。
    read_cached_owner_window_with(&WRITE_OWNER_WINDOW, is_valid_window)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn write_owner_recovers_after_transient_spawn_failure() {
        let slot = Mutex::new(None);
        let first = resolve_owner_window_with(
            &slot,
            |hwnd| hwnd != 0,
            || Err("transient create failure".to_string()),
        );
        assert!(first.is_err());
        assert_eq!(read_cached_owner_window_with(&slot, |hwnd| hwnd != 0), 0);

        // 失败绝不被缓存，下次调用可正常恢复。
        let second = resolve_owner_window_with(&slot, |hwnd| hwnd != 0, || Ok(0x1234));
        assert_eq!(second.unwrap(), 0x1234);
        assert_eq!(
            read_cached_owner_window_with(&slot, |hwnd| hwnd != 0),
            0x1234
        );
    }

    #[test]
    fn write_owner_rebuilds_when_cached_window_becomes_invalid() {
        let slot = Mutex::new(Some(0x1000usize));
        let alive_hwnd = AtomicUsize::new(0x1000);
        let is_alive = |hwnd: usize| hwnd != 0 && hwnd == alive_hwnd.load(Ordering::SeqCst);

        assert_eq!(read_cached_owner_window_with(&slot, is_alive), 0x1000);

        // 模拟消息泵退出、窗口失效：只读探活必须返回 0 且不隐式重建。
        alive_hwnd.store(0, Ordering::SeqCst);
        assert_eq!(read_cached_owner_window_with(&slot, is_alive), 0);

        // 主动获取写板 owner 时自动重建有效新句柄。
        let rebuilt = resolve_owner_window_with(&slot, is_alive, || {
            alive_hwnd.store(0x2000, Ordering::SeqCst);
            Ok(0x2000)
        })
        .unwrap();
        assert_eq!(rebuilt, 0x2000);
        assert_eq!(read_cached_owner_window_with(&slot, is_alive), 0x2000);
    }

    #[test]
    fn write_owner_timeout_cancels_and_destroys_orphan_window() {
        let (release_tx, release_rx) = mpsc::sync_channel::<()>(1);
        let (destroyed_tx, destroyed_rx) = mpsc::sync_channel::<usize>(1);
        let loop_entered = Arc::new(AtomicBool::new(false));
        let worker_loop_entered = Arc::clone(&loop_entered);

        let result = spawn_write_owner_window_with(
            Duration::from_millis(15),
            move || {
                let _ = release_rx.recv_timeout(Duration::from_secs(2));
                Ok(0xBEEF)
            },
            move |hwnd| {
                let _ = destroyed_tx.send(hwnd);
            },
            move |_| {
                worker_loop_entered.store(true, Ordering::SeqCst);
            },
        );
        assert!(result.is_err());

        // 放行后台延迟建窗，验证后台线程立即销毁孤儿窗口并退出，不进入消息循环。
        let _ = release_tx.send(());
        let destroyed = destroyed_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("超时后后台线程必须立即销毁孤儿窗口");
        assert_eq!(destroyed, 0xBEEF);
        assert!(!loop_entered.load(Ordering::SeqCst));
    }

    #[test]
    fn write_owner_timeout_race_before_drop_destroys_window_and_joins_cleanly() {
        // 精确复现「主线程 recv_timeout 刚超时返回、尚未 drop(rx)/ack_tx 之前，后台线程已完成建窗并尝试 send(hwnd)」的边界交错。
        let (allow_create_tx, allow_create_rx) = mpsc::sync_channel::<()>(1);
        let (created_tx, created_rx) = mpsc::sync_channel::<()>(1);
        let (destroyed_tx, destroyed_rx) = mpsc::sync_channel::<usize>(1);
        let loop_entered = Arc::new(AtomicBool::new(false));
        let worker_loop_entered = Arc::clone(&loop_entered);

        let (result, handle) = spawn_write_owner_window_with_hooks(
            Duration::from_millis(15),
            move || {
                let _ = allow_create_rx.recv_timeout(Duration::from_secs(2));
                let _ = created_tx.send(());
                Ok(0xCAFE)
            },
            move |hwnd| {
                let _ = destroyed_tx.send(hwnd);
            },
            move |_| {
                worker_loop_entered.store(true, Ordering::SeqCst);
            },
            move || {
                // 主线程已超时但尚未 drop(hwnd_rx)/drop(ack_tx) 时，放行后台完成建窗并撞上零容量 send(hwnd)。
                let _ = allow_create_tx.send(());
                created_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("后台建窗应先完成");
                // 给后台线程短暂时间抵达 hwnd_tx.send(Ok(0xCAFE))，再由主线程 drop(hwnd_rx) 与 ack_tx。
                thread::sleep(Duration::from_millis(20));
            },
        );

        assert!(result.is_err());
        let destroyed = destroyed_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("零容量交接 + ACK 握手下，超时临界建窗必须被立即销毁");
        assert_eq!(destroyed, 0xCAFE);
        assert!(
            !loop_entered.load(Ordering::SeqCst),
            "超时窗口绝不允许进入消息泵"
        );
        handle
            .expect("应返回后台线程句柄")
            .join()
            .expect("后台线程必须干净退出，零孤儿线程泄漏");
    }
}
