//! Phase 2 D3: exit, upgrade and crash recovery (C5, W3). A crash is simulated by dropping the
//! connection without any closing step (the file is what a crash leaves behind).
use cs_store::journal::{ActState, Journal, Status};
use std::path::PathBuf;

fn db(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-journal-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d); // P14-01: no dirs left behind
    std::fs::create_dir_all(&d).unwrap();
    d.join("journal.sqlite")
}

fn three_tasks(j: &Journal) {
    // 甲: a mail send handed over (pending), waiting on nothing else.
    j.begin("run-a", "example.mail", false).unwrap();
    j.action("run-a", "req-7f3a", "mail.send", ActState::Pending, "chk-1").unwrap();
    // 乙: waiting on a confirmation that was prepared but not confirmed.
    j.begin("run-b", "example.mail", false).unwrap();
    j.status("run-b", Status::Waiting, None, false).unwrap();
    j.action("run-b", "req-91c2", "mail.send", ActState::Prepared, "chk-2").unwrap();
    // 丙: finished as a panel result the user has not saved yet.
    j.begin("run-c", "local.trim", false).unwrap();
    j.status("run-c", Status::Done, Some("OK"), true).unwrap();
}

#[test]
fn exit_prompt_counts_live_tasks_and_unsaved_results() {
    let j = Journal::open(&db("prompt")).unwrap();
    three_tasks(&j);
    let p = j.exit_prompt().unwrap();
    assert_eq!((p.running, p.waiting, p.unsaved_results, p.choices), (1, 1, 1, ["等待", "取消后退出", "返回"]));
}

#[test]
fn cancel_then_exit_never_turns_pending_into_not_sent() {
    let path = db("exit");
    {
        let j = Journal::open(&path).unwrap();
        three_tasks(&j);
        j.close_for_exit().unwrap();
    }
    let j = Journal::open(&path).unwrap();
    let s = j.recover().unwrap();
    let a = &s[0];
    assert_eq!((a.status, a.end_code.as_deref(), a.actions[0].state), (Status::Stopped, Some("CANCELLED"), ActState::Unknown));
    assert!(a.actions[0].to_verify(), "shown as 待核实");
    assert_eq!((s[1].status, s[1].actions[0].state), (Status::Stopped, ActState::NotSubmitted));
    assert_eq!((s[2].status, s[2].end_code.as_deref(), s[2].unsaved_result, s[2].restarted), (Status::Done, Some("OK"), true, false),
        "a finished task is left as it was");
}

#[test]
fn after_a_crash_nothing_resumes_and_pending_is_to_be_verified() {
    let path = db("crash");
    {
        let j = Journal::open(&path).unwrap();
        three_tasks(&j);
        // crash: no closing step at all
    }
    let j = Journal::open(&path).unwrap();
    let s = j.recover().unwrap();
    assert_eq!(s.iter().map(|t| t.status).collect::<Vec<_>>(), vec![Status::Stopped, Status::Stopped, Status::Done]);
    assert_eq!((s[0].end_code.as_deref(), s[0].actions[0].state), (Some("DISCONNECTED"), ActState::Unknown));
    assert_eq!(s[1].actions[0].state, ActState::NotSubmitted);
    assert!(s[0].restarted && s[1].restarted);
    // Nothing live is left to continue, and a second recovery changes nothing.
    let p = j.exit_prompt().unwrap();
    assert_eq!((p.running, p.waiting), (0, 0));
    assert_eq!(j.recover().unwrap(), s);
    // A stopped task cannot be brought back to running by a late event.
    j.status("run-a", Status::Running, None, false).unwrap();
    assert_eq!(j.summaries().unwrap()[0].status, Status::Stopped);
}

#[test]
fn an_earlier_terminal_survives_recovery() {
    let path = db("earlier");
    {
        let j = Journal::open(&path).unwrap();
        j.begin("run-d", "example.mail", false).unwrap();
        // The host had locked REVOKED and was still releasing resources when the app died.
        j.status("run-d", Status::Running, Some("REVOKED"), false).unwrap();
    }
    let s = Journal::open(&path).unwrap().recover().unwrap();
    assert_eq!((s[0].status, s[0].end_code.as_deref()), (Status::Stopped, Some("REVOKED")));
}

#[test]
fn temporary_runs_leave_no_record() {
    let j = Journal::open(&db("temp")).unwrap();
    assert!(!j.begin("run-t", "local.trim", true).unwrap());
    j.action("run-t", "req-1", "clipboard.write", ActState::Pending, "chk").unwrap();
    j.status("run-t", Status::Done, Some("OK"), true).unwrap();
    assert!(j.summaries().unwrap().is_empty());
}

#[test]
fn the_journal_has_no_column_for_content() {
    let j = Journal::open(&db("cols")).unwrap();
    let cols = j.columns().unwrap();
    assert_eq!(cols, vec!["run_id", "script_id", "status", "end_code", "unsaved_result", "restarted", "stage", "run_id", "request", "kind", "state", "check_value"]);
    for bad in ["body", "text", "payload", "address", "recipient", "path", "name", "secret", "token"] {
        assert!(!cols.iter().any(|c| c.contains(bad)), "{bad}");
    }
}

#[test]
fn result_taken_clears_the_unsaved_mark() {
    let j = Journal::open(&db("taken")).unwrap();
    three_tasks(&j);
    j.result_taken("run-c").unwrap();
    assert_eq!(j.exit_prompt().unwrap().unsaved_results, 0);
}

/// Review F-04: a late or replayed write never moves an action backwards. Once a row is
/// unknown ("待核实") it can only settle to accepted or failed; prepared cannot come back and be
/// recovered as notSubmitted, and accepted cannot fall back to pending. After a task has
/// ended, only unknown → accepted/failed is taken.
#[test]
fn action_states_only_move_forward() {
    let path = db("monotonic");
    {
        let j = Journal::open(&path).unwrap();
        j.begin("run-m", "example.mail", false).unwrap();
        assert!(j.action("run-m", "req-1", "mail.send", ActState::Prepared, "chk").unwrap());
        assert!(j.action("run-m", "req-1", "mail.send", ActState::Pending, "chk").unwrap());
        // crash
    }
    let j = Journal::open(&path).unwrap();
    assert_eq!(j.recover().unwrap()[0].actions[0].state, ActState::Unknown);
    // The review's probe: a stale "prepared" after recovery.
    for back in [ActState::Prepared, ActState::Pending, ActState::NotSubmitted] {
        assert!(!j.action("run-m", "req-1", "mail.send", back, "chk").unwrap(), "{back:?} refused on an unknown row");
    }
    let s = j.recover().unwrap();
    assert_eq!((s[0].status, s[0].actions[0].state), (Status::Stopped, ActState::Unknown), "still 待核实, never 未发送");
    // A late receipt settles it once, then it stays.
    assert!(j.action("run-m", "req-1", "mail.send", ActState::Accepted, "chk").unwrap());
    for any in [ActState::Pending, ActState::Unknown, ActState::Failed, ActState::Prepared] {
        assert!(!j.action("run-m", "req-1", "mail.send", any, "chk").unwrap(), "{any:?} refused on an accepted row");
    }
    assert_eq!(j.summaries().unwrap()[0].actions[0].state, ActState::Accepted);
    // Forward moves on a live task; nothing new is added to an ended one.
    j.begin("run-n", "example.mail", false).unwrap();
    assert!(!j.action("run-n", "req-2", "mail.send", ActState::Accepted, "chk").unwrap(), "a row starts as prepared or pending");
    assert!(j.action("run-n", "req-2", "mail.send", ActState::Prepared, "chk").unwrap());
    assert!(!j.action("run-n", "req-2", "mail.send", ActState::Accepted, "chk").unwrap(), "prepared cannot skip the handover");
    assert!(j.action("run-n", "req-2", "mail.send", ActState::NotSubmitted, "chk").unwrap());
    assert!(!j.action("run-n", "req-2", "mail.send", ActState::Pending, "chk").unwrap(), "notSubmitted is final");
    j.status("run-n", Status::Done, Some("OK"), false).unwrap();
    assert!(!j.action("run-n", "req-3", "mail.send", ActState::Prepared, "chk").unwrap(), "an ended task takes no new action");
}

/// P20-01/02 (X-P20-1, X-P20-2): with another connection holding the write lock, every
/// journal write comes back busy at once with nothing written (no hidden wait, no half
/// upgrade), and the same write succeeds once the lock is released.
#[test]
fn p20_busy_is_immediate_and_writes_nothing() {
    let path = db("p20-busy");
    let j = Journal::open(&path).unwrap();
    j.begin("run-p", "example.mail", false).unwrap();
    j.action("run-p", "req-1", "mail.send", ActState::Prepared, "chk").unwrap();
    let other = rusqlite::Connection::open(&path).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let t0 = std::time::Instant::now();
    let a = j.action("run-p", "req-1", "mail.send", ActState::Pending, "chk");
    let s = j.status("run-p", Status::Done, Some("OK"), false);
    let g = j.stage("run-p", cs_store::journal::Stage::Delegated);
    let ms = t0.elapsed().as_millis();
    assert!(a.as_ref().err().map_or(false, cs_store::is_busy), "{a:?}");
    assert!(s.as_ref().err().map_or(false, cs_store::is_busy), "{s:?}");
    assert!(g.as_ref().err().map_or(false, cs_store::is_busy), "{g:?}");
    assert!(ms < 500, "a busy journal write waited {ms} ms inside the step");
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(j.action_state("run-p", "req-1").unwrap(), Some(ActState::Prepared));
    assert!(j.action("run-p", "req-1", "mail.send", ActState::Pending, "chk").unwrap());
    assert_eq!(j.action_state("run-p", "req-1").unwrap(), Some(ActState::Pending));
}

/// P20-03: a write that needs a new page in a library that cannot grow is refused as FULL,
/// not as busy (no waiting for it), and nothing of it is written.
#[test]
fn p20_full_write_is_refused_and_not_busy() {
    let path = db("p20-full");
    let j = Journal::open(&path).unwrap();
    j.begin("run-f", "example.mail", false).unwrap();
    j.fill_to_limit().unwrap();
    let mut i = 0;
    let err = loop {
        match j.action("run-f", &format!("req-{i:04}"), "mail.send", ActState::Pending, &"c".repeat(64)) {
            Ok(_) => i += 1,
            Err(e) => break e,
        }
        assert!(i < 100_000);
    };
    assert!(!cs_store::is_busy(&err), "{err:?}");
    assert!(matches!(&err, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::DiskFull), "{err:?}");
    assert_eq!(j.action_state("run-f", &format!("req-{i:04}")).unwrap(), None);
}
