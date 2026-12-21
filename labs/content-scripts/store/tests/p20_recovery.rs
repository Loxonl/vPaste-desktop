//! P20-05: recovery when the library is busy or cannot be read at start-up. The centre keeps
//! every earlier task "待核实", starts nothing, mints no run id, and once storage is back it
//! settles once and then only re-reads.
use cs_store::journal::{ActState, Journal, Recovery, RecoveryView, Status, RECOVERY_PENDING_PROMPT};
use std::path::PathBuf;

fn db(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p20rec-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("history.sqlite")
}
fn crashed_send(path: &PathBuf) {
    let j = Journal::open(path).unwrap();
    j.inject_pragma("journal_mode=WAL").unwrap();
    j.begin("run-a", "example.mail", false).unwrap();
    j.action("run-a", "req-1", "mail.send", ActState::Pending, "chk").unwrap();
    // the host dies here: the row stays running, the intent pending
}
fn raw(path: &PathBuf) -> (i64, String, String) {
    let c = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let n: i64 = c.query_row("SELECT COUNT(*) FROM task_journal", [], |r| r.get(0)).unwrap();
    let st: String = c.query_row("SELECT status FROM task_journal", [], |r| r.get(0)).unwrap();
    let a: String = c.query_row("SELECT state FROM action_journal", [], |r| r.get(0)).unwrap();
    (n, st, a)
}

#[test]
fn busy_at_start_up_keeps_to_verify_then_settles_once() {
    let p = db("busy");
    crashed_send(&p);
    let other = rusqlite::Connection::open(&p).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut r = Recovery::new(&p);
    for _ in 0..3 {
        assert_eq!(r.poll(), &RecoveryView::Pending { reason: "busy", prompt: RECOVERY_PENDING_PROMPT });
    }
    // Nothing was settled or added while it waited (the row is exactly as the crash left it).
    assert_eq!(raw(&p), (1, "running".into(), "pending".into()));
    other.execute_batch("ROLLBACK").unwrap();
    let RecoveryView::Ready(v) = r.poll().clone() else { panic!() };
    assert_eq!(v.len(), 1);
    assert_eq!((v[0].status, v[0].end_code.as_deref(), v[0].restarted), (Status::Stopped, Some("DISCONNECTED"), true));
    assert!(v[0].actions[0].to_verify());
    // Polls after that only re-read: same rows, no new task, no new run id.
    let again = r.poll().clone();
    assert_eq!(again, RecoveryView::Ready(v.clone()));
    assert_eq!(raw(&p), (1, "stopped".into(), "unknown".into()));
    assert_eq!(r.attempts, 5);
}

#[test]
fn unreadable_at_start_up_then_readable() {
    let p = db("excl");
    crashed_send(&p);
    // Another process holds the file in exclusive locking mode: not even readable now.
    let other = rusqlite::Connection::open(&p).unwrap();
    other.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; SELECT * FROM task_journal;").unwrap();
    let mut r = Recovery::new(&p);
    let v = r.poll().clone();
    assert!(matches!(v, RecoveryView::Pending { .. }), "{v:?}");
    other.execute_batch("COMMIT; PRAGMA locking_mode=NORMAL; SELECT 1 FROM task_journal LIMIT 1;").unwrap();
    drop(other);
    let RecoveryView::Ready(v) = r.poll().clone() else { panic!("{:?}", r.view()) };
    assert!(v[0].actions[0].to_verify());
}

#[test]
fn a_damaged_file_is_never_replaced() {
    let p = db("damaged");
    std::fs::write(&p, b"this is not a database, and recovery must not make it one").unwrap();
    let before = std::fs::read(&p).unwrap();
    let mut r = Recovery::new(&p);
    assert_eq!(r.poll(), &RecoveryView::Pending { reason: "unreadable", prompt: RECOVERY_PENDING_PROMPT });
    assert_eq!(std::fs::read(&p).unwrap(), before);
}

#[test]
fn cold_start_creates_nothing() {
    let p = db("cold");
    let mut r = Recovery::new(&p);
    assert_eq!(r.poll(), &RecoveryView::Ready(Vec::new()));
    assert!(!p.exists());
}
