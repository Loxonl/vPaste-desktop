//! R04: a library made by the earlier lab layout (records.id a plain rowid) reuses the id of a
//! deleted newest card. Reproduce "delete the newest card -> copy the same text and format ->
//! an approval issued for the old card starts on the new one", then show the upgraded library
//! refuses it. A fresh empty library, clearing markers, or only changing CREATE TABLE is not
//! a migration: the live rows, their search copies, start markers and journal rows must stay.
use cs_store::journal::{ActState, Journal};
use cs_store::*;
use cs_contract::sha256_hex;
use rusqlite::Connection;
use std::path::PathBuf;

fn lib(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-r04-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("history.sqlite")
}

/// The earlier lab layout, written the way that build wrote it (no Store::open involved).
pub fn old_library(p: &PathBuf) {
    let c = Connection::open(p).unwrap();
    let old = SCHEMA.replace("id INTEGER PRIMARY KEY AUTOINCREMENT,", "id INTEGER PRIMARY KEY,");
    assert_ne!(old, SCHEMA);
    c.execute_batch(&old).unwrap();
    c.execute_batch(journal::SCHEMA).unwrap();
}

/// (id, revision, kind, format, sha, payload) of every record, in id order.
fn records(p: &PathBuf) -> Vec<(i64, i64, String, String, String, Vec<u8>)> {
    let c = Connection::open(p).unwrap();
    let mut st = c.prepare("SELECT id, revision, kind, format, sha, payload FROM records ORDER BY id").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap().map(Result::unwrap).collect()
}

#[test]
fn r04_old_layout_reuses_the_deleted_newest_id() {
    let p = lib("reuse");
    old_library(&p);
    let mut s = Store::open(&p).unwrap();
    s.ordinary_copy(&Original::text("R04 第一张"), "listener").unwrap();
    let o = Original::text("R04-MARK 同文同格式");
    let old = s.ordinary_copy(&o, "listener").unwrap();
    // The approval the user gave on the old card: (record, revision) as the selector holds it.
    let grant = Mode::Existing { record: old, revision: 1 };
    s.delete_history(old).unwrap();
    let again = s.ordinary_copy(&o, "listener").unwrap();
    println!("R04\told={old}\tnew={again}");
    let r = s.commit_start_with("r04-run", &o, &grant, 7, "editor-A", Some("local.trim"));
    println!("R04\tstale grant on the new card: {r:?}");
    assert!(matches!(r, Err(CommitError::InputChanged)), "an approval for a deleted card started on another card: {r:?}");
}

/// Compare a fresh library with an upgraded one: the upgrade keeps every live row, its search
/// copy, its start marker and the journal, and the next new card gets an id never used.
#[test]
fn r04_upgrade_keeps_live_rows_and_never_reuses() {
    let p = lib("keep");
    old_library(&p);
    {
        let c = Connection::open(&p).unwrap();
        for (i, t) in ["R04 一", "R04 二", "R04 三"].iter().enumerate() {
            c.execute("INSERT INTO records(kind,format,payload,sha,origin,source,seq,revision,no_auto_egress) VALUES ('text','text/plain',?1,?2,'listener','listener',?3,1,0)",
                rusqlite::params![t.as_bytes(), sha256_hex(t.as_bytes()), i as i64 + 1]).unwrap();
            let id = c.last_insert_rowid();
            c.execute("INSERT INTO search_index(record_id, body) VALUES (?1, ?2)", rusqlite::params![id, t.as_bytes()]).unwrap();
        }
        c.execute("INSERT INTO start_markers(run_id, record_id) VALUES ('run-old', 2)", []).unwrap();
        // The newest card (3) was deleted under the old layout.
        c.execute("DELETE FROM records WHERE id=3", []).unwrap();
        c.execute("DELETE FROM search_index WHERE record_id=3", []).unwrap();
    }
    Journal::open(&p).unwrap().action("run-old", "q1", "mail.send", ActState::Prepared, "chk").ok();
    let before = records(&p);
    let s = Store::open(&p).unwrap();
    let after = records(&p);
    assert_eq!(before.iter().map(|r| (r.0, r.2.clone(), r.3.clone(), r.4.clone(), r.5.clone())).collect::<Vec<_>>(),
               after.iter().map(|r| (r.0, r.2.clone(), r.3.clone(), r.4.clone(), r.5.clone())).collect::<Vec<_>>(), "live rows keep id and content");
    assert_eq!(s.count("search_index"), 2);
    assert_eq!(s.check_marker("run-old"), MarkerCheck::Committed);
    // Ids deleted before the upgrade were never recorded and may be issued once more (R04: the
    // upgrade cannot assume AUTOINCREMENT recovers them). What keeps it safe is the epoch: the
    // approval issued before the upgrade for card 3 no longer matches whatever now holds 3.
    let mut s = s;
    let o = Original::text("R04 三");
    let id = s.ordinary_copy(&o, "listener").unwrap();
    let r = s.commit_start_with("r04-stale", &o, &Mode::Existing { record: 3, revision: 1 }, 7, "editor-A", Some("local.trim"));
    println!("R04	pre-upgrade grant for 3 after upgrade (new id {id}): {r:?}");
    assert!(matches!(r, Err(CommitError::InputChanged)), "{r:?}");
    // A grant for a live row issued before the upgrade is stale too: select again.
    let r = s.commit_start_with("r04-live", &Original::text("R04 一"), &Mode::Existing { record: 1, revision: 1 }, 7, "editor-A", Some("local.trim"));
    assert!(matches!(r, Err(CommitError::InputChanged)), "{r:?}");
    // After the upgrade a delete is never followed by reuse.
    let newest = s.ordinary_copy(&Original::text("R04 四"), "listener").unwrap();
    s.delete_history(newest).unwrap();
    assert!(s.ordinary_copy(&Original::text("R04 四"), "listener").unwrap() > newest);
}
