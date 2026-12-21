//! P18: a lost end row, restarts and late receipts. The session keeps what it knows; recovery
//! reads durable rows only and never turns "could not tell" into "nothing happened".
mod common;
use common::*;
use cs_harness::*;
use cs_store::journal::{reading, ActState, Journal, Reading, Stage, Status};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

type Holder = Rc<RefCell<Option<rusqlite::Connection>>>;
fn lock_at(l: &mut Live<Child>, dir: &Path, at: &'static str) -> Holder {
    let db = dir.join("history.sqlite");
    let holder: Holder = Default::default();
    let h = holder.clone();
    l.hook = Some(Box::new(move |p| if p == at && h.borrow().is_none() {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("BEGIN EXCLUSIVE").unwrap();
        *h.borrow_mut() = Some(c);
    }));
    holder
}
fn task_reading(dir: &Path, recover: bool) -> (Reading, bool, String) {
    let db = read_db(dir, recover);
    let v = reading(&db.tasks[0]);
    (v[0].reading, v[0].retry_offered, v[0].prompt.clone())
}
fn ok_next(dir: &Path) -> (String, &'static str) {
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    (o.end, o.delivery)
}
fn p18(tag: &str, cols: Vec<(&str, String)>) {
    println!("P18\t{tag}\t{}", cols.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\t"));
}

/// P12-04 / R3a: the lock is taken right after the start commit. The permit is never delegated
/// (P18-02 gate): nothing is written back, the original stays, and recovery can say so.
#[test]
fn p18_r3a_lock_after_commit_never_delegates() {
    let dir = fresh("p18-r3a");
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(&dir, &k);
    let holder = lock_at(&mut l, &dir, "committed");
    let o = run_case(&mut l, &k.pkg, &k.case);
    let note = session_note(&l);
    drop(l);
    holder.borrow_mut().take();
    assert_eq!((o.end.as_str(), o.delivery, o.counts[2]), ("STORE_FAILED", "none", Some(1)));
    assert_ne!(o.clipboard.text, "a  b", "nothing was copied");
    assert!(o.frames.iter().all(|f| !f.body.contains("\"start\"")), "no start frame was sent");
    assert!(note.starts_with("脚本未运行，原文已保存。记录未保存"), "{note}");
    let (r, retry, prompt) = task_reading(&dir, true);
    assert_eq!((r, retry), (Reading::OriginalOnly, true), "{prompt}");
    let next = ok_next(&dir);
    p18("r3a", vec![("end", o.end.clone()), ("delivery", o.delivery.into()), ("clipboard", o.clipboard.text.clone()), ("note", note), ("reading", r.as_str().into()), ("prompt", prompt), ("next", format!("{next:?}"))]);
    assert_eq!(next, ("OK".into(), "copied"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// R3b: the lock comes once the script has answered. The copy happened; the session says so
/// and that the record was not saved; recovery says "不确定", never "未产生结果".
#[test]
fn p18_r3b_copy_kept_and_recovery_uncertain() {
    let dir = fresh("p18-r3b");
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(&dir, &k);
    let holder = lock_at(&mut l, &dir, "js");
    let o = run_case(&mut l, &k.pkg, &k.case);
    let note = session_note(&l);
    // The lock is still held: the one re-write is refused again and the note stays.
    assert!(!l.resave());
    assert_eq!(session_note(&l), note);
    drop(l);
    holder.borrow_mut().take();
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("OK", "copied", "a  b"));
    assert!(note.starts_with("已复制。记录未保存"), "{note}");
    assert!(!note.contains("失败"));
    let (r, retry, prompt) = task_reading(&dir, true);
    assert_eq!((r, retry), (Reading::Uncertain, false), "{prompt}");
    p18("r3b", vec![("end", o.end.clone()), ("delivery", o.delivery.into()), ("note", note), ("reading", r.as_str().into()), ("prompt", prompt)]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// P18-04: once the lock is gone, the session re-writes the same end once; nothing replays.
#[test]
fn p18_resave_in_the_same_session_is_idempotent() {
    let dir = fresh("p18-resave");
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(&dir, &k);
    let holder = lock_at(&mut l, &dir, "js");
    let o = run_case(&mut l, &k.pkg, &k.case);
    holder.borrow_mut().take();
    let clip_before = o.clipboard.epoch;
    assert!(l.resave(), "the same end is written once the library is free");
    assert!(l.session_note().is_none());
    assert!(!l.resave(), "nothing left to write");
    drop(l);
    let db = read_db(&dir, false);
    assert_eq!((db.tasks[0].status, db.tasks[0].end_code.as_deref()), (Status::Done, Some("OK")));
    assert_eq!(task_reading(&dir, true).0, Reading::Succeeded);
    assert_eq!(o.clipboard.epoch, clip_before, "a re-write never writes back again");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// P18-04: a recovery in between (another start of the app) settles the row first; the old
/// session can no longer reverse it.
#[test]
fn p18_resave_after_recovery_is_refused() {
    let dir = fresh("p18-resave-late");
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(&dir, &k);
    let holder = lock_at(&mut l, &dir, "js");
    let _ = run_case(&mut l, &k.pkg, &k.case);
    holder.borrow_mut().take();
    Journal::open(&dir.join("history.sqlite")).unwrap().recover().unwrap();
    assert!(!l.resave(), "a recovered row is never re-written");
    drop(l);
    let db = read_db(&dir, false);
    assert_eq!((db.tasks[0].status, db.tasks[0].restarted), (Status::Stopped, true));
    assert_eq!(task_reading(&dir, true).0, Reading::Uncertain);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// P18-06: a mail whose receipt row was refused, then three restarts, a late receipt, a
/// duplicate and a contrary one. The readings never drift; only the matching receipt corrects
/// its own row, once; the task's end never changes and the adapter is never called again.
#[test]
fn p18_restarts_and_late_receipts() {
    let dir = fresh("p18-restarts");
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    l.refuse_writes = vec!["receipt"];
    let o = run_case(&mut l, &k.pkg, &k.case);
    let calls = l.adapter_calls();
    drop(l);
    assert_eq!((o.end.as_str(), calls[1]), ("OK", 1));
    let mut seen = Vec::new();
    for _ in 0..3 {
        let db = read_db(&dir, true);
        let v = reading(&db.tasks[0]);
        seen.push(v.iter().map(|x| x.reading).collect::<Vec<_>>());
    }
    assert!(seen.windows(2).all(|w| w[0] == w[1]), "{seen:?}");
    assert_eq!(seen[0], vec![Reading::Succeeded, Reading::ToConfirm]);
    let j = Journal::open(&dir.join("history.sqlite")).unwrap();
    let t = &j.summaries().unwrap()[0];
    let (run, req, check) = (t.run_id.clone(), t.actions[0].request.clone(), t.actions[0].check_value.clone());
    assert!(!j.action(&run, &req, "mail.send", ActState::Accepted, "another-payload").unwrap());
    assert!(!j.action("another-run", &req, "mail.send", ActState::Accepted, &check).unwrap(), "never another task's row");
    assert!(j.action(&run, &req, "mail.send", ActState::Accepted, &check).unwrap());
    assert!(!j.action(&run, &req, "mail.send", ActState::Accepted, &check).unwrap(), "a duplicate changes nothing");
    assert!(!j.action(&run, &req, "mail.send", ActState::Failed, &check).unwrap(), "nor a contrary late one");
    drop(j);
    let v = reading(&read_db(&dir, true).tasks[0]);
    assert_eq!(v.iter().map(|x| x.reading).collect::<Vec<_>>(), vec![Reading::Succeeded, Reading::Succeeded]);
    assert_eq!(read_db(&dir, false).tasks[0].end_code.as_deref(), Some("OK"));
    p18("restarts", vec![("calls", format!("{calls:?}")), ("readings", format!("{seen:?}")), ("after", format!("{:?}", v.iter().map(|x| x.reading).collect::<Vec<_>>()))]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A temporary run leaves no row, so recovery has no card to build (P18-05).
#[test]
fn p18_temporary_leaves_no_recovery_card() {
    let dir = fresh("p18-temp");
    let mut k = combo("trim-ok");
    k.case.source = Source::UseOnce;
    k.case.paused = true;
    let (mut l, _) = live_fresh(&dir, &k);
    let _ = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    assert!(read_db(&dir, true).tasks.is_empty());
    assert_eq!(read_db(&dir, true).tasks.iter().flat_map(reading).count(), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The stage gate leaves `approved` only for a run that never got its permit.
#[test]
fn p18_delegated_stage_is_durable_before_the_start() {
    let dir = fresh("p18-stage");
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(&dir, &k);
    let seen: Rc<RefCell<Option<Stage>>> = Default::default();
    let s2 = seen.clone();
    let p = dir.join("history.sqlite");
    l.hook = Some(Box::new(move |pt| if pt == "started" && s2.borrow().is_none() {
        *s2.borrow_mut() = Some(Journal::open(&p).unwrap().summaries().unwrap()[0].stage);
    }));
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    assert_eq!(o.end, "OK");
    assert_eq!(*seen.borrow(), Some(Stage::Delegated), "the row says delegated before the start frame is written");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// E-P17-1 with the end row also refused: the session says "未交出", never "失败" or a code
/// that invites another send; recovery reads the row as 已准备 (not handed over).
#[test]
fn p18_intent_refused_and_end_unsaved() {
    let dir = fresh("p18-intent-unsaved");
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    l.refuse_writes = vec!["pending", "status"];
    let o = run_case(&mut l, &k.pkg, &k.case);
    let note = session_note(&l);
    let calls = l.adapter_calls();
    drop(l);
    assert_eq!((o.end.as_str(), calls[1]), ("STORE_FAILED", 0));
    assert!(note.starts_with("未交出"), "{note}");
    let v = reading(&read_db(&dir, true).tasks[0]);
    assert_eq!(v.iter().map(|x| x.reading).collect::<Vec<_>>(), vec![Reading::Uncertain, Reading::Prepared]);
    p18("intent-unsaved", vec![("note", note), ("readings", format!("{:?}", v.iter().map(|x| x.reading).collect::<Vec<_>>()))]);
    std::fs::remove_dir_all(&dir).unwrap();
}
