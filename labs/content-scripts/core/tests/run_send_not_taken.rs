//! P4 F-11c: a send the adapter proves it did not take ends the call at once.
//!
//! Decision P4-1 (work/DECISIONS.md, protocol errata E-P4-1): when the mail adapter
//! returns NotTaken, can prove it, and no earlier terminal is locked, the host ends the
//! run straight away with the existing SEND_REJECTED (phase call). The row is
//! notSubmitted, nothing is delegated, and the window says "发送未提交", never that the
//! other side refused. A service that clearly refuses a request it was handed keeps the
//! old meaning (row failed, one delegation). Unprovable handovers stay unknown, and an
//! earlier cancel, timeout or revoke keeps its verdict. Tools and translation keep their
//! own rules. All times are the caller's controllable monotonic clock (ms).
use cs_contract::errors::{Code, Phase};
use cs_core::run::*;

const RUN_MS: u64 = 140_000;

fn confirmed_send(at: u64) -> Run {
    let mut r = Run::new(RUN_MS, 0);
    r.call_send(1, "q1", at, true);
    assert!(r.confirm("q1", at + 1_000));
    r
}

#[test]
fn a_proven_not_taken_send_settles_at_once_with_send_rejected() {
    let mut r = confirmed_send(0);
    // The clock stands at 1 s; the run's own deadline (runMs, 140 s) is nowhere near.
    let run_deadline = r.deadline();
    assert!(run_deadline > 100_000, "runMs, not paused by the preview wait, still far off");
    assert!(r.delegate("q1", 1_000, Handover::NotTaken));
    assert!(r.ended(), "settled without advancing the clock to runMs");
    let e = r.end.clone().unwrap().unwrap_err();
    assert_eq!((e.code, e.phase), (Code::SendRejected, Phase::Call));
    assert_eq!((r.delivery, r.delegations), ("none", Some(0)));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted]);
    // Decided at 1 s, long before the run deadline; a later timeout cannot replace it.
    assert!(1_000 < run_deadline, "decided long before the run deadline");
    r.reach_deadline();
    assert_eq!(r.end_str(), "SEND_REJECTED", "a later deadline changes nothing");
}

#[test]
fn a_clear_service_refusal_after_handover_keeps_failed_and_one_delegation() {
    let mut r = confirmed_send(0);
    assert!(r.delegate("q1", 1_000, Handover::Taken));
    r.service_refused("q1", 1_500, false);
    assert_eq!((r.end_str().as_str(), r.delegations), ("SEND_REJECTED", Some(1)));
    assert_eq!(r.effects(), vec![Eff::Failed], "the two reasons differ only by the action state");
}

#[test]
fn an_unprovable_handover_stays_unknown_and_is_never_called_not_submitted() {
    let mut r = confirmed_send(0);
    assert!(r.delegate("q1", 1_000, Handover::ThrewAfterConsume));
    assert_eq!((r.end_str().as_str(), r.delegations), ("EFFECT_UNKNOWN", None));
    assert_eq!(r.effects(), vec![Eff::Unknown]);
    let mut r = confirmed_send(0);
    assert!(r.delegate("q1", 1_000, Handover::Taken));
    r.service_lost("q1", 2_000);
    assert_eq!((r.end_str().as_str(), r.delegations), ("EFFECT_UNKNOWN", Some(1)));
    assert_eq!(r.effects(), vec![Eff::Unknown]);
}

#[test]
fn an_earlier_cancel_timeout_or_revoke_keeps_its_verdict() {
    for (name, first) in [("cancel", 0u8), ("revoke", 1), ("timeout", 2)] {
        let mut r = confirmed_send(0);
        match first {
            0 => r.cancel(1_500),
            1 => r.revoke(1_500),
            _ => { r.reach_deadline(); }
        }
        let before = r.end_str();
        let ignored = r.ignored;
        assert!(!r.delegate("q1", 1_600, Handover::NotTaken), "{name}: no handover after the end");
        assert_eq!(r.end_str(), before, "{name}: the earlier verdict stands");
        assert_eq!((r.delegations, r.ignored), (Some(0), ignored + 1), "{name}");
        assert_eq!(r.effects(), vec![Eff::NotSubmitted], "{name}");
    }
}

#[test]
fn late_receipts_and_repeated_notices_change_nothing() {
    let mut r = confirmed_send(0);
    assert!(r.delegate("q1", 1_000, Handover::NotTaken));
    let ignored = r.ignored;
    assert!(!r.delegate("q1", 1_001, Handover::NotTaken), "a repeated not-taken notice is ignored");
    assert!(!r.delegate("q1", 1_002, Handover::Taken), "never handed over afterwards");
    r.late_receipt("q1", true);
    r.late_receipt("q1", false);
    r.cancel(1_003);
    r.fail(Code::Timeout, RUN_MS + 1);
    assert_eq!((r.end_str().as_str(), r.delegations, r.ignored), ("SEND_REJECTED", Some(0), ignored + 4));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted]);
}

#[test]
fn edit_then_cancel_and_edit_then_not_taken() {
    // Edit the preview, then cancel the new one: CANCELLED, two notSubmitted rows, no handover.
    let mut r = Run::new(RUN_MS, 0);
    r.call_send(1, "q1", 0, true);
    r.edit("q1", "q2", 500);
    r.cancel_preview("q2", 800);
    assert_eq!((r.end_str().as_str(), r.delegations), ("CANCELLED", Some(0)));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted, Eff::NotSubmitted]);
    // Edit, confirm the new preview, the adapter does not take it: SEND_REJECTED at once.
    let mut r = Run::new(RUN_MS, 0);
    r.call_send(1, "q1", 0, true);
    r.edit("q1", "q2", 500);
    assert!(!r.confirm("q1", 600), "the old confirmation is void");
    assert!(r.confirm("q2", 700));
    assert!(r.delegate("q2", 700, Handover::NotTaken));
    assert_eq!((r.end_str().as_str(), r.delegations), ("SEND_REJECTED", Some(0)));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted, Eff::NotSubmitted]);
}

#[test]
fn a_not_taken_send_after_an_accepted_one_keeps_the_first_receipt() {
    let mut r = Run::new(RUN_MS, 0);
    r.call_send(1, "q1", 0, true);
    assert!(r.confirm("q1", 100));
    assert!(r.delegate("q1", 100, Handover::Taken));
    r.accepted("q1", 200);
    r.call_send(2, "q2", 300, true);
    assert!(r.confirm("q2", 400));
    assert!(r.delegate("q2", 400, Handover::NotTaken));
    assert_eq!((r.end_str().as_str(), r.delegations), ("SEND_REJECTED", Some(1)));
    assert_eq!(r.effects(), vec![Eff::Accepted, Eff::NotSubmitted]);
}

#[test]
fn tools_and_translation_keep_their_own_rules() {
    // Tool: the object could not be launched -> DEPENDENCY_MISSING (unchanged).
    let mut r = Run::new(RUN_MS, 0);
    assert!(r.call_tool(1, "t1", 0));
    assert!(r.start_tool("t1", 1, Handover::NotTaken));
    assert_eq!(r.end_str(), "DEPENDENCY_MISSING");
    // Translation: no send branch; the row is notSubmitted and the run is not ended here.
    let mut r = Run::new(RUN_MS, 0);
    assert!(r.call_service(1, "s1", 0));
    assert!(r.delegate("s1", 1, Handover::NotTaken));
    assert_eq!((r.end_str().as_str(), r.delegations), ("running", Some(0)));
    assert_eq!(r.effects(), vec![Eff::NotSubmitted]);
}
