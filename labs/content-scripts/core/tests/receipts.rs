//! P7-05: synthetic adapter receipts against the run ledger (05-core C5 "竞争" row).
//!
//! Three things are kept apart in every case: the public terminal state (`end`, `delivery`,
//! locked at the first terminal decision), the action row (notSubmitted / pending /
//! accepted / failed / unknown) and the count of handovers. The display text that the task
//! window derives from them is pinned by the UI tests (ui/test, SEND_REJECTED and
//! EFFECT_UNKNOWN wording); here each case states which text family it leads to.
//!
//! Cases: NotTaken, taken with no receipt, a clear refusal, a late trusted receipt, a
//! duplicate receipt, a receipt for another request, and cancel racing the handover on
//! both sides.
use cs_contract::errors::Code;
use cs_core::run::{Eff, Handover, Run};

/// A send that has been shown and confirmed, ready to hand over at t=10.
fn confirmed_send() -> Run {
    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, true);
    assert!(r.confirm("q1", 5));
    r
}
fn end(r: &Run) -> (String, &'static str) { (r.end_str(), r.delivery) }

#[test]
fn not_taken_is_send_rejected_with_nothing_handed_over() {
    let mut r = confirmed_send();
    assert!(r.delegate("q1", 10, Handover::NotTaken));
    assert_eq!(end(&r), ("SEND_REJECTED".into(), "none"));
    assert_eq!((r.effects(), r.delegations), (vec![Eff::NotSubmitted], Some(0)));
    // Display family: "发送未提交" (every row notSubmitted), never "对方拒收".
}

#[test]
fn taken_without_a_receipt_is_unknown_and_never_retried() {
    let mut r = confirmed_send();
    assert!(r.delegate("q1", 10, Handover::Taken));
    r.service_lost("q1", 20);
    assert_eq!(end(&r), ("EFFECT_UNKNOWN".into(), "none"));
    assert_eq!((r.effects(), r.delegations), (vec![Eff::Unknown], Some(1)));
    assert!(!r.delegate("q1", 21, Handover::Taken), "no second handover after the end");
    assert_eq!(r.delegations, Some(1));
}

#[test]
fn a_clear_refusal_is_failed_and_ends_the_send() {
    let mut r = confirmed_send();
    assert!(r.delegate("q1", 10, Handover::Taken));
    r.service_refused("q1", 20, false);
    assert_eq!(end(&r), ("SEND_REJECTED".into(), "none"));
    assert_eq!((r.effects(), r.delegations), (vec![Eff::Failed], Some(1)));
    // Display family: "邮件服务拒收了已提交的发送" (a failed row after handover).
}

#[test]
fn a_late_trusted_receipt_corrects_only_the_row() {
    for accepted in [true, false] {
        let mut r = confirmed_send();
        assert!(r.delegate("q1", 10, Handover::Taken));
        r.service_lost("q1", 20);
        let before = (end(&r), r.delegations, r.prompts);
        r.late_receipt("q1", accepted);
        assert_eq!(r.effects(), vec![if accepted { Eff::Accepted } else { Eff::Failed }]);
        assert_eq!((end(&r), r.delegations, r.prompts), before, "end, delivery and counts are unchanged; nothing is delivered or woken");
    }
}

#[test]
fn a_duplicate_or_foreign_receipt_changes_nothing() {
    let mut r = confirmed_send();
    assert!(r.delegate("q1", 10, Handover::Taken));
    r.service_lost("q1", 20);
    r.late_receipt("q1", true);
    let ignored = r.ignored;
    // The same receipt again, then a contradicting one: the definite row stays.
    r.late_receipt("q1", true);
    r.late_receipt("q1", false);
    assert_eq!((r.effects(), r.ignored), (vec![Eff::Accepted], ignored + 2));
    // A receipt for a request this run never made.
    r.late_receipt("q9", true);
    assert_eq!((r.effects(), r.ignored), (vec![Eff::Accepted], ignored + 3));
    // While the call is live, an acceptance for another request is ignored too.
    let mut r = confirmed_send();
    assert!(r.delegate("q1", 10, Handover::Taken));
    r.accepted("q2", 11);
    assert_eq!((r.effects(), r.ended()), (vec![Eff::Pending], false));
    // And a late receipt never touches a row that is not unknown.
    let mut r = confirmed_send();
    r.late_receipt("q1", true);
    assert_eq!(r.effects(), vec![Eff::Prepared]);
}

#[test]
fn cancel_before_the_handover_hands_over_nothing() {
    let mut r = confirmed_send();
    r.cancel(9);
    assert!(!r.delegate("q1", 10, Handover::Taken), "the permission was revoked with the cancel");
    assert_eq!(end(&r), ("CANCELLED".into(), "none"));
    assert_eq!((r.effects(), r.delegations), (vec![Eff::NotSubmitted], Some(0)));
    r.late_receipt("q1", true);
    assert_eq!(r.effects(), vec![Eff::NotSubmitted], "no receipt can make an unsent row sent");
}

#[test]
fn cancel_after_the_handover_keeps_the_fact_and_leaves_it_unknown() {
    let mut r = confirmed_send();
    assert!(r.delegate("q1", 10, Handover::Taken));
    r.cancel(11);
    assert_eq!(end(&r), ("CANCELLED".into(), "none"));
    assert_eq!((r.effects(), r.delegations), (vec![Eff::Unknown], Some(1)), "a cancel never pretends the send did not happen");
    // The service's acceptance arrives after the cancel: as a live event it is ignored...
    r.accepted("q1", 12);
    assert_eq!(r.effects(), vec![Eff::Unknown]);
    // ...and as trusted late evidence it corrects the row, not the end.
    r.late_receipt("q1", true);
    assert_eq!((end(&r), r.effects()), (("CANCELLED".into(), "none"), vec![Eff::Accepted]));
    // Display family: "已取消。取消不会撤回已提交的动作。" plus the row "已提交".
}

#[test]
fn acceptance_that_won_before_the_cancel_stays_accepted() {
    let mut r = confirmed_send();
    assert!(r.delegate("q1", 10, Handover::Taken));
    r.accepted("q1", 11);
    r.cancel(12);
    assert_eq!(end(&r), ("CANCELLED".into(), "none"));
    assert_eq!((r.effects(), r.delegations), (vec![Eff::Accepted], Some(1)));
}

#[test]
fn a_handover_that_threw_after_consuming_is_uncountable() {
    let mut r = confirmed_send();
    assert!(r.delegate("q1", 10, Handover::ThrewAfterConsume));
    assert_eq!(end(&r), ("EFFECT_UNKNOWN".into(), "none"));
    assert_eq!((r.effects(), r.delegations), (vec![Eff::Unknown], None), "the count is unknown, not zero and not one");
    let _ = Code::EffectUnknown;
}
