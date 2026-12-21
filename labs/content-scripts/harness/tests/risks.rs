//! P15-05/06/07: the three P14 risks as one replayable entry, so the original counterexample and
//! the repaired behaviour can be told apart from the same command.
//!
//!   R1 same library, second ordinary run (fixed run id in P14)
//!   R2 the pending intent cannot be written before the mail handover / tool start
//!   R3 the copy succeeded, then the final status could not be written
//!
//! Every case prints one line `RISK\t<json>` with what the user and the adapters saw:
//! end, delivery, the adapter's own request count, what the library holds and what recovery
//! shows. Run: `bash harness/risks.sh [case] [seed]` (seed only orders the R1 inputs).
//! The library is a throwaway directory; another connection holding the write lock is the only
//! fault used here (nothing fills a disk or kills unrelated processes).
mod common;
use common::*;
use cs_harness::*;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

fn seed() -> u64 { std::env::var("CS_RISK_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1) }

fn line(case: &str, fields: Vec<(&str, String)>) -> String {
    let mut s = format!("{{\"case\":\"{case}\"");
    for (k, v) in fields { s.push_str(&format!(",\"{k}\":{v}")); }
    s.push('}');
    println!("RISK\t{s}");
    s
}
fn q(s: &str) -> String { format!("{:?}", s) }

/// P29-02: with CS_RISK_KEEP set, a copy of the history library taken right after the run and
/// before anything reads or recovers it, for the independent checker (harness/oracle).
fn keep(dir: &Path, case: &str) {
    let Ok(to) = std::env::var("CS_RISK_KEEP") else { return };
    let to = Path::new(&to).join(case);
    std::fs::create_dir_all(&to).unwrap();
    for name in ["history.sqlite", "history.sqlite-wal", "history.sqlite-shm"] {
        if dir.join(name).exists() { std::fs::copy(dir.join(name), to.join(name)).unwrap(); }
    }
}

/// Takes the library's write lock from another connection at hook point `at`; held until dropped.
fn lock_at(l: &mut Live<Child>, dir: &Path, at: &'static str) -> Rc<RefCell<Option<rusqlite::Connection>>> {
    let db = dir.join("history.sqlite");
    let holder: Rc<RefCell<Option<rusqlite::Connection>>> = Default::default();
    let h = holder.clone();
    l.hook = Some(Box::new(move |p| if p == at && h.borrow().is_none() {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("BEGIN EXCLUSIVE").unwrap();
        *h.borrow_mut() = Some(c);
    }));
    holder
}

#[test]
fn r1_same_library_second_run() {
    let dir = fresh("risk-r1");
    let mut inputs = vec!["  a  b  ", "  c  "];
    if seed() % 2 == 0 { inputs.reverse(); }
    let mut ends = Vec::new();
    for (i, input) in inputs.iter().enumerate() {
        let mut k = combo("trim-ok");
        k.case.input = input.to_string();
        let (mut l, _) = next_live(&dir, &k);
        let o = run_case(&mut l, &k.pkg, &k.case);
        drop(l);
        ends.push(format!("{}:{}/{}:{}", i + 1, o.end, o.delivery, q(&o.clipboard.text)));
    }
    keep(&dir, "R1");
    let db = read_db(&dir, false);
    let s = line("R1", vec![
        ("ids", q(ids_mode())),
        ("runs", format!("{:?}", ends)),
        ("records", db.records.to_string()),
        ("markers", db.markers.to_string()),
        ("tasks", db.tasks.len().to_string()),
        ("taskEnds", format!("{:?}", db.tasks.iter().map(|t| format!("{:?}/{}", t.status, t.end_code.clone().unwrap_or_default())).collect::<Vec<_>>())),
    ]);
    std::fs::remove_dir_all(&dir).unwrap();
    if std::env::var("CS_RISK_EXPECT").as_deref() == Ok("fixed") { assert!(s.contains("records\":2")); }
}

#[test]
fn r2_intent_unwritable_before_mail_handover() {
    let dir = fresh("risk-r2m");
    let k = combo("mail-accepted");
    let (mut l, _) = next_live(&dir, &k);
    let holder = lock_at(&mut l, &dir, "prepared");
    let o = run_case(&mut l, &k.pkg, &k.case);
    let refused = l.journal_errors.clone();
    let calls = l.adapter_calls();
    drop(l);
    holder.borrow_mut().take();
    keep(&dir, "R2-mail");
    let after = read_db(&dir, false);
    let rec = read_db(&dir, true);
    line("R2-mail", vec![("adapterCalls", format!("{calls:?}")),
        ("end", q(&o.end)), ("delivery", q(o.delivery)), ("effects", format!("{:?}", o.effects)),
        ("mailReceived", o.received[1].to_string()), ("journalRefused", format!("{:?}", refused)),
        ("journal", q(&task_str(&after))), ("recovered", q(&task_str(&rec))),
    ]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn r2_intent_unwritable_before_tool_start() {
    let dir = fresh("risk-r2t");
    let mut k = combo("not-taken");
    k.case.tool = Some(cs_tool::ToolScript::Exit { code: 0, stdout: b"ok".to_vec(), stderr: Vec::new() });
    let (mut l, _) = next_live(&dir, &k);
    let holder = lock_at(&mut l, &dir, "js");
    let o = run_case(&mut l, &k.pkg, &k.case);
    let refused = l.journal_errors.clone();
    let calls = l.adapter_calls();
    drop(l);
    holder.borrow_mut().take();
    keep(&dir, "R2-tool");
    let after = read_db(&dir, false);
    let rec = read_db(&dir, true);
    line("R2-tool", vec![("adapterCalls", format!("{calls:?}")),
        ("end", q(&o.end)), ("delivery", q(o.delivery)), ("effects", format!("{:?}", o.effects)),
        ("toolReceived", o.tool.map(|t| t.1).unwrap_or(0).to_string()), ("journalRefused", format!("{:?}", refused)),
        ("journal", q(&task_str(&after))), ("recovered", q(&task_str(&rec))),
    ]);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn r3(case: &str, at: &'static str) {
    let dir = fresh(&format!("risk-{case}"));
    let k = combo("trim-ok");
    let (mut l, _) = next_live(&dir, &k);
    let holder = lock_at(&mut l, &dir, at);
    let o = run_case(&mut l, &k.pkg, &k.case);
    let refused = l.journal_errors.clone();
    let note = session_note(&l);
    drop(l);
    holder.borrow_mut().take();
    keep(&dir, case);
    let after = read_db(&dir, false);
    let rec = read_db(&dir, true);
    line(case, vec![
        ("lockAt", q(at)), ("end", q(&o.end)), ("delivery", q(o.delivery)), ("clipboard", q(&o.clipboard.text)),
        ("journalRefused", format!("{:?}", refused)), ("sessionNote", q(&note)),
        ("journal", q(&task_str(&after))), ("recovered", q(&task_str(&rec))), ("recoveryView", q(&recovery_view(&rec))),
    ]);
    std::fs::remove_dir_all(&dir).unwrap();
}
/// P12-04 exactly: another writer takes the lock right after the start commit.
#[test] fn r3a_locked_after_commit() { r3("R3a", "committed"); }
/// The lock is taken once the script has answered: the copy happens, the end row cannot be written.
#[test] fn r3b_locked_after_js() { r3("R3b", "js"); }
