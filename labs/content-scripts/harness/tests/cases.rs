//! Work order 26: the shared core on both engines. Single card, temporary selection and
//! target change, the V3 local.trim traces, replay from tape, and real/simulation alignment.
//! Also carries over every check of the work-order-14 host it replaces.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_engine::{quickjs::QuickJs, Limits};
use cs_fixtures::*;
use cs_harness::*;
use std::path::PathBuf;

fn trim_package() -> String {
    k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"local.trim\"")).expect("local.trim sample")
}
fn fresh(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-harness-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Both engines, byte-identical frames, replay; evidence as 26-<case>-<engine>.json.
fn on_both(case: &Case) -> Outcome { on_both_engines(&trim_package(), case, "26") }

fn expect(id: &str) -> Json { find(&load_vectors(&design_dir()).traces, id).get("expect").unwrap().clone() }
fn ints(j: &Json) -> Vec<i64> { j.as_arr().unwrap().iter().map(|x| x.as_int().unwrap()).collect() }
fn kinds(o: &Outcome) -> Vec<(char, String)> {
    o.frames.iter().map(|f| (f.from, parse(&f.body, &ParseOptions::WIRE).unwrap().get("kind").and_then(Json::as_str).unwrap().to_string())).collect()
}

#[test]
fn v3_trim_basic() {
    let base = load_vectors(&design_dir()).traces.get("base").unwrap().clone();
    let c = Case::new("trim-basic", base.get("input").and_then(Json::as_str).unwrap());
    let o = on_both(&c);
    let exp = expect("trim-basic");
    assert_eq!(o.counts_json(), *exp.get("counts").unwrap());
    assert_eq!((o.end.as_str(), o.delivery), (exp.get("end").and_then(Json::as_str).unwrap(), exp.get("delivery").and_then(Json::as_str).unwrap()));
    assert_eq!(o.probe.iter().map(|n| *n as i64).collect::<Vec<_>>(), ints(exp.get("probe").unwrap()));
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str()), (18, "a  b"));
    assert!(o.clipboard.recorded.is_empty(), "the host's own write is not recorded");
}

#[test]
fn chinese_whitespace_frames_match_the_design() {
    let input = "\u{3000}\u{3000} 周报\u{3000}草稿  \t\n";
    let o = on_both(&Case::new("chinese-whitespace", input));
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("OK", "copied", "周报\u{3000}草稿"));
    assert_eq!(kinds(&o), vec![('H', "hello".into()), ('J', "ready".into()), ('H', "start".into()), ('J', "result".into()), ('H', "finish".into())]);
    let frames = load_vectors(&design_dir()).frames;
    for (i, id) in [(0, "F01"), (1, "F02")] {
        assert_eq!(o.frames[i].sha256, find(&frames, id).get("sha256").and_then(Json::as_str).unwrap(), "{id}");
    }
    assert!(o.frames[4].body.contains("\"delivery\":\"copied\",\"end\":\"OK\",\"error\":null"));
    assert!(o.clean_eof);
}

#[test]
fn v3_selection_stale_target_change() {
    let mut c = Case::new("selection-stale", "sample-A");
    c.clipboard_epoch = 4;
    c.during = During::UserCopy("sample-B".into());
    let o = on_both(&c);
    let exp = expect("selection-stale");
    assert_eq!(o.counts_json(), *exp.get("counts").unwrap());
    assert_eq!((o.end.as_str(), o.delivery, o.note), ("OK", "panel", exp.get("note").and_then(Json::as_str)));
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str(), o.panel.as_deref()), (5, "sample-B", Some("sample-A")));
    assert_eq!(o.clipboard.recorded, vec!["sample-B".to_string()], "the user's copy is recorded normally");
}

#[test]
fn v3_second_copy() {
    let mut c = Case::new("second-copy", "  a  b  ");
    c.during = During::UserCopy("B".into());
    let mut o = on_both(&c);
    let exp = expect("second-copy");
    assert_eq!(o.counts_json(), *exp.get("counts").unwrap());
    assert_eq!((o.delivery, o.note), ("panel", Some("TARGET_CHANGED")));
    // explicitCopy@18, then C@19 before the queued write: keep C, ask again, no extra write.
    let intent = cs_core::output::explicit_confirm(o.panel.as_deref().unwrap(), 2, &o.clipboard);
    o.clipboard.user_copy("C");
    assert_eq!(cs_core::output::explicit_commit(&intent, &mut o.clipboard), cs_core::output::Explicit::Reconfirm { now: 19 });
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str()), (19, "C"));
}

#[test]
fn v3_pause_after_and_cancel_in_flight() {
    let mut c = Case::new("pause-after", "  a  b  ");
    c.during = During::Revoke;
    let o = on_both(&c);
    assert_eq!(o.counts_json(), *expect("pause-after").get("counts").unwrap());
    assert_eq!((o.end.as_str(), o.delivery), ("REVOKED", "none"));
    untouched(&o);

    let mut c = Case::new("cancel-in-flight", "\u{3000}周报\u{3000}");
    c.during = During::Cancel;
    let o = on_both(&c);
    assert_eq!((o.end.as_str(), o.delivery), ("CANCELLED", "none"));
    let fin = &o.frames[o.frames.len() - 2];
    assert_eq!(fin.body, format!("{{\"delivery\":\"none\",\"end\":\"CANCELLED\",\"error\":{{\"code\":\"CANCELLED\",\"phase\":\"run\",\"retryable\":false}},\"kind\":\"finish\",\"runId\":\"{RUN_ID}\"}}"));
    assert_eq!(o.frames.last().unwrap().from, 'J', "the late result reaches H after finish");
    untouched(&o);
}
fn untouched(o: &Outcome) {
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str(), o.panel.as_deref()), (17, "old", None));
    assert!(o.late_bytes_discarded > 0);
    assert_eq!(o.counts[6], Some(0));
}

#[test]
fn single_card_reuses_the_record() {
    let mut c = Case::new("single-card", "  卡片  ");
    c.source = Source::Card;
    let o = on_both(&c);
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("OK", "copied", "卡片"));
    assert_eq!(o.probe, [0, 0, 0], "a card never touches the selection adapter");
    assert_eq!(o.counts_json(), Json::Arr([1, 1, 0, 0, 0, 0, 1].iter().map(|n| Json::Int(*n)).collect()), "no new history record");
    assert!(o.stages.iter().any(|s| s.stage == "commit" && s.detail == Json::str("Existing(1)")));
}

#[test]
fn single_card_changed_before_commit() {
    let mut c = Case::new("card-changed", "  卡片  ");
    c.source = Source::Card;
    c.during = During::CardEdited;
    let o = on_both(&c);
    assert_eq!((o.end.as_str(), o.delivery, o.counts[1]), ("INPUT_CHANGED", "none", Some(0)), "zero starts");
    assert_eq!(kinds(&o), vec![('H', "hello".into()), ('J', "ready".into()), ('H', "finish".into())]);
    assert_eq!(o.clipboard.epoch, 17);
}

#[test]
fn temporary_selection_keeps_nothing() {
    let mut c = Case::new("temporary-selection", "  a  ");
    c.source = Source::UseOnce;
    c.paused = true;
    let o = on_both(&c);
    assert_eq!((o.end.as_str(), o.delivery, o.panel.as_deref()), ("OK", "panel", Some("a")));
    assert_eq!(o.counts_json(), Json::Arr([1, 1, 0, 0, 0, 0, 0].iter().map(|n| Json::Int(*n)).collect()));
    // V3 "temp-resume": a resume while the use-once run is going changes nothing.
    let exp = expect("temp-resume");
    assert_eq!((o.counts_json(), o.end.as_str(), o.delivery), (exp.get("counts").unwrap().clone(), exp.get("end").and_then(Json::as_str).unwrap(), exp.get("delivery").and_then(Json::as_str).unwrap()));
    assert_eq!(o.probe, [2, 1, 0], "candidate checks identity, use-once rechecks and reads once, nothing published");
    assert!(o.stages.iter().any(|s| s.stage == "commit" && s.detail == Json::str("InMemory")));
    assert_eq!(o.clipboard.epoch, 17, "no automatic write");
}

#[test]
fn empty_result_stays_in_the_window() {
    let o = on_both(&Case::new("empty-result", "\u{3000} \n"));
    assert_eq!((o.end.as_str(), o.delivery, o.panel.as_deref(), o.clipboard.epoch), ("OK", "panel", Some(""), 17));
}

#[test]
fn real_and_simulation_align_step_by_step() {
    for (name, during) in [("align-basic", During::Nothing), ("align-target-change", During::UserCopy("B".into())), ("align-cancel", During::Cancel)] {
        let mut real = Case::new(name, "  a  b  ");
        real.during = during.clone();
        let mut sim = real.clone();
        sim.mode = RunMode::Simulation;
        sim.name = format!("{name}-sim");
        let r = on_both(&real);
        let s = on_both(&sim);
        align(&r, &s).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((s.probe, s.counts[2], s.counts[6]), ([0, 0, 0], Some(0), Some(0)), "{name}: simulation reads, saves and writes nothing");
        if during != During::Cancel { assert_eq!((s.delivery, s.panel.as_deref()), ("panel", Some("a  b")), "{name}"); }
    }
}

#[test]
fn replay_detects_a_changed_tape() {
    let pkg = trim_package();
    let c = Case::new("tamper", "  a  ");
    let d = fresh("tamper");
    let o = run_case(&mut Live::new(QuickJs::new(Limits::default()), &d, &c), &pkg, &c);
    let mut tape = o.tape.clone();
    // Pretend the adapter had said the source is protected.
    tape[0] = parse(r#"{"answer":{"done":{"focusEpoch":1,"protected":true,"source":"editor-A"}},"op":"probe"}"#, &ParseOptions::WIRE).unwrap();
    let again = run_case(&mut Replay::new(tape), &pkg, &c);
    assert_eq!(again.end, "noRun");
    assert_ne!(encode(&again.summary()), encode(&o.summary()));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn large_chinese_input_matches_on_both_engines() {
    let input = format!("\u{3000}{}\u{3000}", "中文 English 👩‍💻\n".repeat(20_000));
    let o = on_both(&Case::new("large", &input));
    assert_eq!(o.clipboard.text, input.trim());
}

/// V3 "link-local": a URL is just text to a script. The user copied B while it ran, so the
/// result waits in a panel. The trace's later reopen, search and cache events are 2.0 link
/// previews; the lab has no preview queue, so previewQueued 0 is only shown for the run itself.
#[test]
fn v3_link_local() {
    let t = find(&load_vectors(&design_dir()).traces, "link-local").clone();
    let input = t.get("initial").unwrap().get("input").and_then(Json::as_str).unwrap();
    let mut c = Case::new("link-local", input);
    c.during = During::UserCopy("B".into());
    let o = on_both(&c);
    let exp = t.get("expect").unwrap();
    assert_eq!(o.counts_json(), *exp.get("counts").unwrap());
    assert_eq!((o.end.as_str(), o.delivery, o.note), ("OK", "panel", exp.get("note").and_then(Json::as_str)));
    assert_eq!(o.panel.as_deref(), Some(input));
    assert_eq!(exp.get("previewQueued").and_then(Json::as_int), Some(0));
    assert!(o.tape.iter().all(|e| e.get("op").and_then(Json::as_str) != Some("preview")), "a run never queues a link preview");
}
