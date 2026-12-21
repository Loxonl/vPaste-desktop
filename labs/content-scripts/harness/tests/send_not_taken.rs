//! P4 F-11c end to end: the shared core, the wire, a real engine and the fake mail
//! service. The mail adapter proves it did not take the confirmed request: the run ends at
//! once with SEND_REJECTED (phase call), the row is notSubmitted, the service received
//! nothing, the script never continues and no reply is left pending. Each case is also
//! replayed from its tape (on_both_engines), so the verdict does not depend on timing.
//! Evidence files are written with the prefix "f11c" when $CS_EVIDENCE_DIR is set.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_harness::*;
use cs_services::Behavior;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn mail_package() -> String {
    k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"example.mail\"")).expect("example.mail sample")
}
fn kinds(o: &Outcome) -> Vec<String> {
    o.frames.iter().map(|f| {
        let b = j(&f.body);
        let k = b.get("kind").and_then(Json::as_str).unwrap().to_string();
        match b.get("op").and_then(Json::as_str) { Some(op) => format!("{}:{k}:{op}", f.from), None => format!("{}:{k}", f.from) }
    }).collect()
}
fn statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn case(name: &str, previews: Vec<PreviewAct>, mail: Behavior) -> Case {
    let mut c = Case::new(name, "周报");
    c.mode = RunMode::Real;
    c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
    c.previews = previews;
    c.bind = vec!["account".into()];
    c.mail = Some(mail);
    c
}
fn run(c: &Case) -> Outcome { on_both_engines(&mail_package(), c, "f11c") }

/// The finish frame is the last one and carries the same verdict; J got no reply after the
/// send and returned no result.
fn ends_cleanly(o: &Outcome) {
    let k = kinds(o);
    assert_eq!(k.last().map(String::as_str), Some("H:finish"), "{k:?}");
    let fin = j(&o.frames.last().unwrap().body);
    assert_eq!(fin.get("end").and_then(Json::as_str), Some(o.end.as_str()));
    assert!(!k.contains(&"J:result".to_string()), "the script never continues: {k:?}");
    let after_send = k.iter().skip_while(|s| s.as_str() != "J:call:mail.send").skip(1).filter(|s| s.as_str() == "H:reply").count();
    assert_eq!(after_send, 0, "no reply for the send: {k:?}");
}

#[test]
fn a_send_the_adapter_did_not_take_ends_at_once_as_not_submitted() {
    let o = run(&case("not-taken", vec![PreviewAct::Confirm], Behavior::NotTaken));
    assert_eq!((o.end.as_str(), o.delivery), ("SEND_REJECTED", "none"));
    let e = o.error.clone().unwrap();
    assert_eq!(e.phase.as_str(), "call");
    assert_eq!((o.effects.clone(), o.received, o.counts[4]), (vec!["notSubmitted".to_string()], [0, 0], Some(0)));
    assert_eq!(statuses(&o, "send"), ["notTaken"]);
    assert_eq!(o.replies, 1, "only the ask form was answered");
    ends_cleanly(&o);
}

#[test]
fn a_clear_rejection_after_handover_still_reads_failed() {
    let o = run(&case("refused", vec![PreviewAct::Confirm], Behavior::Refuse));
    assert_eq!((o.end.as_str(), o.delivery), ("SEND_REJECTED", "none"));
    assert_eq!((o.effects.clone(), o.received, o.counts[4]), (vec!["failed".to_string()], [0, 1], Some(1)));
    assert_eq!(statuses(&o, "send"), ["rejected"]);
    ends_cleanly(&o);
}

#[test]
fn a_double_click_gives_one_notice_and_no_handover() {
    let o = run(&case("not-taken-double", vec![PreviewAct::DoubleConfirm], Behavior::NotTaken));
    assert_eq!((o.end.as_str(), o.effects.clone(), o.received, o.counts[4]), ("SEND_REJECTED", vec!["notSubmitted".to_string()], [0, 0], Some(0)));
    assert_eq!(statuses(&o, "send"), ["notTaken"]);
    ends_cleanly(&o);
}

#[test]
fn edit_then_not_taken_and_edit_then_cancel() {
    let edit = || PreviewAct::Edit(j(r#"{"subject":"周报 2"}"#));
    let o = run(&case("edit-not-taken", vec![edit(), PreviewAct::StaleConfirm, PreviewAct::Confirm], Behavior::NotTaken));
    assert_eq!((o.end.as_str(), o.counts[4], o.received), ("SEND_REJECTED", Some(0), [0, 0]));
    assert_eq!(o.effects, ["notSubmitted", "notSubmitted"]);
    ends_cleanly(&o);
    let o = run(&case("edit-cancel", vec![edit(), PreviewAct::Cancel], Behavior::NotTaken));
    assert_eq!((o.end.as_str(), o.counts[4], o.received), ("CANCELLED", Some(0), [0, 0]));
    assert_eq!(o.effects, ["notSubmitted", "notSubmitted"]);
    assert_eq!(statuses(&o, "send"), Vec::<&str>::new(), "nothing reached the adapter");
}

#[test]
fn an_expired_preview_never_reaches_the_adapter() {
    let o = run(&case("not-taken-expired", vec![PreviewAct::Expire], Behavior::NotTaken));
    assert_eq!((o.end.as_str(), o.effects.clone(), o.counts[4]), ("TIMEOUT", vec!["notSubmitted".to_string()], Some(0)));
    assert_eq!(statuses(&o, "send"), Vec::<&str>::new());
}
