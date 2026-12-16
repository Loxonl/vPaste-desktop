//! Work order 34 end to end: a trusted, hand-bound high private panel script on both
//! engines through the shared core, with a scripted fake tool that never runs anything.
//! The host's trust preview (S4), the binding and minimum-version check, the recheck right
//! before the start, and the stream rules decide every step. V4 tool-return and
//! tool-decode are reproduced; no run ever produces a success receipt.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_harness::*;
use cs_tool::{Binding, ToolScript, STREAM_MAX};

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn variant(manifest: &str, body: &str) -> String { format!("// @vpaste-script 1\n// @manifest {manifest}\nasync function run(ctx) {{\n{body}\n}}\n") }
fn manifest(version: &str, min: &str, extra_perm: &str, settings: &str) -> String {
    format!(r#"{{"id":"me.toolcheck","name":"工具检查","description":"用本机已绑定的检查工具处理文字","version":"{version}","sdk":"1.0","platforms":["windows","macos"],"tier":"high","input":["text"],"output":"panel","permissions":[{{"op":"local.exec","key":"toolA"}}{extra_perm}],"settings":{settings},"dependencies":[{{"key":"toolA","kind":"tool","platform":"both","version":"{min}"}}],"assets":[]}}"#)
}
const BODY: &str = r#"  const r = await ctx.local.exec({ key: "toolA", args: ["--check", "a b"], stdin: ctx.input.text });
  if (r.exitCode !== 0) return { type: "panel", items: [{ label: "工具失败", text: "退出码 " + r.exitCode + "：" + r.stderr }] };
  return { type: "panel", items: [{ label: "工具输出", text: r.stdout }] };"#;
fn package() -> String { variant(&manifest("1.0.0", "1.0.0", "", "[]"), BODY) }
fn bound(v: &str, fp: &str) -> Binding {
    Binding { key: "toolA".into(), platform: "windows".into(), publisher: "Synthetic Ltd".into(), version: v.into(), fingerprint: fp.repeat(32), object: "synthetic-tool-A".into() }
}
fn exit(code: i32, stdout: &[u8], stderr: &[u8]) -> ToolScript { ToolScript::Exit { code, stdout: stdout.to_vec(), stderr: stderr.to_vec() } }
fn case(name: &str, script: ToolScript) -> Case {
    let mut c = Case::new(name, "第一行");
    c.tool = Some(script);
    c.bindings = vec![bound("1.0.0", "f1")];
    c.trust = TrustAct::Trust;
    c
}
fn run(pkg: &str, c: &Case) -> Outcome { on_both_engines(pkg, c, "34") }
fn counts(o: &Outcome) -> String { encode_jcs(&o.counts_json()) }
fn statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn detail(o: &Outcome, name: &str, status: &str) -> String { encode_jcs(&o.stages.iter().find(|s| s.stage == name && s.status == status).unwrap().detail) }
fn effects(o: &Outcome) -> Vec<&str> { o.effects.iter().map(String::as_str).collect() }
fn host_replies(o: &Outcome) -> Vec<String> { o.frames.iter().filter(|f| f.from == 'H' && j(&f.body).get("kind").and_then(Json::as_str) == Some("reply")).map(|f| f.body.clone()).collect() }
fn boundary(id: &str) -> Json { find(&load_vectors(&design_dir()).boundaries, id).clone() }
fn vhex(v: &Json, k: &str) -> Vec<u8> { cs_tool::hex(v.get(k).and_then(Json::as_str).unwrap()).unwrap() }
/// No run ever writes a receipt stage or a receipt delivery.
fn no_receipt(o: &Outcome) {
    assert!(statuses(&o, "send").is_empty() && o.delivery != "receipt", "{}: a tool result is never a success receipt", o.end);
}

// ---------------------------------------------------------------- V4

#[test]
fn v4_tool_return_exit_one_is_an_ordinary_reply_and_a_failed_row() {
    let v = boundary("tool-return");
    let o = run(&package(), &case("tool-return", exit(v.get("exitCode").and_then(Json::as_int).unwrap() as i32, &vhex(&v, "stdoutHex"), &vhex(&v, "stderrHex"))));
    assert_eq!((o.end.as_str(), o.delivery), (v.get("end").and_then(Json::as_str).unwrap(), v.get("delivery").and_then(Json::as_str).unwrap()));
    assert_eq!(effects(&o), ["failed"]);
    // The reply is exactly the vector's object, sent once.
    let replies = host_replies(&o);
    assert_eq!(replies.len(), 1);
    assert_eq!(encode_jcs(j(&replies[0]).get("value").unwrap()), encode_jcs(v.get("reply").unwrap()));
    assert_eq!(o.items.len(), 1);
    assert_eq!((o.items[0].label.as_str(), o.items[0].text.as_str()), ("工具失败", "退出码 1：err"));
    // Saved once (real), one host notice (the trust preview), no service delegation; one tool start.
    assert_eq!(counts(&o), "[1,1,1,1,0,0,0]");
    assert_eq!(o.tool, Some((Some(1), 1)));
    no_receipt(&o);
}

#[test]
fn v4_tool_decode_fails_with_no_reply_and_no_delivery() {
    let v = boundary("tool-decode");
    let o = run(&package(), &case("tool-decode", exit(1, &vhex(&v, "stdoutHex"), &vhex(&v, "stderrHex"))));
    assert_eq!((o.end.as_str(), o.delivery), (v.get("end").and_then(Json::as_str).unwrap(), v.get("delivery").and_then(Json::as_str).unwrap()));
    assert_eq!(o.error.unwrap().phase.as_str(), "call");
    assert_eq!(host_replies(&o).len(), v.get("replyCount").and_then(Json::as_int).unwrap() as usize);
    assert_eq!(effects(&o), ["failed"]);
    assert_eq!((o.items.len(), o.tool), (0, Some((Some(1), 1))));
    no_receipt(&o);
}

// ---------------------------------------------------------------- exits and streams

#[test]
fn exit_zero_returns_the_output_but_is_still_no_receipt() {
    let o = run(&package(), &case("exit-zero", exit(0, "第一行\r\n".as_bytes(), b"")));
    assert_eq!((o.end.as_str(), o.delivery, effects(&o)), ("OK", "panel", vec!["accepted"]));
    assert_eq!(o.items[0].text, "第一行\r\n", "line ends kept");
    no_receipt(&o);
}

#[test]
fn over_long_streams_end_the_call_and_are_never_cut_short() {
    let long = vec![b'a'; STREAM_MAX + 1];
    let o = run(&package(), &case("stdout-over", exit(1, &long, b"")));
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), effects(&o)), ("LIMIT_EXCEEDED", "call", vec!["failed"]));
    assert!(host_replies(&o).is_empty());
    // Exit 0 but output unusable: not confirmed, so unknown rather than accepted.
    let o = run(&package(), &case("stderr-over-zero", exit(0, b"", &long)));
    assert_eq!((o.end.as_str(), effects(&o)), ("LIMIT_EXCEEDED", vec!["unknown"]));
    let o = run(&package(), &case("decode-zero", exit(0, &[0xe4, 0xb8], b"")));
    assert_eq!((o.end.as_str(), effects(&o)), ("TOOL_FAILED", vec!["unknown"]));
    // Exactly at the limit is fine.
    let at = vec![b'a'; STREAM_MAX];
    let o = run(&package(), &case("stdout-at-limit", exit(0, &at, b"")));
    assert_eq!((o.end.as_str(), o.items[0].text.len()), ("OK", STREAM_MAX));
}

#[test]
fn crash_lost_contact_and_deadline_never_become_success() {
    let o = run(&package(), &case("crash", ToolScript::Crash));
    assert_eq!((o.end.as_str(), effects(&o), o.tool), ("TOOL_FAILED", vec!["unknown"], Some((Some(1), 1))));
    let o = run(&package(), &case("lost", ToolScript::Lost));
    assert_eq!((o.end.as_str(), effects(&o)), ("EFFECT_UNKNOWN", vec!["unknown"]));
    let mut c = case("silent", ToolScript::Silent);
    c.run_ms = 3000;
    let o = run(&package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), effects(&o)), ("TIMEOUT", "call", vec!["unknown"]));
    assert_eq!(o.tool, Some((Some(1), 1)), "one start, no retry");
    for o in [&o] { no_receipt(o); }
}

#[test]
fn a_tool_that_cannot_launch_starts_nothing() {
    let o = run(&package(), &case("not-started", ToolScript::NotStarted));
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), effects(&o)), ("DEPENDENCY_MISSING", "call", vec!["notSubmitted"]));
    assert_eq!(o.tool, Some((Some(0), 0)));
}

#[test]
fn arguments_and_stdin_reach_the_tool_separately() {
    let o = run(&package(), &case("argv", exit(0, b"x", b"")));
    let t = o.tape.iter().find(|e| e.get("op").and_then(Json::as_str) == Some("tool")).unwrap();
    assert!(t.get("answer").is_some());
    // What was handed over is the exact request: two argv entries, stdin apart.
    let started = detail(&o, "tool", "started");
    let req = cs_tool::ExecRequest { key: "toolA".into(), args: vec!["--check".into(), "a b".into()], stdin: "第一行".into() };
    assert!(started.contains(&req.digest()), "{started}");
    assert!(started.contains(&"f1".repeat(32)), "the fingerprint checked just before the start");
}

// ---------------------------------------------------------------- trust (S4)

#[test]
fn nothing_runs_until_the_user_trusts_this_exact_package() {
    let mut c = case("trust-cancel", exit(0, b"x", b""));
    c.trust = TrustAct::Cancel;
    let o = run(&package(), &c);
    assert_eq!(o.end, "noRun");
    assert_eq!(statuses(&o, "trust"), ["shown", "refused"]);
    assert!(detail(&o, "trust", "shown").contains("此脚本可启动外部程序"));
    assert!(detail(&o, "trust", "shown").contains(r#""changed":"new""#));
    assert!(o.frames.is_empty(), "no executor, no start");
    assert_eq!((counts(&o), o.tool), ("[1,0,0,1,0,0,0]".to_string(), Some((Some(0), 0))));
}

#[test]
fn trust_is_reused_only_for_the_identical_record() {
    let mut c = case("trust-reused", exit(0, b"x", b""));
    c.trust = TrustAct::Cancel;
    c.trusted_before = Some((package(), vec![bound("1.0.0", "f1")]));
    let o = run(&package(), &c);
    assert_eq!((o.end.as_str(), statuses(&o, "trust")), ("OK", vec!["reused"]));
    assert_eq!(counts(&o), "[1,1,1,0,0,0,0]", "no notice when nothing changed");
}

#[test]
fn a_version_change_voids_trust_and_shows_what_changed() {
    let new = variant(&manifest("1.0.1", "1.0.0", "", "[]"), BODY);
    let mut c = case("trust-version", exit(0, b"x", b""));
    c.trust = TrustAct::Cancel;
    c.trusted_before = Some((package(), vec![bound("1.0.0", "f1")]));
    let o = run(&new, &c);
    assert_eq!(o.end, "noRun");
    assert!(detail(&o, "trust", "shown").contains(r#""changed":["version","packageDigest"]"#), "{}", detail(&o, "trust", "shown"));
    assert_eq!(o.tool, Some((Some(0), 0)));
    // Trusting the new version lets it run once more with a notice.
    c.trust = TrustAct::Trust;
    let o = run(&new, &c);
    assert_eq!((o.end.as_str(), counts(&o)), ("OK", "[1,1,1,1,0,0,0]".to_string()));
}

#[test]
fn one_body_character_or_a_new_tool_voids_trust() {
    let edited = variant(&manifest("1.0.0", "1.0.0", "", "[]"), &BODY.replace("工具输出", "工具结果"));
    let mut c = case("trust-body", exit(0, b"x", b""));
    c.trust = TrustAct::Cancel;
    c.trusted_before = Some((package(), vec![bound("1.0.0", "f1")]));
    let o = run(&edited, &c);
    assert!(detail(&o, "trust", "shown").contains(r#""changed":["packageDigest"]"#));
    // Same package, the tool updated to 1.0.1 with new content.
    let mut c = case("trust-tool", exit(0, b"x", b""));
    c.trust = TrustAct::Cancel;
    c.trusted_before = Some((package(), vec![bound("1.0.0", "f1")]));
    c.bindings = vec![bound("1.0.1", "e2")];
    let o = run(&package(), &c);
    assert!(detail(&o, "trust", "shown").contains(r#""changed":["tools"]"#));
    // Rolling back to the trusted binding needs no new notice.
    c.bindings = vec![bound("1.0.0", "f1")];
    let o = run(&package(), &c);
    assert_eq!(statuses(&o, "trust"), ["reused"]);
}

#[test]
fn an_unready_binding_never_starts_a_run() {
    for (name, b, why) in [("unbound", vec![], "unbound"), ("too-old", vec![bound("0.9.9", "f1")], "tooOld"), ("incomparable", vec![bound("1.0", "f1")], "incomparable")] {
        let mut c = case(name, exit(0, b"x", b""));
        c.bindings = b;
        let o = run(&package(), &c);
        assert_eq!(o.end, "DEPENDENCY_MISSING", "{name}");
        assert!(detail(&o, "tool", "refused").contains(why), "{name}");
        assert!(statuses(&o, "trust").is_empty(), "{name}: readiness comes before trust");
        assert_eq!((counts(&o), o.tool), ("[1,0,0,0,0,0,0]".to_string(), Some((Some(0), 0))), "{name}");
    }
}

#[test]
fn a_tool_swapped_after_the_start_is_refused_before_it_starts() {
    let mut c = case("swap-content", exit(0, b"x", b""));
    c.swap_binding = Some(bound("1.0.0", "e2"));
    let o = run(&package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str()), ("PERMISSION_DENIED", "call"));
    assert!(detail(&o, "tool", "refused").contains(r#""changed":["tools"]"#));
    assert_eq!((o.tool, o.effects.len()), (Some((Some(0), 0)), 0));
    let mut c = case("swap-old", exit(0, b"x", b""));
    c.swap_binding = Some(bound("0.1.0", "f1"));
    let o = run(&package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.tool), ("DEPENDENCY_MISSING", "call", Some((Some(0), 0))));
}

// ---------------------------------------------------------------- no simulator, no proxy, bad calls

#[test]
fn a_simulation_never_stands_in_for_a_tool() {
    let mut c = case("simulation", exit(0, b"x", b""));
    c.mode = RunMode::Simulation;
    let o = run(&package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str()), ("CAPABILITY_MISSING", "call"));
    assert_eq!((o.tool, o.effects.len()), (Some((Some(0), 0)), 0));
    let mut c = case("no-proxy", exit(0, b"x", b""));
    c.tool = None;
    let o = run(&package(), &c);
    assert_eq!((o.end.as_str(), o.tool), ("CAPABILITY_MISSING", Some((Some(0), 0))));
}

#[test]
fn a_bad_call_reaches_no_tool() {
    for (name, call, end) in [
        ("undeclared-key", r#"{ key: "toolB", args: [], stdin: "" }"#, "PERMISSION_DENIED"),
        ("extra-key", r#"{ key: "toolA", args: [], stdin: "", cwd: "/" }"#, "ARG_INVALID"),
        ("string-args", r#"{ key: "toolA", args: "--check a", stdin: "" }"#, "ARG_INVALID"),
        ("no-stdin", r#"{ key: "toolA", args: [] }"#, "ARG_INVALID"),
    ] {
        let p = variant(&manifest("1.0.0", "1.0.0", "", "[]"), &format!("  const r = await ctx.local.exec({call});\n  return {{ type: \"panel\", items: [{{ label: \"x\", text: r.stdout }}] }};"));
        let o = run(&p, &case(name, exit(0, b"x", b"")));
        assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str()), (end, "call"), "{name}");
        assert_eq!(o.tool, Some((Some(0), 0)), "{name}");
    }
}

#[test]
fn tool_output_cannot_be_sent_to_an_online_service() {
    let m = manifest("1.0.0", "1.0.0", r#",{"op":"process.translate","service":"translate.demo","types":["text"],"credential":"token"}"#,
        r#"[{"key":"token","label":"翻译服务凭据","type":"secret","required":true}]"#);
    let body = "  const r = await ctx.local.exec({ key: \"toolA\", args: [], stdin: ctx.input.text });\n  const t = await ctx.process.translate({ service: \"translate.demo\", text: r.stdout, to: \"en\" });\n  return { type: \"panel\", items: [{ label: \"译文\", text: t }] };";
    let mut c = case("tool-then-translate", exit(0, "春天".as_bytes(), b""));
    c.bind = vec!["token".into()];
    let o = run(&variant(&m, body), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str()), ("PERMISSION_DENIED", "call"));
    assert_eq!((o.received, o.tool, effects(&o)), ([0, 0], Some((Some(1), 1)), vec!["accepted"]));
}
