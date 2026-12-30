//! Pause state for clipboard recording.
//!
//! macOS polls under the pause lock so a resume can exclude unobserved copies.
//! Other readers still use the lock-free `CLIPBOARD_HISTORY_PAUSED` flag.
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
        }
    }

    fn set(&mut self, state: PauseState) -> u64 {
        self.state = state;
        self.generation += 1;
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

    fn paused(&self) -> bool {
        self.state != PauseState::Recording
    }

    fn tick(&mut self, generation: u64, now: Clock) -> Tick {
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

static MACHINE: Mutex<Machine> = Mutex::new(Machine::new());

/// Changes the state and the flag the capture paths read as one step.
fn with_machine<T>(change: impl FnOnce(&mut Machine) -> T) -> T {
    let mut machine = MACHINE.lock().unwrap_or_else(|error| error.into_inner());
    #[cfg(target_os = "macos")]
    let result = machine.update(change, || {
        objc::rc::autoreleasepool(pasteboard_change_count)
    });
    #[cfg(not(target_os = "macos"))]
    let result = change(&mut machine);
    CLIPBOARD_HISTORY_PAUSED.store(machine.paused(), Ordering::SeqCst);
    result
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
}
