//! R05: the layout upgrade is one version-checked transaction. Old references stop working,
//! a delete after it is never followed by reuse, the same id in two libraries never matches
//! across them, a crash in the middle or a failed check leaves the earlier library as it was,
//! a second open does nothing, a busy library refuses to open rather than half-upgrade, and a
//! library written by a newer layout is read without trusting card identity.
use cs_contract::sha256_hex;
use cs_store::layout::{Layout, UpgradeFault};
use cs_store::*;
use rusqlite::Connection;
use std::path::PathBuf;

fn lib(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-r05-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("history.sqlite")
}
/// The earlier lab layout with three cards, the newest one deleted.
fn old_library(p: &PathBuf) {
    let c = Connection::open(p).unwrap();
    c.execute_batch(&SCHEMA.replace("id INTEGER PRIMARY KEY AUTOINCREMENT,", "id INTEGER PRIMARY KEY,")).unwrap();
    c.execute_batch(journal::SCHEMA).unwrap();
    for (i, t) in ["R05 一", "R05 二", "R05 三"].iter().enumerate() {
        c.execute("INSERT INTO records(kind,format,payload,sha,origin,source,seq,revision,no_auto_egress) VALUES ('text','text/plain',?1,?2,'listener','listener',?3,1,0)",
            rusqlite::params![t.as_bytes(), sha256_hex(t.as_bytes()), i as i64 + 1]).unwrap();
        c.execute("INSERT INTO search_index(record_id, body) VALUES (?1, ?2)", rusqlite::params![c.last_insert_rowid(), t.as_bytes()]).unwrap();
    }
    c.execute_batch("DELETE FROM records WHERE id=3; DELETE FROM search_index WHERE record_id=3;").unwrap();
}
/// Everything the upgrade must keep or change, as one comparable string.
fn shape(p: &PathBuf) -> String {
    let c = Connection::open(p).unwrap();
    let sql: String = c.query_row("SELECT sql FROM sqlite_master WHERE name='records'", [], |r| r.get(0)).unwrap();
    let uv: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    let mut st = c.prepare("SELECT id, kind, format, sha, hex(payload), revision FROM records ORDER BY id").unwrap();
    let rows: Vec<String> = st.query_map([], |r| Ok(format!("{}:{}:{}:{}:{}:{}", r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?)))
        .unwrap().map(Result::unwrap).collect();
    let idx: i64 = c.query_row("SELECT COUNT(*) FROM search_index", [], |r| r.get(0)).unwrap();
    format!("auto={} uv={uv} idx={idx} rows={}", sql.contains("AUTOINCREMENT"), rows.join(","))
}
fn existing(s: &mut Store, id: i64, rev: i64, text: &str) -> Result<Started, CommitError> {
    s.commit_start_with(&format!("r05-{id}-{rev}"), &Original::text(text), &Mode::Existing { record: id, revision: rev }, 7, "editor-A", Some("local.trim"))
}

#[test]
fn r05_upgrade_once_and_repeat_is_a_no_op() {
    let p = lib("repeat");
    old_library(&p);
    let s = Store::open(&p).unwrap();
    let Layout::Ready { epoch, .. } = s.layout.clone() else { panic!("{:?}", s.layout) };
    assert!(epoch > 0);
    let first = shape(&p);
    assert!(first.starts_with("auto=true uv=3 idx=2"), "{first}"); // P31-04: step 3 (personal tables) follows
    drop(s);
    let s2 = Store::open(&p).unwrap();
    assert_eq!(s2.layout, Layout::Ready { epoch, library_id: match &s2.layout { Layout::Ready { library_id, .. } => library_id.clone(), _ => unreachable!() } });
    assert_eq!(shape(&p), first, "a second open changes nothing");
    let lay: (i64, i64) = s2.conn.query_row("SELECT version, upgraded_rows FROM layout", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(lay, (3, 2)); // P31-04: layout 3; upgraded_rows from step 2
}

#[test]
fn r05_old_references_fail_new_ones_work() {
    let p = lib("refs");
    old_library(&p);
    let mut s = Store::open(&p).unwrap();
    assert!(matches!(existing(&mut s, 1, 1, "R05 一"), Err(CommitError::InputChanged)), "pre-upgrade reference to a live card");
    assert!(matches!(existing(&mut s, 3, 1, "R05 三"), Err(CommitError::InputChanged)), "pre-upgrade reference to a deleted card");
    let rev: i64 = s.conn.query_row("SELECT revision FROM records WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_eq!(existing(&mut s, 1, rev, "R05 一"), Ok(Started::Existing(1)), "a reference taken after the upgrade works");
    // Delete then recreate the same text: a new id, never the deleted one.
    let a = s.ordinary_copy(&Original::text("R05 新"), "listener").unwrap();
    let rev_a: i64 = s.conn.query_row("SELECT revision FROM records WHERE id=?1", [a], |r| r.get(0)).unwrap();
    s.delete_history(a).unwrap();
    let b = s.ordinary_copy(&Original::text("R05 新"), "listener").unwrap();
    assert!(b > a);
    assert!(matches!(existing(&mut s, a, rev_a, "R05 新"), Err(CommitError::InputChanged)));
}

#[test]
fn r05_same_id_in_two_libraries_never_matches_across() {
    let (pa, pb) = (lib("cross-a"), lib("cross-b"));
    old_library(&pa);
    old_library(&pb);
    let sa = Store::open(&pa).unwrap();
    let mut sb = Store::open(&pb).unwrap();
    let ra: i64 = sa.conn.query_row("SELECT revision FROM records WHERE id=1", [], |r| r.get(0)).unwrap();
    let rb: i64 = sb.conn.query_row("SELECT revision FROM records WHERE id=1", [], |r| r.get(0)).unwrap();
    assert_ne!(ra, rb, "each library has its own epoch");
    assert!(matches!(existing(&mut sb, 1, ra, "R05 一"), Err(CommitError::InputChanged)), "library A's reference refused in B");
}

#[test]
fn r05_failed_check_and_failed_commit_leave_the_old_library() {
    for f in [UpgradeFault::FailCheck, UpgradeFault::FailBeforeCommit] {
        let p = lib(&format!("fail-{f:?}"));
        old_library(&p);
        let before = shape(&p);
        let mut s = Store::open_with_upgrade_fault(&p, f).unwrap();
        assert!(matches!(s.layout, Layout::Legacy { .. }), "{f:?}: {:?}", s.layout);
        assert_eq!(shape(&p), before, "{f:?}: the earlier library is untouched");
        assert!(matches!(existing(&mut s, 1, 1, "R05 一"), Err(CommitError::InputChanged)), "{f:?}: no identity-dependent start");
        drop(s);
        let s = Store::open(&p).unwrap();
        assert!(s.layout.ready(), "{f:?}: the next open upgrades");
    }
    // A stored sha that does not match its payload stops the upgrade (content check).
    let p = lib("badsha");
    old_library(&p);
    Connection::open(&p).unwrap().execute("UPDATE records SET sha='00' WHERE id=2", []).unwrap();
    let before = shape(&p);
    let s = Store::open(&p).unwrap();
    assert_eq!(s.layout, Layout::Legacy { why: "check" });
    assert_eq!(shape(&p), before);
}

#[test]
fn r05_busy_library_is_not_half_upgraded() {
    let p = lib("busy");
    old_library(&p);
    let before = shape(&p);
    let holder = Connection::open(&p).unwrap();
    holder.execute_batch("PRAGMA journal_mode=WAL; BEGIN IMMEDIATE;").unwrap();
    let r = Store::open(&p);
    match &r { Ok(s) => assert!(matches!(s.layout, Layout::Legacy { why: "busy" }), "{:?}", s.layout), Err(e) => assert!(is_busy(e), "{e}") }
    drop(r);
    holder.execute_batch("ROLLBACK").unwrap();
    drop(holder);
    assert_eq!(shape(&p), before);
    assert!(Store::open(&p).unwrap().layout.ready());
}

#[test]
fn r05_newer_layout_is_read_without_identity() {
    let p = lib("newer");
    old_library(&p);
    drop(Store::open(&p).unwrap());
    Connection::open(&p).unwrap().execute("UPDATE layout SET version=4", []).unwrap(); // newer than this build (3)
    let mut s = Store::open(&p).unwrap();
    assert_eq!(s.layout, Layout::Legacy { why: "newer" });
    assert_eq!(s.count("records"), 2, "still readable");
    let rev: i64 = s.conn.query_row("SELECT revision FROM records WHERE id=1", [], |r| r.get(0)).unwrap();
    assert!(matches!(existing(&mut s, 1, rev, "R05 一"), Err(CommitError::InputChanged)));
}

/// A crash in the middle: a child process starts the upgrade and is killed before COMMIT.
#[test]
fn r05_killed_mid_upgrade_reopens_on_the_old_library() {
    if let Ok(path) = std::env::var("CS_R05_CHILD") {
        let _ = Store::open_with_upgrade_fault(std::path::Path::new(&path), UpgradeFault::PauseBeforeCommitMs(30_000));
        return;
    }
    let p = lib("killed");
    old_library(&p);
    let before = shape(&p);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "r05_killed_mid_upgrade_reopens_on_the_old_library", "--nocapture"])
        .env("CS_R05_CHILD", &p).spawn().unwrap();
    // Wait until the child holds the write lock inside its upgrade transaction.
    let probe = Connection::open(&p).unwrap();
    let t0 = std::time::Instant::now();
    loop {
        match probe.execute_batch("BEGIN IMMEDIATE; ROLLBACK;") { Err(e) if is_busy(&e) => break, _ => {} }
        assert!(t0.elapsed().as_secs() < 20, "the child never entered the upgrade");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().unwrap();
    let status = child.wait().unwrap();
    println!("R05\tchild killed mid-upgrade: {status:?}");
    drop(probe);
    assert_eq!(shape(&p), before, "the killed upgrade left nothing behind");
    let s = Store::open(&p).unwrap();
    assert!(s.layout.ready(), "the next open upgrades");
    assert!(shape(&p).starts_with("auto=true uv=3 idx=2"));
}
