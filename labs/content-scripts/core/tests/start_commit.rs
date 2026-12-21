//! P4 F-12 (decision P4-2): the shared start step, with a scripted host and a controllable
//! clock. The harness tests (harness/tests/start_busy.rs) run the same step on a real
//! SQLite file with a second connection holding the lock; these pin the order of steps.
use cs_contract::errors::Code;
use cs_core::start::*;

#[derive(Default)]
struct Fake {
    now: u64,
    /// Answers of the commit section, in order; Busy once the script runs out.
    attempts: Vec<Attempt<&'static str>>,
    /// Re-check answers keyed by how many waits have happened.
    recheck_after_waits: Vec<(usize, Code)>,
    marker: Option<Marker>,
    log: Vec<String>,
    waits: usize,
    commits: usize,
}
impl StartHost for Fake {
    type Started = &'static str;
    fn now(&self) -> u64 { self.now }
    fn recheck(&mut self) -> Result<(), Code> {
        self.log.push(format!("recheck@{}", self.now));
        match self.recheck_after_waits.iter().find(|(w, _)| *w == self.waits) { Some((_, c)) => Err(*c), None => Ok(()) }
    }
    fn try_commit(&mut self) -> Attempt<&'static str> {
        self.log.push(format!("commit@{}", self.now));
        let a = if self.attempts.is_empty() { Attempt::Busy } else { self.attempts.remove(0) };
        if matches!(a, Attempt::Committed(_)) { self.commits += 1; }
        a
    }
    fn check_marker(&mut self) -> Marker { self.log.push("marker".into()); self.marker.unwrap() }
    fn wait_outside(&mut self, until: u64) { self.log.push(format!("wait {}..{until}", self.now)); self.now = until; self.waits += 1; }
}

#[test]
fn every_attempt_is_preceded_by_a_recheck_and_busy_waits_outside() {
    let mut h = Fake { attempts: vec![Attempt::Busy, Attempt::Busy, Attempt::Committed("rec")], ..Default::default() };
    let r = commit_start(&mut h, 10_000);
    assert_eq!(r.outcome, StartOutcome::Started("rec"));
    assert_eq!((r.attempts, r.busy, h.commits), (3, 2, 1));
    assert_eq!(h.log, ["recheck@0", "commit@0", "wait 0..20", "recheck@20", "commit@20", "wait 20..60", "recheck@60", "commit@60"]);
    assert_eq!(r.waits, vec![Wait { from: 0, until: 20 }, Wait { from: 20, until: 60 }]);
}

#[test]
fn the_wait_never_passes_the_deadline_and_ends_as_timeout() {
    let mut h = Fake::default(); // always busy
    let r = commit_start(&mut h, 1_000);
    assert_eq!(r.outcome, StartOutcome::NotStarted(Code::Timeout));
    assert!(r.waits.iter().all(|w| w.until <= 1_000));
    assert_eq!(r.waits.last().unwrap().until, 1_000);
    assert_eq!(h.now, 1_000);
    // 20+40+80+160+320 = 620, then one wait cut at 1000.
    assert_eq!((r.attempts, r.busy), (6, 6));
    assert_eq!(h.commits, 0);
}

#[test]
fn a_change_arbitrated_during_the_wait_wins_before_the_next_attempt() {
    for code in [Code::Revoked, Code::Cancelled, Code::InputChanged, Code::PermissionDenied] {
        let mut h = Fake { recheck_after_waits: vec![(1, code)], ..Default::default() };
        let r = commit_start(&mut h, 10_000);
        assert_eq!(r.outcome, StartOutcome::NotStarted(code));
        assert_eq!((r.attempts, h.commits), (1, 0), "{code:?}: no attempt after the change");
        assert_eq!(h.log.last().unwrap(), "recheck@20");
    }
}

#[test]
fn a_change_that_won_before_the_first_attempt_writes_nothing() {
    let mut h = Fake { recheck_after_waits: vec![(0, Code::Revoked)], attempts: vec![Attempt::Committed("never")], ..Default::default() };
    let r = commit_start(&mut h, 10_000);
    assert_eq!((r.outcome, r.attempts, h.commits), (StartOutcome::NotStarted(Code::Revoked), 0, 0));
}

#[test]
fn an_unknown_commit_reads_the_marker_once_and_never_commits_again() {
    for m in [Marker::Committed, Marker::NotCommitted, Marker::Unreadable] {
        let mut h = Fake { attempts: vec![Attempt::Busy, Attempt::Unknown, Attempt::Committed("never")], marker: Some(m), ..Default::default() };
        let r = commit_start(&mut h, 10_000);
        assert_eq!(r.outcome, StartOutcome::Uncertain(m));
        assert_eq!((r.attempts, h.commits), (2, 0));
        assert_eq!(h.log.iter().filter(|l| *l == "marker").count(), 1);
    }
}

#[test]
fn a_store_refusal_is_not_busy_and_is_not_retried() {
    let mut h = Fake { attempts: vec![Attempt::Busy, Attempt::Refused(Code::StoreFailed), Attempt::Committed("never")], ..Default::default() };
    let r = commit_start(&mut h, 10_000);
    assert_eq!((r.outcome, r.attempts, r.busy, h.commits), (StartOutcome::NotStarted(Code::StoreFailed), 2, 1, 0));
}

#[test]
fn a_deadline_already_passed_decides_before_any_attempt() {
    let mut h = Fake { now: 5_000, attempts: vec![Attempt::Committed("never")], ..Default::default() };
    let r = commit_start(&mut h, 5_000);
    assert_eq!((r.outcome, r.attempts, h.commits), (StartOutcome::NotStarted(Code::Timeout), 0, 0));
}

// ---------------------------------------------------------------- P7-01 / P7-02: the wait cap

#[test]
fn g_p4_1_the_cap_counts_from_entry_not_from_the_wake() {
    // The user spent 7 s at the source before the run reached the start step.
    // Old call shape (absolute 10 s from the wake): only 3 s of waiting remain. This is the
    // failing sample kept for G-P4-1: user think time was charged to the commit wait.
    let mut old = Fake { now: 7_000, ..Default::default() };
    let r = commit_start(&mut old, 10_000);
    assert_eq!((r.outcome, r.deadline, old.now), (StartOutcome::NotStarted(Code::Timeout), 10_000, 10_000));
    // The cap, fixed at entry: the full 10 s of waiting, ending at 17 s.
    let mut h = Fake { now: 7_000, ..Default::default() };
    let r = commit_start_within(&mut h, StartBudget::default());
    assert_eq!((r.outcome, r.deadline, h.now), (StartOutcome::NotStarted(Code::Timeout), 17_000, 17_000));
    assert_eq!(r.busy, 24, "the same bounded number of busy attempts as a step entered at 0");
}

#[test]
fn an_earlier_existing_deadline_wins_over_the_cap() {
    let mut h = Fake { now: 1_000, ..Default::default() };
    let r = commit_start_within(&mut h, StartBudget { cap_ms: START_WAIT_CAP_MS, earlier: Some(4_000) });
    assert_eq!((r.deadline, h.now), (4_000, 4_000));
    // A later one does not stretch the cap.
    let mut h = Fake { now: 1_000, ..Default::default() };
    let r = commit_start_within(&mut h, StartBudget { cap_ms: START_WAIT_CAP_MS, earlier: Some(60_000) });
    assert_eq!(r.deadline, 11_000);
}

#[test]
fn retries_never_refresh_the_budget() {
    // Every wait ends no later than the deadline fixed at entry, however many busy retries.
    let mut h = Fake { now: 500, ..Default::default() };
    let r = commit_start_within(&mut h, StartBudget { cap_ms: 2_000, earlier: None });
    assert_eq!(r.deadline, 2_500);
    assert!(r.waits.iter().all(|w| w.until <= 2_500), "{:?}", r.waits);
    assert_eq!(r.waits.last().unwrap().until, 2_500);
    let total: u64 = r.waits.iter().map(|w| w.until - w.from).sum();
    assert_eq!(total, 2_000, "waited exactly the cap, not cap per retry");
}

#[test]
fn the_cap_is_injectable_and_the_product_value_is_not_fixed_here() {
    for cap in [0, 1, 20, 10_000] {
        let mut h = Fake { now: 100, attempts: vec![Attempt::Committed("rec")], ..Default::default() };
        let r = commit_start_within(&mut h, StartBudget { cap_ms: cap, earlier: None });
        if cap == 0 {
            assert_eq!(r.outcome, StartOutcome::NotStarted(Code::Timeout), "a zero cap means no attempt at all");
        } else {
            assert_eq!(r.outcome, StartOutcome::Started("rec"));
        }
    }
}

/// Virtual clock around the deadline: the attempt just before it still runs, at and after it
/// none does. A commit that would succeed is never attempted past the deadline.
#[test]
fn before_at_and_after_the_deadline() {
    for (now, attempted) in [(9_999u64, true), (10_000, false), (10_001, false)] {
        let mut h = Fake { now, attempts: vec![Attempt::Committed("rec")], ..Default::default() };
        let r = commit_start(&mut h, 10_000);
        assert_eq!((r.attempts > 0, h.commits == 1), (attempted, attempted), "now={now}");
    }
    // Busy at 9 990: the wait is cut at 10 000 and no attempt follows it.
    let mut h = Fake { now: 9_990, attempts: vec![Attempt::Busy, Attempt::Committed("late")], ..Default::default() };
    let r = commit_start(&mut h, 10_000);
    assert_eq!((r.outcome, r.attempts, h.commits), (StartOutcome::NotStarted(Code::Timeout), 1, 0));
    assert_eq!(r.waits, vec![Wait { from: 9_990, until: 10_000 }]);
}

/// A pause arbitrated in the same instant the lock is released: the re-check comes first, so
/// the pause wins and the free lock is not used.
#[test]
fn a_pause_and_a_lock_release_at_the_same_moment() {
    let mut h = Fake { attempts: vec![Attempt::Busy, Attempt::Committed("would-commit")], recheck_after_waits: vec![(1, Code::Revoked)], ..Default::default() };
    let r = commit_start(&mut h, 10_000);
    assert_eq!((r.outcome, h.commits), (StartOutcome::NotStarted(Code::Revoked), 0));
    assert_eq!(h.log, ["recheck@0", "commit@0", "wait 0..20", "recheck@20"]);
}
