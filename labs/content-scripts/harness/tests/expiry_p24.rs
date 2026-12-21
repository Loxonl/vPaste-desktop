//! P24-04: pause, revocation, an account switch, a changed service declaration (and cancel)
//! arbitrated while a run waits in the start queue, while the online grant page is open, or
//! while the send preview is open. Each one voids what the user had not yet answered: the
//! late answer or the old confirm button counts for nothing, nothing is handed over, and the
//! run ends REVOKED (CANCELLED for cancel). A tool that becomes unavailable is covered by
//! tool.rs (an_unready_binding_never_starts_a_run, a_tool_swapped_after_the_start_is_refused_before_it_starts).
//! Real executor child, shared host, synthetic store. Writes p24-expiry.tsv to CS_P24_OUT.
mod common;
use common::*;
use cs_harness::*;
use cs_services::Behavior;
use std::path::Path;

const EVENTS: [(WaitEvent, &str); 5] = [
    (WaitEvent::Pause, "REVOKED"), (WaitEvent::Revoke, "REVOKED"), (WaitEvent::AccountSwitch, "REVOKED"),
    (WaitEvent::ServiceChanged, "REVOKED"), (WaitEvent::Cancel, "CANCELLED"),
];

fn run_live(name: &str, pkg: &str, case: Case, lock: bool) -> (Outcome, [u32; 3], Db) {
    let dir = fresh(&format!("p24-ex-{name}"));
    let mut l = Live::with_exec(cs_harness::exec::Child::spawn(&exe(), RUN_ID, BUILD, None), &dir, &case);
    if lock {
        let c = rusqlite::Connection::open(dir.join("history.sqlite")).unwrap();
        c.execute_batch("BEGIN IMMEDIATE").unwrap();
        l.holder = Some(c);
    }
    let o = run_case(&mut l, pkg, &case);
    let calls = l.adapter_calls();
    drop(l);
    let db = read_db(&dir, false);
    let _ = std::fs::remove_dir_all(Path::new(&dir));
    (o, calls, db)
}
fn statuses(o: &Outcome, s: &str) -> Vec<&'static str> { o.stages.iter().filter(|x| x.stage == s).map(|x| x.status).collect() }

#[test]
fn p24_events_void_unanswered_grants_previews_and_queued_starts() {
    let mut rows = vec!["场合\t事件\t结束\t阶段\t交出\t适配器调用\t外部动作\t原文记录\t任务行".to_string()];
    for (e, end) in EVENTS {
        // 1. In the start queue: another connection holds the write lock.
        let mut c = Case::new(&format!("q-{}", e.name()), "  a  b  ");
        c.start = StartScript { deadline_ms: 10_000, during_wait: Some((1, e)), ..Default::default() };
        let (o, calls, db) = run_live(&format!("q-{}", e.name()), &trim(), c, true);
        assert_eq!((o.end.as_str(), o.error.as_ref().map(|x| x.phase.as_str())), (end, Some("prepare")), "queue {e:?}");
        assert_eq!((db.records, db.markers, o.counts[1]), (0, 0, Some(0)), "queue {e:?}: nothing written, never released");
        rows.push(format!("排队\t{}\t{}\tprepare\t{:?}\t{:?}\t{:?}\t{}\t{}", e.name(), o.end, o.received, calls, o.effects, db.records, task_str(&db)));

        // 2. While the grant page is open: the user's late "仅本次" counts for nothing.
        let mut c = translate_case(&format!("g-{}", e.name()), Behavior::Answer);
        c.confirm_event = Some(e);
        let (o, calls, db) = run_live(&format!("g-{}", e.name()), &translate_pkg(), c, false);
        assert_eq!(o.end, end, "grant {e:?}");
        assert_eq!(statuses(&o, "grant"), ["shown", "void", "late"], "grant {e:?}");
        assert_eq!((o.received, calls[0], o.counts[4]), ([0, 0], 0, Some(0)), "grant {e:?}: nothing handed over");
        assert!(o.effects.is_empty(), "grant {e:?}: {:?}", o.effects);
        rows.push(format!("授权页\t{}\t{}\tcall\t{:?}\t{:?}\t{:?}\t{}\t{}", e.name(), o.end, o.received, calls, o.effects, db.records, task_str(&db)));

        // 3. While the send preview is open: the old confirm button is void.
        let mut c = Case::new(&format!("p-{}", e.name()), "周报");
        c.mode = RunMode::Real; c.bind = vec!["account".into()]; c.mail = Some(Behavior::Answer);
        c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
        c.previews = vec![PreviewAct::Confirm];
        c.confirm_event = Some(e);
        let (o, calls, db) = run_live(&format!("p-{}", e.name()), &mail(), c, false);
        assert_eq!((o.end.as_str(), o.delivery), (end, "none"), "preview {e:?}");
        assert_eq!(statuses(&o, "preview"), ["shown", "void", "late"], "preview {e:?}");
        assert_eq!((o.received, calls[1], o.counts[4]), ([0, 0], 0, Some(0)), "preview {e:?}");
        assert_eq!(o.effects, ["notSubmitted"], "preview {e:?}: the open request is recorded as not submitted");
        rows.push(format!("发送预览\t{}\t{}\tcall\t{:?}\t{:?}\t{:?}\t{}\t{}", e.name(), o.end, o.received, calls, o.effects, db.records, task_str(&db)));
    }
    if let Ok(d) = std::env::var("CS_P24_OUT") { std::fs::write(format!("{d}/p24-expiry.tsv"), rows.join("\n") + "\n").unwrap(); }
    eprintln!("{}", rows.join("\n"));
}
