//! P3-03: the run journal on the real run path (a real executor process, a real SQLite file).
//! At each reproducible sync point (Live::hook) a second, independent connection reads the
//! file, so each test shows what a crash at that point would leave: the order of writes, not
//! only the end state. Then the file is closed, reopened by fresh connections and queried.
mod common;
use common::*;
use cs_harness::*;
use cs_store::journal::{Journal, Stage, Status};
use std::cell::RefCell;
use std::rc::Rc;

type Seen = Rc<RefCell<Vec<(String, String, i64, i64)>>>;

/// Runs a combination in this process with a hook that snapshots the file at every point.
fn run_watched(name: &str, tag: &str) -> (Outcome, Vec<(String, String, i64, i64)>, std::path::PathBuf) {
    let k = combo(name);
    let dir = fresh(&format!("j-{tag}-{name}"));
    let (mut l, _lock) = live(&dir, &k);
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let (s2, d2) = (seen.clone(), dir.clone());
    l.hook = Some(Box::new(move |p: &'static str| {
        let db = peek(&d2);
        s2.borrow_mut().push((p.to_string(), task_str(&db), db.records, db.markers));
    }));
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    let seen = seen.borrow().clone();
    if let Some(t) = std::env::var_os("CS_P3_TRACE_DIR") {
        let txt: String = seen.iter().map(|(p, t, r, m)| format!("{p}\t{t}\trecords={r}\tmarkers={m}\n")).collect();
        std::fs::write(std::path::Path::new(&t).join(format!("p303-{name}.tsv")), format!("# end={} delivery={}\n{txt}", o.end, o.delivery)).unwrap();
    }
    (o, seen, dir)
}
fn at<'a>(seen: &'a [(String, String, i64, i64)], p: &str) -> &'a (String, String, i64, i64) {
    seen.iter().find(|s| s.0 == p).unwrap_or_else(|| panic!("never reached {p}: {seen:?}"))
}

#[test]
fn trim_writes_each_stage_before_the_step_it_names() {
    let (o, seen, dir) = run_watched("trim-ok", "stages");
    assert_eq!(o.end, "OK");
    let points: Vec<&str> = seen.iter().map(|s| s.0.as_str()).collect();
    assert_eq!(points, ["approving", "committed", "delegated", "started", "js", "settling"]);
    // Before the commit nothing exists; the original, its start marker and the task row
    // arrive together, in one transaction.
    assert_eq!(at(&seen, "approving").1, "无任务行");
    assert_eq!((at(&seen, "approving").2, at(&seen, "approving").3), (0, 0));
    assert_eq!(at(&seen, "committed").1, "Running/-/approved");
    assert_eq!((at(&seen, "committed").2, at(&seen, "committed").3), (1, 1));
    // "delegated" is durable before the start frame is written; "js" once J answered.
    assert_eq!(at(&seen, "delegated").1, "Running/-/delegated");
    assert_eq!(at(&seen, "started").1, "Running/-/delegated");
    assert_eq!(at(&seen, "js").1, "Running/-/js");
    // Settlement is written before J is told the run is over.
    assert_eq!(at(&seen, "settling").1, "Done/OK/js");
    // Close, reopen with fresh connections, query; recovery leaves a finished task alone.
    let db = read_db(&dir, true);
    assert_eq!(task_str(&db), "Done/OK/js");
    assert_eq!((db.records, db.markers), (1, 1));
    assert!(!db.tasks[0].script_id.is_empty() && !db.tasks[0].script_id.contains(' '), "script id only");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mail_intent_is_durable_before_the_handover() {
    let (o, seen, dir) = run_watched("mail-accepted", "intent");
    assert_eq!(o.end, "OK");
    let points: Vec<&str> = seen.iter().map(|s| s.0.as_str()).collect();
    let (p, i) = (points.iter().position(|p| *p == "prepared").unwrap(), points.iter().position(|p| *p == "intent").unwrap());
    assert!(p < i, "{points:?}");
    assert_eq!(at(&seen, "prepared").1, "Running/-/js mail.send:Prepared");
    // At "intent" the service has not been called yet (the hook runs before env.mail), and
    // an independent reader already sees the pending action.
    assert_eq!(at(&seen, "intent").1, "Running/-/js mail.send:Pending");
    assert_eq!(o.received.iter().sum::<u32>(), 1, "handed over once: {:?}", o.received);
    let db = read_db(&dir, true);
    assert_eq!(task_str(&db), "Done/OK/js mail.send:Accepted");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tool_not_taken_settles_as_not_submitted() {
    let (o, seen, dir) = run_watched("not-taken", "nt");
    assert_eq!(o.end, "DEPENDENCY_MISSING");
    assert_eq!(at(&seen, "intent").1, "Running/-/js local.exec:Pending");
    assert_eq!(task_str(&read_db(&dir, true)), "Done/DEPENDENCY_MISSING/js local.exec:NotSubmitted");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn temporary_run_is_memory_only() {
    let k = { let mut k = combo("temporary-kill"); k.pkg = trim(); k.case.run_ms = 5000; k };
    let dir = fresh("j-temporary");
    let (mut l, _) = live(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    assert_eq!(o.end, "OK");
    let db = read_db(&dir, true);
    assert_eq!((task_str(&db).as_str(), db.records, db.markers), ("无任务行", 0, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// P3 pinned a busy start as STORE_FAILED with no retry. P4 decision P4-2 (F-12, owner's
/// phase-4 instruction §3): busy leaves the commit section, waits outside the arbiter and
/// retries within the start's own deadline; a lock held through the whole deadline ends as
/// TIMEOUT (prepare) with nothing written. Changed expectation, reason recorded there.
#[test]
fn busy_store_writes_nothing_and_is_not_retried() {
    let (o, seen, dir) = run_watched("sqlite-busy", "busy");
    assert_eq!(o.end, "TIMEOUT");
    assert_eq!(o.error.map(|e| e.phase), Some(cs_contract::errors::Phase::Prepare));
    let busy = o.stages.iter().find(|s| s.stage == "commit" && s.status == "busy").expect("busy attempts recorded");
    assert!(busy.detail.get("busy").and_then(cs_contract::json::Json::as_int).unwrap() > 1, "retried while busy: {busy:?}");
    assert!(!seen.iter().any(|s| s.0 == "delegated" || s.0 == "started"), "nothing started: {seen:?}");
    let db = read_db(&dir, true);
    assert_eq!((task_str(&db).as_str(), db.records, db.markers), ("无任务行", 0, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commit_unknown_is_settled_by_the_marker() {
    for (name, want, rows) in [("commit-unknown-applied", "Done/COMMIT_UNKNOWN/approved", 1), ("commit-unknown-rolled-back", "无任务行", 0)] {
        let (o, seen, dir) = run_watched(name, "cu");
        assert_eq!(o.end, "COMMIT_UNKNOWN", "{name}");
        assert!(!seen.iter().any(|s| s.0 == "started"), "{name}: never started");
        let db = read_db(&dir, true);
        assert_eq!((task_str(&db).as_str(), db.records, db.markers), (want, rows, rows), "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn journal_keeps_only_states_and_ids() {
    let (_, _, dir) = run_watched("mail-accepted", "columns");
    let p = dir.join("history.sqlite");
    let j = Journal::open(&p).unwrap();
    let cols = j.columns().unwrap();
    // States and ids only: the run, the script, status, end code, two flags, the stage, and
    // per action its request id, kind, state and the check value (a digest, not the content).
    assert_eq!(cols, ["run_id", "script_id", "status", "end_code", "unsaved_result", "restarted", "stage", "run_id", "request", "kind", "state", "check_value"]);
    let c = rusqlite::Connection::open(&p).unwrap();
    for t in ["task_journal", "action_journal"] {
        let dump: String = c.query_row(&format!("SELECT group_concat(quote(t.*)) FROM (SELECT * FROM {t}) t"), [], |r| r.get::<_, Option<String>>(0)).ok().flatten().unwrap_or_default();
        for s in ["周报", "a@example.invalid"] { assert!(!dump.contains(s), "{t} holds {s}"); }
    }
    let t = &j.summaries().unwrap()[0];
    assert_eq!((t.status, t.stage), (Status::Done, Stage::Js));
    let _ = std::fs::remove_dir_all(&dir);
}

/// P4 F-11c on the real run path: the intent is durable before the handover; the adapter
/// then proves it did not take the request, the row moves pending -> notSubmitted, and the
/// task settles SEND_REJECTED before J is told. The service received nothing.
#[test]
fn a_not_taken_send_settles_pending_to_not_submitted_before_j_is_told() {
    let (o, seen, dir) = run_watched("mail-not-taken", "nottaken");
    assert_eq!((o.end.as_str(), o.delivery), ("SEND_REJECTED", "none"));
    assert_eq!((o.effects.clone(), o.received, o.counts[4]), (vec!["notSubmitted".to_string()], [0, 0], Some(0)));
    assert_eq!(at(&seen, "intent").1, "Running/-/js mail.send:Pending");
    assert_eq!(at(&seen, "settling").1, "Done/SEND_REJECTED/js mail.send:NotSubmitted");
    let db = read_db(&dir, true);
    assert_eq!(task_str(&db), "Done/SEND_REJECTED/js mail.send:NotSubmitted");
    assert_eq!((db.records, db.markers), (1, 1));
    let _ = std::fs::remove_dir_all(&dir);
}
