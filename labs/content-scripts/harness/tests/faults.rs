//! P12-04: faults on an isolated test path, then the next ordinary task. Nothing here fills a
//! real disk or exhausts memory. The disk budget is a per-process file size limit (ulimit -f)
//! on a helper copy of this test binary, so only that helper's own files are capped.
//! - write failure: the library refuses writes (query_only) at the start commit;
//! - resource unavailable: the executor program is missing; the library is locked by another writer;
//! - disk budget: the library cannot grow past a cap while a large original is committed.
//! After each fault: the run ends with a clear code, nothing is delivered, no child or temp
//! folder is left, and the next ordinary task in the same library succeeds.
#![cfg(any(target_os = "linux", windows))]
mod common;
use common::*;
use cs_harness::*;
use std::path::Path;

fn ok_next(dir: &Path) -> (String, &'static str) {
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    (o.end, o.delivery)
}
fn row(name: &str, end: &str, delivery: &str, next: &(String, &'static str)) -> String {
    format!("{name}\t{end}\t{delivery}\t{}\t{}", next.0, next.1)
}

#[test]
fn write_failure_at_commit_then_next_task() {
    let k = combo("trim-ok");
    let dir = fresh("f-readonly");
    let (mut l, _) = live_fresh(&dir, &k);
    l.store.conn.execute_batch("PRAGMA query_only = ON").unwrap();
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    assert_eq!((o.end.as_str(), o.delivery), ("STORE_FAILED", "none"));
    let next = ok_next(&dir);
    assert_eq!(next, ("OK".into(), "copied"), "the next task in the same library");
    println!("{}", row("写入失败（库拒绝写入）", &o.end, o.delivery, &next));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn executor_missing_then_next_task() {
    let k = combo("trim-ok");
    let dir = fresh("f-noexe");
    let mut l = Live::with_exec(Child::spawn(&dir.join("no-such-executor"), RUN_ID, BUILD, None), &dir, &k.case);
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    assert_eq!(o.delivery, "none");
    assert_ne!(o.end, "OK");
    let db = read_db(&dir, false);
    assert_eq!((db.records, db.markers), (0, 0), "nothing was committed before the executor was ready");
    let next = ok_next(&dir);
    assert_eq!(next, ("OK".into(), "copied"));
    println!("{}", row("资源不可用（执行器程序缺失）", &o.end, o.delivery, &next));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn library_locked_then_next_task() {
    let k = combo("sqlite-busy");
    let dir = fresh("f-busy");
    let (mut l, lock) = live_fresh(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l); drop(lock);
    assert_eq!(o.delivery, "none");
    assert_ne!(o.end, "OK");
    let next = ok_next(&dir);
    assert_eq!(next, ("OK".into(), "copied"));
    println!("{}", row("资源不可用（库被另一写入者占用）", &o.end, o.delivery, &next));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Helper: runs one task with a large original under the file size cap its parent set.
/// Prints one line: end, delivery, and the library's size. Never runs in a normal pass.
#[cfg(target_os = "linux")]
#[test]
#[ignore]
fn helper_large_original_under_cap() {
    let Some(dir) = std::env::var_os("CS_FAULT_DIR") else { return };
    let dir = std::path::PathBuf::from(dir);
    let mut k = combo("trim-ok");
    k.case.input = format!("  {}  ", "大".repeat(170_000)); // about 510 KB of UTF-8
    let (mut l, _) = live_fresh(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    let size = std::fs::metadata(dir.join("history.sqlite")).map(|m| m.len()).unwrap_or(0);
    let err = o.error.map(|e| format!("{:?}/{:?}", e.code, e.phase)).unwrap_or_default();
    let panicked = o.stages.iter().any(|s| s.status == "panicked");
    println!("RESULT\t{}\t{}\t{size}\t{err}\t{panicked}", o.end, o.delivery);
}

#[cfg(target_os = "linux")]
#[test]
fn disk_budget_then_next_task() {
    let dir = fresh("f-budget");
    // Create the library first (about 45 KB), then give the helper a 256 KB cap: a 510 KB
    // original needs about twice that (the record and its search copy).
    let _ = ok_next(&dir); // also leaves one finished task, as a library in use would have
    // Control: the same large original in a copy of the library, without the cap, succeeds.
    let control = copy_lib(&dir, "control");
    let c = helper(&control, "unlimited");
    assert_eq!((c[1].as_str(), c[2].as_str()), ("OK", "copied"), "control without the cap: {c:?}");
    assert!(c[3].parse::<u64>().unwrap() > 256 * 1024, "the control library grew past the cap: {c:?}");
    std::fs::remove_dir_all(&control).unwrap();
    let before = read_db(&dir, false);
    let f = helper(&dir, "256");
    let line = f.join("\t");
    assert_eq!(f[2], "none", "nothing delivered under the cap: {line}");
    // The rows fit in memory; the COMMIT is what fails to write. A failed COMMIT is an unknown
    // outcome by design (C3.4): the run ends COMMIT_UNKNOWN, is never released or resent, and
    // the marker shows that nothing was kept.
    assert_eq!(f[1], "COMMIT_UNKNOWN", "{line}");
    let after = read_db(&dir, false);
    assert_eq!((after.records, after.markers), (before.records, before.markers), "nothing was kept: {line}");
    assert_eq!(f[5], "false", "the host did not panic: {line}");
    let size: u64 = f[3].parse().unwrap();
    assert!(size <= 256 * 1024, "the cap held: {size}");
    // The next ordinary task, without the cap, in the same library.
    let leftovers: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with("-journal") || n.ends_with("-wal") || n.ends_with("-shm")).collect();
    assert!(leftovers.is_empty(), "no rollback journal left behind: {leftovers:?}");
    println!("control (no cap): {}\ncapped (256 KB): {line}", c.join("\t"));
    let next = ok_next_again(&dir);
    assert_eq!(next, ("OK".into(), "copied"));
    println!("{}", row("磁盘预算不足（库上限 256 KB，原文约 510 KB）", &f[1], "none", &next));
    println!("library after the fault: {size} bytes, records {} markers {}", after.records, after.markers);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The next ordinary task after the budget fault, in the same library. P16-06: each run has
/// its own host-minted id, so nothing is cleared between tasks (P14 deleted the markers and
/// journal rows here to stand in for a new run id).
fn ok_next_again(dir: &Path) -> (String, &'static str) { ok_next(dir) }
#[cfg(target_os = "linux")]
fn copy_lib(dir: &Path, tag: &str) -> std::path::PathBuf {
    let copy = dir.with_extension(tag);
    let _ = std::fs::remove_dir_all(&copy);
    std::fs::create_dir_all(&copy).unwrap();
    for e in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) { if e.path().is_file() { std::fs::copy(e.path(), copy.join(e.file_name())).unwrap(); } }
    copy
}
/// Runs the helper in a child process with `ulimit -f <cap>` (in 1 KiB blocks, or "unlimited").
/// SIGXFSZ is ignored so a write past the cap fails with EFBIG instead of killing the process.
#[cfg(target_os = "linux")]
fn helper(dir: &Path, cap: &str) -> Vec<String> {
    let me = std::env::current_exe().unwrap();
    let out = std::process::Command::new("bash")
        .args(["-c", "trap '' XFSZ; ulimit -f \"$1\"; exec \"$0\" --exact helper_large_original_under_cap --ignored --nocapture --test-threads=1"])
        .arg(&me).arg(cap).env("CS_FAULT_DIR", dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find_map(|l| l.find("RESULT\t").map(|i| &l[i..])).unwrap_or_else(|| panic!("helper said nothing: status {:?}\n{text}\n{}", out.status, String::from_utf8_lossy(&out.stderr)));
    line.split('\t').map(str::to_owned).collect()
}


/// Another writer takes the library's write lock right after the start commit (a backup tool,
/// a second copy of the app) and keeps it until the run has ended. The run itself needs no
/// more library writes to deliver; only the task journal's later rows are refused.
#[test]
fn library_locked_after_commit_then_next_task() {
    let k = combo("trim-ok");
    let dir = fresh("f-lock-mid");
    let (mut l, _) = live_fresh(&dir, &k);
    let db = dir.join("history.sqlite");
    let holder: std::rc::Rc<std::cell::RefCell<Option<rusqlite::Connection>>> = Default::default();
    let h = holder.clone();
    l.hook = Some(Box::new(move |p| if p == "committed" {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("BEGIN EXCLUSIVE").unwrap();
        *h.borrow_mut() = Some(c);
    }));
    let o = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_case(&mut l, &k.pkg, &k.case)));
    let refused = l.journal_errors.clone();
    drop(l);
    let held = holder.borrow_mut().take().is_some();
    assert!(held, "the lock was taken after the commit");
    let o = o.unwrap_or_else(|_| panic!("the host panicked when the journal could not be written"));
    // P18-02 (was: OK/copied while every later journal row was refused, so recovery showed
    // "未产生结果" for a run that had copied; P14 evidence in round/evidence/p18). The permit is
    // now delegated only once the `delegated` stage is durable: nothing runs, nothing is
    // written back, the original stays saved, and the end is a legal prepare terminal.
    assert_eq!((o.end.as_str(), o.delivery), ("STORE_FAILED", "none"), "no durable delegation, no run");
    assert_eq!(o.error.map(|e| e.phase.as_str()), Some("prepare"));
    assert_eq!(o.counts[2], Some(1), "the original was committed before the lock");
    assert!(o.stages.iter().any(|s| s.stage == "delegate" && s.status == "refused"));
    assert!(refused.contains(&"stage") && refused.contains(&"status"), "the refused journal writes are recorded: {refused:?}");
    println!("journal writes refused: {refused:?}");
    // Recovery reads the task conservatively: its journal row never reached done.
    let rec = cs_store::journal::Journal::open(&dir.join("history.sqlite")).unwrap().recover().unwrap();
    println!("recover {rec:?}");
    assert_eq!(rec.len(), 1);
    assert_eq!((rec[0].status, rec[0].restarted), (cs_store::journal::Status::Stopped, true), "recovery reads it as stopped");
    assert_eq!(rec[0].stage, cs_store::journal::Stage::Approved, "approved now means: never delegated");
    let next = ok_next_again(&dir);
    assert_eq!(next, ("OK".into(), "copied"));
    println!("{}", row("资源不可用（提交后库被另一写入者占用）", &o.end, o.delivery, &next));
    std::fs::remove_dir_all(&dir).unwrap();
}
