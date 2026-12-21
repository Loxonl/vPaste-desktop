//! P4 F-12 (decision P4-2): a busy write lock at the start commit, on the shared run entry
//! (`run_case` → `cs_core::start::commit_start`), with a real executor child process, a
//! temporary SQLite history file and a second connection that really holds the write lock.
//!
//! Each case checks, and writes one evidence row (`f12-<case>.tsv` under $CS_EVIDENCE_DIR):
//! original rows, start markers, task rows, release count (start frames sent), whether J ran
//! its first JS, external actions, the final error, attempts and waits, and the arbiter's log.
//! The start clock is the host's simulated monotonic clock, so the rows are deterministic.
mod common;
use common::*;
use cs_harness::*;
use std::path::Path;

struct Row { end: String, phase: String, records: i64, markers: i64, task: String, released: String, first_js: bool, actions: usize, attempts: i64, busy: i64, log: Vec<String> }

fn holder(dir: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(dir.join("history.sqlite")).unwrap();
    c.execute_batch("BEGIN IMMEDIATE").unwrap();
    c
}

/// Builds the case, sets the store up, runs it through the shared entry and reopens the file.
fn go(name: &str, pkg: &str, mut case: Case, start: StartScript, lock: bool, fault: Option<cs_store::Fault>) -> Row {
    case.start = start;
    let dir = fresh(&format!("f12-{name}"));
    let mut l = Live::with_exec(cs_harness::exec::Child::spawn(&exe(), RUN_ID, BUILD, None), &dir, &case);
    if lock { l.holder = Some(holder(&dir)); }
    if let Some(f) = fault { l.store.fault = f; }
    let o = run_case(&mut l, pkg, &case);
    let log = std::mem::take(&mut l.start_log);
    drop(l);
    let db = read_db(&dir, false);
    let busy = o.stages.iter().find(|s| s.stage == "commit" && s.status == "busy");
    let n = |k: &str| busy.and_then(|b| b.detail.get(k)).and_then(cs_contract::json::Json::as_int).unwrap_or(0);
    let start_at = o.frames.iter().position(|f| f.from == 'H' && f.body.contains("\"kind\":\"start\""));
    let first_js = start_at.is_some_and(|i| o.frames[i + 1..].iter().any(|f| f.from == 'J'));
    let row = Row {
        end: o.end.clone(), phase: o.error.map(|e| e.phase.as_str().to_string()).unwrap_or_else(|| "-".into()),
        records: db.records, markers: db.markers, task: task_str(&db),
        released: o.counts[1].map_or("null".into(), |c| c.to_string()), first_js, actions: o.effects.len(),
        attempts: if busy.is_some() { n("attempts") } else { 1 }, busy: n("busy"), log,
    };
    if let Some(ev) = std::env::var_os("CS_EVIDENCE_DIR") {
        let txt = format!(
            "case\tend\tphase\trecords\tmarkers\ttask\treleased\tfirstJs\texternalActions\tattempts\tbusy\n{name}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n# arbiter log\n{}\n",
            row.end, row.phase, row.records, row.markers, row.task, row.released, row.first_js, row.actions, row.attempts, row.busy,
            row.log.iter().map(|l| format!("# {l}")).collect::<Vec<_>>().join("\n"));
        std::fs::write(Path::new(&ev).join(format!("f12-{name}.tsv")), txt).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
    row
}

fn text_case(name: &str) -> Case { Case::new(name, "  a  b  ") }
fn script(release: Option<u32>, during: Option<(u32, WaitEvent)>) -> StartScript { StartScript { deadline_ms: 10_000, release_after_busy: release, during_wait: during, ..Default::default() } }

#[test]
fn a_short_busy_then_one_commit_and_one_release() {
    let r = go("short-busy", &trim(), text_case("short-busy"), script(Some(2), None), true, None);
    assert_eq!((r.end.as_str(), r.records, r.markers, r.task.as_str()), ("OK", 1, 1, "Done/OK/js"));
    assert_eq!((r.attempts, r.busy, r.released.as_str(), r.first_js), (3, 2, "1", true), "two busy attempts, one commit, one release");
    assert!(r.log.iter().any(|l| l.contains("released the write lock")), "{:?}", r.log);
}

#[test]
fn busy_through_the_deadline_ends_as_timeout_with_nothing_written() {
    let r = go("busy-deadline", &trim(), text_case("busy-deadline"), script(None, None), true, None);
    assert_eq!((r.end.as_str(), r.phase.as_str()), ("TIMEOUT", "prepare"));
    assert_eq!((r.records, r.markers, r.task.as_str(), r.released.as_str(), r.first_js), (0, 0, "无任务行", "0", false));
    assert!(r.busy > 1 && r.busy == r.attempts, "bounded retries, every one busy: {}", r.busy);
    // Bounded: the doubling back-off reaches the 10 s deadline in a known number of waits.
    // 20+40+80+160+320 = 620 ms, then 18 waits of 500 ms and one cut at 10 s: 24 busy attempts.
    assert_eq!(r.busy, 24, "bounded by the deadline");
}

#[test]
fn a_pause_during_the_wait_is_decided_at_once_and_the_start_writes_nothing() {
    let r = go("busy-pause", &trim(), text_case("busy-pause"), script(None, Some((1, WaitEvent::Pause))), true, None);
    assert_eq!((r.end.as_str(), r.phase.as_str()), ("REVOKED", "prepare"));
    assert_eq!((r.records, r.markers, r.task.as_str(), r.released.as_str(), r.first_js, r.actions), (0, 0, "无任务行", "0", false, 0));
    assert_eq!((r.attempts, r.busy), (1, 1), "no further attempt after the pause");
    // The pause was arbitrated while the other connection still held the write lock: the
    // busy wait did not hold it up.
    assert!(r.log.iter().any(|l| l.contains("arbitrated Pause at once (other connection holds the write lock: true)")), "{:?}", r.log);
}

#[test]
fn a_revocation_during_the_wait_wins() {
    let r = go("busy-revoke", &trim(), text_case("busy-revoke"), script(None, Some((2, WaitEvent::Revoke))), true, None);
    assert_eq!((r.end.as_str(), r.records, r.markers, r.released.as_str()), ("REVOKED", 0, 0, "0"));
    assert_eq!((r.attempts, r.busy), (2, 2));
}

#[test]
fn a_cancel_or_an_input_change_during_the_wait_wins() {
    let r = go("busy-cancel", &trim(), text_case("busy-cancel"), script(None, Some((1, WaitEvent::Cancel))), true, None);
    assert_eq!((r.end.as_str(), r.phase.as_str(), r.records, r.markers, r.released.as_str()), ("CANCELLED", "prepare", 0, 0, "0"));
    let r = go("busy-input-changed", &trim(), text_case("busy-input-changed"), script(None, Some((1, WaitEvent::InputChanged))), true, None);
    assert_eq!((r.end.as_str(), r.phase.as_str(), r.records, r.markers, r.released.as_str()), ("INPUT_CHANGED", "prepare", 0, 0, "0"));
}

#[test]
fn an_uncertain_commit_after_busy_is_settled_by_the_marker_never_retried() {
    let r = go("busy-uncertain", &trim(), text_case("busy-uncertain"), script(Some(1), None), true, Some(cs_store::Fault::AmbiguousCommitApplied));
    assert_eq!((r.end.as_str(), r.records, r.markers), ("COMMIT_UNKNOWN", 1, 1), "the marker says committed");
    assert_eq!((r.attempts, r.busy, r.first_js), (2, 1, false), "one busy, one uncertain commit, no second commit, not released");
    assert_eq!(r.released.as_str(), "null");
}

#[test]
fn a_real_write_failure_after_busy_keeps_store_failed() {
    let r = go("busy-store-failed", &trim(), text_case("busy-store-failed"), script(Some(1), None), true, Some(cs_store::Fault::FailMarkerInsert));
    assert_eq!((r.end.as_str(), r.phase.as_str(), r.records, r.markers, r.released.as_str()), ("STORE_FAILED", "prepare", 0, 0, "0"));
    assert_eq!((r.attempts, r.busy), (2, 1), "a store failure is not busy: no further retry");
}

#[test]
fn a_send_after_a_busy_start_hands_over_once() {
    let mut c = text_case("busy-mail");
    c.input = "周报".into();
    c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
    c.previews = vec![PreviewAct::Confirm];
    c.bind = vec!["account".into()];
    c.mail = Some(cs_services::Behavior::Answer);
    let r = go("busy-mail", &mail(), c, script(Some(1), None), true, None);
    assert_eq!((r.end.as_str(), r.records, r.markers, r.released.as_str(), r.actions), ("OK", 1, 1, "1", 1));
    assert_eq!(r.task, "Done/OK/js mail.send:Accepted");
}

#[test]
fn a_temporary_run_never_touches_the_locked_file() {
    let mut c = text_case("busy-temporary");
    c.source = Source::UseOnce;
    c.paused = true;
    let r = go("busy-temporary", &trim(), c, script(None, None), true, None);
    assert_eq!((r.end.as_str(), r.records, r.markers, r.task.as_str()), ("OK", 0, 0, "无任务行"));
    assert_eq!((r.attempts, r.busy, r.released.as_str()), (1, 0, "1"), "accepted in memory, no busy");
}
