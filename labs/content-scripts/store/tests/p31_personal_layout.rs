//! P31-04: the personal library tables come as step 3 of the one layout migrator, on a
//! separate throwaway library. First open of an old library, an interrupted step, a repeated
//! open, and compatibility both ways (an older lab build still opens and writes; a newer
//! layout is not trusted).
use cs_contract::sha256_hex;
use cs_store::layout::{Layout, UpgradeFault, PERSONAL_SCHEMA};
use cs_store::*;
use rusqlite::Connection;
use std::path::PathBuf;

fn lib(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p31-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("history.sqlite")
}
fn tables(p: &PathBuf) -> Vec<String> {
    let c = Connection::open(p).unwrap();
    let mut st = c.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 'pl_%' ORDER BY name").unwrap();
    st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}
fn version(p: &PathBuf) -> (i64, i64) {
    let c = Connection::open(p).unwrap();
    (c.query_row("SELECT version FROM layout", [], |r| r.get(0)).unwrap(), c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap())
}
const ALL: [&str; 7] = ["pl_bindings", "pl_glossaries", "pl_items", "pl_order", "pl_presets", "pl_samples", "pl_unbound"];

#[test]
fn p31_old_library_first_open_reaches_layout_3() {
    let p = lib("old");
    {
        let c = Connection::open(&p).unwrap();
        c.execute_batch(&SCHEMA.replace("id INTEGER PRIMARY KEY AUTOINCREMENT,", "id INTEGER PRIMARY KEY,")).unwrap();
        c.execute("INSERT INTO records(kind,format,payload,sha,origin,source,seq,revision,no_auto_egress) VALUES ('text','text/plain',?1,?2,'listener','listener',1,1,0)",
            rusqlite::params![b"P31".to_vec(), sha256_hex(b"P31")]).unwrap();
    }
    let s = Store::open(&p).unwrap();
    assert!(s.layout.ready() && s.personal);
    assert_eq!(tables(&p), ALL);
    assert_eq!(version(&p), (3, 3));
    assert_eq!(s.count("records"), 1);
}

#[test]
fn p31_new_library_and_repeat_open() {
    let p = lib("new");
    let s = Store::open(&p).unwrap();
    assert!(s.personal);
    let epoch = s.layout.clone();
    s.conn.execute("INSERT INTO pl_glossaries(name, entries, revision, updated) VALUES ('术语', '[]', 1, 0)", []).unwrap();
    drop(s);
    let s = Store::open(&p).unwrap();
    assert_eq!(s.layout, epoch, "a second open changes nothing");
    assert_eq!(s.count("pl_glossaries"), 1, "personal rows kept");
    assert_eq!(version(&p), (3, 3));
}

#[test]
fn p31_interrupted_step_leaves_a_complete_version_2() {
    let p = lib("interrupted");
    let s = Store::open_with_upgrade_fault(&p, UpgradeFault::FailPersonalStep).unwrap();
    assert!(s.layout.ready(), "identity rules still hold");
    assert!(!s.personal, "personal features report unavailable");
    assert!(tables(&p).is_empty(), "no half set of tables");
    assert_eq!(version(&p), (2, 2));
    // Ordinary work goes on: a save run on this library.
    let mut s = s;
    assert!(s.commit_start_with("p31-run", &Original::text("P31 仍可运行"), &Mode::Save, 7, "editor-A", Some("local.trim")).is_ok());
    drop(s);
    let s = Store::open(&p).unwrap();
    assert!(s.personal, "the next open completes step 3");
    assert_eq!(tables(&p), ALL);
}

#[test]
fn p31_compatibility_both_ways() {
    // An older lab build (P30: its own SCHEMA, no layout awareness) still opens a layout 3
    // library and writes a record; the personal tables are left alone.
    let p = lib("older");
    drop(Store::open(&p).unwrap());
    {
        let c = Connection::open(&p).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        c.execute_batch(journal::SCHEMA).unwrap();
        c.execute("INSERT INTO records(kind,format,payload,sha,origin,source,seq,revision,no_auto_egress) VALUES ('text','text/plain',?1,?2,'listener','listener',1,1,0)",
            rusqlite::params![b"old build".to_vec(), sha256_hex(b"old build")]).unwrap();
    }
    let s = Store::open(&p).unwrap();
    assert!(s.personal);
    assert_eq!((s.count("records"), tables(&p).len()), (1, 7));
    // A newer layout: nothing is trusted, the personal step does not run over it.
    let q = lib("newer");
    drop(Store::open(&q).unwrap());
    Connection::open(&q).unwrap().execute("UPDATE layout SET version=4", []).unwrap();
    let s = Store::open(&q).unwrap();
    assert_eq!(s.layout, Layout::Legacy { why: "newer" });
    assert!(!s.personal);
    // The schema text is idempotent (CREATE IF NOT EXISTS only).
    Connection::open(&p).unwrap().execute_batch(PERSONAL_SCHEMA).unwrap();
}
