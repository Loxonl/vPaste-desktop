//! Work order 22 on a throwaway SQLite file per test.
use cs_store::*;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-store-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d); // P14-01: no dirs left behind
    std::fs::create_dir_all(&d).unwrap();
    d.join("t.db")
}
fn rows(s: &Store) -> [i64; 4] { [s.count("records"), s.count("start_markers"), s.count("preview_queue"), s.count("search_index")] }

#[test]
fn new_input_is_one_record_plus_marker_in_one_transaction() {
    let mut s = Store::open(&tmp("new")).unwrap();
    let rev = s.policy_revision();
    let o = Original::text("  a  b  \u{3000}");
    let st = s.commit_start("r1", &o, &Mode::Save, rev, "editor-A").unwrap();
    let Started::NewRecord(id) = st else { panic!("{st:?}") };
    assert_eq!(rows(&s), [1, 1, 0, 1]);
    // Byte-exact, flagged as no automatic egress.
    assert_eq!(s.payload(id).unwrap(), ("text/plain".into(), o.bytes.clone(), 1));
    assert_eq!(s.check_marker("r1"), MarkerCheck::Committed);
    // The same run id cannot start twice.
    assert_eq!(s.commit_start("r1", &o, &Mode::Save, rev, "editor-A"), Err(CommitError::StoreFailed));
    assert_eq!(rows(&s), [1, 1, 0, 1]);
}

#[test]
fn same_value_is_reused_and_ordinary_copy_is_the_positive_control() {
    let mut s = Store::open(&tmp("dedup")).unwrap();
    let rev = s.policy_revision();
    let link = Original::link("https://example.invalid/p?x=test");
    // Ordinary copy: listener record, search index, one preview queued.
    let id = s.ordinary_copy(&link, "browser").unwrap();
    assert_eq!(rows(&s), [1, 0, 1, 1]);
    // A script run on the same full value reuses it: zero new rows, no new preview.
    assert_eq!(s.commit_start("r1", &link, &Mode::Save, rev, "browser").unwrap(), Started::Reused(id));
    assert_eq!(rows(&s), [1, 1, 1, 1]);
    // A new script link is stored but never queued for preview, even on request.
    let other = Original::link("https://example.invalid/q");
    let Started::NewRecord(nid) = s.commit_start("r2", &other, &Mode::Save, rev, "editor-A").unwrap() else { panic!() };
    assert_eq!(rows(&s), [2, 2, 1, 2]);
    assert_eq!(s.enqueue_preview(nid), Err(cs_contract::errors::Code::PermissionDenied));
    assert_eq!(s.enqueue_preview(id), Ok(()), "ordinary record keeps its own policy");
    // Same bytes, different format: not storable without loss → refuse before start.
    let html = Original { format: "text/html".into(), ..Original::text("x") };
    s.ordinary_copy(&html, "editor-A").unwrap();
    let before = rows(&s);
    assert_eq!(s.commit_start("r3", &Original::text("x"), &Mode::Save, rev, "editor-A"), Err(CommitError::NotStorable));
    assert_eq!(rows(&s), before);
}

#[test]
fn two_tasks_same_value_first_writes_second_reuses() {
    let p = tmp("race");
    let mut a = Store::open(&p).unwrap();
    let mut b = Store::open(&p).unwrap();
    let rev = a.policy_revision();
    let o = Original::text("同值");
    let ra = a.commit_start("ra", &o, &Mode::Save, rev, "x").unwrap();
    let rb = b.commit_start("rb", &o, &Mode::Save, rev, "x").unwrap();
    let Started::NewRecord(id) = ra else { panic!() };
    assert_eq!(rb, Started::Reused(id));
    assert_eq!(a.count("records"), 1);
    assert_eq!(a.count("start_markers"), 2);
}

#[test]
fn busy_lock_leaves_the_commit_section_without_writing() {
    let p = tmp("busy");
    let mut a = Store::open(&p).unwrap();
    let holder = Store::open(&p).unwrap();
    let rev = a.policy_revision();
    holder.conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
    assert_eq!(a.commit_start("r1", &Original::text("x"), &Mode::Save, rev, "s"), Err(CommitError::Busy));
    // While the caller is out of the section a pause is arbitrated; the retry is then refused.
    holder.conn.execute_batch("COMMIT;").unwrap();
    holder.change_policy().unwrap();
    assert_eq!(a.commit_start("r1", &Original::text("x"), &Mode::Save, rev, "s"), Err(CommitError::Revoked));
    assert_eq!(rows(&a), [0, 0, 0, 0]);
    assert_eq!(a.check_marker("r1"), MarkerCheck::NotCommitted);
}

#[test]
fn pause_race_both_orders() {
    // Pause first: the commit loses, nothing saved.
    let mut s = Store::open(&tmp("pause1")).unwrap();
    let rev = s.policy_revision();
    s.change_policy().unwrap();
    assert_eq!(s.commit_start("r1", &Original::text("a"), &Mode::Save, rev, "s"), Err(CommitError::Revoked));
    assert_eq!(rows(&s), [0, 0, 0, 0]);
    // Commit first: a later pause does not delete what was saved.
    let mut s = Store::open(&tmp("pause2")).unwrap();
    let rev = s.policy_revision();
    let Started::NewRecord(id) = s.commit_start("r1", &Original::text("a"), &Mode::Save, rev, "s").unwrap() else { panic!() };
    s.change_policy().unwrap();
    assert_eq!(rows(&s), [1, 1, 0, 1]);
    assert_eq!(s.payload(id).unwrap().1, b"a");
}

#[test]
fn disk_failure_before_commit_adds_nothing() {
    let mut s = Store::open(&tmp("disk")).unwrap();
    let rev = s.policy_revision();
    s.fault = Fault::FailMarkerInsert;
    assert_eq!(s.commit_start("r1", &Original::text("abc"), &Mode::Save, rev, "s"), Err(CommitError::StoreFailed));
    assert_eq!(rows(&s), [0, 0, 0, 0], "record insert rolled back with the failed marker");
    assert_eq!(s.check_marker("r1"), MarkerCheck::NotCommitted);
}

#[test]
fn ambiguous_commit_is_resolved_only_by_the_marker() {
    for (fault, want, recs) in [(Fault::AmbiguousCommitApplied, MarkerCheck::Committed, 1), (Fault::AmbiguousCommitRolledBack, MarkerCheck::NotCommitted, 0)] {
        let mut s = Store::open(&tmp(&format!("amb{recs}"))).unwrap();
        let rev = s.policy_revision();
        s.fault = fault;
        assert_eq!(s.commit_start("r1", &Original::text("abc"), &Mode::Save, rev, "s"), Err(CommitError::Unknown));
        assert_eq!(CommitError::Unknown.code(), Some(cs_contract::errors::Code::CommitUnknown));
        // Never re-written: the same marker answers the question.
        assert_eq!(s.check_marker("r1"), want);
        assert_eq!(s.count("records"), recs);
    }
    // Unreadable store → still pending verification, never "not started".
    let s = Store::open(&tmp("amb-unreadable")).unwrap();
    s.conn.execute_batch("DROP TABLE start_markers;").unwrap();
    assert_eq!(s.check_marker("r1"), MarkerCheck::Unreadable);
}

#[test]
fn existing_card_and_temporary() {
    let mut s = Store::open(&tmp("card")).unwrap();
    let rev = s.policy_revision();
    let o = Original::text("卡片");
    let id = s.ordinary_copy(&o, "editor").unwrap();
    assert_eq!(s.commit_start("r1", &o, &Mode::Existing { record: id, revision: 1 }, rev, "history").unwrap(), Started::Existing(id));
    assert_eq!(rows(&s), [1, 1, 0, 1]);
    // Card changed or gone: stop, nothing written, no rebuild.
    assert_eq!(s.commit_start("r2", &o, &Mode::Existing { record: id, revision: 2 }, rev, "history"), Err(CommitError::InputChanged));
    s.conn.execute("DELETE FROM records WHERE id=?1", [id]).unwrap();
    assert_eq!(s.commit_start("r3", &o, &Mode::Existing { record: id, revision: 1 }, rev, "history"), Err(CommitError::InputChanged));
    assert_eq!(s.count("records"), 0);
    // Temporary: no rows anywhere, even with an identical stored value.
    let before = rows(&s);
    assert_eq!(s.commit_start("r4", &o, &Mode::Temporary, rev, "editor"), Ok(Started::InMemory));
    assert_eq!(rows(&s), before);
    assert_eq!(s.check_marker("r4"), MarkerCheck::NotCommitted);
}

/// Renamed in P3-06 (review F-15; was `failure_after_start_keeps_the_original`): the body
/// arbitrates a policy change after the commit, it does not inject a failure.
#[test]
fn a_policy_change_after_the_commit_keeps_the_original() {
    let mut s = Store::open(&tmp("after")).unwrap();
    let rev = s.policy_revision();
    let o = Original::text("保留\n原文");
    let Started::NewRecord(id) = s.commit_start("r1", &o, &Mode::Save, rev, "s").unwrap() else { panic!() };
    // The script then fails, times out or is cancelled: no rollback of the commit.
    s.change_policy().unwrap();
    assert_eq!(s.payload(id).unwrap().1, o.bytes);
    assert_eq!(s.check_marker("r1"), MarkerCheck::Committed);
}

fn trace(id: &str) -> cs_contract::json::Json {
    use cs_fixtures::*;
    find(&load_vectors(&design_dir()).traces, id).clone()
}
fn end_of(t: &cs_contract::json::Json) -> String { t.get("expect").unwrap().get("end").and_then(cs_contract::json::Json::as_str).unwrap().to_string() }

/// V3 "pause-resume": the store was busy, the user paused and resumed, then the old commit
/// arrives. Its policy revision is stale, so it is refused: one read, nothing started or saved.
#[test]
fn v3_pause_resume_old_commit_is_refused() {
    let t = trace("pause-resume");
    assert_eq!(cs_contract::json::encode_jcs(t.get("expect").unwrap().get("counts").unwrap()), "[1,0,0,0,0,0,0]");
    let p = tmp("pause-resume");
    let mut s = Store::open(&p).unwrap();
    let holder = Store::open(&p).unwrap();
    let rev = s.policy_revision();
    holder.conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
    assert_eq!(s.commit_start("r1", &Original::text("a"), &Mode::Save, rev, "s"), Err(CommitError::Busy)); // dbBusy
    holder.conn.execute_batch("COMMIT;").unwrap(); // dbReady
    holder.change_policy().unwrap(); // pause:8
    holder.change_policy().unwrap(); // resume:9
    let e = s.commit_start("r1", &Original::text("a"), &Mode::Save, rev, "s").unwrap_err(); // oldCommit
    assert_eq!(e, CommitError::Revoked);
    assert_eq!(e.code().map(|c| c.as_str().to_string()), Some(end_of(&t)));
    assert_eq!(rows(&s), [0, 0, 0, 0]);
}

/// V3 "commit-uncertain": the commit throws and the marker cannot be read. The start and the
/// saved record stay unknown (null counts), never "not started".
#[test]
fn v3_commit_uncertain_stays_unknown() {
    let t = trace("commit-uncertain");
    assert_eq!(cs_contract::json::encode_jcs(t.get("expect").unwrap().get("counts").unwrap()), "[1,null,null,0,0,0,0]");
    let mut s = Store::open(&tmp("commit-uncertain")).unwrap();
    let rev = s.policy_revision();
    s.fault = Fault::AmbiguousCommitApplied;
    let e = s.commit_start("r1", &Original::text("abc"), &Mode::Save, rev, "s").unwrap_err(); // commitThrows
    assert_eq!(e.code().map(|c| c.as_str().to_string()), Some(end_of(&t)));
    s.conn.execute_batch("DROP TABLE start_markers;").unwrap(); // cannotReadMarker
    assert_eq!(s.check_marker("r1"), MarkerCheck::Unreadable);
}

/// Review P2-D6 F-12 (P3-06). Busy and a store failure both write nothing, but they are
/// different facts: Busy carries no end code (C3: leave the commit section, revalidate,
/// then retry), a store failure is STORE_FAILED. This pins the store side of the three
/// combinations the lab can build: busy then a clean retry commits exactly once (one
/// record, one marker, one journal row), busy then a revocation is refused with nothing
/// written, and busy followed by a failing insert is STORE_FAILED with nothing written.
/// The harness still ends a busy start as STORE_FAILED without retrying (kept; see
/// evidence/p3-06): that is the conservative end, never a double start.
#[test]
fn busy_is_not_a_store_failure_and_a_clean_retry_commits_once() {
    let journal_rows = |s: &Store| s.conn.query_row("SELECT COUNT(*) FROM task_journal", [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(CommitError::Busy.code(), None);
    assert_eq!(CommitError::StoreFailed.code(), Some(cs_contract::errors::Code::StoreFailed));
    // busy → clean retry
    let p = tmp("f12-retry");
    let mut s = Store::open(&p).unwrap();
    let holder = Store::open(&p).unwrap();
    let rev = s.policy_revision();
    holder.conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
    for _ in 0..2 {
        assert_eq!(s.commit_start_with("r1", &Original::text("x"), &Mode::Save, rev, "s", Some("local.trim")), Err(CommitError::Busy));
    }
    holder.conn.execute_batch("COMMIT;").unwrap();
    assert_eq!((rows(&s), journal_rows(&s)), ([0, 0, 0, 0], 0), "busy wrote nothing");
    assert_eq!(s.check_marker("r1"), MarkerCheck::NotCommitted);
    assert!(matches!(s.commit_start_with("r1", &Original::text("x"), &Mode::Save, rev, "s", Some("local.trim")), Ok(Started::NewRecord(_))));
    assert_eq!((rows(&s), journal_rows(&s)), ([1, 1, 0, 1], 1), "the revalidated retry commits exactly once");
    assert_eq!(s.commit_start_with("r1", &Original::text("x"), &Mode::Save, rev, "s", Some("local.trim")), Err(CommitError::StoreFailed), "a second start of the same run is refused");
    assert_eq!((rows(&s), journal_rows(&s)), ([1, 1, 0, 1], 1));
    // busy → revoked
    let p = tmp("f12-revoked");
    let mut s = Store::open(&p).unwrap();
    let holder = Store::open(&p).unwrap();
    let rev = s.policy_revision();
    holder.conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
    assert_eq!(s.commit_start_with("r1", &Original::text("x"), &Mode::Save, rev, "s", Some("local.trim")), Err(CommitError::Busy));
    holder.conn.execute_batch("COMMIT;").unwrap();
    holder.change_policy().unwrap();
    assert_eq!(s.commit_start_with("r1", &Original::text("x"), &Mode::Save, rev, "s", Some("local.trim")), Err(CommitError::Revoked));
    assert_eq!((rows(&s), journal_rows(&s)), ([0, 0, 0, 0], 0));
    // busy → store failure
    let p = tmp("f12-failed");
    let mut s = Store::open(&p).unwrap();
    let holder = Store::open(&p).unwrap();
    let rev = s.policy_revision();
    holder.conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
    assert_eq!(s.commit_start_with("r1", &Original::text("x"), &Mode::Save, rev, "s", Some("local.trim")), Err(CommitError::Busy));
    holder.conn.execute_batch("COMMIT;").unwrap();
    s.fault = Fault::FailMarkerInsert;
    assert_eq!(s.commit_start_with("r1", &Original::text("x"), &Mode::Save, rev, "s", Some("local.trim")), Err(CommitError::StoreFailed));
    assert_eq!((rows(&s), journal_rows(&s)), ([0, 0, 0, 0], 0));
    assert_eq!(s.check_marker("r1"), MarkerCheck::NotCommitted);
}
