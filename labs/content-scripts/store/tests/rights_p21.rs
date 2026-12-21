//! P21-05: who may delete what, on throwaway libraries with synthetic text only.
//! Design: 06-data ("确认前删除即停，不换卡、不复建"; "条目不可复用的实例 ID"; "删除后同 hash
//! 重建…要求重选"), 11-library ("删除时区分移除脚本、清除设置与解绑凭据…不能触碰其他脚本或剪贴板
//! 历史"), 09-panels (closing a finished window releases the window only).
use cs_store::journal::{ActState, Journal};
use cs_store::*;
use rusqlite::Connection;
use std::path::PathBuf;

fn lib(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p21-rights-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("history.sqlite")
}
fn rows(p: &PathBuf, table: &str, id: i64) -> i64 {
    let c = Connection::open(p).unwrap();
    let col = if table == "records" { "id" } else { "record_id" };
    c.query_row(&format!("SELECT COUNT(*) FROM {table} WHERE {col}=?1"), [id], |r| r.get(0)).unwrap()
}

#[test]
fn p21_history_delete_removes_every_body_copy() {
    let p = lib("copies");
    let s = Store::open(&p).unwrap();
    let id = s.ordinary_copy(&Original::link("https://example.invalid/P21-MARK-LINK"), "listener").unwrap();
    assert_eq!((rows(&p, "records", id), rows(&p, "search_index", id), rows(&p, "preview_queue", id)), (1, 1, 1));
    assert!(s.delete_history(id).unwrap());
    assert_eq!((rows(&p, "records", id), rows(&p, "search_index", id), rows(&p, "preview_queue", id)), (0, 0, 0));
    assert_eq!(s.payload(id), None);
    // A preview cannot be queued again for a deleted record (no egress of deleted data).
    assert!(s.enqueue_preview(id).is_err());
    assert_eq!(rows(&p, "preview_queue", id), 0);
    assert!(!s.delete_history(id).unwrap(), "a second delete finds nothing");
}

#[test]
fn p21_existing_run_on_a_deleted_card_stops_and_rebuilds_nothing() {
    let p = lib("existing");
    let mut s = Store::open(&p).unwrap();
    let o = Original::text("P21-MARK 合成正文：周报草稿");
    let id = s.ordinary_copy(&o, "listener").unwrap();
    s.delete_history(id).unwrap();
    let before = s.count("records");
    let r = s.commit_start_with("run-del", &o, &Mode::Existing { record: id, revision: 1 }, 7, "editor-A", Some("local.trim"));
    assert!(matches!(r, Err(CommitError::InputChanged)), "{r:?}");
    assert_eq!(s.count("records"), before, "no record rebuilt");
    assert_eq!(s.check_marker("run-del"), MarkerCheck::NotCommitted);
}

/// X-P21-1: the instance id must never be reused. Deleting the newest card and copying the same
/// text again must not let a run approved on the deleted card start on the new one.
#[test]
fn p21_a_deleted_id_is_never_reused() {
    let p = lib("reuse");
    let mut s = Store::open(&p).unwrap();
    s.ordinary_copy(&Original::text("P21 first"), "listener").unwrap();
    let o = Original::text("P21-MARK same text");
    let old = s.ordinary_copy(&o, "listener").unwrap();
    s.delete_history(old).unwrap();
    let again = s.ordinary_copy(&o, "listener").unwrap();
    assert_ne!(again, old, "the deleted card's id came back for a new record");
    let r = s.commit_start_with("run-old-card", &o, &Mode::Existing { record: old, revision: 1 }, 7, "editor-A", Some("local.trim"));
    assert!(matches!(r, Err(CommitError::InputChanged)), "{r:?}");
}

/// The start marker is evidence that the start committed; deleting the card keeps that evidence
/// (recovery still knows the run started) but drops the link to the deleted record. The task row
/// and action rows hold no body and stay.
#[test]
fn p21_delete_after_start_keeps_marker_and_journal_without_body() {
    let p = lib("marker");
    let mut s = Store::open(&p).unwrap();
    let j = Journal::open(&p).unwrap();
    let o = Original::text("P21-MARK 待删除的输入");
    let st = s.commit_start_with("run-m", &o, &Mode::Save, 7, "editor-A", Some("local.trim")).unwrap();
    let id = match st { Started::NewRecord(i) => i, other => panic!("{other:?}") };
    j.action("run-m", "r1", "mail.send", ActState::Prepared, "chk").unwrap();
    s.delete_history(id).unwrap();
    assert_eq!(s.check_marker("run-m"), MarkerCheck::Committed);
    let c = Connection::open(&p).unwrap();
    let rec: Option<i64> = c.query_row("SELECT record_id FROM start_markers WHERE run_id='run-m'", [], |r| r.get(0)).unwrap();
    assert_eq!(rec, None);
    assert_eq!(j.summaries().unwrap().len(), 1);
    // No table that remains holds the body text.
    let mark = "P21-MARK".as_bytes();
    for t in ["records", "search_index", "preview_queue", "start_markers", "task_journal", "action_journal", "policy"] {
        let mut st = c.prepare(&format!("SELECT * FROM {t}")).unwrap();
        let n = st.column_count();
        let hit = st.query_map([], |r| {
            Ok((0..n).any(|k| match r.get_ref(k).unwrap() {
                rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) => b.windows(mark.len()).any(|w| w == mark),
                _ => false,
            }))
        }).unwrap().any(|x| x.unwrap());
        assert!(!hit, "{t} still holds the deleted body");
    }
}

/// A Save run of the same text after the delete makes a new record (06-data: the user's own
/// delete stands; a script never brings the deleted card back under its old identity).
#[test]
fn p21_save_after_delete_is_a_new_record() {
    let p = lib("save");
    let mut s = Store::open(&p).unwrap();
    let o = Original::text("P21-MARK 再次保存");
    let id = s.ordinary_copy(&o, "listener").unwrap();
    s.delete_history(id).unwrap();
    match s.commit_start_with("run-s", &o, &Mode::Save, 7, "editor-A", Some("local.trim")).unwrap() {
        Started::NewRecord(n) => assert_ne!(n, id),
        other => panic!("{other:?}"),
    }
}

/// A library made by the earlier lab layout (plain rowid) still opens, reads and deletes. Before
/// R05 its ids were reused (X-P21-1, recorded in round2/evidence/r05-workspace-first.txt); the
/// first open now upgrades it (layout 2), so a delete is no longer followed by reuse.
#[test]
fn p21_earlier_layout_still_opens_and_deletes() {
    let p = lib("earlier");
    {
        let c = Connection::open(&p).unwrap();
        let old = cs_store::SCHEMA.replace("id INTEGER PRIMARY KEY AUTOINCREMENT,", "id INTEGER PRIMARY KEY,");
        assert_ne!(old, cs_store::SCHEMA);
        c.execute_batch(&old).unwrap();
    }
    let s = Store::open(&p).unwrap();
    let id = s.ordinary_copy(&Original::text("P21 earlier layout"), "listener").unwrap();
    assert!(s.delete_history(id).unwrap());
    let again = s.ordinary_copy(&Original::text("P21 earlier layout"), "listener").unwrap();
    assert!(s.layout.ready(), "{:?}", s.layout);
    assert!(again > id, "upgraded on open (R05): the deleted id is not reused");
}
