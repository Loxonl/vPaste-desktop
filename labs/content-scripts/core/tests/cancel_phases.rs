//! Phase 2 D3: a cancel at every phase of one run, on the run ledger alone (no engine, no
//! clock but the explicit millisecond arguments: a fake clock). C5: cancel stops what follows,
//! is never a rollback, and a terminal already locked stays.
use cs_contract::errors::{Code, Phase, WireError};
use cs_core::run::{Eff, Handover, Run};

fn err(r: &Run) -> Option<WireError> { match &r.end { Some(Err(e)) => Some(*e), _ => None } }

#[test]
fn cancel_while_the_send_waits_in_the_queue() {
    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, false); // registered, not yet shown (another confirmation is in front)
    r.cancel(5);
    assert_eq!(err(&r), Some(WireError::new(Code::Cancelled, Phase::Call)));
    assert_eq!((r.effects(), r.prompts, r.delegations), (vec![Eff::NotSubmitted], 0, Some(0)));
    r.show("q1", 6);
    assert_eq!(r.prompts, 0, "a cancelled queue entry is never shown later");
}

#[test]
fn cancel_while_the_confirmation_is_shown() {
    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, true);
    r.cancel(5);
    assert_eq!((r.end_str().as_str(), r.effects(), r.prompts, r.delegations), ("CANCELLED", vec![Eff::NotSubmitted], 1, Some(0)));
    assert!(!r.confirm("q1", 6), "a late confirm hands nothing over");
    assert!(!r.delegate("q1", 7, Handover::Taken));
}

#[test]
fn cancel_while_the_script_computes() {
    let mut r = Run::new(10_000, 0);
    r.cancel(40);
    assert_eq!(err(&r), Some(WireError::new(Code::Cancelled, Phase::Run)));
    assert_eq!(r.delivery, "none");
    r.result(true, "copied", 41);
    assert_eq!((r.end_str().as_str(), r.delivery), ("CANCELLED", "none"), "a late result changes nothing");
}

#[test]
fn cancel_while_waiting_for_an_answer() {
    let mut r = Run::new(10_000, 0);
    r.call_form(1, 1);
    r.cancel(30);
    assert_eq!(err(&r), Some(WireError::new(Code::Cancelled, Phase::Call)));
    assert!(!r.answer_form(1, 31), "a late answer is dropped");
}

#[test]
fn cancel_after_the_handover_is_not_a_rollback() {
    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, true);
    assert!(r.confirm("q1", 2));
    assert!(r.delegate("q1", 3, Handover::Taken));
    r.cancel(4);
    assert_eq!((r.end_str().as_str(), r.effects(), r.delegations), ("CANCELLED", vec![Eff::Unknown], Some(1)),
        "the handed-over send is shown as unknown, not as undone");
    r.late_receipt("q1", true);
    assert_eq!((r.end_str().as_str(), r.effects()), ("CANCELLED", vec![Eff::Accepted]),
        "a late receipt corrects the row's record, never the locked end");
}

/// Renamed in P3-06 (review F-15; was `cancel_while_delivering_keeps_the_locked_result`):
/// `result` locks OK before the cancel arrives, so this is a cancel after the result, not
/// during delivery. Cancel during delivery is the wire test
/// `c3_delivering_lost_contact_is_disconnected_in_deliver`.
#[test]
fn a_cancel_after_the_result_keeps_the_locked_result() {
    let mut r = Run::new(10_000, 0);
    r.result(true, "copied", 10);
    r.cancel(11);
    assert_eq!((r.end_str().as_str(), r.delivery), ("OK", "copied"), "the first terminal is locked; the write-back is the host's own step");
}
