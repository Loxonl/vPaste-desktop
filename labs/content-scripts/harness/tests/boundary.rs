//! P6-02/P6-03: representative behaviour with the executor J as a real child process.
//!
//! Every case here runs twice: J in this process (the P4 reference path) and J as its own
//! process via `cs-executor`. The child run must be a real child (two pids, reaped with an
//! exit status, no spawn error) and must give the same public result and the same frames byte
//! for byte. The old path never stands in for the new one: a failed spawn is a failed test.
//!
//! The default tests are the stable subset that runs in every regression. The `#[ignore]`d
//! ones are heavier combinations for the explicit extension suite (`cs-entry.sh suite child`,
//! which also reruns every `on_engines` case of the category tests with `CS_BOUNDARY=child`).
//! With `CS_BOUNDARY_DIR` set, each run leaves a row in `paths.tsv` and a `child-b6-*.json`.
use cs_contract::json::{encode_jcs as encode, parse, Json, ParseOptions};
use cs_engine::{quickjs::QuickJs, Limits};
use cs_fixtures::*;
use cs_harness::boundary::{differences, note_paths, ownership_problems, real_child_problems, run_in_child, ChildRun};
use cs_harness::*;
use cs_services::Behavior;
use cs_tool::{Binding, ToolScript};
use std::path::{Path, PathBuf};

fn exe() -> PathBuf { PathBuf::from(env!("CARGO_BIN_EXE_cs-executor")) }
fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn sample(id: &str) -> String {
    k5_samples(&design_dir()).into_iter().find(|s| s.contains(&format!("\"id\":\"{id}\""))).unwrap_or_else(|| panic!("{id} sample"))
}
fn askecho() -> String { std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/text/packages/example.askecho.vps")).unwrap() }

fn inproc(pkg: &str, case: &Case) -> Outcome {
    let d = std::env::temp_dir().join(format!("cs-b6-{}-{}", std::process::id(), case.name));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let o = run_case(&mut Live::new(QuickJs::new(Limits::default()), &d, case), pkg, case);
    let _ = std::fs::remove_dir_all(&d);
    o
}

/// Runs both paths, proves the child is real and reaped, proves nothing differs, and returns
/// the child's run for the semantic checks of each test.
fn across(pkg: &str, case: &Case) -> ChildRun {
    let old = inproc(pkg, case);
    let new = run_in_child(&exe(), pkg, case, "b6");
    note_paths("b6", case, &old, Some(&new));
    let p = real_child_problems(&new.ev);
    assert!(p.is_empty(), "{}: {p:?}", case.name);
    let d = differences(&old, &new.o);
    assert!(d.is_empty(), "{}: {d:#?}\n{:#?}", case.name, new.trace);
    let own = ownership_problems(&new.o);
    assert!(own.is_empty(), "{}: {own:?}", case.name);
    // The child ends the way the host expects: finished after a run, host-gone when idle.
    let exit = new.ev.get("exit").and_then(Json::as_int);
    let want = if new.o.frames.is_empty() { 3 } else if new.o.clean_eof { 0 } else { exit.unwrap_or(-1) };
    assert_eq!(exit, Some(want), "{}: exit {:?}, events {:#?}", case.name, new.ev, new.trace);
    new
}
fn end(r: &ChildRun) -> (&str, &str) { (r.o.end.as_str(), r.o.delivery) }
fn counts(r: &ChildRun) -> String { encode(&r.o.counts_json()) }

// ------------------------------------------------------------------ text (local.trim)

fn trim() -> String { sample("local.trim") }
fn text(name: &str, input: &str) -> Case { Case::new(name, input) }

#[test]
fn trim_ascii_and_chinese_whitespace() {
    let r = across(&trim(), &text("b6-trim-ascii", "  hello  "));
    assert_eq!(end(&r), ("OK", "copied"));
    assert_eq!(r.o.clipboard.text, "hello");
    let r = across(&trim(), &text("b6-trim-cjk", "\u{3000}\u{3000}你好，世界\u{3000}\n"));
    assert_eq!(end(&r), ("OK", "copied"));
    assert_eq!(r.o.clipboard.text, "你好，世界");
}

#[test]
fn trim_multiline_keeps_inner_lines() {
    let r = across(&trim(), &text("b6-trim-lines", "\n  第一行\n\n第二行  \n"));
    assert_eq!(end(&r), ("OK", "copied"));
    assert_eq!(r.o.clipboard.text, "第一行\n\n第二行");
}

#[test]
fn empty_input_and_empty_result() {
    // Nothing selected: the host never starts J (the idle child exits as host-gone).
    let r = across(&trim(), &text("b6-empty", ""));
    assert_eq!(r.o.counts[1], Some(0), "{}", counts(&r));
    // Whitespace only: J runs and the empty result stays in the window, nothing is written.
    let r = across(&trim(), &text("b6-blank", " \u{3000}\n "));
    assert!(!r.o.frames.is_empty());
    assert_eq!((end(&r), r.o.panel.as_deref()), (("OK", "panel"), Some("")));
    assert_eq!(r.o.clipboard.text, "old", "an empty result never overwrites the clipboard");
}

#[test]
fn malformed_packages_never_reach_the_child() {
    // An import error is the host's: the package is refused before any run, so no J is asked.
    for pkg in ["not a script\n", "// @vpaste-script 1\n// @manifest {\"id\":\n async function run(ctx) {}\n"] {
        assert!(cs_contract::package::import_text(pkg, &cs_checks::Es2022Strict).is_err(), "{pkg:?}");
    }
    // Imports, but throws inside run(): J reports it across the boundary, the host ends SCRIPT_ERROR.
    let m = r#"{"id":"b6.throws","name":"抛错","description":"运行时抛出错误","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[],"dependencies":[],"assets":[]}"#;
    let pkg = format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  throw new Error(\"boom\");\n}}\n");
    let r = across(&pkg, &text("b6-throws", "x"));
    assert_eq!(end(&r), ("SCRIPT_ERROR", "none"));
    assert_eq!(r.o.clipboard.text, "old");
}

#[test]
fn temporary_use_once_keeps_nothing() {
    let mut c = text("b6-use-once", "  临时  ");
    c.source = Source::UseOnce;
    c.paused = true;
    let r = across(&trim(), &c);
    assert_eq!(end(&r), ("OK", "panel"), "a use-once selection shows its result and writes nothing");
    assert_eq!(r.o.panel.as_deref(), Some("临时"));
    assert_eq!(r.o.counts[0..3], [Some(1), Some(1), Some(0)], "read and started once, nothing saved to history: {}", counts(&r));
}

#[test]
fn cancel_during_the_run() {
    let mut c = text("b6-cancel", "  x  ");
    c.during = During::Cancel;
    let r = across(&trim(), &c);
    assert_eq!(end(&r), ("CANCELLED", "none"));
    assert_eq!(r.o.clipboard.text, "old");
}

// ------------------------------------------------------------------ ui.ask

fn ask(name: &str, answers: Vec<Answer>) -> Case { let mut c = text(name, "原文"); c.answers = answers; c }
fn tone(t: &str) -> Answer { Answer::Submit(j(&format!(r#"{{"tone":"{t}"}}"#))) }

#[test]
fn ask_submit_invalid_then_valid_and_cancel() {
    // An invalid submission is blocked in the form (state owned by the host UI); the form
    // stays open and the next valid one goes to J.
    let r = across(&askecho(), &ask("b6-ask-submit", vec![Answer::Submit(j(r#"{"tone":5}"#)), tone("正式")]));
    assert_eq!(end(&r).0, "OK", "{:?}", r.o.stages);
    assert_eq!(r.o.asks, 1);
    assert!(r.o.stages.iter().any(|s| s.stage == "ask" && s.status == "blocked"));
    let replies = r.o.frames.iter().filter(|f| f.from == 'H' && f.body.contains("\"kind\":\"reply\"")).count();
    assert_eq!(replies, 1, "two submissions in the host's form, one reply to J: the blocked one stays in the UI");
    let r = across(&askecho(), &ask("b6-ask-cancel", vec![Answer::Cancel]));
    assert_eq!(end(&r), ("CANCELLED", "none"));
    assert_eq!(r.o.clipboard.text, "old");
}

#[test]
fn a_slow_answer_is_not_a_timeout() {
    // The user takes longer than runMs: the budget pauses while the form waits (F-02), so a
    // late answer is still this run's answer and the run finishes normally in the child.
    let mut c = ask("b6-ask-slow", vec![tone("自然")]);
    c.run_ms = 300;
    c.user_wait_ms = 450;
    let r = across(&askecho(), &c);
    assert_eq!(end(&r).0, "OK", "{:?}", r.o.error);
}

#[test]
fn lost_connection_while_the_form_is_open() {
    // J dies after its first call (the ask): the host owns the outcome, DISCONNECTED, nothing
    // delivered, and the dead child is still reaped with its own status.
    let mut c = ask("b6-ask-lost", vec![tone("自然")]);
    c.accept_panel = true;
    let d = std::env::temp_dir().join(format!("cs-b6-{}-lost", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let mut live = Live::with_exec(Child::spawn(&exe(), RUN_ID, BUILD, Some("exit-after-first-frame")), &d, &c);
    let o = run_case(&mut live, &askecho(), &c);
    let ev = live.exec.evidence();
    drop(live);
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(o.error.map(|e| e.code.as_str()), Some("DISCONNECTED"));
    assert_eq!((o.delivery, o.clipboard.text.as_str()), ("none", "old"));
    assert!(real_child_problems(&ev).is_empty(), "{ev:?}");
    assert_eq!(ev.get("exit").and_then(Json::as_int), Some(86), "the injected fault's own exit status");
}

// ------------------------------------------------------------------ image / document

fn png() -> Vec<u8> {
    cs_image::encode_png(&cs_image::Raster::new(2, 2, vec![[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [0, 0, 0, 255]]), None)
}
fn rect() -> Answer { Answer::Submit(j(r#"{"x":0,"y":0,"width":1,"height":1}"#)) }

#[test]
fn image_crop_saves_and_cancel_saves_nothing() {
    let mut c = Case::image("b6-crop", png());
    c.answers = vec![rect()];
    let r = across(&sample("example.crop"), &c);
    assert_eq!((end(&r), r.o.saved.len()), (("OK", "saved"), 1));
    let mut c = Case::image("b6-crop-cancel", png());
    c.answers = vec![Answer::Cancel];
    let r = across(&sample("example.crop"), &c);
    assert_eq!((end(&r), r.o.saved.len()), (("CANCELLED", "none"), 0));
}

fn files() -> Vec<CaseFile> {
    ["A", "B"].iter().map(|l| CaseFile { name: format!("{l}.png"), mime: "image/png".into(), bytes: format!("png-bytes-of-{l}").into_bytes(), pages: Some(1), actual: 1 }).collect()
}
fn order(refs: &[usize]) -> Answer { Answer::Submit(Json::Arr(refs.iter().map(|i| Json::str(source_ref(*i))).collect())) }

#[test]
fn pdf_stand_in_saves_and_cancel_converts_nothing() {
    let mut c = Case::files("b6-pdf", files());
    c.answers = vec![order(&[1, 0])];
    let r = across(&sample("example.pdf"), &c);
    assert_eq!((end(&r), r.o.saved.len()), (("OK", "saved"), 1));
    let mut c = Case::files("b6-pdf-cancel", files());
    c.answers = vec![Answer::Cancel];
    let r = across(&sample("example.pdf"), &c);
    assert_eq!((end(&r), r.o.saved.len()), (("CANCELLED", "none"), 0));
    assert!(!r.o.tape.iter().any(|t| t.get("op").and_then(Json::as_str) == Some("toPdf")));
}

// ------------------------------------------------------------------ fake services

fn translate(name: &str, mode: RunMode, b: Behavior) -> Case {
    let mut c = text(name, "Friday");
    c.mode = mode;
    c.translate = Some(b);
    c.answers = vec![Answer::Submit(Json::str("once"))];
    if mode == RunMode::Real { c.bind = vec!["token".into()]; }
    c
}

#[test]
fn fake_translate_answers_and_refuses_in_both_modes() {
    for mode in [RunMode::Simulation, RunMode::Real] {
        let r = across(&sample("example.translate"), &translate(&format!("b6-tr-ok-{}", mode.as_str()), mode, Behavior::Answer));
        assert_eq!(end(&r).0, "OK", "{}", mode.as_str());
        let r = across(&sample("example.translate"), &translate(&format!("b6-tr-refused-{}", mode.as_str()), mode, Behavior::Refuse));
        assert_ne!(end(&r).0, "OK", "{}", mode.as_str());
        assert_eq!(r.o.clipboard.text, "old");
    }
}

fn mail(name: &str, mode: RunMode, previews: Vec<PreviewAct>) -> Case {
    let mut c = text(name, "周报");
    c.mode = mode;
    c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
    c.previews = previews;
    if mode == RunMode::Real { c.bind = vec!["account".into()]; }
    c
}

#[test]
fn fake_mail_confirm_hands_over_once_and_refusal_hands_over_nothing() {
    let r = across(&sample("example.mail"), &mail("b6-mail-expire", RunMode::Real, vec![PreviewAct::Expire]));
    assert_eq!(end(&r), ("TIMEOUT", "none"), "an unanswered preview times out and sends nothing");
    assert_eq!(r.o.counts[4], Some(0));
    let r = across(&sample("example.mail"), &mail("b6-mail-sim", RunMode::Simulation, vec![PreviewAct::Confirm]));
    assert_eq!(end(&r).0, "OK");
    let r = across(&sample("example.mail"), &mail("b6-mail-real", RunMode::Real, vec![PreviewAct::Confirm]));
    assert_eq!(end(&r).0, "OK");
    assert_eq!(r.o.counts[4], Some(1), "exactly one service hand-over: {}", counts(&r));
    for (n, p) in [("b6-mail-deny", PreviewAct::Deny), ("b6-mail-close", PreviewAct::Cancel)] {
        let r = across(&sample("example.mail"), &mail(n, RunMode::Real, vec![p]));
        assert_ne!(end(&r).0, "OK", "{n}");
        assert_eq!(r.o.counts[4], Some(0), "{n}: nothing handed over: {}", counts(&r));
    }
}

// ------------------------------------------------------------------ fake local tool

fn tool_pkg() -> String {
    let m = r#"{"id":"me.toolcheck","name":"工具检查","description":"用本机已绑定的检查工具处理文字","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"high","input":["text"],"output":"panel","permissions":[{"op":"local.exec","key":"toolA"}],"settings":[],"dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}],"assets":[]}"#;
    let body = r#"  const r = await ctx.local.exec({ key: "toolA", args: ["--check"], stdin: ctx.input.text });
  return { type: "panel", items: [{ label: "工具输出", text: r.exitCode === 0 ? r.stdout : "退出码 " + r.exitCode }] };"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n")
}
fn tool(name: &str, code: i32, trust: TrustAct) -> Case {
    let mut c = text(name, "第一行");
    c.tool = Some(ToolScript::Exit { code, stdout: b"ok".to_vec(), stderr: Vec::new() });
    c.bindings = vec![Binding { key: "toolA".into(), platform: "windows".into(), publisher: "Synthetic Ltd".into(), version: "1.0.0".into(), fingerprint: "f1".repeat(32), object: "synthetic-tool-A".into() }];
    c.trust = trust;
    c
}

#[test]
fn fake_tool_runs_when_trusted_and_never_when_trust_is_cancelled() {
    let r = across(&tool_pkg(), &tool("b6-tool-ok", 0, TrustAct::Trust));
    assert_eq!(end(&r), ("OK", "panel"));
    let r = across(&tool_pkg(), &tool("b6-tool-exit1", 1, TrustAct::Trust));
    assert_eq!(end(&r), ("OK", "panel"), "a non-zero exit is an ordinary reply the script handles");
    let r = across(&tool_pkg(), &tool("b6-tool-untrusted", 0, TrustAct::Cancel));
    assert!(r.o.frames.is_empty(), "no trust, no start");
}

// ------------------------------------------------------------------ anti-fallback

#[test]
fn a_missing_executor_is_a_failure_not_an_in_process_run() {
    let case = text("b6-no-exe", "  x  ");
    let d = std::env::temp_dir().join(format!("cs-b6-{}-noexe", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let mut live = Live::with_exec(Child::spawn(Path::new("/nonexistent/cs-executor"), RUN_ID, BUILD, None), &d, &case);
    let o = run_case(&mut live, &trim(), &case);
    let ev = live.exec.evidence();
    drop(live);
    let _ = std::fs::remove_dir_all(&d);
    assert_ne!(o.end, "OK", "no executor, no result");
    assert_eq!(o.clipboard.text, "old");
    let p = real_child_problems(&ev);
    assert!(p.iter().any(|s| s.contains("spawn failed")), "{p:?}");
}

#[test]
fn in_process_evidence_never_passes_as_a_child() {
    let p = real_child_problems(&Json::obj(vec![("mode", Json::str("inProcess"))]));
    assert!(p.iter().any(|s| s.contains("mode")), "{p:?}");
    let same_pid = Json::obj(vec![
        ("mode", Json::str("childProcess")), ("hostPid", Json::Int(std::process::id() as i64)), ("childPid", Json::Int(std::process::id() as i64)),
        ("spawnError", Json::Null), ("exit", Json::Int(0)), ("signal", Json::Null), ("killed", Json::Bool(false)),
    ]);
    assert!(!real_child_problems(&same_pid).is_empty(), "one pid is not two processes");
    let unreaped = Json::obj(vec![
        ("mode", Json::str("childProcess")), ("hostPid", Json::Int(std::process::id() as i64)), ("childPid", Json::Int(1)),
        ("spawnError", Json::Null), ("exit", Json::Null), ("signal", Json::Null), ("killed", Json::Bool(false)),
    ]);
    assert!(real_child_problems(&unreaped).iter().any(|s| s.contains("reaped")));
}

// ------------------------------------------------------------------ heavier (extension suite)

#[test]
#[ignore = "extension suite: cs-entry.sh suite child"]
fn heavy_large_chinese_input() {
    let big: String = "  ".to_string() + &"中文内容，带标点。".repeat(20_000) + "\u{3000}";
    let r = across(&trim(), &text("b6x-large", &big));
    assert_eq!(end(&r), ("OK", "copied"));
    assert_eq!(r.o.clipboard.text.chars().count(), 9 * 20_000);
}

#[test]
#[ignore = "extension suite: cs-entry.sh suite child"]
fn heavy_mail_reconfirm_edit_and_double_confirm() {
    let edit = PreviewAct::Edit(j(r#"{"subject":"分享文字 2"}"#));
    let r = across(&sample("example.mail"), &mail("b6x-mail-edit", RunMode::Real, vec![edit, PreviewAct::Confirm]));
    assert_eq!(r.o.counts[4], Some(1), "{}", counts(&r));
    let r = across(&sample("example.mail"), &mail("b6x-mail-stale", RunMode::Real, vec![PreviewAct::Edit(j(r#"{"subject":"分享文字 3"}"#)), PreviewAct::StaleConfirm, PreviewAct::Confirm]));
    assert_eq!(r.o.counts[4], Some(1), "a click on the replaced preview is void: {}", counts(&r));
    let r = across(&sample("example.mail"), &mail("b6x-mail-double", RunMode::Real, vec![PreviewAct::DoubleConfirm]));
    assert_eq!(r.o.counts[4], Some(1), "a second click hands over nothing more: {}", counts(&r));
}

#[test]
#[ignore = "extension suite: cs-entry.sh suite child"]
fn heavy_services_silent_and_not_taken() {
    let r = across(&sample("example.translate"), &translate("b6x-tr-silent", RunMode::Real, Behavior::Silent));
    assert_ne!(end(&r).0, "OK");
    let mut c = mail("b6x-mail-silent", RunMode::Real, vec![PreviewAct::Confirm]);
    c.mail = Some(Behavior::Silent);
    let r = across(&sample("example.mail"), &c);
    assert_eq!(end(&r).0, "EFFECT_UNKNOWN");
    let mut c = mail("b6x-mail-not-taken", RunMode::Real, vec![PreviewAct::Confirm]);
    c.mail = Some(Behavior::NotTaken);
    let r = across(&sample("example.mail"), &c);
    assert_ne!(end(&r).0, "EFFECT_UNKNOWN", "a proven not-taken is never unknown");
}

#[test]
#[ignore = "extension suite: cs-entry.sh suite child"]
fn heavy_selection_changes_and_revokes_mid_run() {
    for (n, d) in [("b6x-user-copy", During::UserCopy("别的".into())), ("b6x-revoke", During::Revoke)] {
        let mut c = text(n, "  x  ");
        c.during = d;
        let r = across(&trim(), &c);
        assert_ne!(r.o.clipboard.text, "x", "{n}: a changed or revoked run never writes its result");
    }
}

#[test]
#[ignore = "extension suite: cs-entry.sh suite child"]
fn heavy_repeated_runs_leave_no_child_behind() {
    for i in 0..40 {
        let r = across(&trim(), &text(&format!("b6x-repeat-{i}"), "  x  "));
        assert_eq!(end(&r), ("OK", "copied"));
    }
}

/// G-P4-3 recheck: when J exits right after its first call, whether the host's reply frame
/// still reaches J's stdin is a race with J's exit. Over many runs that race may only change
/// the wording of one boundary event ("written" / "not written"); the frames the host
/// recorded, the public result and the child's exit status must be identical every time.
#[test]
#[ignore = "extension suite: cs-entry.sh suite child"]
fn heavy_exit_after_call_race_changes_only_the_write_note() {
    let n: usize = std::env::var("CS_RACE_N").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
    let mut c = ask("b6x-exit-after-call", vec![tone("自然")]);
    c.accept_panel = true;
    let mut first: Option<(String, Vec<String>)> = None;
    let (mut written, mut not_written, mut absent) = (0, 0, 0);
    for i in 0..n {
        let d = std::env::temp_dir().join(format!("cs-b6-{}-eac-{i}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut live = Live::with_exec(Child::spawn(&exe(), RUN_ID, BUILD, Some("exit-after-first-frame")), &d, &c);
        let o = run_case(&mut live, &askecho(), &c);
        let ev = live.exec.evidence();
        let trace: Vec<String> = live.exec.trace.iter().map(|t| t.what.clone()).collect();
        drop(live);
        let _ = std::fs::remove_dir_all(&d);
        assert!(real_child_problems(&ev).is_empty(), "{ev:?}");
        assert_eq!(ev.get("exit").and_then(Json::as_int), Some(86));
        let reply = trace.iter().find(|t| t.starts_with("H->J kind=reply"));
        match reply.map(|t| t.ends_with(" written")) { Some(true) => written += 1, Some(false) => not_written += 1, None => absent += 1 }
        let key = (encode(&o.summary()), o.frames.iter().map(|f| format!("{}{}", f.from, f.sha256)).collect::<Vec<_>>());
        match &first { None => first = Some(key), Some(k) => assert_eq!(k, &key, "run {i}: the race changed more than the write note") }
    }
    let line = format!("exit-after-call runs={n} replyWritten={written} replyNotWritten={not_written} noReplyEvent={absent}");
    eprintln!("{line}");
    if let Some(dir) = std::env::var_os("CS_BOUNDARY_DIR") { std::fs::write(Path::new(&dir).join("g-p4-3.txt"), line + "\n").unwrap(); }
}
