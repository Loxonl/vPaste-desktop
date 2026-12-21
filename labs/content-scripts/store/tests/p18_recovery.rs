//! P18: recovery trust. A late or repeated receipt only corrects its own row (same run, same
//! request, same payload check), never another task's or a stronger fact; repeated restarts
//! and refused writes never turn "待核实" into "未发生".
use cs_store::journal::{ActState, Journal, Status};
use std::path::PathBuf;

fn db(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p18-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("journal.sqlite")
}

/// P18-04/06: a late receipt whose payload check differs (an old request's answer, a receipt
/// for another payload) must not settle the row.
#[test]
fn p18_late_receipt_must_match_its_payload() {
    let path = db("late-check");
    {
        let j = Journal::open(&path).unwrap();
        j.begin("run-a", "example.mail", false).unwrap();
        assert!(j.action("run-a", "q1", "mail.send", ActState::Pending, "chk-new").unwrap());
    }
    let j = Journal::open(&path).unwrap();
    j.recover().unwrap();
    assert!(!j.action("run-a", "q1", "mail.send", ActState::Accepted, "chk-old").unwrap(), "a receipt for another payload is refused");
    assert_eq!(j.summaries().unwrap()[0].actions[0].state, ActState::Unknown);
    assert!(j.action("run-a", "q1", "mail.send", ActState::Failed, "chk-new").unwrap(), "the matching receipt corrects the row once");
    assert!(!j.action("run-a", "q1", "mail.send", ActState::Accepted, "chk-new").unwrap(), "a duplicate or contrary receipt changes nothing");
    let s = j.summaries().unwrap();
    assert_eq!((s[0].status, s[0].end_code.as_deref(), s[0].actions[0].state), (Status::Stopped, Some("DISCONNECTED"), ActState::Failed), "the task's end is never changed by a receipt");
}

/// P18-06: exit while a panel result was never saved, the window closed during exit. After the
/// restart the result is gone with its window: the row says so and offers no pickup.
#[test]
fn p18_exit_with_the_result_window_closed() {
    let path = db("exit-closed");
    {
        let j = Journal::open(&path).unwrap();
        j.begin("run-p", "local.trim", false).unwrap();
        j.status("run-p", Status::Done, Some("OK"), true).unwrap();
        j.begin("run-q", "example.mail", false).unwrap();
        j.action("run-q", "q1", "mail.send", ActState::Pending, "c").unwrap();
        j.close_for_exit().unwrap();
    }
    let j = Journal::open(&path).unwrap();
    for _ in 0..2 {
        let s = j.recover().unwrap();
        let p = cs_store::journal::reading(&s[0]);
        assert_eq!((p[0].reading, p[0].prompt.as_str(), p[0].retry_offered), (cs_store::journal::Reading::Succeeded, "已完成，结果未存入历史（重启后结果窗不再保留）", false));
        let q = cs_store::journal::reading(&s[1]);
        assert_eq!(q.iter().map(|l| l.reading).collect::<Vec<_>>(), vec![cs_store::journal::Reading::Uncertain, cs_store::journal::Reading::ToConfirm], "an exit-cancelled pending send stays 待确认");
    }
}

/// P18-01: the four-column map (run end, action fact, durable state, prompt), printed for the
/// evidence file and checked for the two rules that matter: nothing short of positive evidence
/// reads as "nothing happened", and only that reading offers a re-run.
#[test]
fn p18_four_column_map() {
    use cs_store::journal::{reading, ActionRow, Reading, Stage, TaskSummary};
    let ends: [(Status, Option<&str>); 4] = [(Status::Done, Some("OK")), (Status::Done, Some("CANCELLED")), (Status::Stopped, Some("DISCONNECTED")), (Status::Running, None)];
    let stages = [Stage::Approved, Stage::Delegated, Stage::Js];
    let acts: [Option<ActState>; 7] = [None, Some(ActState::Prepared), Some(ActState::NotSubmitted), Some(ActState::Pending), Some(ActState::Accepted), Some(ActState::Failed), Some(ActState::Unknown)];
    for (status, end) in ends { for stage in stages { for a in acts {
        let t = TaskSummary { run_id: "r".into(), script_id: "s".into(), status, end_code: end.map(String::from), unsaved_result: false, restarted: status == Status::Stopped, stage,
            actions: a.map(|st| vec![ActionRow { request: "q1".into(), kind: "mail.send".into(), state: st, check_value: "c".into() }]).unwrap_or_default() };
        let v = reading(&t);
        println!("MAP\t{status:?}/{}\t{stage:?}\t{}\t{}\t{}", end.unwrap_or("-"), a.map(|x| format!("{x:?}")).unwrap_or("-".into()),
            v.iter().map(|l| l.reading.as_str()).collect::<Vec<_>>().join("+"), v.iter().map(|l| l.prompt.as_str()).collect::<Vec<_>>().join(" / "));
        let original_only = v[0].reading == Reading::OriginalOnly;
        assert_eq!(original_only, stage == Stage::Approved && a.is_none() && end != Some("OK"), "{status:?} {stage:?} {a:?}");
        assert_eq!(v[0].retry_offered, original_only);
        if status != Status::Done && !original_only { assert_eq!(v[0].reading, Reading::Uncertain); }
        if matches!(a, Some(ActState::Pending | ActState::Unknown)) { assert_eq!(v[1].reading, Reading::ToConfirm); }
    }}}
}

/// P51-04: the equivalence argument for mutant M4 rests on this. An action line (any line with a
/// request) never reads as `Uncertain` or `OriginalOnly`, so the UI entry that maps `Uncertain`
/// to an effect state is never reached by an action. If this ever changes, M4 is no longer
/// equivalent and the UI map needs a test of its own.
#[test]
fn p51_action_lines_never_read_uncertain() {
    use cs_store::journal::{reading, ActionRow, Reading, Stage, TaskSummary};
    let ends: [(Status, Option<&str>); 6] = [(Status::Done, Some("OK")), (Status::Done, Some("STORE_FAILED")), (Status::Done, Some("CANCELLED")), (Status::Stopped, Some("DISCONNECTED")), (Status::Running, None), (Status::Waiting, None)];
    let stages = [Stage::Approved, Stage::Delegated, Stage::Js];
    let states = [ActState::Prepared, ActState::NotSubmitted, ActState::Pending, ActState::Accepted, ActState::Failed, ActState::Unknown];
    let mut seen = std::collections::BTreeSet::new();
    for (status, end) in ends { for stage in stages { for a in states { for b in states {
        let t = TaskSummary { run_id: "r".into(), script_id: "s".into(), status, end_code: end.map(String::from), unsaved_result: false, restarted: false, stage,
            actions: vec![ActionRow { request: "q1".into(), kind: "translate.request".into(), state: a, check_value: "c".into() },
                          ActionRow { request: "q2".into(), kind: "mail.send".into(), state: b, check_value: "c".into() }] };
        for l in reading(&t).iter().filter(|l| l.request.is_some()) {
            assert!(!matches!(l.reading, Reading::Uncertain | Reading::OriginalOnly), "{status:?} {stage:?} {a:?} {b:?}");
            seen.insert(format!("{:?}", l.reading));
        }
    }}}}
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), ["Failed", "Prepared", "Succeeded", "ToConfirm"]);
}
