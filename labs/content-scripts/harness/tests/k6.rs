//! Work order 11 leftover: K6 / Q4 diagnostic redaction. Raw stacks, standard error, call
//! arguments and service or tool output never enter the default diagnostic. Every error the
//! host or the executor reports is exactly `{code,phase,retryable:false}` with a code the Q4
//! table allows in that phase, and the import diagnostic carries only field, line and column.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_harness::*;
use cs_tool::{Binding, ToolScript, STREAM_MAX};

const MARK: &str = "K6-SECRET-7f3a";

fn pkg(output: &str, tier: &str, perms: &str, deps: &str, body: &str) -> String {
    format!("// @vpaste-script 1\n// @manifest {{\"id\":\"me.k6check\",\"name\":\"诊断检查\",\"description\":\"检查默认诊断不带原始内容\",\"version\":\"1.0.0\",\"sdk\":\"1.0\",\"platforms\":[\"windows\",\"macos\"],\"tier\":\"{tier}\",\"input\":[\"text\"],\"output\":\"{output}\",\"permissions\":[{perms}],\"settings\":[],\"dependencies\":[{deps}],\"assets\":[]}}\nasync function run(ctx) {{\n{body}\n}}\n")
}
fn tool_pkg(body: &str) -> String {
    pkg("panel", "high", r#"{"op":"local.exec","key":"toolA"}"#, r#"{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}"#, body)
}
fn tool_case(name: &str, script: ToolScript) -> Case {
    let mut c = Case::new(name, &format!("输入{MARK}"));
    c.tool = Some(script);
    c.bindings = vec![Binding { key: "toolA".into(), platform: "windows".into(), publisher: "Synthetic Ltd".into(), version: "1.0.0".into(), fingerprint: "f1".repeat(32), object: "synthetic-tool-A".into() }];
    c.trust = TrustAct::Trust;
    c
}

/// Q4: which codes each phase may carry.
fn allowed(phase: &str, code: &str) -> bool {
    let active = ["CANCELLED", "TIMEOUT", "REVOKED", "PERMISSION_DENIED", "LIMIT_EXCEEDED", "PROTOCOL_ERROR", "DISCONNECTED"];
    let own: &[&str] = match phase {
        "prepare" => &["SDK_UNSUPPORTED", "PLATFORM_UNSUPPORTED", "CAPABILITY_MISSING", "DEPENDENCY_MISSING", "INPUT_CHANGED", "STORE_FAILED", "COMMIT_UNKNOWN"],
        "run" => &["SCRIPT_ERROR", "RESULT_INVALID"],
        "call" => &["ARG_INVALID", "SERVICE_FAILED", "SEND_REJECTED", "CONVERSION_FAILED", "TOOL_FAILED", "INPUT_CHANGED", "CAPABILITY_MISSING", "DEPENDENCY_MISSING", "EFFECT_UNKNOWN"],
        "deliver" => &["RESULT_INVALID", "INPUT_CHANGED", "EFFECT_UNKNOWN", "STORE_FAILED"],
        _ => return false,
    };
    own.contains(&code) || active.contains(&code)
}

/// Every error object in every frame is the bare Q4 triple; the executor reports only its own codes.
fn q4_only(o: &Outcome) -> usize {
    let mut n = 0;
    for f in &o.frames {
        let j = parse(&f.body, &ParseOptions::WIRE).unwrap();
        let Some(e) = j.get("error") else { continue };
        if matches!(e, Json::Null) { continue; }
        let keys: Vec<&str> = match e { Json::Obj(kv) => kv.iter().map(|(k, _)| k.as_str()).collect(), _ => panic!("error is not an object: {}", f.body) };
        assert_eq!(keys.len(), 3, "{}", f.body);
        let (code, phase) = (e.get("code").and_then(Json::as_str).unwrap(), e.get("phase").and_then(Json::as_str).unwrap());
        assert_eq!(e.get("retryable"), Some(&Json::Bool(false)), "{}", f.body);
        assert!(allowed(phase, code), "{phase}/{code} not allowed by Q4: {}", f.body);
        if f.from == 'J' {
            let kind = j.get("kind").and_then(Json::as_str).unwrap();
            let ok = matches!((phase, code), ("prepare", "SDK_UNSUPPORTED") | ("run", "SCRIPT_ERROR") | ("run", "RESULT_INVALID") | ("call", "ARG_INVALID") | ("call", "SERVICE_FAILED") | (_, "LIMIT_EXCEEDED") | ("call", "PROTOCOL_ERROR"));
            assert!(ok, "executor may not report {phase}/{code} ({kind})");
        }
        n += 1;
    }
    n
}

/// The default diagnostic: the end, the error and the host's stage record. None may carry the marker.
fn clean(o: &Outcome, what: &str) {
    let mut diag = format!("{} {:?}", o.end, o.error.as_ref().map(|e| (e.code.as_str(), e.phase.as_str())));
    for s in &o.stages { diag.push_str(&cs_harness::encode(&s.detail)); }
    if let Some(n) = o.note { diag.push_str(n); }
    assert!(!diag.contains(MARK), "{what}: raw content reached the default diagnostic: {diag}");
    for f in o.frames.iter().filter(|f| f.from == 'J') {
        let kind = parse(&f.body, &ParseOptions::WIRE).unwrap().get("kind").and_then(Json::as_str).unwrap().to_string();
        if kind == "fail" { assert!(!f.body.contains(MARK), "{what}: the executor's fail frame carries raw content"); }
    }
}

#[test]
fn a_thrown_error_reaches_the_host_as_a_bare_code() {
    for (name, body) in [
        ("throw-error", format!("  throw new Error(\"{MARK} at /Users/someone/secret.txt\");")),
        ("throw-string", format!("  throw \"{MARK}\";")),
        ("throw-object", format!("  throw {{ code: \"SERVICE_FAILED\", phase: \"call\", retryable: false, detail: \"{MARK}\" }};")),
        ("reject-late", format!("  await Promise.resolve(0);\n  throw new TypeError(ctx.input.text + \"{MARK}\");")),
    ] {
        let o = on_both_engines(&pkg("copyText", "normal", "", "", &body), &Case::new(name, "正文"), "k6");
        assert_eq!((o.end.as_str(), o.delivery), ("SCRIPT_ERROR", "none"), "{name}");
        assert_eq!(o.error.as_ref().unwrap().phase.as_str(), "run", "{name}");
        assert!(q4_only(&o) >= 2, "{name}: fail and finish both carry the triple");
        clean(&o, name);
        assert_eq!(o.clipboard.recorded.len(), 0, "{name}: nothing delivered");
    }
}

#[test]
fn a_result_that_breaks_k4_is_reported_without_its_content() {
    let body = format!("  return {{ type: \"text\", text: \"{MARK}\", extra: 1 }};");
    let o = on_both_engines(&pkg("copyText", "normal", "", "", &body), &Case::new("bad-result", "正文"), "k6");
    assert_eq!(o.end, "RESULT_INVALID");
    q4_only(&o);
    clean(&o, "bad-result");
}

#[test]
fn bad_call_arguments_are_reported_without_the_arguments() {
    let m = r#"{"id":"me.k6translate","name":"翻译诊断","description":"检查参数不进诊断","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[{"op":"process.translate","service":"translate.demo","types":["text"],"credential":"token"}],"settings":[{"key":"token","label":"翻译服务凭据","type":"secret","required":true}],"dependencies":[],"assets":[]}"#;
    for (name, args) in [
        ("bad-language", format!("service: \"translate.demo\", text: ctx.input.text, to: \"{MARK}\"")),
        ("bad-extra", format!("service: \"translate.demo\", text: ctx.input.text, to: \"en\", model: \"{MARK}\"")),
    ] {
        let pkg = format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  const text = await ctx.process.translate({{ {args} }});\n  return {{ type: \"text\", text }};\n}}\n");
        let mut c = Case::new(name, &format!("周五交付{MARK}"));
        c.mode = RunMode::Real;
        c.bind = vec!["token".into()];
        let o = on_both_engines(&pkg, &c, "k6");
        assert_eq!((o.end.as_str(), o.error.as_ref().unwrap().phase.as_str()), ("ARG_INVALID", "call"), "{name}");
        q4_only(&o);
        assert!(o.frames.iter().any(|f| f.body.contains(MARK)), "{name}: the marker did travel in the call itself");
        clean(&o, name);
    }
}

#[test]
fn tool_streams_and_arguments_stay_out_of_a_failed_call_diagnostic() {
    let body = format!("  const r = await ctx.local.exec({{ key: \"toolA\", args: [\"--x\", \"{MARK}\"], stdin: ctx.input.text }});\n  return {{ type: \"panel\", items: [{{ label: \"结果\", text: String(r.exitCode) }}] }};");
    let long = format!("{MARK}{}", "e".repeat(STREAM_MAX)).into_bytes();
    for (name, script) in [
        ("stderr-over", ToolScript::Exit { code: 1, stdout: vec![], stderr: long.clone() }),
        ("stdout-undecodable", ToolScript::Exit { code: 0, stdout: [MARK.as_bytes(), &[0xe4, 0xb8][..]].concat(), stderr: MARK.as_bytes().to_vec() }),
        ("crash", ToolScript::Crash),
    ] {
        let o = on_both_engines(&tool_pkg(&body), &tool_case(name, script), "k6");
        assert_ne!(o.end, "OK", "{name}");
        q4_only(&o);
        assert!(o.frames.iter().any(|f| f.body.contains(MARK)), "{name}: the marker did travel in the call itself");
        // The handed-over request is the host's own audit of what it sent; the failure diagnostic is not.
        let mut diag = format!("{} {:?}", o.end, o.error.as_ref().map(|e| (e.code.as_str(), e.phase.as_str())));
        for s in o.stages.iter().filter(|s| s.status != "started") { diag.push_str(&cs_harness::encode(&s.detail)); }
        assert!(!diag.contains(MARK), "{name}: {diag}");
        assert!(o.items.iter().all(|i| !i.text.contains(MARK)), "{name}: no partial stream reached the result");
    }
}

#[test]
fn import_diagnostics_carry_position_only() {
    use cs_contract::package::import_text;
    let bad = [
        pkg("copyText", "normal", "", "", "  return 1;").replacen("诊断检查", &format!("{MARK}\u{202E}"), 1),
        pkg("copyText", "normal", "", "", "  return 1;").replacen("\"tier\":\"normal\"", &format!("\"tier\":\"{MARK}\""), 1),
        pkg("copyText", "normal", "", "", &format!("  return eval(\"{MARK}\");")),
    ];
    for t in &bad {
        let d = import_text(t, &cs_checks::Es2022Strict).unwrap_err();
        let shown = format!("{d:?}");
        assert!(!shown.contains(MARK) && !shown.contains("eval"), "{shown}");
        assert!(d.line.is_some() && d.column.is_some(), "{shown}");
    }
}
