//! R03: the two IntentWrite answers that let a handover go on without a fresh durable write.
//!
//! `Exists` may only be reused inside the same, still valid delegation path whose pending
//! intent has not yet been consumed by a handover. A pending row that is already consumed, a
//! row left by an earlier process of the same run id, or a second request under the same label
//! (even with another action or another check value) is never a basis for a second handover.
//!
//! `NotJournaled` belongs to the memory-only mode only (a temporary run, by design). An
//! ordinary run that has lost its journal must stop, never hand over without a record.
//!
//! Independent evidence: each fake adapter counts its own calls (`adapter_calls`), and the
//! gate's verdict (`proceeds()`) is read directly for the cases a run cannot reach by itself.
mod common;
use common::*;
use cs_harness::*;
use cs_tool::ToolScript;

fn finished(tag: &str, k: &Combo, refuse: &[&'static str]) -> (std::path::PathBuf, Live<Child>, Outcome) {
    let dir = fresh(tag);
    let (mut l, _) = live_fresh(&dir, k);
    l.refuse_writes = refuse.to_vec();
    let o = run_case(&mut l, &k.pkg, &k.case);
    l.refuse_writes.clear();
    (dir, l, o)
}

/// Same request, same path, already handed over (receipt row refused, so the row stays
/// pending in memory and on disk): asking again must not proceed.
#[test]
fn r03_consumed_pending_is_not_reused() {
    let (dir, mut l, o) = finished("r03-consumed", &combo("mail-accepted"), &["receipt"]);
    assert_eq!((o.end.as_str(), l.adapter_calls()[1]), ("OK", 1));
    let w = l.intent("q1", "mail.send", "same-check");
    println!("R03\tconsumed\t{}", w.as_str());
    assert!(!w.proceeds(), "a consumed pending intent is not a second handover: {}", w.as_str());
    let w = l.intent("q1", "local.exec", "other-check");
    println!("R03\tsame-label-other-action\t{}", w.as_str());
    assert!(!w.proceeds(), "same label, another action: {}", w.as_str());
    assert_eq!(l.adapter_calls()[1], 1, "still exactly one send");
    drop(l);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A pending row left by an earlier process of the same run id (restart remnant) is not this
/// process's unconsumed intent.
#[test]
fn r03_restart_remnant_is_not_reused() {
    let (dir, l, o) = finished("r03-remnant", &combo("mail-accepted"), &["receipt"]);
    assert_eq!(o.end.as_str(), "OK");
    let run_id = l.run_ids.run_id.clone();
    drop(l);
    // A second process opens the same library under the same run id with no memory of it.
    let (mut l2, _) = live_fresh(&dir, &combo("mail-accepted"));
    l2.run_ids.run_id = run_id;
    l2.journaled = true;
    let w = l2.intent("q1", "mail.send", "same-check");
    println!("R03\trestart-remnant\t{}", w.as_str());
    assert!(!w.proceeds(), "a remnant pending row is never a basis for handover: {}", w.as_str());
    drop(l2);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An ordinary (journaled) run that lost its journal cannot fall back to "not journaled".
#[test]
fn r03_lost_journal_stops_ordinary_run() {
    let (dir, mut l, _) = finished("r03-lostjournal", &combo("trim-ok"), &[]);
    assert!(l.journaled, "an ordinary run is journaled");
    l.journaled = false; // the journal became unavailable
    let w = l.intent("q9", "mail.send", "c");
    println!("R03\tlost-journal\t{}", w.as_str());
    assert!(!w.proceeds(), "an ordinary run without its journal stops: {}", w.as_str());
    drop(l);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The memory-only mode keeps working: a temporary run hands over once without a row.
#[test]
fn r03_temporary_run_still_memory_only() {
    let mut k = combo("mail-accepted");
    k.case.source = Source::UseOnce;
    k.case.paused = true;
    let (dir, mut l, o) = finished("r03-temp", &k, &[]);
    assert_eq!((o.end.as_str(), l.adapter_calls()[1]), ("OK", 1));
    assert!(l.intent("q7", "mail.send", "c").proceeds(), "memory-only by design");
    drop(l);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// End to end, independent counts: double confirmation sends once; refused intent, revoke
/// between intent and handover, and a tool whose intent is refused call nothing.
#[test]
fn r03_counts_no_miss_no_resend() {
    let mut k = combo("mail-accepted");
    k.case.previews = vec![PreviewAct::DoubleConfirm];
    let (d, l, _) = finished("r03-double", &k, &[]);
    assert_eq!(l.adapter_calls()[1], 1); drop(l); std::fs::remove_dir_all(&d).unwrap();
    let (d, l, _) = finished("r03-double-refused", &k, &["pending"]);
    assert_eq!(l.adapter_calls()[1], 0); drop(l); std::fs::remove_dir_all(&d).unwrap();
    let dir = fresh("r03-revoke");
    let (mut l, _) = live_fresh(&dir, &combo("mail-accepted"));
    l.handover_event = Some((1, WaitEvent::Revoke));
    let o = run_case(&mut l, &combo("mail-accepted").pkg, &combo("mail-accepted").case);
    assert_eq!((o.end.as_str(), l.adapter_calls()[1]), ("REVOKED", 0)); drop(l); std::fs::remove_dir_all(&dir).unwrap();
    let mut t = combo("not-taken");
    t.case.tool = Some(ToolScript::Exit { code: 0, stdout: b"ok".to_vec(), stderr: Vec::new() });
    let (d, l, _) = finished("r03-tool-refused", &t, &["pending"]);
    assert_eq!(l.adapter_calls()[2], 0); drop(l); std::fs::remove_dir_all(&d).unwrap();
}
