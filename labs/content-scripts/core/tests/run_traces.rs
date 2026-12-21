//! Work order 23: the run ledger driven by the V3 mail/queue traces.
//! reads/starts/saved come from 20-22 and are fixed at 1/1/1 for these traces; this test
//! checks prompts, delegations, end, delivery and the per-action effects.
use cs_contract::json::Json;
use cs_contract::errors::{Code, Phase, WireError};
use cs_core::run::*;
use cs_fixtures::*;

const RUN_MS: u64 = 140_000;

fn eff_name(e: Eff) -> &'static str {
    match e { Eff::Accepted => "accepted", Eff::NotSubmitted => "notSubmitted", Eff::Unknown => "unknown", Eff::Failed => "failed", Eff::Pending => "pending", Eff::Prepared => "prepared" }
}

/// Interpret one trace's events for example.mail (ask → send) or pair (send, send).
fn interpret(script: &str, events: &[String]) -> Run { interpret_with(script, events, RUN_MS) }
fn interpret_with(script: &str, events: &[String], run_ms: u64) -> Run {
    let mut now = 0u64;
    let mut r = Run::new(run_ms, now);
    let mut seq = 0i64;
    let mut req_n = 0u32;
    let mut cur_req = String::new();
    fn new_send(r: &mut Run, now: u64, show: bool, seq: &mut i64, cur: &mut String, n: &mut u32) {
        *seq += 1; *n += 1; *cur = format!("q{n}");
        r.call_send(*seq, cur, now, show);
    }
    let at = |e: &str| -> Option<u64> { e.split_once('@').map(|(_, t)| (t.parse::<f64>().unwrap() * 1000.0) as u64) };
    let queued = events.iter().any(|e| e.starts_with("enqueue"));
    // example.mail opens with an ask form; pair sends straight away.
    if script == "pair" { new_send(&mut r, now, true, &mut seq, &mut cur_req, &mut req_n); }
    else { seq += 1; r.call_form(seq, now); }
    for e in events {
        if let Some(t) = at(e) { now = t; }
        let name = e.split('@').next().unwrap();
        match name {
            "read" | "start" | "resultList" => {}
            // With a queue the send is registered at enqueue time instead.
            "draft" => { r.answer_form(seq, now); if !queued { new_send(&mut r, now, true, &mut seq, &mut cur_req, &mut req_n); } }
            "askPending" | "hide" => r.hide(now),
            "enqueue" => {
                // The draft was answered at 0; the preview is registered (queued) now but shown later.
                new_send(&mut r, now, false, &mut seq, &mut cur_req, &mut req_n);
            }
            "show" | "reopen" => r.show(&cur_req.clone(), now),
            "confirm" => { r.confirm(&cur_req.clone(), now); }
            "delegate" => { r.delegate(&cur_req.clone(), now, Handover::Taken); }
            "consume" | "previewPending" => {}
            "handoffThrows" => { r.delegate(&cur_req.clone(), now, Handover::ThrewAfterConsume); }
            "cannotConfirm" => {}
            "accept" => {
                r.accepted(&cur_req.clone(), now);
                if script == "pair" && r.actions.len() == 1 { new_send(&mut r, now, true, &mut seq, &mut cur_req, &mut req_n); }
            }
            "click" => {
                let q = cur_req.clone();
                if r.confirm(&q, now) && r.delegate(&q, now, Handover::Taken) { r.accepted(&q, now); r.result(true, "receipt", now); }
            }
            "returnReceipt" => r.result(true, "receipt", now),
            "deadline" => { if at(e).is_none() { now = r.reach_deadline(); } else { r.hide(now); } }
            "verifiedLateAccept" => r.late_receipt(&cur_req.clone(), true),
            "lateAnswer" => { r.answer_form(seq, now + 1); }
            "lateJs" => r.result(true, "receipt", now),
            "lateDelegateBlocked" => { assert!(!r.delegate(&cur_req.clone(), now, Handover::Taken)); }
            "lateConfirm" => { r.confirm(&cur_req.clone(), now); }
            "cancel" => r.cancel(now),
            "cancelPreview" => r.cancel_preview(&cur_req.clone(), now),
            "revoke" => r.revoke(now),
            "inject:earlyReturn" => r.result(true, "receipt", now),
            "inject:panel" => r.result(false, "panel", now),
            "staleConfirm:q1" => { assert!(!r.confirm("q1", now), "stale preview cannot be confirmed"); }
            "confirm:q2" => { r.confirm("q2", now); }
            "edit:q1>q2" => { req_n += 1; cur_req = "q2".into(); r.edit("q1", "q2", now); }
            other => panic!("unhandled event {other}"),
        }
    }
    r
}

fn check(id: &str) -> Run {
    let traces = load_vectors(&design_dir()).traces;
    let t = find(&traces, id);
    let script = t.get("initial").unwrap().get("script").and_then(Json::as_str).unwrap();
    let events: Vec<String> = t.get("events").unwrap().as_arr().unwrap().iter().map(|e| e.as_str().unwrap().to_string()).collect();
    let r = interpret(script, &events);
    let exp = t.get("expect").unwrap();
    let counts = exp.get("counts").unwrap().as_arr().unwrap();
    assert_eq!(Json::Int(r.prompts as i64), counts[3], "{id}: prompts");
    assert_eq!(r.delegations.map(|d| Json::Int(d as i64)).unwrap_or(Json::Null), counts[4], "{id}: delegations");
    assert_eq!(r.end_str(), exp.get("end").and_then(Json::as_str).unwrap(), "{id}: end");
    assert_eq!(r.delivery, exp.get("delivery").and_then(Json::as_str).unwrap(), "{id}: delivery");
    let effects: Vec<&str> = exp.get("effects").unwrap().as_arr().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
    assert_eq!(r.effects().into_iter().map(eff_name).collect::<Vec<_>>(), effects, "{id}: effects");
    r
}

#[test] fn mail_invalid() { check("mail-invalid"); }
#[test] fn mail_cancel2() { check("mail-cancel2"); }
#[test] fn mail_unknown2() { check("mail-unknown2"); }
#[test] fn mail_reconfirm() { let r = check("mail-reconfirm"); assert!(r.ignored >= 1); }
#[test] fn mail_early() { check("mail-early"); }
#[test] fn mail_preview_early() { check("mail-preview-early"); }
#[test] fn cancel_after_start() { check("cancel-after-start"); }
#[test] fn revoke_after() { let r = check("revoke-after"); assert!(r.ignored >= 1, "late JS dropped"); }
#[test] fn hidden_wait() { let r = check("hidden-wait"); assert!(r.ignored >= 1, "late answer dropped"); }
#[test] fn late_receipt() { check("late-receipt"); }
#[test] fn handoff_unknown() { check("handoff-unknown"); }
#[test] fn queue_120() { check("queue-120"); }
/// r1 errata (15, "r1 勘误版补充对照", row 1): queue-120 with only 5000 ms of run budget
/// left when 乙 is queued. The form is answered at 0 and 乙 is queued at 1 s, so 1000 ms of
/// run time is used by then; a 6000 ms budget leaves exactly 5000 ms.
#[test]
fn errata_queue_wait_pauses_run_budget() {
    let traces = load_vectors(&design_dir()).traces;
    let events: Vec<String> = find(&traces, "queue-120").get("events").unwrap().as_arr().unwrap().iter().map(|e| e.as_str().unwrap().to_string()).collect();
    let upto = events.iter().position(|e| e.starts_with("enqueue")).unwrap() + 1;
    let queued = interpret_with("example.mail", &events[..upto], 6_000);
    assert_eq!(queued.deadline(), 121_000, "confirmation deadline is 120 s after enqueue, untouched by the 5000 ms left");
    let r = interpret_with("example.mail", &events, 6_000);
    assert_eq!((r.end_str().as_str(), r.delivery, r.delegations), ("OK", "receipt", Some(1)));
    assert_eq!(r.effects(), vec![Eff::Accepted]);
    errata_evidence("queue-budget-5000", &r);
}

/// With $CS_EVIDENCE_DIR set, record the measured snapshot (prefix 60).
fn errata_evidence(name: &str, r: &Run) {
    if let Some(d) = std::env::var_os("CS_EVIDENCE_DIR") {
        let effects: Vec<&str> = r.effects().into_iter().map(eff_name).collect();
        let line = format!("{name}\t{}\t{}\t{}\t{:?}\n", r.end_str(), r.delivery, r.delegations.map(|d| d.to_string()).unwrap_or("null".into()), effects);
        std::fs::write(std::path::Path::new(&d).join(format!("60-errata-{name}.tsv")), line).unwrap();
    }
}

#[test] fn queue_121() { check("queue-121"); }
#[test] fn queue_122() { check("queue-122"); }
#[test] fn queue_reopen() { check("queue-reopen"); }
#[test] fn queue_hidden() { check("queue-hidden"); }

#[test]
fn second_call_while_pending_stops_with_protocol_error() {
    let mut r = Run::new(RUN_MS, 0);
    r.call_send(1, "q1", 0, true);
    r.call_form(2, 1);
    assert_eq!(r.end_str(), "PROTOCOL_ERROR");
    assert_eq!(r.effects(), vec![Eff::NotSubmitted]);
}

#[test]
fn run_ms_pauses_while_waiting_for_the_user() {
    let mut r = Run::new(10_000, 0);
    r.call_form(1, 4_000);            // 4 s of run time used
    assert!(r.answer_form(1, 100_000)); // 96 s waiting does not count
    assert_eq!(r.deadline(), 106_000);
    r.result(true, "panel", 105_999);
    assert_eq!(r.end_str(), "OK");
    let mut r = Run::new(10_000, 0);
    r.call_form(1, 4_000);
    r.answer_form(1, 100_000);
    r.result(true, "panel", 106_000); // deadline first, even if the result arrives at that instant
    assert_eq!(r.end_str(), "TIMEOUT");
}

#[test]
fn end_and_delivery_lock_once() {
    let mut r = Run::new(RUN_MS, 0);
    r.result(true, "copied", 1);
    r.cancel(2);
    r.revoke(3);
    assert_eq!((r.end_str().as_str(), r.delivery), ("OK", "copied"));
    // A late receipt cannot touch a definite row.
    r.late_receipt("nothing", true);
    assert_eq!(r.ignored, 1);
}

/// V4 "edit-clock": preview at 1 (deadline 121), the edit form opened at 120 has its own
/// deadline 240, the new preview submitted at 122 has 242. The old confirm at 123 is void.
fn edit_clock(confirm_at: u64) -> Run {
    let mut r = Run::new(RUN_MS, 0);
    r.call_form(1, 0);
    assert!(r.answer_form(1, 0));
    r.call_send(2, "q1", 1_000, true);
    assert_eq!(r.deadline(), 121_000);
    assert!(r.begin_edit("q1", 120_000));
    assert_eq!(r.deadline(), 240_000, "the edit form is timed from its own registration");
    assert!(r.submit_edit("q2", 122_000));
    assert_eq!(r.deadline(), 242_000, "the new preview is timed from its own registration");
    assert!(!r.confirm("q1", 123_000), "the old preview cannot be confirmed");
    if r.confirm("q2", confirm_at) && r.delegate("q2", confirm_at, Handover::Taken) {
        r.accepted("q2", confirm_at);
        r.result(true, "receipt", confirm_at);
    }
    r
}

#[test]
fn v4_edit_clock() {
    let v = find(&load_vectors(&design_dir()).boundaries, "edit-clock").clone();
    let secs = |k: &str| v.get(k).unwrap().as_arr().unwrap().iter().map(|j| j.as_int().unwrap() as u64).collect::<Vec<_>>();
    assert_eq!(secs("deadlines"), [121, 240, 242]);
    let strs = |j: &Json, k: &str| j.get(k).unwrap().as_arr().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect::<Vec<_>>();
    let r = edit_clock(241_000);
    assert_eq!((r.end_str(), r.delivery, r.delegations), (v.get("end").and_then(Json::as_str).unwrap().to_string(), v.get("delivery").and_then(Json::as_str).unwrap(), Some(v.get("delegations").and_then(Json::as_int).unwrap() as u32)));
    assert_eq!(r.effects().into_iter().map(eff_name).collect::<Vec<_>>(), strs(&v, "effects"));
    let late = v.get("at242").unwrap();
    let r = edit_clock(242_000);
    assert_eq!((r.end_str(), r.delivery, r.delegations), (late.get("end").and_then(Json::as_str).unwrap().to_string(), late.get("delivery").and_then(Json::as_str).unwrap(), Some(late.get("delegations").and_then(Json::as_int).unwrap() as u32)));
    assert_eq!(r.effects().into_iter().map(eff_name).collect::<Vec<_>>(), strs(late, "effects"));
}

/// Review P2-D6 F-06: late evidence (C5, Q3) may only settle an `unknown` row. A receipt,
/// either way, for an accepted, failed or not-submitted row changes nothing and is counted
/// as ignored; the same receipt for an unknown row settles it.
#[test]
fn a_late_receipt_never_touches_a_definite_row() {
    // accepted
    let mut r = Run::new(RUN_MS, 0);
    assert!(r.call_service(1, "acc", 0));
    assert!(r.delegate("acc", 1, Handover::Taken));
    r.accepted("acc", 2);
    r.result(true, "panel", 3);
    // failed (a caught translate refusal)
    let mut f = Run::new(RUN_MS, 0);
    assert!(f.call_service(1, "fail", 0));
    assert!(f.delegate("fail", 1, Handover::Taken));
    f.service_refused("fail", 2, true);
    f.result(true, "panel", 3);
    // not submitted (preview closed)
    let mut n = Run::new(RUN_MS, 0);
    n.call_send(1, "ns", 0, true);
    n.cancel_preview("ns", 1);
    for (run, req, want) in [(&mut r, "acc", Eff::Accepted), (&mut f, "fail", Eff::Failed), (&mut n, "ns", Eff::NotSubmitted)] {
        assert_eq!(run.effects(), vec![want]);
        let before = run.ignored;
        run.late_receipt(req, true);
        run.late_receipt(req, false);
        assert_eq!(run.effects(), vec![want], "{req}: a definite row stays as it was");
        assert_eq!(run.ignored, before + 2, "{req}: both receipts are ignored");
    }
    // positive control: an unknown row is settled once, then stays definite
    let mut u = Run::new(RUN_MS, 0);
    assert!(u.call_service(1, "unk", 0));
    assert!(u.delegate("unk", 1, Handover::Taken));
    u.service_lost("unk", 2);
    assert_eq!(u.effects(), vec![Eff::Unknown]);
    u.late_receipt("unk", false);
    assert_eq!(u.effects(), vec![Eff::Failed]);
    u.late_receipt("unk", true);
    assert_eq!(u.effects(), vec![Eff::Failed], "settled rows are definite from then on");
}

/// Review F-01: an executor-reported failure keeps the phase it was reported in, and the
/// ledger refuses (in debug builds) to invent a phase that Q4 does not allow for the code.
#[test]
fn an_executor_failure_keeps_its_reported_phase() {
    let mut r = Run::new(10_000, 0);
    r.fail_in(Code::ArgInvalid, Phase::Call, 1);
    assert_eq!(r.end, Some(Err(WireError::new(Code::ArgInvalid, Phase::Call))));
    let mut r = Run::new(10_000, 0);
    r.fail_in(Code::LimitExceeded, Phase::Call, 1);
    assert_eq!(r.end, Some(Err(WireError::new(Code::LimitExceeded, Phase::Call))));
    // The first terminal stays locked.
    r.fail_in(Code::ScriptError, Phase::Run, 2);
    assert_eq!(r.end, Some(Err(WireError::new(Code::LimitExceeded, Phase::Call))));
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "use fail_in")]
fn a_code_illegal_in_the_derived_phase_is_refused() {
    let mut r = Run::new(10_000, 0);
    r.fail(Code::ArgInvalid, 1); // no call outstanding: `run` does not allow ARG_INVALID
}

/// Review P2-D6 F-11 (P3-06), part one. C5 "普通回答、返回编辑": an explicit cancel of
/// this step ends the run CANCELLED. While the edit form is open the step is still the
/// same send (same seq), so cancelling the form must end the run, not be ignored, and
/// nothing may be handed over afterwards: a late confirm of either request is void.
#[test]
fn cancelling_the_edit_form_ends_the_run_with_nothing_handed_over() {
    let mut r = Run::new(RUN_MS, 0);
    r.call_send(1, "q1", 0, true);
    assert!(r.begin_edit("q1", 1_000));
    r.cancel_preview("q1", 2_000);
    assert_eq!((r.end_str(), r.delivery, r.delegations), ("CANCELLED".to_string(), "none", Some(0)));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted]);
    let before = r.ignored;
    assert!(!r.confirm("q1", 3_000), "a late confirm of the old preview is void");
    assert!(!r.delegate("q1", 3_000, Handover::Taken), "and cannot be handed over");
    assert!(!r.submit_edit("q2", 3_000), "the form cannot be submitted after the cancel");
    assert_eq!(r.delegations, Some(0));
    assert_eq!(r.ignored, before + 3);
    // a cancel naming some other request is still ignored and the form stays open
    let mut o = Run::new(RUN_MS, 0);
    o.call_send(1, "q1", 0, true);
    assert!(o.begin_edit("q1", 1_000));
    o.cancel_preview("other", 2_000);
    assert_eq!(o.end_str(), "running");
    assert!(o.submit_edit("q2", 3_000));
}

/// Review P2-D6 F-11 (P3-06), part two: after an edit the old confirmation is void and a
/// late confirm of the old request never reaches the service; only the new preview, once
/// confirmed, is handed over, exactly once.
#[test]
fn a_late_confirm_of_the_edited_request_is_never_delegated() {
    let mut r = Run::new(RUN_MS, 0);
    r.call_send(1, "q1", 0, true);
    assert!(r.begin_edit("q1", 1_000));
    assert!(r.submit_edit("q2", 2_000));
    assert!(!r.confirm("q1", 3_000));
    assert!(!r.delegate("q1", 3_000, Handover::Taken));
    assert!(r.confirm("q2", 4_000));
    assert!(r.delegate("q2", 4_000, Handover::Taken));
    assert!(!r.delegate("q2", 4_000, Handover::Taken), "one handover per confirmation");
    r.accepted("q2", 5_000);
    r.result(true, "receipt", 6_000);
    assert_eq!((r.end_str(), r.delegations), ("OK".to_string(), Some(1)));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted, Eff::Accepted]);
}

/// Review P2-D6 F-11 (P3-06), part three. P3 pinned this as "call stays outstanding, run
/// ends on runMs as TIMEOUT" because the design named no end code. P4 decision P4-1
/// (errata E-P4-1, F-11c) gives it one: a send the adapter provably did not take ends the
/// call at once with the existing SEND_REJECTED (phase call), row notSubmitted, zero
/// handovers. Changed expectation, reason: the owner's phase-4 instruction §2. Still
/// nothing is retried and a late receipt changes nothing.
#[test]
fn a_send_the_adapter_did_not_take_is_not_submitted_and_never_retried() {
    let mut r = Run::new(RUN_MS, 0);
    r.call_send(1, "q1", 0, true);
    assert!(r.confirm("q1", 1_000));
    assert!(r.delegate("q1", 1_000, Handover::NotTaken));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted]);
    assert_eq!((r.end_str(), r.delivery, r.delegations), ("SEND_REJECTED".to_string(), "none", Some(0)));
    assert!(!r.delegate("q1", 2_000, Handover::Taken), "a not-taken row is not handed over again");
    r.late_receipt("q1", true);
    assert_eq!(r.effects(), vec![Eff::NotSubmitted]);
    r.cancel(RUN_MS + 1_000);
    assert_eq!((r.end_str(), r.delivery, r.delegations), ("SEND_REJECTED".to_string(), "none", Some(0)));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted]);
}
