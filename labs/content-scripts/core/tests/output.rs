//! Work order 24: output delivery.
//! - V3 save-* and files-one-card traces against the C5 save table, plus the r1 errata rows.
//! - V3 trim-basic / selection-stale / second-copy / pause-after for I4 write-back.
//! - Clipboard epoch and target binding changing independently; uncertainty keeps the window.
use cs_contract::json::Json;
use cs_core::input::Origin;
use cs_core::output::*;
use cs_core::run::{Eff, Handover};
use cs_fixtures::*;

const RUN_LEFT: u64 = 140_000;

fn eff_name(e: Eff) -> &'static str {
    match e { Eff::Accepted => "accepted", Eff::NotSubmitted => "notSubmitted", Eff::Unknown => "unknown", Eff::Failed => "failed", Eff::Pending => "pending", Eff::Prepared => "prepared" }
}
fn n(v: Option<u32>) -> Json { v.map(|x| Json::Int(x as i64)).unwrap_or(Json::Null) }

struct Snap { end: String, delivery: &'static str, effects: Vec<&'static str>, file: [Json; 3] }
fn snap(s: &Save) -> Snap {
    Snap { end: s.end_str(), delivery: s.delivery, effects: vec![eff_name(s.effect)], file: [n(s.handoffs), n(s.files), Json::Bool(s.reclaim)] }
}
fn assert_snap(id: &str, what: &str, got: &Snap, exp: &Json) {
    assert_eq!(got.end, exp.get("end").and_then(Json::as_str).unwrap(), "{id} {what}: end");
    assert_eq!(got.delivery, exp.get("delivery").and_then(Json::as_str).unwrap(), "{id} {what}: delivery");
    let effects: Vec<&str> = exp.get("effects").unwrap().as_arr().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
    assert_eq!(got.effects, effects, "{id} {what}: effects");
    assert_eq!(&got.file[..], exp.get("file").unwrap().as_arr().unwrap(), "{id} {what}: file");
}

/// Events after `pages:CAB` are the save part: the valid result and the save registration
/// come first (t = 0), then one second per event unless the event jumps to a deadline.
fn run_save(events: &[String]) -> (Save, Option<Snap>) {
    let start = events.iter().position(|e| e == "pages:CAB").map(|i| i + 1).unwrap_or(0);
    let mut s = Save::register(0, RUN_LEFT);
    let mut now = 0u64;
    let mut at_finish = None;
    for e in &events[start..] {
        now += 1_000;
        if e == "lateWritten" && at_finish.is_none() { at_finish = Some(snap(&s)); }
        match e.as_str() {
            "saveDialog" | "finish" => {}
            "saveNew" => { s.choose(now); s.handover(now, Handover::Taken); s.written(now); }
            "cancelSave" | "cancel" => s.cancel(now),
            "lateCancel" => { assert!(s.ended()); s.cancel(now); }
            "deadline" => now = s.reach_deadline(),
            "leaseLost" => s.lease_lost(now),
            "replaceA" => s.input_replaced(now),
            "recheck" => { s.recheck(now); }
            "revoke" => s.revoke(now),
            "choose" => s.choose(now),
            "handoffSave" => s.handover(now, Handover::Taken),
            "written" => s.written(now),
            "lateWritten" => s.late_written(),
            other => panic!("unhandled event {other}"),
        }
    }
    (s, at_finish)
}

fn check_save(id: &str) -> Save {
    let traces = load_vectors(&design_dir()).traces;
    let t = find(&traces, id);
    let events: Vec<String> = t.get("events").unwrap().as_arr().unwrap().iter().map(|e| e.as_str().unwrap().to_string()).collect();
    let (s, at_finish) = run_save(&events);
    let exp = t.get("expect").unwrap();
    assert_snap(id, "final", &snap(&s), exp);
    if let Some(af) = exp.get("atFinish") { assert_snap(id, "atFinish", at_finish.as_ref().expect("snapshot before late evidence"), af); }
    s
}

#[test] fn files_one_card() { check_save("files-one-card"); }
#[test] fn save_cancel() { check_save("save-cancel"); }
#[test] fn save_timeout() { check_save("save-timeout"); }
#[test] fn save_cancel_expired() { check_save("save-cancel-expired"); }
#[test] fn save_timeout_expired() { check_save("save-timeout-expired"); }
#[test] fn save_changed() { check_save("save-changed"); }
#[test] fn save_revoked() { check_save("save-revoked"); }
#[test] fn save_unknown() { check_save("save-unknown"); }
#[test] fn save_late() { check_save("save-late"); }
#[test] fn save_cancel_late() { check_save("save-cancel-late"); }
#[test] fn save_revoke_late() { check_save("save-revoke-late"); }
#[test] fn save_first() { let s = check_save("save-first"); assert!(s.ignored >= 1, "late cancel changes nothing"); }

#[test]
fn every_save_trace_in_the_set_is_covered() {
    let traces = load_vectors(&design_dir()).traces;
    let ids: Vec<String> = items(&traces).iter().map(|t| t.get("id").and_then(Json::as_str).unwrap().to_string()).filter(|i| i.starts_with("save-")).collect();
    assert_eq!(ids.len(), 11, "{ids:?}");
}

/// r1 errata (15, "r1 勘误版补充对照"): three hand-derived rows, same fake clock and proxy.
#[test]
fn errata_handover_unprovable() {
    let mut s = Save::register(0, RUN_LEFT);
    s.choose(1_000);
    s.handover(2_000, Handover::ThrewAfterConsume);
    assert_eq!((s.end_str().as_str(), s.delivery, s.effect), ("EFFECT_UNKNOWN", "none", Eff::Unknown));
    assert_eq!((s.handoffs, s.files, s.reclaim), (None, None, false), "two unknowns, not zeros");
    s.cancel(3_000);
    assert_eq!(s.end_str(), "EFFECT_UNKNOWN");
    assert!(s.reclaim(4_000, RUN_LEFT, true).is_none(), "no automatic retry, no pickup");
    errata_evidence("save-handover-unprovable", &s);
}

/// With $CS_EVIDENCE_DIR set, record the measured snapshot (prefix 60): end, delivery,
/// effect, file=[handoffs, files, reclaim] with null for an unknown count.
fn errata_evidence(name: &str, s: &Save) {
    if let Some(d) = std::env::var_os("CS_EVIDENCE_DIR") {
        let n = |x: Option<u32>| x.map(|v| v.to_string()).unwrap_or("null".into());
        let eff = format!("{:?}", s.effect);
        let eff = format!("{}{}", eff[..1].to_lowercase(), &eff[1..]);
        let line = format!("{name}\t{}\t{}\t[\"{eff}\"]\t[{},{},{}]\n", s.end_str(), s.delivery, n(s.handoffs), n(s.files), s.reclaim);
        std::fs::write(std::path::Path::new(&d).join(format!("60-errata-{name}.tsv")), line).unwrap();
    }
}
#[test]
fn errata_disk_failed_after_handover() {
    let mut s = Save::register(0, RUN_LEFT);
    s.choose(1_000);
    s.handover(2_000, Handover::Taken);
    s.disk_failed(3_000, DiskFail::AfterHandover);
    assert_eq!((s.end_str().as_str(), s.delivery, s.effect), ("STORE_FAILED", "none", Eff::Failed));
    assert_eq!((s.handoffs, s.files, s.reclaim), (Some(1), Some(0), false));
    errata_evidence("save-disk-failed-after", &s);
}
#[test]
fn errata_disk_failed_before_handover() {
    let mut s = Save::register(0, RUN_LEFT);
    s.choose(1_000);
    s.disk_failed(2_000, DiskFail::BeforeHandover);
    assert_eq!((s.end_str().as_str(), s.delivery, s.effect), ("STORE_FAILED", "none", Eff::NotSubmitted));
    assert_eq!((s.handoffs, s.files, s.reclaim), (Some(0), Some(0), false));
    errata_evidence("save-disk-failed-before", &s);
}

#[test]
fn only_the_panel_branch_can_be_picked_up_again() {
    let (cancelled, _) = run_save(&["cancelSave".to_string()]);
    let again = cancelled.reclaim(5_000, RUN_LEFT, true).expect("panel branch");
    assert_eq!((again.end_str().as_str(), again.effect, again.handoffs), ("running", Eff::Prepared, Some(0)), "a brand-new operation");
    assert!(cancelled.reclaim(5_000, RUN_LEFT, false).is_none(), "lease must still be valid at pickup");
    for evs in [vec!["leaseLost", "cancelSave"], vec!["revoke"], vec!["replaceA", "recheck"], vec!["choose", "handoffSave", "cancel"]] {
        let (s, _) = run_save(&evs.iter().map(|e| e.to_string()).collect::<Vec<_>>());
        assert!(s.reclaim(5_000, RUN_LEFT, true).is_none(), "{evs:?}");
    }
}

#[test]
fn dialog_waits_120s_then_only_the_run_budget() {
    let mut s = Save::register(10_000, 5_000);
    assert_eq!(s.deadline(), 130_000, "user wait: 120 s from registration, run clock paused");
    s.choose(129_000);
    s.handover(129_500, Handover::Taken);
    assert_eq!(s.deadline(), 134_500, "after handover only the remaining run budget counts");
    s.written(134_500);
    assert_eq!(s.end_str(), "TIMEOUT", "deadline is judged before the write evidence at the same instant");
    assert_eq!(s.effect, Eff::Unknown);
}

#[test]
fn input_replaced_is_caught_at_handover_too() {
    let mut s = Save::register(0, RUN_LEFT);
    s.choose(1_000);
    s.input_replaced(1_500);
    s.handover(2_000, Handover::Taken);
    assert_eq!((s.end_str().as_str(), s.effect, s.handoffs), ("INPUT_CHANGED", Eff::NotSubmitted, Some(0)), "never write the old product");
}

// ---------------------------------------------------------------- I4 write-back

fn plan(output: Output, epoch: u64) -> Plan {
    Plan { output, temporary: false, origin: Origin::Selection, clipboard_epoch: epoch, policy_revision: 7, target: None, registered_ms: 0 }
}
fn facts() -> Facts { Facts { policy_revision: 7, paused: false, user_acted: false, events_missed: false, now_ms: 10 } }

#[test]
fn v3_trim_basic() {
    let mut clip = Clipboard::new(17, "old");
    let d = deliver_text(&plan(Output::CopyText, 17), "a  b", 1, &facts(), &mut clip, None);
    assert_eq!(d, Delivered::Copied { epoch: 18 });
    assert_eq!((d.delivery(), d.automatic_writes(), d.end().is_ok()), ("copied", Some(1), true));
    clip.poll();
    assert!(clip.recorded.is_empty(), "the host's own proven write is not recorded as a copy");
}

#[test]
fn v3_selection_stale() {
    let mut clip = Clipboard::new(4, "old");
    clip.user_copy("sample-B");
    let d = deliver_text(&plan(Output::CopyText, 4), "sample-A", 1, &facts(), &mut clip, None);
    assert_eq!((d.delivery(), d.automatic_writes()), ("panel", Some(0)));
    assert_eq!(d, Delivered::Panel { hold: Some(Hold::ClipboardChanged), note: Some("TARGET_CHANGED") });
    assert_eq!(clip.text, "sample-B", "the user's copy is kept");
    clip.poll();
    assert_eq!(clip.recorded, vec!["sample-B".to_string()]);
}

#[test]
fn v3_second_copy() {
    let mut clip = Clipboard::new(17, "old");
    clip.user_copy("B");
    let d = deliver_text(&plan(Output::CopyText, 17), "a  b", 1, &facts(), &mut clip, None);
    assert_eq!(d.delivery(), "panel");
    let intent = explicit_confirm("a  b", 2, &clip);
    assert_eq!(intent.epoch, 18);
    clip.user_copy("C");
    assert_eq!(explicit_commit(&intent, &mut clip), Explicit::Reconfirm { now: 19 });
    assert_eq!((clip.epoch, clip.text.as_str()), (19, "C"), "extra explicit writes: zero");
}

#[test]
fn v3_pause_after() {
    let mut clip = Clipboard::new(17, "old");
    let f = Facts { paused: true, policy_revision: 8, ..facts() };
    let d = deliver_text(&plan(Output::CopyText, 17), "a  b", 1, &f, &mut clip, None);
    assert_eq!((d.end().unwrap_err().code.as_str(), d.delivery(), clip.epoch), ("REVOKED", "none", 17));
}

#[test]
fn two_runs_from_the_same_epoch_only_one_writes() {
    let mut clip = Clipboard::new(17, "old");
    let a = deliver_text(&plan(Output::CopyText, 17), "A", 1, &facts(), &mut clip, None);
    let b = deliver_text(&plan(Output::CopyText, 17), "B", 2, &facts(), &mut clip, None);
    assert_eq!(a, Delivered::Copied { epoch: 18 });
    assert_eq!(b.delivery(), "panel");
    assert_eq!(clip.text, "A");
}

#[test]
fn identical_text_copied_by_the_user_is_still_a_conflict() {
    let mut clip = Clipboard::new(17, "a  b");
    clip.user_copy("a  b");
    let d = deliver_text(&plan(Output::CopyText, 17), "a  b", 1, &facts(), &mut clip, None);
    assert_eq!(d, Delivered::Panel { hold: Some(Hold::ClipboardChanged), note: Some("TARGET_CHANGED") });
}

#[test]
fn temporary_empty_and_panel_outputs_never_write() {
    let mut clip = Clipboard::new(17, "old");
    let mut p = plan(Output::CopyText, 17);
    p.temporary = true;
    assert_eq!(deliver_text(&p, "x", 1, &facts(), &mut clip, None), Delivered::Panel { hold: Some(Hold::Temporary), note: None });
    assert_eq!(deliver_text(&plan(Output::CopyText, 17), "", 1, &facts(), &mut clip, None), Delivered::Panel { hold: Some(Hold::Empty), note: None });
    assert_eq!(deliver_text(&plan(Output::Panel, 17), "x", 1, &facts(), &mut clip, None), Delivered::Panel { hold: None, note: None });
    assert_eq!(clip.epoch, 17);
    // A temporary run started under the pause is not revoked by that same pause.
    let paused = Facts { paused: true, ..facts() };
    assert_eq!(deliver_text(&p, "x", 1, &paused, &mut clip, None), Delivered::Panel { hold: Some(Hold::Temporary), note: None });
    assert_eq!(deliver_text(&plan(Output::CopyText, 17), "x", 1, &paused, &mut clip, None), Delivered::Revoked);
}

#[test]
fn without_a_provable_conditional_write_the_window_is_kept() {
    for (cond, mark, competing, hold) in [(false, true, false, Hold::NoConditionalWrite), (true, false, false, Hold::NoReliableMark), (true, true, true, Hold::CompetingWrite)] {
        let mut clip = Clipboard::new(17, "old");
        clip.conditional = cond;
        clip.reliable_mark = mark;
        clip.competing_write = competing;
        let d = deliver_text(&plan(Output::CopyText, 17), "x", 1, &facts(), &mut clip, None);
        assert_eq!(d.delivery(), "panel", "{hold:?}");
        assert!(matches!(d, Delivered::Panel { hold: Some(h), .. } if h == hold));
        assert_eq!(clip.epoch, 17, "never write, never restore");
    }
}

#[test]
fn unknown_commit_is_not_retried_and_skips_nothing_else() {
    let mut clip = Clipboard::new(17, "old");
    clip.next_commit_unknown = true;
    let d = deliver_text(&plan(Output::CopyText, 17), "x", 1, &facts(), &mut clip, None);
    assert_eq!((d.clone(), d.automatic_writes(), d.effect()), (Delivered::Unknown, None, Some(Eff::Unknown)));
    assert_eq!(d.delivery(), "panel", "the result stays retrievable");
    assert_eq!(clip.unverified.len(), 1, "evidence kept for checking");
    let e = clip.epoch;
    clip.poll();
    clip.user_copy("y");
    clip.poll();
    assert_eq!(clip.epoch, e + 1, "no rewrite");
    assert_eq!(clip.recorded.last().map(String::as_str), Some("y"), "other epochs are handled normally");
}

#[test]
fn self_write_filter_has_no_ignore_next() {
    let mut clip = Clipboard::new(17, "old");
    deliver_text(&plan(Output::CopyText, 17), "a  b", 1, &facts(), &mut clip, None);
    // A stable new copy with the same text arrives before the listener polls.
    clip.user_copy("a  b");
    clip.poll();
    assert_eq!(clip.recorded, vec!["a  b".to_string()], "handled exactly once");
    clip.poll();
    assert_eq!(clip.recorded.len(), 1);
}

#[test]
fn slow_or_unobserved_paths_count_as_target_unknown() {
    let mut clip = Clipboard::new(17, "old");
    let late = Facts { now_ms: MAX_WRITE_WAIT_MS + 1, ..facts() };
    assert!(matches!(deliver_text(&plan(Output::CopyText, 17), "x", 1, &late, &mut clip, None), Delivered::Panel { hold: Some(Hold::TooLate), .. }));
    let missed = Facts { events_missed: true, ..facts() };
    assert!(matches!(deliver_text(&plan(Output::CopyText, 17), "x", 1, &missed, &mut clip, None), Delivered::Panel { hold: Some(Hold::EventsMissed), .. }));
    let acted = Facts { user_acted: true, ..facts() };
    assert!(matches!(deliver_text(&plan(Output::CopyText, 17), "x", 1, &acted, &mut clip, None), Delivered::Panel { hold: Some(Hold::UserActed), .. }));
    assert_eq!(clip.epoch, 17);
}

fn target() -> Target {
    Target { process: 11, window: 2, document: 3, control: 4, range: (2, 6), text: "  a  b  ".into(), switch_gen: 1, conditional_edit: true, blind_keys_only: false, readable: true }
}
fn replace_plan() -> Plan { Plan { target: Some(target()), ..plan(Output::ReplaceText, 17) } }

#[test]
fn replace_text_only_with_an_unchanged_binding() {
    let mut clip = Clipboard::new(17, "old");
    let mut t = target();
    assert_eq!(deliver_text(&replace_plan(), "a b", 1, &facts(), &mut clip, Some(&mut t)), Delivered::Replaced);
    assert_eq!(t.text, "  a b  ");
    assert_eq!(clip.epoch, 17, "replacing does not go through the clipboard here");

    let cases: Vec<(&str, Box<dyn Fn(&mut Target)>, Hold)> = vec![
        ("switched away and back", Box::new(|t| t.switch_gen += 1), Hold::TargetChanged),
        ("same text, other range", Box::new(|t| { t.text = "a  b  a  b".into(); t.range = (0, 4); }), Hold::TargetChanged),
        ("restarted process", Box::new(|t| t.process = 12), Hold::TargetChanged),
        ("edited text", Box::new(|t| t.text.push('!')), Hold::TargetChanged),
        ("blind keystrokes only", Box::new(|t| { t.blind_keys_only = true; t.conditional_edit = false; }), Hold::BlindKeysOnly),
        ("unreadable", Box::new(|t| t.readable = false), Hold::Unreadable),
    ];
    for (what, change, hold) in cases {
        let mut t = target();
        change(&mut t);
        let before = t.clone();
        let d = deliver_text(&replace_plan(), "a b", 1, &facts(), &mut clip, Some(&mut t));
        assert!(matches!(d, Delivered::Panel { hold: Some(h), .. } if h == hold), "{what}: {d:?}");
        assert_eq!(t, before, "{what}: target untouched");
    }
    // The clipboard is part of the binding as well.
    let mut clip = Clipboard::new(17, "old");
    clip.user_copy("other");
    let mut t = target();
    assert!(matches!(deliver_text(&replace_plan(), "a b", 1, &facts(), &mut clip, Some(&mut t)), Delivered::Panel { hold: Some(Hold::ClipboardChanged), .. }));
}

#[test]
fn replace_text_without_a_selection_is_announced_and_only_shown() {
    let a = announce(Output::ReplaceText, Origin::History);
    assert!(a.needs_accept, "the user accepts the panel-only destination before starting");
    assert!(!announce(Output::ReplaceText, Origin::Selection).needs_accept);
    let mut clip = Clipboard::new(17, "old");
    let p = Plan { origin: Origin::History, ..plan(Output::ReplaceText, 17) };
    assert_eq!(deliver_text(&p, "x", 1, &facts(), &mut clip, None), Delivered::Panel { hold: Some(Hold::NoSelection), note: None });
}

#[test]
fn explicit_copy_is_a_new_intent() {
    let mut clip = Clipboard::new(30, "old");
    let i = explicit_confirm("r", 9, &clip);
    assert_eq!(explicit_commit(&i, &mut clip), Explicit::Written { epoch: 31 });
    clip.poll();
    assert!(clip.recorded.is_empty(), "proven own write");
    let mut clip = Clipboard::new(30, "old");
    clip.conditional = false;
    let i = explicit_confirm("r", 9, &clip);
    assert_eq!(explicit_commit(&i, &mut clip), Explicit::Manual, "text stays selectable for manual copying");
    assert_eq!(clip.epoch, 30);
}

#[test]
fn local_calls_consent_and_conclude() {
    use cs_contract::errors::{Code, Phase, WireError};
    let mut r = cs_core::run::Run::new(10_000, 0);
    assert!(r.call_local(0, 1));
    assert!(!r.call_local(1, 2), "one call outstanding at a time");
    assert_eq!(r.end_str(), "PROTOCOL_ERROR");
    let mut r = cs_core::run::Run::new(10_000, 0);
    assert!(r.call_local(0, 1));
    r.consent_wait(0, 2);
    assert!(!r.local_done(0, 3), "not done while the user is asked");
    assert_eq!(r.deadline(), 2 + cs_core::run::USER_WAIT_MS, "the run clock pauses for the question");
    assert!(r.consent_given(0, 5));
    assert!(r.local_done(0, 6));
    r.conclude(Err(WireError::new(Code::Cancelled, Phase::Deliver)), "panel", 7);
    assert_eq!((r.end_str(), r.delivery), ("CANCELLED".to_string(), "panel"));
    let mut r = cs_core::run::Run::new(10_000, 0);
    r.reject_call(0, Code::ArgInvalid, 1);
    assert_eq!(r.end, Some(Err(WireError::new(Code::ArgInvalid, Phase::Call))));
}

/// V4 "two-windows": r1 (w1) and r2 (w2) both start at epoch 17; r2 finishes first and
/// writes (epoch 18), r1 then finds the epoch moved and keeps its panel.
#[test]
fn v4_two_windows() {
    let v = find(&load_vectors(&design_dir()).boundaries, "two-windows").clone();
    assert_eq!(v.get("output").and_then(Json::as_str), Some("copyText"));
    let starts: Vec<(String, u64)> = v.get("start").unwrap().as_arr().unwrap().iter()
        .map(|s| { let a = s.as_arr().unwrap(); (a[0].as_str().unwrap().to_string(), a[2].as_int().unwrap() as u64) }).collect();
    let mut clip = Clipboard::new(starts[0].1, "old");
    let mut got = std::collections::BTreeMap::new();
    for (op, r) in v.get("finishOrder").unwrap().as_arr().unwrap().iter().map(|r| r.as_str().unwrap()).enumerate() {
        let epoch = starts.iter().find(|(n, _)| n == r).unwrap().1;
        got.insert(r.to_string(), deliver_text(&plan(Output::CopyText, epoch), r, op as u64 + 1, &facts(), &mut clip, None));
    }
    let exp = v.get("expect").unwrap();
    let writer = exp.get("writer").and_then(Json::as_str).unwrap();
    let panel_run = exp.get("panel").and_then(Json::as_str).unwrap();
    assert_eq!(clip.epoch, exp.get("epoch").and_then(Json::as_int).unwrap() as u64);
    assert_eq!((got[writer].delivery(), clip.text.as_str()), ("copied", writer));
    assert_eq!(got[panel_run], Delivered::Panel { hold: Some(Hold::ClipboardChanged), note: Some("TARGET_CHANGED") });
    let writes: u32 = got.values().map(|d| d.automatic_writes().unwrap()).sum();
    assert_eq!(writes as i64, exp.get("automaticWrites").and_then(Json::as_int).unwrap());
}

/// P17-05: the replace write-back asks for its durable intent after every hold check and right
/// before the write. Refused: nothing written, the result stays in the window. A hold found
/// first never asks (no pending row for a write that was never going to happen).
#[test]
fn p17_replace_intent_gate() {
    let mut clip = Clipboard::new(17, "old");
    let mut t = target();
    let mut asked = 0;
    let d = deliver_text_gated(&replace_plan(), "a b", 1, &facts(), &mut clip, Some(&mut t), &mut || { asked += 1; false });
    assert_eq!(d, Delivered::Panel { hold: Some(Hold::RecordFailed), note: None });
    assert_eq!((asked, t.text.as_str(), d.automatic_writes(), d.effect()), (1, "  a  b  ", Some(0), None));
    let mut asked = 0;
    let mut moved = target();
    moved.switch_gen += 1;
    let d = deliver_text_gated(&replace_plan(), "a b", 1, &facts(), &mut clip, Some(&mut moved), &mut || { asked += 1; true });
    assert!(matches!(d, Delivered::Panel { hold: Some(Hold::TargetChanged), .. }));
    assert_eq!(asked, 0, "a hold found first never writes an intent");
    let mut asked = 0;
    let mut t = target();
    assert_eq!(deliver_text_gated(&replace_plan(), "a b", 1, &facts(), &mut clip, Some(&mut t), &mut || { asked += 1; true }), Delivered::Replaced);
    assert_eq!((asked, t.text.as_str()), (1, "  a b  "));
}
