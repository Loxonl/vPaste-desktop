//! P7: race points of the start commit and of the steps right after it, on the shared run
//! entry (`run_case` → `cs_core::start::commit_start_within`), with a real executor child,
//! a throwaway SQLite file per case and, where a case says so, a second connection that
//! really holds the write lock (BEGIN IMMEDIATE).
//!
//! The start clock here is the host's simulated monotonic clock, so "before / at / after the
//! deadline" are exact. `realclock_*` tests run the same step on the wall clock with real
//! threads to measure how fast a pause is decided while the start is waiting.
//!
//! Each case writes one row to $CS_RACE_DIR/races-run.tsv when that is set (P7-06 table, no header):
//! race point, the order used, end, records, markers, task row, release count, first JS,
//! busy attempts, the deadline and the marker read.
mod common;
use common::*;
use cs_harness::*;
use std::io::Write as _;
use std::path::{Path, PathBuf};

struct Got { o: Outcome, db: Db, log: Vec<String>, marker: Option<cs_core::start::Marker>, dir: PathBuf }
impl Got {
    fn released(&self) -> String { self.o.counts[1].map_or("null".into(), |c| c.to_string()) }
    fn first_js(&self) -> bool {
        let at = self.o.frames.iter().position(|f| f.from == 'H' && f.body.contains("\"kind\":\"start\""));
        at.is_some_and(|i| self.o.frames[i + 1..].iter().any(|f| f.from == 'J'))
    }
    fn busy(&self) -> (i64, i64) {
        let b = self.o.stages.iter().find(|s| s.stage == "commit" && s.status == "busy");
        let n = |k: &str| b.and_then(|b| b.detail.get(k)).and_then(cs_contract::json::Json::as_int).unwrap_or(0);
        (n("busy"), n("deadline"))
    }
    fn row(&self) -> (String, i64, i64, String, String) { (self.o.end.clone(), self.db.records, self.db.markers, task_str(&self.db), self.released()) }
}
impl Drop for Got { fn drop(&mut self) { if std::env::var_os("REGRESS_KEEP").is_none() { let _ = std::fs::remove_dir_all(&self.dir); } } }

#[derive(Clone, Copy, Default)]
struct Setup { lock: bool, fault: Option<cs_store::Fault>, marker_unreadable: bool }

fn holder(dir: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(dir.join("history.sqlite")).unwrap();
    c.execute_batch("BEGIN IMMEDIATE").unwrap();
    c
}

/// Runs one case in `dir` (kept for a follow-up run) and reopens the file afterwards.
fn go_in(dir: &Path, point: &str, order: &str, pkg: &str, case: &Case, s: Setup) -> Got {
    let mut l = Live::with_exec(cs_harness::exec::Child::spawn(&exe(), RUN_ID, BUILD, None), dir, case);
    if s.lock { l.holder = Some(holder(dir)); }
    if let Some(f) = s.fault { l.store.fault = f; }
    l.marker_unreadable = s.marker_unreadable;
    let o = run_case(&mut l, pkg, case);
    let log = std::mem::take(&mut l.start_log);
    let marker = l.marker_read;
    drop(l);
    let db = read_db(dir, false);
    let g = Got { o, db, log, marker, dir: dir.to_path_buf() };
    note(point, order, &g);
    g
}
fn go(point: &str, order: &str, pkg: &str, case: Case, s: Setup) -> Got {
    let dir = fresh(&format!("p7-{}", case.name));
    go_in(&dir, point, order, pkg, &case, s)
}

fn note(point: &str, order: &str, g: &Got) {
    let Some(d) = std::env::var_os("CS_RACE_DIR") else { return };
    std::fs::create_dir_all(&d).unwrap();
    let p = Path::new(&d).join("races-run.tsv");
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p).unwrap();
    // One write per line: tests run in parallel and append to the same file.
    let mut line = String::new();
    // No header here (parallel tests); columns: point order end records markers task
    // released firstJs busy deadline marker delivery effects.
    let (busy, deadline) = g.busy();
    use std::fmt::Write as _;
    writeln!(line, "{point}\t{order}\t{}\t{}\t{}\t{}\t{}\t{}\t{busy}\t{deadline}\t{}\t{}\t{}", g.o.end, g.db.records, g.db.markers, task_str(&g.db), g.released(), g.first_js(),
        g.marker.map_or("-".into(), |m| format!("{m:?}")), g.o.delivery,
        if g.o.effects.is_empty() { "-".into() } else { g.o.effects.iter().map(|e| format!("{e:?}")).collect::<Vec<_>>().join(",") }).unwrap();
    f.write_all(line.as_bytes()).unwrap();
}

fn text(name: &str) -> Case { Case::new(name, "  a  b  ") }
fn with(mut c: Case, s: StartScript) -> Case { c.start = s; c }
fn script(entered: u64, deadline: u64, cap: u64, release: Option<u32>, during: Option<(u32, WaitEvent)>) -> StartScript {
    StartScript { deadline_ms: deadline, entered_at_ms: entered, cap_ms: cap, release_after_busy: release, during_wait: during }
}
const NONE: u64 = u64::MAX;
const CAP: u64 = cs_core::start::START_WAIT_CAP_MS;

// ---------------------------------------------------------------- P7-01 / P7-02 budget

/// The G-P4-1 failing sample, minimized: the step is entered at 7 s on the start clock. The
/// P4 call fixed the deadline at the absolute 10 s, so only 3 s were left for the lock. The
/// cap now counts from entry: 17 s, the same 24 busy attempts as a step entered at 0.
#[test]
fn g_p4_1_a_late_entry_still_gets_the_whole_cap() {
    let g = go("budget/late-entry", "entered@7000, lock held throughout", &trim(), with(text("late-entry"), script(7_000, NONE, CAP, None, None)), Setup { lock: true, ..Default::default() });
    assert_eq!(g.row(), ("TIMEOUT".into(), 0, 0, "无任务行".into(), "0".into()));
    assert_eq!(g.busy(), (24, 17_000));
    // The P4 shape for comparison (absolute deadline 10 s from a 7 s entry): fewer attempts.
    let g = go("budget/late-entry-p4-shape", "entered@7000, absolute deadline 10000", &trim(), with(text("late-entry-p4"), script(7_000, 10_000, CAP, None, None)), Setup { lock: true, ..Default::default() });
    assert_eq!(g.busy().1, 10_000);
    assert!(g.busy().0 < 24, "an earlier existing deadline is kept as it is: {}", g.busy().0);
}

#[test]
fn an_earlier_existing_deadline_wins() {
    let g = go("budget/earlier-wins", "entered@1000, earlier deadline 4000", &trim(), with(text("earlier-wins"), script(1_000, 4_000, CAP, None, None)), Setup { lock: true, ..Default::default() });
    assert_eq!(g.row(), ("TIMEOUT".into(), 0, 0, "无任务行".into(), "0".into()));
    assert_eq!(g.busy().1, 4_000);
}

/// cap 1000 from entry 0 with the lock held: busy at 0,20,60,140,300,620 (6 attempts), the
/// wait after the 6th is cut at 1000, and at 1000 the deadline decides before any attempt.
/// The lock is released after the n-th busy attempt:
/// n=5 frees it before the 6th attempt at 620 (before the deadline): one commit.
/// n=6 frees it during the last wait: at 1000 the deadline and the free lock meet; the
///     deadline is checked first, so nothing is written (at the deadline).
/// n=7 never comes: the lock is still held at the deadline (after the deadline).
#[test]
fn before_at_and_after_the_deadline_with_a_real_lock() {
    let g = go("deadline/before", "release after busy 5 (t=300..620), cap 1000", &trim(), with(text("deadline-before"), script(0, NONE, 1_000, Some(5), None)), Setup { lock: true, ..Default::default() });
    assert_eq!(g.row(), ("OK".into(), 1, 1, "Done/OK/js".into(), "1".into()));
    assert_eq!(g.busy(), (5, 1_000));
    let g = go("deadline/at", "release after busy 6 (t=620..1000), cap 1000", &trim(), with(text("deadline-at"), script(0, NONE, 1_000, Some(6), None)), Setup { lock: true, ..Default::default() });
    assert_eq!(g.row(), ("TIMEOUT".into(), 0, 0, "无任务行".into(), "0".into()));
    assert_eq!(g.busy(), (6, 1_000));
    assert!(g.log.iter().any(|l| l.contains("released the write lock")), "{:?}", g.log);
    let g = go("deadline/after", "lock never released, cap 1000", &trim(), with(text("deadline-after"), script(0, NONE, 1_000, Some(7), None)), Setup { lock: true, ..Default::default() });
    assert_eq!(g.row(), ("TIMEOUT".into(), 0, 0, "无任务行".into(), "0".into()));
    assert_eq!(g.busy(), (6, 1_000));
}

#[test]
fn a_short_and_a_long_wait_both_commit_once() {
    let g = go("wait/short", "release after busy 1", &trim(), with(text("wait-short"), script(0, NONE, CAP, Some(1), None)), Setup { lock: true, ..Default::default() });
    assert_eq!(g.row(), ("OK".into(), 1, 1, "Done/OK/js".into(), "1".into()));
    assert_eq!(g.busy().0, 1);
    let g = go("wait/long", "release after busy 20 (t≈8.1 s)", &trim(), with(text("wait-long"), script(0, NONE, CAP, Some(20), None)), Setup { lock: true, ..Default::default() });
    assert_eq!(g.row(), ("OK".into(), 1, 1, "Done/OK/js".into(), "1".into()));
    assert_eq!(g.busy().0, 20);
    assert!(g.first_js());
}

/// The lock is released and a pause is arbitrated in the same wait. The arbiter's order:
/// the pause is decided at once, the re-check before the next attempt sees it, nothing is
/// written although the lock is now free.
#[test]
fn a_lock_release_and_a_pause_in_the_same_wait() {
    for (n, name) in [(1u32, "release-pause-1"), (3, "release-pause-3")] {
        let g = go("wait/release+pause", &format!("release and pause after busy {n}"), &trim(), with(text(name), script(0, NONE, CAP, Some(n), Some((n, WaitEvent::Pause)))), Setup { lock: true, ..Default::default() });
        assert_eq!(g.row(), ("REVOKED".into(), 0, 0, "无任务行".into(), "0".into()));
        assert_eq!(g.busy().0, n as i64, "no attempt after the pause");
        assert!(!g.first_js());
        let i = g.log.iter().position(|l| l.contains("arbitrated Pause")).unwrap();
        let k = g.log.iter().position(|l| l.contains("released the write lock")).unwrap();
        assert!(i < k, "the pause was decided while the other connection still held the lock: {:?}", g.log);
    }
}

// ---------------------------------------------------------------- P7-03 interleavings

/// Each change arbitrated before the commit wins: nothing saved, started or released.
#[test]
fn changes_that_win_before_the_commit() {
    for (e, end) in [(WaitEvent::Pause, "REVOKED"), (WaitEvent::Cancel, "CANCELLED"), (WaitEvent::Revoke, "REVOKED"), (WaitEvent::VersionRevoked, "REVOKED"), (WaitEvent::InputChanged, "INPUT_CHANGED")] {
        let name = format!("before-{e:?}").to_lowercase();
        let g = go("order/before-commit", &format!("{e:?} during the wait after busy 1"), &trim(), with(text(&name), script(0, NONE, CAP, None, Some((1, e)))), Setup { lock: true, ..Default::default() });
        assert_eq!(g.row(), (end.into(), 0, 0, "无任务行".into(), "0".into()), "{e:?}");
        assert_eq!(g.o.error.map(|x| x.phase.as_str()), Some("prepare"));
        assert!(!g.first_js());
    }
}

/// The commit won, then the change came: the saved original stays (no delete-back), and the
/// work that was not released or delegated yet stops.
#[test]
fn changes_that_come_after_the_commit() {
    for (d, name, end) in [(During::Cancel, "after-cancel", "CANCELLED"), (During::Revoke, "after-revoke", "REVOKED")] {
        let mut c = with(text(name), script(0, NONE, CAP, Some(1), None));
        c.during = d.clone();
        let g = go("order/after-commit", &format!("commit after busy 1, then {d:?}"), &trim(), c, Setup { lock: true, ..Default::default() });
        assert_eq!((g.o.end.as_str(), g.db.records, g.db.markers, g.released().as_str(), g.o.delivery), (end, 1, 1, "1", "none"), "{d:?}");
        assert!(task_str(&g.db).starts_with(&format!("Done/{end}/")), "{}", task_str(&g.db));
    }
    // The input (a user copy) changes after the commit: the original is kept, and the
    // delivery is decided against the target, not by stopping the start.
    let mut c = with(text("after-user-copy"), script(0, NONE, CAP, Some(1), None));
    c.during = During::UserCopy("别的内容".into());
    let g = go("order/after-commit", "commit after busy 1, then the user copies", &trim(), c, Setup { lock: true, ..Default::default() });
    assert_eq!((g.db.records, g.db.markers, g.released().as_str()), (1, 1, "1"));
    assert_ne!(g.o.delivery, "copied", "a newer user copy is never overwritten");
}

/// A send: a cancel or a pause before the handover hands over nothing; the commit stays.
#[test]
fn a_send_stopped_before_its_handover() {
    for (d, name, end) in [(During::Cancel, "send-cancel", "CANCELLED"), (During::Revoke, "send-revoke", "REVOKED")] {
        let mut c = with(text(name), script(0, NONE, CAP, Some(1), None));
        c.input = "周报".into();
        c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
        c.previews = vec![PreviewAct::Confirm];
        c.bind = vec!["account".into()];
        c.mail = Some(cs_services::Behavior::Answer);
        c.during = d.clone();
        let g = go("order/before-delegation", &format!("commit, then {d:?} before the handover"), &mail(), c, Setup { lock: true, ..Default::default() });
        assert_eq!((g.o.end.as_str(), g.db.records, g.db.markers, g.o.delivery), (end, 1, 1, "none"), "{d:?}");
        assert_eq!(g.o.counts[4], Some(0), "no delegation: {:?}", g.o.counts);
    }
}

/// A send that was handed over and then lost its receipt: unknown, once, never resent.
#[test]
fn a_send_after_its_handover_stays_unknown() {
    let mut c = with(text("send-silent"), script(0, NONE, CAP, Some(1), None));
    c.input = "周报".into();
    c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
    c.previews = vec![PreviewAct::Confirm];
    c.bind = vec!["account".into()];
    c.mail = Some(cs_services::Behavior::Silent);
    let g = go("order/after-delegation", "commit, handover, no receipt", &mail(), c, Setup { lock: true, ..Default::default() });
    assert_eq!((g.o.end.as_str(), g.db.records, g.o.delivery), ("EFFECT_UNKNOWN", 1, "none"));
    assert_eq!(g.o.counts[4], Some(1), "handed over exactly once");
}

// ---------------------------------------------------------------- P7-04 unknown commits

/// The commit applied but its outcome was lost; the marker read says committed. The run
/// ends as COMMIT_UNKNOWN and is never released. Reopened on a new connection the original
/// is there once; starting again on the same content reuses it: no duplicate original.
#[test]
fn unknown_commit_marker_present_then_a_new_run_reuses() {
    let dir = fresh("p7-unknown-applied");
    let g = go_in(&dir, "unknown/applied", "busy 1, then the commit applies but reports unknown", &trim(), &with(text("unknown-applied"), script(0, NONE, CAP, Some(1), None)),
        Setup { lock: true, fault: Some(cs_store::Fault::AmbiguousCommitApplied), ..Default::default() });
    assert_eq!(g.row(), ("COMMIT_UNKNOWN".into(), 1, 1, "Done/COMMIT_UNKNOWN/approved".into(), "null".into()));
    assert_eq!(g.marker, Some(cs_core::start::Marker::Committed));
    assert!(!g.first_js(), "never released");
    // Reopen: a fresh connection sees the marker.
    let s = cs_store::Store::open(&dir.join("history.sqlite")).unwrap();
    assert_eq!(s.check_marker(RUN_ID), cs_store::MarkerCheck::Committed);
    drop(s);
    // The same run id can never start again (the marker is its primary key).
    let mut s = cs_store::Store::open(&dir.join("history.sqlite")).unwrap();
    let rev = s.policy_revision();
    assert_eq!(s.commit_start(RUN_ID, &cs_store::Original::text("  a  b  "), &cs_store::Mode::Save, rev, "editor-A"), Err(cs_store::CommitError::StoreFailed));
    // A new run on the same content (a new run id) reuses the saved original.
    assert!(matches!(s.commit_start("p7-second", &cs_store::Original::text("  a  b  "), &cs_store::Mode::Save, rev, "editor-A"), Ok(cs_store::Started::Reused(_))));
    assert_eq!((s.count("records"), s.count("start_markers")), (1, 2));
    drop(s);
    drop(g); // removes the directory
}

#[test]
fn unknown_commit_marker_missing() {
    let g = go("unknown/rolled-back", "busy 1, then the commit rolls back but reports unknown", &trim(), with(text("unknown-rolled-back"), script(0, NONE, CAP, Some(1), None)),
        Setup { lock: true, fault: Some(cs_store::Fault::AmbiguousCommitRolledBack), ..Default::default() });
    assert_eq!(g.row(), ("COMMIT_UNKNOWN".into(), 0, 0, "无任务行".into(), "null".into()));
    assert_eq!(g.marker, Some(cs_core::start::Marker::NotCommitted));
    assert!(!g.first_js());
}

#[test]
fn unknown_commit_and_the_marker_cannot_be_read() {
    let g = go("unknown/unreadable", "the commit applies but reports unknown; the marker read fails", &trim(), with(text("unknown-unreadable"), script(0, NONE, CAP, None, None)),
        Setup { fault: Some(cs_store::Fault::AmbiguousCommitApplied), marker_unreadable: true, ..Default::default() });
    assert_eq!((g.o.end.as_str(), g.released().as_str()), ("COMMIT_UNKNOWN", "null"));
    assert_eq!(g.marker, Some(cs_core::start::Marker::Unreadable));
    assert!(!g.first_js(), "an unreadable marker never releases and never commits again");
    assert_eq!((g.db.records, g.db.markers), (1, 1), "what was written stays; nothing is written twice");
}

/// A real read failure on a disposable file: the marker table is gone (a damaged or foreign
/// file). The read reports unreadable, not "not committed".
#[test]
fn a_real_marker_read_failure_is_unreadable_not_missing() {
    let dir = fresh("p7-marker-broken");
    let p = dir.join("history.sqlite");
    let mut s = cs_store::Store::open(&p).unwrap();
    let rev = s.policy_revision();
    s.fault = cs_store::Fault::AmbiguousCommitApplied;
    assert_eq!(s.commit_start("r-broken", &cs_store::Original::text("x"), &cs_store::Mode::Save, rev, "editor-A"), Err(cs_store::CommitError::Unknown));
    let other = rusqlite::Connection::open(&p).unwrap();
    other.execute_batch("DROP TABLE start_markers").unwrap();
    drop(other);
    assert_eq!(s.check_marker("r-broken"), cs_store::MarkerCheck::Unreadable);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- P7-02 wall clock

/// The real-clock host: SQLite with busy_timeout 0, a second connection on another thread
/// that holds the write lock, a pause flag set by a third thread, and a wait that wakes as
/// soon as the flag is set (a condition variable, never a fixed sleep).
mod realclock {
    use cs_contract::errors::Code;
    use cs_core::start::*;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    pub struct Host { pub t0: Instant, pub store: cs_store::Store, pub rev: i64, pub flag: Arc<(Mutex<Option<Instant>>, Condvar)>, pub decided: Option<Instant>, pub waits: Vec<(u64, u64)>, pub sleepy: bool }
    impl StartHost for Host {
        type Started = cs_store::Started;
        fn now(&self) -> u64 { self.t0.elapsed().as_millis() as u64 }
        fn recheck(&mut self) -> Result<(), Code> {
            if self.flag.0.lock().unwrap().is_some() { self.decided = Some(Instant::now()); return Err(Code::Revoked); }
            Ok(())
        }
        fn try_commit(&mut self) -> Attempt<cs_store::Started> {
            match self.store.commit_start("rc-run", &cs_store::Original::text("实时"), &cs_store::Mode::Save, self.rev, "editor-A") {
                Ok(s) => Attempt::Committed(s),
                Err(cs_store::CommitError::Busy) => Attempt::Busy,
                Err(cs_store::CommitError::Unknown) => Attempt::Unknown,
                Err(e) => Attempt::Refused(e.code().unwrap_or(Code::StoreFailed)),
            }
        }
        fn check_marker(&mut self) -> Marker { Marker::Unreadable }
        fn wait_outside(&mut self, until: u64) {
            let from = self.now();
            // Negative control: a host that sleeps the whole back-off cannot see the pause.
            if self.sleepy { std::thread::sleep(Duration::from_millis(until.saturating_sub(from))); self.waits.push((from, self.now())); return; }
            let (m, cv) = &*self.flag;
            let g = m.lock().unwrap();
            let left = Duration::from_millis(until.saturating_sub(from));
            let _ = cv.wait_timeout_while(g, left, |p| p.is_none()).unwrap();
            self.waits.push((from, self.now()));
        }
    }
    pub fn pause_after(flag: Arc<(Mutex<Option<Instant>>, Condvar)>, ms: u64) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            *flag.0.lock().unwrap() = Some(Instant::now());
            flag.1.notify_all();
        })
    }
}

/// A pause while the start waits on the wall clock, with a real second connection holding
/// the lock: it is decided within a few ms, not at the end of the (up to 500 ms) back-off
/// wait. Repeated at several moments; the worst response is written to the race table.
#[test]
fn realclock_a_pause_is_decided_while_the_start_waits() {
    use std::sync::{Arc, Condvar, Mutex};
    let mut worst = 0u128;
    let mut rows = Vec::new();
    for (i, pause_at) in [15u64, 70, 450, 900, 1_400].into_iter().enumerate() {
        let dir = fresh(&format!("p7-realclock-{i}"));
        let p = dir.join("history.sqlite");
        let store = cs_store::Store::open(&p).unwrap();
        let rev = store.policy_revision();
        let lock = rusqlite::Connection::open(&p).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        let flag = Arc::new((Mutex::new(None), Condvar::new()));
        let mut h = realclock::Host { t0: std::time::Instant::now(), store, rev, flag: flag.clone(), decided: None, waits: Vec::new(), sleepy: false };
        let pauser = realclock::pause_after(flag.clone(), pause_at);
        let budget = cs_core::start::StartBudget { cap_ms: 3_000, earlier: None };
        let r = cs_core::start::commit_start_within(&mut h, budget);
        pauser.join().unwrap();
        assert_eq!(r.outcome, cs_core::start::StartOutcome::NotStarted(cs_contract::errors::Code::Revoked), "pause at {pause_at}");
        let paused = flag.0.lock().unwrap().unwrap();
        let us = h.decided.unwrap().saturating_duration_since(paused).as_micros();
        worst = worst.max(us);
        assert_eq!(h.store.count("records") + h.store.count("start_markers"), 0, "nothing written");
        lock.execute_batch("COMMIT").unwrap();
        rows.push(format!("realclock/pause-response\tpause at {pause_at} ms, lock held, cap 3000\tREVOKED\t0\t0\t无任务行\t0\tfalse\t{}\t-\t-\tresponse {us} µs\t-", r.busy));
        let _ = std::fs::remove_dir_all(&dir);
    }
    if let Some(d) = std::env::var_os("CS_RACE_DIR") {
        std::fs::create_dir_all(&d).unwrap();
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(Path::new(&d).join("races-realclock.tsv")).unwrap();
        for r in rows { writeln!(f, "{r}").unwrap(); }
        writeln!(f, "# worst pause response {worst} µs").unwrap();
    }
    assert!(worst < 100_000, "a pause must not wait for the back-off: worst {worst} µs");
}

/// On the wall clock the lock is released by the other connection's own thread while the
/// start waits: one commit, and the wait budget counts from entry.
#[test]
fn realclock_a_release_on_another_thread_commits_once() {
    use std::sync::{Arc, Condvar, Mutex};
    let dir = fresh("p7-realclock-release");
    let p = dir.join("history.sqlite");
    let store = cs_store::Store::open(&p).unwrap();
    let rev = store.policy_revision();
    let p2 = p.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        let c = rusqlite::Connection::open(&p2).unwrap();
        c.execute_batch("BEGIN IMMEDIATE").unwrap();
        tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(250));
        c.execute_batch("COMMIT").unwrap();
    });
    rx.recv().unwrap();
    let flag = Arc::new((Mutex::new(None), Condvar::new()));
    let mut h = realclock::Host { t0: std::time::Instant::now(), store, rev, flag, decided: None, waits: Vec::new(), sleepy: false };
    let r = cs_core::start::commit_start_within(&mut h, cs_core::start::StartBudget::default());
    other.join().unwrap();
    assert!(matches!(r.outcome, cs_core::start::StartOutcome::Started(cs_store::Started::NewRecord(_))), "{:?}", r.outcome);
    assert!(r.busy >= 1);
    assert_eq!((h.store.count("records"), h.store.count("start_markers")), (1, 1));
    assert!(r.deadline >= 10_000 && r.deadline <= 10_050, "the cap counts from entry: {}", r.deadline);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Negative control for the measurement above: a host whose wait sleeps the whole back-off
/// (the shape "busy wait blocks the pause" that C3.3 forbids) decides the same pause only at
/// the end of that wait. Pause at 450 ms falls in the wait 300..620: about 170 ms late.
#[test]
fn realclock_negative_control_a_sleeping_wait_is_detected() {
    use std::sync::{Arc, Condvar, Mutex};
    let dir = fresh("p7-realclock-sleepy");
    let p = dir.join("history.sqlite");
    let store = cs_store::Store::open(&p).unwrap();
    let rev = store.policy_revision();
    let lock = rusqlite::Connection::open(&p).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let flag = Arc::new((Mutex::new(None), Condvar::new()));
    let mut h = realclock::Host { t0: std::time::Instant::now(), store, rev, flag: flag.clone(), decided: None, waits: Vec::new(), sleepy: true };
    let pauser = realclock::pause_after(flag.clone(), 450);
    let r = cs_core::start::commit_start_within(&mut h, cs_core::start::StartBudget { cap_ms: 3_000, earlier: None });
    pauser.join().unwrap();
    assert_eq!(r.outcome, cs_core::start::StartOutcome::NotStarted(cs_contract::errors::Code::Revoked));
    let late = h.decided.unwrap().saturating_duration_since(flag.0.lock().unwrap().unwrap()).as_millis();
    assert!(late >= 100, "the control must fail the 100 ms bound: {late} ms");
    if let Some(d) = std::env::var_os("CS_RACE_DIR") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(Path::new(&d).join("races-realclock.tsv")).unwrap();
        writeln!(f, "# negative control (sleeping wait, pause at 450 ms): decided {late} ms late").unwrap();
    }
    lock.execute_batch("COMMIT").unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
