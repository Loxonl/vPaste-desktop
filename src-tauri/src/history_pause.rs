//! Pause state for clipboard recording.
//!
//! macOS polls under the pause lock so a resume can exclude unobserved copies.
//! Windows records the resume clipboard sequence baseline and pause generation
//! under the pause lock so delayed notifications or in-flight retries never
//! capture paused content. Other readers still use the lock-free
//! `CLIPBOARD_HISTORY_PAUSED` flag.
use std::sync::{atomic::Ordering, Mutex};
use std::time::{Duration, Instant, SystemTime};

use tauri::AppHandle;

use crate::CLIPBOARD_HISTORY_PAUSED;

/// The longest the timer sleeps in one step. Timers do not advance while the computer
/// sleeps, so a due pause ends at most this long after wake.
const TIMER_STEP: Duration = Duration::from_secs(1);

/// The lengths of a timed pause that the Windows and WebView menus offer.
const TIMED_PAUSE_MINUTES: [u64; 4] = [5, 15, 30, 60];

#[derive(Clone, Copy, Debug)]
struct Clock {
    wall: SystemTime,
    monotonic: Instant,
}

impl Clock {
    fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            monotonic: Instant::now(),
        }
    }
}

/// Ends when either clock reaches it: the wall clock covers system sleep, and the monotonic
/// clock keeps a wall clock that is set back from prolonging the pause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Deadline {
    wall: SystemTime,
    monotonic: Instant,
}

impl Deadline {
    fn after(now: Clock, duration: Duration) -> Self {
        Self {
            wall: now.wall + duration,
            monotonic: now.monotonic + duration,
        }
    }

    fn remaining(self, now: Clock) -> Duration {
        self.wall
            .duration_since(now.wall)
            .unwrap_or_default()
            .min(self.monotonic.saturating_duration_since(now.monotonic))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PauseState {
    Recording,
    PausedIndefinitely,
    PausedUntil(Deadline),
}

#[derive(Debug, PartialEq, Eq)]
enum Tick {
    /// A later change replaced the pause this timer belongs to.
    Superseded,
    Waiting(Duration),
    Resumed,
}

struct Machine {
    state: PauseState,
    #[cfg(target_os = "macos")]
    last_count: Option<isize>,
    /// Windows 恢复录制时采样的剪贴板基准序列号，与 generation 同锁保护，杜绝乱序与跨代 ABA。
    #[cfg(target_os = "windows")]
    windows_resume_baseline: Option<u32>,
    /// 若 Windows 监听入口在后台定时线程唤醒前提前检测到定时到期并自动恢复，记录原定时暂停代次，
    /// 使后台定时线程下一次醒来仍可返回 `Tick::Resumed` 以刷新托盘与主面板 UI。
    #[cfg(target_os = "windows")]
    windows_auto_resumed_generation: Option<u64>,
    /// Identifies the timer that may end the current pause. Every change starts a new one.
    generation: u64,
}

impl Machine {
    const fn new() -> Self {
        Self {
            state: PauseState::Recording,
            generation: 0,
            #[cfg(target_os = "macos")]
            last_count: None,
            #[cfg(target_os = "windows")]
            windows_resume_baseline: None,
            #[cfg(target_os = "windows")]
            windows_auto_resumed_generation: None,
        }
    }

    fn set(&mut self, state: PauseState) -> u64 {
        self.state = state;
        self.generation += 1;
        #[cfg(target_os = "windows")]
        {
            self.windows_auto_resumed_generation = None;
        }
        self.generation
    }

    #[cfg(target_os = "macos")]
    fn poll(&mut self, count: isize, internal: Option<isize>) -> bool {
        if count < 0 {
            return false;
        }
        let last = self.last_count.replace(count);
        !self.paused()
            && last.is_some_and(|previous| {
                crate::clipboard::macos::listen::should_capture(previous, count, internal)
            })
    }

    #[cfg(target_os = "macos")]
    fn update<T>(
        &mut self,
        change: impl FnOnce(&mut Self) -> T,
        mut read: impl FnMut() -> isize,
    ) -> T {
        let paused = self.paused();
        let result = change(self);
        if paused && !self.paused() {
            // Sample before publishing resume. If unavailable, baseline the first valid poll.
            self.last_count = (0..3).map(|_| read()).find(|&count| count >= 0);
        }
        result
    }

    /// 在持有状态机锁期间仅执行无阻塞序列号采样（严禁打开剪贴板或执行任何 I/O），
    /// 统一覆盖手动恢复与定时到期恢复，确保暂停期间遗留序列号在恢复后不会被补采。
    #[cfg(target_os = "windows")]
    fn update_windows<T>(
        &mut self,
        change: impl FnOnce(&mut Self) -> T,
        mut read_sequence: impl FnMut() -> u32,
    ) -> T {
        let was_paused = self.paused();
        let result = change(self);
        if self.paused() {
            self.windows_resume_baseline = None;
        } else if was_paused {
            // 仅取非零有效序列号；若系统暂未提供有效序列号（0），则不写入伪基准。
            self.windows_resume_baseline = (0..3).map(|_| read_sequence()).find(|&seq| seq != 0);
        }
        result
    }

    /// Windows 监听入口在持锁期间检查双钟定时是否已到期；若已到期则走统一恢复采样基准，
    /// 并记下原定时暂停代次以保证异步定时任务醒来后仍能刷新托盘状态。
    #[cfg(target_os = "windows")]
    fn expire_due_windows(&mut self, now: Clock, read_sequence: impl FnMut() -> u32) -> bool {
        let PauseState::PausedUntil(deadline) = self.state else {
            return false;
        };
        if !deadline.remaining(now).is_zero() {
            return false;
        }
        let expired_generation = self.generation;
        self.update_windows(
            |machine| {
                machine.set(PauseState::Recording);
                machine.windows_auto_resumed_generation = Some(expired_generation);
            },
            read_sequence,
        );
        true
    }

    fn paused(&self) -> bool {
        self.state != PauseState::Recording
    }

    fn tick(&mut self, generation: u64, now: Clock) -> Tick {
        #[cfg(target_os = "windows")]
        if self.windows_auto_resumed_generation == Some(generation) {
            self.windows_auto_resumed_generation = None;
            return Tick::Resumed;
        }
        let PauseState::PausedUntil(deadline) = self.state else {
            return Tick::Superseded;
        };
        if generation != self.generation {
            return Tick::Superseded;
        }
        let remaining = deadline.remaining(now);
        if remaining.is_zero() {
            self.set(PauseState::Recording);
            Tick::Resumed
        } else {
            Tick::Waiting(remaining)
        }
    }
}

/// Rounds up so that a running pause never reads as zero minutes.
fn whole_minutes(remaining: Duration) -> u64 {
    (remaining.as_millis() as u64).div_ceil(60_000).max(1)
}

/// What a menu shows for the current state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PauseView {
    Recording,
    Paused { minutes_left: Option<u64> },
}

impl PauseView {
    fn of(state: PauseState, now: Clock) -> Self {
        match state {
            PauseState::Recording => Self::Recording,
            PauseState::PausedIndefinitely => Self::Paused { minutes_left: None },
            PauseState::PausedUntil(deadline) => {
                let remaining = deadline.remaining(now);
                if remaining.is_zero() {
                    Self::Recording
                } else {
                    Self::Paused {
                        minutes_left: Some(whole_minutes(remaining)),
                    }
                }
            }
        }
    }
}

#[cfg(all(target_os = "macos", not(test)))]
use crate::clipboard::macos::listen::pasteboard_change_count;

#[cfg(all(target_os = "macos", test))]
fn pasteboard_change_count() -> isize {
    tests::COUNT.load(Ordering::SeqCst)
}

#[cfg(all(target_os = "windows", not(test)))]
use crate::clipboard::windows::listen::clipboard_sequence_number;

#[cfg(all(target_os = "windows", test))]
fn clipboard_sequence_number() -> u32 {
    tests::WINDOWS_SEQUENCE.load(Ordering::SeqCst)
}

static MACHINE: Mutex<Machine> = Mutex::new(Machine::new());

/// 发布锁外轻量读取标志 `CLIPBOARD_HISTORY_PAUSED`；Windows 序列号基准与暂停代次全部在
/// `MACHINE` 锁内原子判定，彻底消除跨代 ABA 与旧序滞留误清基准竞态。
fn publish_atomic_state(machine: &Machine) {
    CLIPBOARD_HISTORY_PAUSED.store(machine.paused(), Ordering::SeqCst);
}

/// Changes the state and the flag the capture paths read as one step.
fn with_machine<T>(change: impl FnOnce(&mut Machine) -> T) -> T {
    let mut machine = MACHINE.lock().unwrap_or_else(|error| error.into_inner());
    #[cfg(target_os = "macos")]
    let result = machine.update(change, || {
        objc::rc::autoreleasepool(pasteboard_change_count)
    });
    #[cfg(target_os = "windows")]
    let result = machine.update_windows(change, clipboard_sequence_number);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let result = change(&mut machine);
    publish_atomic_state(&machine);
    result
}

/// 按 u32 回绕半空间判断序列号是否严格新于恢复基准；0、等于基准或旧于基准均返回 false。
#[cfg(target_os = "windows")]
fn is_sequence_strictly_newer_than_baseline(sequence: u32, baseline: u32) -> bool {
    if sequence == 0 {
        return false;
    }
    let delta = sequence.wrapping_sub(baseline);
    delta != 0 && delta < 0x8000_0000
}

/// 读取当前全局暂停代次（供 Windows 监听与回归测试校验代次一致性）。
#[cfg(target_os = "windows")]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn pause_generation() -> u64 {
    generation()
}

/// Windows 监听入口门禁（在 `MACHINE` 锁内纯内存判定，严禁任何 OpenClipboard 或 I/O）：
/// 1. 先按双钟检查定时暂停是否已到期，若已到期则走统一恢复采样基准并同步发布非暂停标志；
/// 2. 仍处于暂停状态直接返回 `None`；
/// 3. 若存在恢复基准 `Some(base)`，仅当 `sequence` 按 u32 半空间严格新于 `base` 时才清除基准并放行，
///    旧序、0 或等于 `base` 一律拒绝且完整保留基准。
#[cfg(target_os = "windows")]
pub(crate) fn begin_windows_capture(sequence: u32) -> Option<u64> {
    let mut machine = MACHINE.lock().unwrap_or_else(|error| error.into_inner());
    if machine.expire_due_windows(Clock::now(), clipboard_sequence_number) {
        publish_atomic_state(&machine);
    }
    if machine.paused() {
        return None;
    }
    if let Some(base) = machine.windows_resume_baseline {
        if !is_sequence_strictly_newer_than_baseline(sequence, base) {
            return None;
        }
        machine.windows_resume_baseline = None;
    }
    Some(machine.generation)
}

/// Windows 重试、读尾与 worker 入库前门禁（在 `MACHINE` 锁内同锁校验暂停态、代次与恢复基准）：
/// 代次失配绝不触碰当前代次的恢复基准，彻底消除跨代 ABA 误清基准风险。
#[cfg(target_os = "windows")]
pub(crate) fn is_windows_capture_valid(sequence: u32, expected_generation: u64) -> bool {
    let mut machine = MACHINE.lock().unwrap_or_else(|error| error.into_inner());
    if machine.paused() || machine.generation != expected_generation {
        return false;
    }
    if let Some(base) = machine.windows_resume_baseline {
        if !is_sequence_strictly_newer_than_baseline(sequence, base) {
            return false;
        }
        machine.windows_resume_baseline = None;
    }
    true
}

/// Keep the sample and the decision under the same lock as manual and timed resume.
#[cfg(target_os = "macos")]
pub(crate) fn poll_pasteboard(internal: Option<isize>) -> Option<isize> {
    let mut machine = MACHINE.lock().unwrap_or_else(|error| error.into_inner());
    let count = pasteboard_change_count();
    machine.poll(count, internal).then_some(count)
}

fn generation() -> u64 {
    MACHINE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .generation
}

/// Applies one state to the tray and tells the open windows about it. Checks for a change
/// afterwards, so that of two overlapping changes the later one is always shown last.
fn publish(app: &AppHandle) -> bool {
    loop {
        let shown = generation();
        let paused = CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst);
        crate::show_clipboard_history_paused(app, paused);
        if generation() == shown {
            return paused;
        }
    }
}

/// Lets an open menu count down. The tray icon does not show the time left. The macOS menu
/// reads the time when it opens, so it needs no update.
#[cfg(not(target_os = "macos"))]
fn publish_time_left(app: &AppHandle) {
    loop {
        let shown = generation();
        crate::emit_clipboard_history_pause(app);
        if generation() == shown {
            return;
        }
    }
}

/// Starts recording, or pauses it until it is resumed by hand. Ends any timed pause.
pub(crate) fn set_paused(app: &AppHandle, paused: bool) -> bool {
    let state = if paused {
        PauseState::PausedIndefinitely
    } else {
        PauseState::Recording
    };
    with_machine(|machine| machine.set(state));
    publish(app)
}

/// Pauses recording and resumes it after `duration`, unless it is changed before then.
pub(crate) fn pause_for(app: &AppHandle, duration: Duration) {
    let deadline = Deadline::after(Clock::now(), duration);
    let generation = with_machine(|machine| machine.set(PauseState::PausedUntil(deadline)));
    publish(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        #[cfg(not(target_os = "macos"))]
        let mut shown = whole_minutes(duration);
        loop {
            match with_machine(|machine| machine.tick(generation, Clock::now())) {
                Tick::Superseded => return,
                Tick::Waiting(remaining) => {
                    #[cfg(not(target_os = "macos"))]
                    if whole_minutes(remaining) != shown {
                        shown = whole_minutes(remaining);
                        publish_time_left(&app);
                    }
                    tokio::time::sleep(remaining.min(TIMER_STEP)).await;
                }
                Tick::Resumed => {
                    log::info!("timed clipboard history pause ended");
                    publish(&app);
                    return;
                }
            }
        }
    });
}

/// The length a menu asked for, if it is one that the menus offer.
pub(crate) fn offered_duration(minutes: u64) -> Result<Duration, String> {
    if TIMED_PAUSE_MINUTES.contains(&minutes) {
        Ok(Duration::from_secs(minutes * 60))
    } else {
        Err("Unsupported pause length".into())
    }
}

pub(crate) fn view() -> PauseView {
    let machine = MACHINE.lock().unwrap_or_else(|error| error.into_inner());
    PauseView::of(machine.state, Clock::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    pub(super) static COUNT: std::sync::atomic::AtomicIsize =
        std::sync::atomic::AtomicIsize::new(0);

    #[cfg(target_os = "windows")]
    pub(super) static WINDOWS_SEQUENCE: std::sync::atomic::AtomicU32 =
        std::sync::atomic::AtomicU32::new(0);

    static GLOBAL_FLAG_TEST_LOCK: Mutex<()> = Mutex::new(());

    const MINUTE: Duration = Duration::from_secs(60);

    fn later(clock: Clock, wall: Duration, monotonic: Duration) -> Clock {
        Clock {
            wall: clock.wall + wall,
            monotonic: clock.monotonic + monotonic,
        }
    }

    fn timed(machine: &mut Machine, now: Clock, duration: Duration) -> u64 {
        machine.set(PauseState::PausedUntil(Deadline::after(now, duration)))
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn resume_excludes_unpolled_copies_but_keeps_the_next_change() {
        for manual in [true, false] {
            let mut machine = Machine::new();
            assert!(!machine.poll(10, None));
            let start = Clock::now();
            let timer = timed(&mut machine, start, MINUTE);
            machine.update(
                |m| {
                    if manual {
                        m.set(PauseState::Recording);
                    } else {
                        assert_eq!(
                            m.tick(timer, later(start, MINUTE, Duration::ZERO)),
                            Tick::Resumed
                        );
                    }
                },
                || 11,
            );
            assert!(!machine.poll(11, None));
            assert!(machine.poll(12, None));
            machine.set(PauseState::PausedIndefinitely);
            assert!(!machine.poll(13, None));
            machine.update(|m| m.set(PauseState::Recording), || 14);
            assert!(!machine.poll(-1, None));
            assert!(machine.poll(0, None));
            assert!(!machine.poll(0, None));
            machine.set(PauseState::PausedIndefinitely);
            machine.update(|m| m.set(PauseState::Recording), || -1);
            assert!(!machine.poll(-1, None));
            assert!(!machine.poll(1, None));
            assert!(machine.poll(2, None));
            machine.set(PauseState::PausedIndefinitely);
            let mut reads = [-1, 3].into_iter();
            machine.update(|m| m.set(PauseState::Recording), || reads.next().unwrap());
            assert!(machine.poll(4, None));
        }
    }

    #[test]
    fn timed_pause_resumes_once_when_it_is_due() {
        let start = Clock::now();
        let mut machine = Machine::new();
        let timer = timed(&mut machine, start, 5 * MINUTE);
        assert!(machine.paused());
        assert_eq!(machine.tick(timer, start), Tick::Waiting(5 * MINUTE));
        let almost = 5 * MINUTE - Duration::from_millis(1);
        assert_eq!(
            machine.tick(timer, later(start, almost, almost)),
            Tick::Waiting(Duration::from_millis(1))
        );
        let due = later(start, 5 * MINUTE, 5 * MINUTE);
        assert_eq!(machine.tick(timer, due), Tick::Resumed);
        assert_eq!(machine.state, PauseState::Recording);
        assert_eq!(machine.tick(timer, due), Tick::Superseded);
    }

    #[test]
    fn a_replaced_timer_never_changes_the_later_state() {
        let start = Clock::now();
        let due = later(start, 5 * MINUTE, 5 * MINUTE);
        for next in [PauseState::Recording, PauseState::PausedIndefinitely] {
            let mut machine = Machine::new();
            let timer = timed(&mut machine, start, 5 * MINUTE);
            machine.set(next);
            assert_eq!(machine.tick(timer, due), Tick::Superseded);
            assert_eq!(machine.state, next);
        }

        let mut machine = Machine::new();
        let first = timed(&mut machine, start, 5 * MINUTE);
        let second = timed(&mut machine, start, 30 * MINUTE);
        assert_eq!(machine.tick(first, due), Tick::Superseded);
        assert!(machine.paused());
        assert_eq!(machine.tick(second, due), Tick::Waiting(25 * MINUTE));

        // Resuming by hand and pausing again must not let the first timer end the new pause.
        machine.set(PauseState::Recording);
        machine.set(PauseState::PausedIndefinitely);
        assert_eq!(
            machine.tick(second, later(start, 30 * MINUTE, 30 * MINUTE)),
            Tick::Superseded
        );
        assert!(machine.paused());
    }

    #[test]
    fn system_sleep_counts_and_a_clock_set_back_does_not_prolong_the_pause() {
        let start = Clock::now();
        // Asleep for an hour: only the wall clock moved.
        let mut machine = Machine::new();
        let timer = timed(&mut machine, start, 30 * MINUTE);
        assert_eq!(
            machine.tick(timer, later(start, 60 * MINUTE, MINUTE)),
            Tick::Resumed
        );
        // A short sleep leaves the rest of the pause.
        let timer = timed(&mut machine, start, 30 * MINUTE);
        assert_eq!(
            machine.tick(timer, later(start, 20 * MINUTE, MINUTE)),
            Tick::Waiting(10 * MINUTE)
        );
        // The wall clock is set back a day while the computer stays awake.
        let set_back = |elapsed| Clock {
            wall: start.wall - 24 * 60 * MINUTE,
            monotonic: start.monotonic + elapsed,
        };
        assert_eq!(
            machine.tick(timer, set_back(10 * MINUTE)),
            Tick::Waiting(20 * MINUTE)
        );
        assert_eq!(machine.tick(timer, set_back(30 * MINUTE)), Tick::Resumed);
    }

    #[test]
    fn the_menu_rounds_the_remaining_time_up_to_whole_minutes() {
        let start = Clock::now();
        let deadline = PauseState::PausedUntil(Deadline::after(start, 15 * MINUTE));
        for (elapsed, minutes) in [(0, 15), (1, 15), (60, 14), (14 * 60 + 59, 1)] {
            let elapsed = Duration::from_secs(elapsed);
            assert_eq!(
                PauseView::of(deadline, later(start, elapsed, elapsed)),
                PauseView::Paused {
                    minutes_left: Some(minutes)
                }
            );
        }
        // 到期前 1 毫秒仍向上取整为 1 分钟，到期瞬间及之后直接呈现为记录中，消除残留 1 分钟窗口。
        let almost_due = 15 * MINUTE - Duration::from_millis(1);
        assert_eq!(
            PauseView::of(deadline, later(start, almost_due, almost_due)),
            PauseView::Paused {
                minutes_left: Some(1)
            }
        );
        for overdue in [15 * MINUTE, 15 * MINUTE + Duration::from_secs(1)] {
            assert_eq!(
                PauseView::of(deadline, later(start, overdue, overdue)),
                PauseView::Recording
            );
        }
        assert_eq!(
            PauseView::of(PauseState::PausedIndefinitely, start),
            PauseView::Paused { minutes_left: None }
        );
        assert_eq!(
            PauseView::of(PauseState::Recording, start),
            PauseView::Recording
        );
    }

    #[test]
    fn menus_can_only_ask_for_the_offered_lengths() {
        for minutes in [5, 15, 30, 60] {
            assert_eq!(
                offered_duration(minutes),
                Ok(Duration::from_secs(minutes * 60))
            );
        }
        for minutes in [0, 1, 6, 61, u64::MAX] {
            assert!(offered_duration(minutes).is_err());
        }
    }

    #[test]
    fn view_is_read_only_and_does_not_overwrite_capture_flag() {
        let _guard = GLOBAL_FLAG_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        with_machine(|machine| machine.set(PauseState::Recording));
        CLIPBOARD_HISTORY_PAUSED.store(true, Ordering::SeqCst);
        assert_eq!(view(), PauseView::Recording);
        // 只读查询不应覆盖原子标志。
        assert!(CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst));
        CLIPBOARD_HISTORY_PAUSED.store(false, Ordering::SeqCst);
    }

    #[test]
    fn the_capture_flag_follows_every_state() {
        let _guard = GLOBAL_FLAG_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // The flag is process-wide; other tests only read it through explicit arguments.
        let start = Clock::now();
        let timer = with_machine(|machine| timed(machine, start, MINUTE));
        assert!(CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst));
        with_machine(|machine| machine.tick(timer, later(start, MINUTE, MINUTE)));
        assert!(!CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst));
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        assert!(CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst));
        #[cfg(target_os = "macos")]
        {
            COUNT.store(7, Ordering::SeqCst);
            // Either lock order must discard the paused copy.
            std::thread::scope(|scope| {
                let poll = scope.spawn(|| poll_pasteboard(None));
                with_machine(|machine| machine.set(PauseState::Recording));
                assert_eq!(poll.join().unwrap(), None);
            });
            COUNT.store(8, Ordering::SeqCst);
            assert_eq!(poll_pasteboard(None), Some(8));
            assert_eq!(poll_pasteboard(None), None);
        }
        #[cfg(not(target_os = "macos"))]
        with_machine(|machine| machine.set(PauseState::Recording));
        assert!(!CLIPBOARD_HISTORY_PAUSED.load(Ordering::SeqCst));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_resume_blocks_baseline_sequence_and_handles_zero_and_wraparound() {
        let _guard = GLOBAL_FLAG_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let start = Clock::now();
        // 1. 手动恢复与定时到期恢复均在锁内采样基线，拦截暂停期未消费通知，首条新复制立即放行。
        for manual in [true, false] {
            WINDOWS_SEQUENCE.store(100, Ordering::SeqCst);
            let timer = with_machine(|machine| timed(machine, start, MINUTE));
            assert_eq!(begin_windows_capture(100), None);
            // 暂停期间用户复制产生序列号 101。
            WINDOWS_SEQUENCE.store(101, Ordering::SeqCst);
            with_machine(|machine| {
                if manual {
                    machine.set(PauseState::Recording);
                } else {
                    assert_eq!(
                        machine.tick(timer, later(start, MINUTE, Duration::ZERO)),
                        Tick::Resumed
                    );
                }
            });
            // 恢复瞬间滞后到达的 101 与不可信 0 均被拦截，且不会提前清除基准。
            assert_eq!(begin_windows_capture(101), None);
            assert_eq!(begin_windows_capture(0), None);
            assert_eq!(begin_windows_capture(101), None);
            // 恢复后的第一条全新复制（102）立即放行并清除基准。
            let gen = begin_windows_capture(102).expect("恢复后首条新复制必须放行");
            assert_eq!(gen, pause_generation());
            assert!(is_windows_capture_valid(102, gen));
            // 基准清除后，即便未来序列号 u32 回绕回到 101 也不再误拦。
            assert_eq!(begin_windows_capture(101), Some(gen));
        }

        // 2. u32::MAX 回绕到 1：基准为 u32::MAX 时拦截 u32::MAX，新复制回绕为 1 立即放行。
        WINDOWS_SEQUENCE.store(u32::MAX, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        with_machine(|machine| machine.set(PauseState::Recording));
        assert_eq!(begin_windows_capture(u32::MAX), None);
        let wrapped_gen = begin_windows_capture(1).expect("u32 回绕后的新序列号 1 必须放行");
        assert!(is_windows_capture_valid(1, wrapped_gen));
        assert_eq!(begin_windows_capture(u32::MAX), Some(wrapped_gen));

        // 3. 恢复瞬间采样返回 0（系统暂未提供序列号）：不写入伪 0 基准，不阻塞后续正常复制。
        WINDOWS_SEQUENCE.store(0, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        with_machine(|machine| machine.set(PauseState::Recording));
        let zero_gen = begin_windows_capture(200).expect("基准为 0 时首条有效复制必须放行");
        assert!(is_windows_capture_valid(200, zero_gen));

        // 4. 进行中的捕获一旦跨过暂停/恢复代次切换，is_windows_capture_valid 立即失效。
        let old_gen = pause_generation();
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        assert!(!is_windows_capture_valid(201, old_gen));
        WINDOWS_SEQUENCE.store(201, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::Recording));
        assert!(!is_windows_capture_valid(201, old_gen));
        assert!(!is_windows_capture_valid(202, old_gen));
        let new_gen = begin_windows_capture(202).expect("新代次的首条新复制放行");
        assert_ne!(new_gen, old_gen);
        assert!(is_windows_capture_valid(202, new_gen));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_stale_sequence_does_not_clear_resume_baseline() {
        let _guard = GLOBAL_FLAG_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        WINDOWS_SEQUENCE.store(100, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        // 暂停期间复制敏感密码，序列号推进至 101 后恢复。
        WINDOWS_SEQUENCE.store(101, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::Recording));

        // 滞留旧序 100 到达必须被拒，且绝不可破坏恢复基准 101。
        assert_eq!(begin_windows_capture(100), None);
        // 紧随其后的 sequence_catch_up 切至 101 时仍须被基准拦截。
        assert_eq!(begin_windows_capture(101), None);
        // 只有严格新于 101 的 102 到达才放行并清除基准。
        let gen = begin_windows_capture(102).expect("恢复后严格新于基准的 102 必须放行");
        assert!(is_windows_capture_valid(102, gen));
        assert_eq!(begin_windows_capture(101), Some(gen));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_double_copy_during_pause_stale_sequence_preserves_latest_baseline() {
        let _guard = GLOBAL_FLAG_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        WINDOWS_SEQUENCE.store(100, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        // 暂停期间连续两次复制（101、102），恢复时采样到最新基准 102。
        WINDOWS_SEQUENCE.store(102, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::Recording));

        // 先收到滞留的 101：严格旧于 102，必须拒绝并保留基准 102。
        assert_eq!(begin_windows_capture(101), None);
        assert_eq!(begin_windows_capture(100), None);
        // 随后切到 102：命中保留的基准 102，依然拦截。
        assert_eq!(begin_windows_capture(102), None);
        // 恢复后新复制 103 到达才放行并清除基准。
        let gen = begin_windows_capture(103).expect("恢复后新复制 103 必须放行");
        assert!(is_windows_capture_valid(103, gen));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_wraparound_rejects_older_and_accepts_strictly_newer_sequence() {
        let _guard = GLOBAL_FLAG_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        WINDOWS_SEQUENCE.store(u32::MAX, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        with_machine(|machine| machine.set(PauseState::Recording));

        // u32::MAX - 1 严格旧于 u32::MAX，必须拒绝且保留基准 u32::MAX。
        assert_eq!(begin_windows_capture(u32::MAX - 1), None);
        assert_eq!(begin_windows_capture(u32::MAX), None);
        assert_eq!(begin_windows_capture(0), None);
        // 回绕到 1 严格新于 u32::MAX，放行并清除基准。
        let gen = begin_windows_capture(1).expect("u32 回绕后严格新于 u32::MAX 的 1 必须放行");
        assert!(is_windows_capture_valid(1, gen));
        assert_eq!(begin_windows_capture(u32::MAX), Some(gen));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_cross_generation_same_baseline_prevents_aba_clearing() {
        let _guard = GLOBAL_FLAG_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // 第一轮暂停 -> 恢复，基准为 101，记住代次 gen1。
        WINDOWS_SEQUENCE.store(101, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        with_machine(|machine| machine.set(PauseState::Recording));
        let gen1 = pause_generation();

        // 第二轮再暂停 -> 再恢复，仍采样到同值基准 101（新代次 gen2）。
        with_machine(|machine| machine.set(PauseState::PausedIndefinitely));
        WINDOWS_SEQUENCE.store(101, Ordering::SeqCst);
        with_machine(|machine| machine.set(PauseState::Recording));
        let gen2 = pause_generation();
        assert_ne!(gen1, gen2);

        // 滞后的旧代次 gen1 用新序 102 调 is_windows_capture_valid：必须失败且绝不误清 gen2 的基准 101！
        assert!(!is_windows_capture_valid(102, gen1));
        assert_eq!(begin_windows_capture(101), None);
        assert_eq!(begin_windows_capture(100), None);
        assert_eq!(begin_windows_capture(101), None);

        // 当前代次收到严格新序 102 后正常放行。
        let admitted = begin_windows_capture(102).expect("当前代次新序 102 必须放行");
        assert_eq!(admitted, gen2);
        assert!(is_windows_capture_valid(102, gen2));
    }
}
