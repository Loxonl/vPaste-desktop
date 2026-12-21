//! P16: one host-minted run id per run, through the executor, the start commit, the journal,
//! actions and receipts. Same library throughout; nothing is cleared between tasks.
mod common;
use common::*;
use cs_contract::json::{parse, Json, ParseOptions};
use cs_harness::ids::{valid_id, FailingIds, IdMap, InjectedIds, RunIds};
use cs_harness::*;
use std::path::Path;

fn run_trim(dir: &Path, input: &str) -> (Outcome, String) {
    let mut k = combo("trim-ok");
    k.case.input = input.into();
    let (mut l, _) = live_fresh(dir, &k);
    let id = l.run_ids.run_id.clone();
    let o = run_case(&mut l, &k.pkg, &k.case);
    (o, id)
}
fn frame_run_ids(o: &Outcome) -> Vec<(char, String, String)> {
    o.frames.iter().filter_map(|f| {
        let v = parse(&f.body, &ParseOptions::WIRE).ok()?;
        let kind = v.get("kind").and_then(Json::as_str)?.to_string();
        let id = v.get("runId").and_then(Json::as_str)?.to_string();
        Some((f.from, kind, id))
    }).collect()
}

/// P16-02 / P16-07: repeated input, another script and a mail run in one library. Every run
/// has its own valid id, carried by every frame and by its own task row.
#[test]
fn p16_same_library_runs_have_their_own_ids() {
    let dir = fresh("p16-same");
    let mut seen = Vec::new();
    let mut map = IdMap::default();
    for input in ["  a  b  ", "  a  b  ", "  c  "] {
        let (o, id) = run_trim(&dir, input);
        assert_eq!((o.end.as_str(), o.delivery), ("OK", "copied"), "{input:?}");
        assert!(valid_id(&id) && id != RUN_ID, "{id}");
        let ids = frame_run_ids(&o);
        assert!(!ids.is_empty() && ids.iter().all(|(_, _, x)| *x == id), "every frame names this run: {ids:?}");
        seen.push(map.label(&id));
    }
    // Another script (mail, simulated adapter) in the same library.
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    let mail_id = l.run_ids.run_id.clone();
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    assert_eq!(o.end, "OK");
    seen.push(map.label(&mail_id));
    assert_eq!(seen, ["run-1", "run-2", "run-3", "run-4"], "four runs, four identities");
    let db = read_db(&dir, false);
    assert_eq!(db.markers, 4);
    assert_eq!(db.tasks.len(), 4);
    let rows: Vec<String> = db.tasks.iter().map(|t| map.apply(&t.run_id)).collect();
    assert_eq!(rows, ["run-1", "run-2", "run-3", "run-4"]);
    let mail_row = &db.tasks[3];
    assert_eq!(mail_row.actions.len(), 1, "the mail action belongs to the mail run only");
    assert!(db.tasks[..3].iter().all(|t| t.actions.is_empty()));
    // Repeated input: one task and one marker per run, while the identical original is kept
    // once (legal original reuse by the store); the run identity is never shared.
    assert_eq!(db.records, 3, "four runs over three distinct originals");
    println!("P16-07\trecords={}\tmarkers={}\ttasks={}", db.records, db.markers, db.tasks.len());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// P16-02: a failed id source refuses the run before any process or file exists.
#[test]
fn p16_id_failure_starts_nothing() {
    let dir = fresh("p16-fail");
    let k = combo("trim-ok");
    let r = live_from(&dir, &k, &mut FailingIds);
    assert!(r.is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing was opened or written");
    let r = live_from(&dir, &k, &mut InjectedIds::new(["F".repeat(32), "1".repeat(32)]));
    assert!(r.is_err(), "an uppercase id is refused, not repaired");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// P16-05: an id that repeats (a broken source) cannot take over an earlier run: the start
/// commit refuses it, the earlier task and its marker stay as they were, nothing is delivered.
#[test]
fn p16_duplicate_id_overwrites_nothing() {
    let dir = fresh("p16-dup");
    let x = "0123456789abcdef0123456789abcdef";
    let k = combo("trim-ok");
    let (mut l, _) = live_from(&dir, &k, &mut InjectedIds::new([x, "c1".repeat(16).as_str()])).unwrap();
    let o1 = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    assert_eq!(o1.end, "OK");
    let before = read_db(&dir, false);
    let mut k2 = combo("trim-ok");
    k2.case.input = "  other  ".into();
    let (mut l, _) = live_from(&dir, &k2, &mut InjectedIds::new([x, "c2".repeat(16).as_str()])).unwrap();
    let o2 = run_case(&mut l, &k2.pkg, &k2.case);
    drop(l);
    assert_eq!(o2.delivery, "none", "nothing delivered under a repeated id: {}", o2.end);
    assert_eq!(o2.end, "STORE_FAILED");
    let after = read_db(&dir, false);
    assert_eq!((after.records, after.markers, after.tasks.len()), (before.records, before.markers, before.tasks.len()));
    assert_eq!(task_str(&after), task_str(&before), "the earlier task row is unchanged");
    println!("P16-05\tdup\tend={}\tbefore={}\tafter={}", o2.end, task_str(&before), task_str(&after));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// P16-05: a receipt issued to one run is not accepted as another run's result, in either
/// order, and the newest receipt of a run is the only one that counts.
#[test]
fn p16_receipts_do_not_cross_runs() {
    use cs_services::{Receipt, ReceiptMode, Receipts};
    let (a, b) = ("a1".repeat(16), "b2".repeat(16));
    let mut r = Receipts::default();
    let ra = r.issue(Receipt { reference: "r-a".into(), run: a.clone(), request: "q1".into(), mode: ReceiptMode::Real, payload: "p".into() });
    let res = |v: &Json| Json::obj(vec![("type", Json::str("receipt")), ("receipt", v.clone())]);
    assert!(r.check_result(&res(&ra), &a, ReceiptMode::Real));
    assert!(!r.check_result(&res(&ra), &b, ReceiptMode::Real), "a late receipt from run A does not settle run B");
    let rb = r.issue(Receipt { reference: "r-b".into(), run: b.clone(), request: "q1".into(), mode: ReceiptMode::Real, payload: "p".into() });
    assert!(!r.check_result(&res(&rb), &a, ReceiptMode::Real));
    assert!(r.check_result(&res(&ra), &a, ReceiptMode::Real), "run B's receipt does not change run A's");
}

/// P16-04: recovery keeps the old run's identity (marked restarted, never a new row); the
/// next run by the user is a new identity and is not marked restarted.
#[test]
fn p16_recovery_is_not_a_new_run() {
    let dir = fresh("p16-recover");
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(&dir, &k);
    let old = l.run_ids.run_id.clone();
    // The task is left running (the final status write is refused by another writer).
    let db = dir.join("history.sqlite");
    let holder: std::rc::Rc<std::cell::RefCell<Option<rusqlite::Connection>>> = Default::default();
    let h = holder.clone();
    l.hook = Some(Box::new(move |p| if p == "js" && h.borrow().is_none() {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("BEGIN EXCLUSIVE").unwrap();
        *h.borrow_mut() = Some(c);
    }));
    let _ = run_case(&mut l, &k.pkg, &k.case);
    drop(l); drop(holder);
    let rec = read_db(&dir, true);
    assert_eq!(rec.tasks.len(), 1);
    assert_eq!(rec.tasks[0].run_id, old);
    assert!(rec.tasks[0].restarted);
    let (o, new) = run_trim(&dir, "  z  ");
    assert_eq!(o.end, "OK");
    assert_ne!(new, old);
    let db = read_db(&dir, false);
    assert_eq!(db.tasks.len(), 2);
    assert!(db.tasks[0].restarted && !db.tasks[1].restarted);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// P16-03: injected ids give a deterministic run whose frames match a second run from the
/// same source; fixtures and minted ids never mix inside one run.
#[test]
fn p16_injected_ids_are_deterministic() {
    let k = combo("trim-ok");
    let mut outs = Vec::new();
    for tag in ["p16-det-1", "p16-det-2"] {
        let dir = fresh(tag);
        let (mut l, _) = live_from(&dir, &k, &mut InjectedIds::seeded(42, 2)).unwrap();
        assert_ne!(l.run_ids, RunIds::fixture());
        let o = run_case(&mut l, &k.pkg, &k.case);
        drop(l);
        outs.push(o.frames.iter().map(|f| f.sha256.clone()).collect::<Vec<_>>());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert_eq!(outs[0], outs[1]);
}

/// P16-07: a temporary (use-once from a paused source) run writes no marker and no task row.
#[test]
fn p16_temporary_run_leaves_no_identity_behind() {
    let dir = fresh("p16-temp");
    let _ = run_trim(&dir, "  a  ");
    let before = read_db(&dir, false);
    let mut k = combo("trim-ok");
    k.case.source = Source::UseOnce;
    k.case.paused = true;
    let (mut l, _) = live_fresh(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    assert_eq!(o.end, "OK");
    let after = read_db(&dir, false);
    assert_eq!((after.markers, after.tasks.len(), after.records), (before.markers, before.tasks.len(), before.records));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// P16-02: in a minted run the host's request ids and references are random too (no counter
/// pattern on the wire or in the journal), and two runs share none of them.
#[test]
fn p16_request_ids_and_refs_are_random_per_run() {
    let dir = fresh("p16-req");
    let mut all: Vec<Vec<String>> = Vec::new();
    for _ in 0..2 {
        let k = combo("mail-accepted");
        let (mut l, _) = live_fresh(&dir, &k);
        let o = run_case(&mut l, &k.pkg, &k.case);
        drop(l);
        assert_eq!(o.end, "OK");
        let mut ids = Vec::new();
        for f in &o.frames {
            let v = parse(&f.body, &ParseOptions::WIRE).unwrap();
            for k in ["requestId", "ref"] { if let Some(x) = v.get(k).and_then(Json::as_str) { ids.push(x.to_string()); } }
            if let Some(r) = v.get("value").and_then(|x| x.get("ref")).and_then(Json::as_str) { ids.push(r.to_string()); }
        }
        assert!(!ids.is_empty(), "the mail run has host request ids");
        assert!(ids.iter().all(|x| valid_id(x) && *x != repeated_id(2) && *x != repeated_id(3)), "{ids:?}");
        all.push(ids);
    }
    assert!(all[0].iter().all(|x| !all[1].contains(x)), "no id is shared between runs");
    let db = read_db(&dir, false);
    // The journal's action key is (run id, the run's own ledger label): labels such as "q1"
    // repeat across runs by design, the run ids keep them apart.
    let rows: Vec<(String, String)> = db.tasks.iter().flat_map(|t| t.actions.iter().map(move |a| (t.run_id.clone(), a.request.clone()))).collect();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0], rows[1]);
    assert_ne!(rows[0].0, rows[1].0);
    std::fs::remove_dir_all(&dir).unwrap();
}
