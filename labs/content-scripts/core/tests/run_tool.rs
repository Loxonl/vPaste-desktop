//! Work order 34: the run ledger's tool rows. One start per call; a non-zero exit with
//! valid streams is an ordinary reply and a failed row; a decoding or limit failure ends
//! the call phase with no reply; exit 0 without readable output, a crash, lost contact or
//! a deadline after the start never become a success.
use cs_contract::errors::{Code, Phase, WireError};
use cs_core::run::{Eff, Handover, Run};

fn err(r: &Run) -> WireError { r.end.clone().unwrap().unwrap_err() }

#[test]
fn exit_one_is_an_ordinary_reply_and_a_failed_row() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_tool(1, "t1", 1));
    assert!(r.start_tool("t1", 2, Handover::Taken));
    assert!(!r.start_tool("t1", 3, Handover::Taken), "one start per call");
    assert!(r.tool_exited("t1", false, 4));
    assert_eq!((r.effects(), r.tool_starts, r.delegations, r.ended()), (vec![Eff::Failed], Some(1), Some(0), false));
    r.result(true, "panel", 5);
    assert_eq!((r.end_str().as_str(), r.delivery), ("OK", "panel"));
}

#[test]
fn exit_zero_is_accepted_but_counts_no_service_delegation() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_tool(1, "t1", 1));
    assert!(r.start_tool("t1", 2, Handover::Taken));
    assert!(r.tool_exited("t1", true, 3));
    assert_eq!((r.effects(), r.tool_starts, r.delegations), (vec![Eff::Accepted], Some(1), Some(0)));
}

#[test]
fn undecodable_output_ends_the_call_with_no_reply() {
    for (code, exit_zero, eff) in [(Code::ToolFailed, Some(false), Eff::Failed), (Code::ToolFailed, Some(true), Eff::Unknown),
        (Code::LimitExceeded, Some(false), Eff::Failed), (Code::ToolFailed, None, Eff::Unknown)] {
        let mut r = Run::new(10_000, 0);
        assert!(r.call_tool(1, "t1", 1));
        assert!(r.start_tool("t1", 2, Handover::Taken));
        r.tool_broken("t1", code, exit_zero, 3);
        assert_eq!((err(&r), r.delivery, r.effects()), (WireError::new(code, Phase::Call), "none", vec![eff]));
        assert!(!r.tool_exited("t1", true, 4), "nothing after the end");
    }
}

#[test]
fn a_tool_that_could_not_launch_started_nothing() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_tool(1, "t1", 1));
    assert!(r.start_tool("t1", 2, Handover::NotTaken));
    assert_eq!((err(&r), r.effects(), r.tool_starts), (WireError::new(Code::DependencyMissing, Phase::Call), vec![Eff::NotSubmitted], Some(0)));
}

#[test]
fn lost_or_late_after_the_start_is_unknown() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_tool(1, "t1", 1));
    assert!(r.start_tool("t1", 2, Handover::Taken));
    r.service_lost("t1", 3);
    assert_eq!((err(&r).code, r.effects()), (Code::EffectUnknown, vec![Eff::Unknown]));

    let mut r = Run::new(10_000, 0);
    assert!(r.call_tool(1, "t1", 1));
    assert!(r.start_tool("t1", 2, Handover::Taken));
    r.reach_deadline();
    assert_eq!((err(&r), r.effects(), r.tool_starts), (WireError::new(Code::Timeout, Phase::Call), vec![Eff::Unknown], Some(1)));
    // No retry removes the doubt: a late exit is dropped, the row stays unknown.
    assert!(!r.tool_exited("t1", true, 20_000));
    assert_eq!(r.effects(), vec![Eff::Unknown]);

    let mut r = Run::new(10_000, 0);
    assert!(r.call_tool(1, "t1", 1));
    assert!(r.start_tool("t1", 2, Handover::ThrewAfterConsume));
    assert_eq!((err(&r).code, r.tool_starts), (Code::EffectUnknown, None));
}

#[test]
fn a_second_call_while_the_tool_runs_is_a_protocol_error() {
    let mut r = Run::new(10_000, 0);
    assert!(r.call_tool(1, "t1", 1));
    assert!(r.start_tool("t1", 2, Handover::Taken));
    assert!(!r.call_tool(2, "t2", 3));
    assert_eq!((err(&r).code, r.effects()), (Code::ProtocolError, vec![Eff::Unknown]));
}
