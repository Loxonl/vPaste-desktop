//! Work order 33: the run ledger's online-service rows. A grant asked inside a call does
//! not accept the call twice; a translate refusal settles the call for the script, a send
//! refusal ends the run; lost contact after a handover is EFFECT_UNKNOWN; a simulation
//! accepts or refuses without counting a handover.
use cs_contract::errors::{Code, Phase};
use cs_core::run::{Eff, Handover, Run};

#[test]
fn a_grant_inside_the_call_then_one_handover() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_local(1, 1));
    r.consent_wait(1, 2);
    assert!(r.consent_given(1, 50));
    assert!(r.call_service(1, "q1", 51), "the outstanding call is not accepted twice");
    assert!(r.delegate("q1", 52, Handover::Taken));
    assert!(!r.delegate("q1", 53, Handover::Taken), "one handover per request");
    r.accepted("q1", 54);
    assert_eq!((r.effects(), r.delegations, r.ended()), (vec![Eff::Accepted], Some(1), false));
    r.result(true, "replaced", 55);
    assert_eq!(r.end_str(), "OK");
}

#[test]
fn a_translate_refusal_is_catchable_and_a_send_refusal_is_not() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_service(1, "q1", 1));
    assert!(r.delegate("q1", 2, Handover::Taken));
    r.service_refused("q1", 3, true);
    assert_eq!((r.effects(), r.ended()), (vec![Eff::Failed], false));
    r.result(true, "panel", 4);
    assert_eq!(r.end_str(), "OK", "the script caught SERVICE_FAILED and returned");

    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, true);
    assert!(r.confirm("q1", 2));
    assert!(r.delegate("q1", 3, Handover::Taken));
    r.service_refused("q1", 4, false);
    assert_eq!((r.end_str().as_str(), r.effects()), ("SEND_REJECTED", vec![Eff::Failed]));
}

#[test]
fn lost_contact_after_a_handover_is_effect_unknown() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_service(1, "q1", 1));
    r.service_lost("q1", 2);
    assert_eq!(r.ignored, 1, "nothing was handed over yet: not unknown");
    assert!(!r.ended());
    assert!(r.delegate("q1", 3, Handover::Taken));
    r.service_lost("q1", 4);
    assert_eq!((r.end_str().as_str(), r.effects()), ("EFFECT_UNKNOWN", vec![Eff::Unknown]));
}

#[test]
fn refusing_a_preview_is_permission_denied_and_closing_is_cancelled() {
    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, true);
    r.deny_preview("q1", 2);
    assert_eq!((r.end_str().as_str(), r.end.unwrap().unwrap_err().phase, r.effects()), ("PERMISSION_DENIED", Phase::Call, vec![Eff::NotSubmitted]));
    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, true);
    r.cancel_preview("q1", 2);
    assert_eq!((r.end_str().as_str(), r.prompts, r.delegations), ("CANCELLED", 1, Some(0)));
}

#[test]
fn a_simulation_counts_no_handover() {
    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, true);
    assert!(!r.simulated_accept("q1", 2), "not before the user confirms");
    assert!(r.confirm("q1", 3));
    assert!(r.simulated_accept("q1", 4));
    assert_eq!((r.effects(), r.delegations, r.prompts), (vec![Eff::Accepted], Some(0), 1));
    let mut r = Run::new(10_000, 0);
    assert!(r.call_service(1, "q1", 1));
    r.simulated_refuse("q1", 2, true);
    assert_eq!((r.effects(), r.ended()), (vec![Eff::Failed], false));
    let mut r = Run::new(10_000, 0);
    r.call_send(1, "q1", 1, true);
    assert!(r.confirm("q1", 2));
    r.simulated_refuse("q1", 3, false);
    assert_eq!((r.end_str().as_str(), r.delegations), ("SEND_REJECTED", Some(0)));
}

#[test]
fn an_uncaught_service_failure_keeps_its_call_phase() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_service(1, "q1", 1));
    assert!(r.delegate("q1", 2, Handover::Taken));
    r.service_refused("q1", 3, true);
    r.fail_in(Code::ServiceFailed, Phase::Call, 4);
    let e = r.end.unwrap().unwrap_err();
    assert_eq!((e.code, e.phase), (Code::ServiceFailed, Phase::Call));
    assert_eq!(r.effects(), vec![Eff::Failed], "a failed row stays failed");
}

#[test]
fn service_cannot_skip_consent_or_register_twice() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_local(1, 1));
    r.consent_wait(1, 2);
    assert!(!r.call_service(1, "q1", 3));
    assert!(!r.delegate("q1", 4, Handover::Taken));
    assert!(r.consent_given(1, 5));
    assert!(r.call_service(1, "q1", 6));
    assert!(r.delegate("q1", 7, Handover::Taken));
    assert!(!r.call_service(1, "q2", 8));
    assert_eq!(r.effects(), vec![Eff::Pending]);
}

#[test]
fn replay_cannot_create_another_handover() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_service(1, "q1", 1));
    let replay = r.call_service(1, "q1", 2);
    assert!(r.delegate("q1", 3, Handover::Taken));
    assert!(!r.delegate("q1", 4, Handover::Taken));
    assert!(!replay);
    r.accepted("q1", 5);
    assert!(!r.call_service(2, "q1", 6));
    assert!(r.call_service(2, "q2", 7));
}

#[test]
fn another_sequence_during_consent_is_still_a_protocol_error() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_local(1, 1));
    r.consent_wait(1, 2);
    assert!(!r.call_service(2, "q2", 3));
    assert_eq!(r.end_str(), "PROTOCOL_ERROR");
}
