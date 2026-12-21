//! P21-06: synthetic markers for a temporary body, a recipient address and a credential
//! stand-in must not show up in logs, diagnostics, the recovery card, the durable journal or a
//! temporary run's files. Where they are allowed by design (a saved run's own history record,
//! what the fake service itself received, the in-memory wire tape) is listed, not scanned.
//! Nothing here claims physical erasure: deleted pages may keep old bytes until SQLite reuses
//! them; that is recorded separately (p21_deleted_bytes_on_disk_observation).
mod common;
use common::*;
use cs_harness::*;
use cs_store::journal::{reading, Journal, Recovery, RecoveryView};
use std::path::Path;

const BODY: &str = "P21MARKBODY周报正文";
const RCPT: &str = "p21mark-rcpt@example.invalid";

const USER_SURFACES: [&str; 2] = ["ask", "preview"];

fn markers() -> Vec<(&'static str, String)> {
    vec![("body", BODY.into()), ("recipient", RCPT.into()), ("credential", synthetic_ref("account"))]
}
fn hits(place: &str, text: &str, out: &mut Vec<String>) {
    for (what, m) in markers() { if text.contains(&m) { out.push(format!("{what} in {place}")); } }
}
fn hits_bytes(place: &str, b: &[u8], out: &mut Vec<String>) {
    for (what, m) in markers() { if b.windows(m.len()).any(|w| w == m.as_bytes()) { out.push(format!("{what} in {place}")); } }
}

fn mail_case(name: &str) -> Combo {
    let mut k = combo("mail-accepted");
    k.case.name = name.into();
    k.case.input = BODY.into();
    k.case.answers = vec![Answer::Submit(j(&format!(r#"{{"recipient":"{RCPT}"}}"#)))];
    k
}

/// Every place a user, a support person or a later session can read without opening history.
fn scan_run(l: &Live<Child>, o: &Outcome, out: &mut Vec<String>) {
    // The ask form and the send preview are what the user is shown on purpose (their own
    // content, recipient and the account the send uses); every other stage is scanned.
    for s in o.stages.iter().filter(|s| !USER_SURFACES.contains(&s.stage)) { hits(&format!("stage {}", s.stage), &encode(&s.to_json()), out); }
    for e in &o.effects { hits("effects", e, out); }
    if let Some(n) = l.session_note() { hits("session note", &n, out); }
    for x in &l.start_log { hits("start log", x, out); }
    for x in &l.journal_wait_log { hits("journal wait log", x, out); }
    for x in &l.journal_errors { hits("journal errors", x, out); }
    for x in l.exec.diagnostics() { hits("executor diagnostics", &x, out); }
    for t in &l.exec.trace { hits("executor trace", &t.what, out); }
}
/// The durable journal and what the recovery card shows from it.
fn scan_journal(dir: &Path, out: &mut Vec<String>) {
    let p = dir.join("history.sqlite");
    let j = Journal::open(&p).unwrap();
    for t in j.recover().unwrap() {
        hits("journal row", &format!("{t:?}"), out);
        for v in reading(&t) { hits("recovery card", &format!("{} {}", v.kind, v.prompt), out); }
    }
    let mut r = Recovery::new(&p);
    if let RecoveryView::Ready(ts) = r.poll() { for t in ts { hits("start-up recovery", &format!("{t:?}"), out); } }
    let c = rusqlite::Connection::open(&p).unwrap();
    for t in ["task_journal", "action_journal", "start_markers", "policy"] {
        let mut st = c.prepare(&format!("SELECT * FROM {t}")).unwrap();
        let n = st.column_count();
        let rows: Vec<String> = st.query_map([], |r| Ok((0..n).map(|k| format!("{:?}", r.get_ref(k).unwrap())).collect::<Vec<_>>().join("|"))).unwrap().map(Result::unwrap).collect();
        for x in rows { hits(t, &x, out); }
    }
}
/// Every file the run left in its directory (library, WAL, side files, saved files), byte by
/// byte. The settings library is read by table instead: `credential_refs.account_ref` holds the
/// credential reference by design (08-privacy: settings keep references, never secrets).
fn scan_files(dir: &Path, skip_library: bool, out: &mut Vec<String>) {
    let settings = dir.join("settings.sqlite");
    if settings.exists() {
        let c = rusqlite::Connection::open(&settings).unwrap();
        let tables: Vec<String> = c.prepare("SELECT name FROM sqlite_master WHERE type='table'").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        for t in tables {
            let cols = if t == "credential_refs" { "script_id, key, service, purpose, needs_rebind".to_string() } else { "*".to_string() };
            let mut st = c.prepare(&format!("SELECT {cols} FROM {t}")).unwrap();
            let n = st.column_count();
            let rows: Vec<String> = st.query_map([], |r| Ok((0..n).map(|k| format!("{:?}", r.get_ref(k).unwrap())).collect::<Vec<_>>().join("|"))).unwrap().map(Result::unwrap).collect();
            for x in rows { hits(&format!("settings {t}"), &x, out); }
        }
    }
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("settings.sqlite") { continue; }
        if skip_library && name.starts_with("history.sqlite") { continue; }
        if e.path().is_file() { hits_bytes(&format!("file {name}"), &std::fs::read(e.path()).unwrap(), out); }
    }
}

#[test]
fn p21_saved_mail_run_leaves_markers_only_in_its_own_record() {
    let dir = fresh("p21-leak-saved");
    let k = mail_case("p21-leak-saved");
    let (mut l, _) = live_fresh(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "receipt"));
    let mut out = vec![];
    scan_run(&l, &o, &mut out);
    drop(l);
    scan_journal(&dir, &mut out);
    scan_files(&dir, true, &mut out);
    assert!(out.is_empty(), "{out:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn p21_failed_store_run_leaves_no_marker_in_logs_or_card() {
    let dir = fresh("p21-leak-busy");
    let k = mail_case("p21-leak-busy");
    let (mut l, _) = live_fresh(&dir, &k);
    l.journal_wait_cap_ms = 300;
    let db = dir.join("history.sqlite");
    let mut done = false;
    let holder: std::sync::Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> = Default::default();
    let slot = holder.clone();
    l.hook = Some(Box::new(move |p| {
        if p != "intent-write" || done { return; }
        done = true;
        let (tx, rx) = std::sync::mpsc::channel();
        let db = db.clone();
        *slot.lock().unwrap() = Some(std::thread::spawn(move || {
            let c = rusqlite::Connection::open(&db).unwrap();
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1200));
            c.execute_batch("ROLLBACK").unwrap();
        }));
        rx.recv().unwrap();
    }));
    let o = run_case(&mut l, &k.pkg, &k.case);
    assert_eq!(l.adapter_calls(), [0, 0, 0], "nothing handed over");
    let mut out = vec![];
    scan_run(&l, &o, &mut out);
    drop(l);
    // P29-05: wait for the other connection itself, not for a guessed 1.4 s.
    if let Some(t) = holder.lock().unwrap().take() { t.join().unwrap(); }
    scan_journal(&dir, &mut out);
    scan_files(&dir, true, &mut out);
    assert!(out.is_empty(), "{out:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A temporary run (use once, pause on) writes none of the markers anywhere on disk, library
/// and its WAL included.
#[test]
fn p21_temporary_run_writes_no_marker_to_disk() {
    let dir = fresh("p21-leak-temp");
    let mut k = mail_case("p21-leak-temp");
    k.case.source = Source::UseOnce;
    k.case.paused = true;
    let (mut l, _) = live_fresh(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    let mut out = vec![];
    scan_run(&l, &o, &mut out);
    let files_while_open = { let mut v = vec![]; scan_files(&dir, false, &mut v); v };
    drop(l);
    scan_journal(&dir, &mut out);
    scan_files(&dir, false, &mut out);
    out.extend(files_while_open.into_iter().map(|x| format!("{x} (before close)")));
    assert!(out.is_empty(), "end={} delivery={} {out:?}", o.end, o.delivery);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The child-process evidence (pids, exit, frame kinds and digests, the child's diagnostics)
/// is content-free: none of the markers appear in it.
#[test]
fn p21_child_diagnostics_are_content_free() {
    let k = mail_case("p21-leak-child");
    let r = cs_harness::boundary::run_in_child(&exe(), &k.pkg, &k.case, "p21");
    let mut out = vec![];
    hits("child evidence", &encode(&r.ev), &mut out);
    for x in &r.diag { hits("child diagnostics", x, &mut out); }
    for x in &r.trace { hits("child trace", x, &mut out); }
    assert!(out.is_empty(), "{out:?}");
}

/// Observation only (no promise of physical erasure): after a history delete the logical copies
/// are gone, but the file may still hold the old bytes in free pages until SQLite reuses them.
/// Writes what it saw to $CS_P21_OUT/p21-deleted-bytes.tsv.
#[test]
#[ignore]
fn p21_deleted_bytes_on_disk_observation() {
    let dir = fresh("p21-leak-deleted");
    let p = dir.join("history.sqlite");
    let mut rows = vec!["secureDelete\tlogicalRows\tfileHasBytesAfterCheckpoint\tafterVacuum".to_string()];
    for secure in [false, true] {
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(dir.join("history.sqlite-wal"));
        let s = cs_store::Store::open(&p).unwrap();
        if secure { s.conn.execute_batch("PRAGMA secure_delete=ON").unwrap(); }
        for i in 0..50 { s.ordinary_copy(&cs_store::Original::text(&format!("filler {i}")), "listener").unwrap(); }
        let id = s.ordinary_copy(&cs_store::Original::text(BODY), "listener").unwrap();
        s.delete_history(id).unwrap();
        let logical: i64 = s.conn.query_row("SELECT (SELECT COUNT(*) FROM records WHERE id=?1)+(SELECT COUNT(*) FROM search_index WHERE record_id=?1)", [id], |r| r.get(0)).unwrap();
        s.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
        let has = |p: &Path| std::fs::read(p).map(|b| b.windows(BODY.len()).any(|w| w == BODY.as_bytes())).unwrap_or(false);
        let a = has(&p);
        s.conn.execute_batch("VACUUM").unwrap();
        s.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
        let b = has(&p);
        drop(s);
        rows.push(format!("{secure}\t{logical}\t{a}\t{b}"));
    }
    let txt = rows.join("\n") + "\n";
    println!("{txt}");
    if let Ok(d) = std::env::var("CS_P21_OUT") { std::fs::write(Path::new(&d).join("p21-deleted-bytes.tsv"), &txt).unwrap(); }
    let _ = std::fs::remove_dir_all(&dir);
}
