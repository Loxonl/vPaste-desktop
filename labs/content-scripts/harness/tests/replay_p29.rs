//! P29 X-P29-1: a replayed tape that does not match the code fails loudly. A handover recheck
//! answer that is not a wire code used to be replayed as CANCELLED, so a damaged or hand-edited
//! tape could pass as a cancelled run.
mod common;
use common::*;
use cs_harness::*;
use cs_contract::json::Json;

fn revoked_tape(tag: &str) -> (Outcome, Vec<Json>, Combo) {
    let dir = fresh(tag);
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    l.handover_event = Some((1, WaitEvent::Revoke));
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    std::fs::remove_dir_all(&dir).unwrap();
    let tape = o.tape.clone();
    (o, tape, k)
}

#[test]
fn p29_replay_of_a_handover_recheck_matches() {
    let (o, tape, k) = revoked_tape("p29-replay-ok");
    assert_eq!(o.end, "REVOKED");
    assert!(tape.iter().any(|e| e.get("op").and_then(Json::as_str) == Some("handoverRecheck")));
    let mut r = Replay::new(tape);
    let again = run_case(&mut r, &k.pkg, &k.case);
    assert!(r.exhausted());
    assert_eq!(again.end, "REVOKED");
}

#[test]
fn p29_replay_rejects_an_unknown_handover_recheck_code() {
    let (_, mut tape, k) = revoked_tape("p29-replay-bad");
    let i = tape.iter().position(|e| e.get("op").and_then(Json::as_str) == Some("handoverRecheck")).unwrap();
    tape[i] = Json::obj(vec![("answer", Json::str("NOT_A_CODE")), ("op", Json::str("handoverRecheck"))]);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut r = Replay::new(tape);
        run_case(&mut r, &k.pkg, &k.case).end
    }));
    assert!(res.is_err(), "an unknown code on the tape was replayed as {:?}", res.ok());
}
