//! P9-02 / P9-03: the offline author check. It calls the real import validator (contract +
//! the ES2022 strict pre-parse + the SDK compatibility stage) and never runs the script; it
//! only explains what the validator decided: where (line and column, field path), what kind
//! of problem, and a fixed repair example. Static hints (undeclared capability, a call
//! argument with the wrong keys, a return literal of the wrong type) never change the
//! accept/reject decision, which stays the importer's alone.
use cs_checks::author::{check_text, explain_run, Kind, Level, Report};
use cs_contract::json::{parse, Json, ParseOptions};
use std::process::Command;

fn k5() -> Vec<String> { cs_fixtures::k5_samples(&cs_fixtures::design_dir()) }
fn trim() -> String { k5().into_iter().find(|x| x.contains("\"id\":\"local.trim\"")).unwrap() }
fn pkg(manifest_edit: &dyn Fn(&str) -> String, body: &str) -> String {
    let m = r#"{"id":"local.sample","name":"样例","description":"作者检查样例","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {}\nasync function run(ctx) {{\n{body}\n}}\n", manifest_edit(m))
}
fn same(m: &str) -> String { m.to_string() }
fn errors(r: &Report) -> Vec<cs_checks::author::Finding> { r.findings.iter().filter(|f| f.level == Level::Error).cloned().collect() }
fn hints(r: &Report) -> Vec<cs_checks::author::Finding> { r.findings.iter().filter(|f| f.level == Level::Hint).cloned().collect() }
/// 1-based column of the first occurrence of `needle` on 1-based line `line`, in scalars.
fn col(text: &str, line: usize, needle: &str) -> usize {
    let l = text.lines().nth(line - 1).unwrap();
    l[..l.find(needle).unwrap_or_else(|| panic!("{needle} not on line {line}"))].chars().count() + 1
}

#[test]
fn version_incompatible_points_at_the_value_and_says_what_to_write() {
    let t = trim().replace("\"sdk\":\"1.0\"", "\"sdk\":\"1.9\"");
    let r = check_text(&t);
    assert!(r.accepted && !r.runnable, "imports as a draft, cannot run");
    let f = &errors(&r)[0];
    assert_eq!((f.kind, f.code, f.field.as_deref(), f.line, f.column), (Kind::Version, Some("SDK_UNSUPPORTED"), Some("/sdk"), Some(2), Some(col(&t, 2, "\"1.9\""))));
    assert!(f.fix.contains("\"sdk\":\"1.0\""), "{}", f.fix);
    let t = trim().replacen("script 1", "script 2", 1);
    let r = check_text(&t);
    let f = &errors(&r)[0];
    assert_eq!((r.accepted, f.kind, f.line, f.column), (false, Kind::Version, Some(1), Some(1)));
    assert!(f.fix.contains("// @vpaste-script 1"));
}

#[test]
fn field_errors_name_the_field_and_its_column() {
    let t = pkg(&|m| m.replace("\"copyText\"", "\"clipboardAll\""), "  return { type: \"text\", text: ctx.input.text };");
    let f = &errors(&check_text(&t))[0];
    assert_eq!((f.kind, f.field.as_deref(), f.line, f.column), (Kind::Field, Some("/output"), Some(2), Some(col(&t, 2, "\"clipboardAll\""))));
    assert!(f.fix.contains("copyText") && f.fix.contains("mailReceipt"));
    // An unknown key is named locally and the fix is to delete it.
    let t = pkg(&|m| m.replace("\"assets\":[]", "\"assets\":[],\"autorun\":true"), "  return { type: \"text\", text: \"\" };");
    let f = &errors(&check_text(&t))[0];
    assert_eq!((f.kind, f.field.as_deref()), (Kind::Field, Some("/autorun")));
    assert!(f.message.contains("autorun") && f.fix.contains("删除"), "{} / {}", f.message, f.fix);
    assert!(!f.fix.contains("autorun"), "the fix is a fixed template, never script text");
    // A setting with an unknown type.
    let t = pkg(&|m| m.replace("\"settings\":[]", r#""settings":[{"key":"n","label":"数量","type":"number","required":false}]"#), "  return { type: \"text\", text: \"\" };");
    let f = &errors(&check_text(&t))[0];
    assert_eq!((f.kind, f.field.as_deref(), f.column), (Kind::Field, Some("/settings/0/type"), Some(col(&t, 2, "\"number\""))));
    assert!(f.fix.contains("choice") && f.fix.contains("secret"));
    // JSON syntax inside the manifest: the parser's own reason, not a generic one.
    let t = pkg(&|m| m.replace("\"tier\":\"normal\"", "\"tier\":\"normal\",\"tier\":\"normal\""), "  return { type: \"text\", text: \"\" };");
    let f = &errors(&check_text(&t))[0];
    assert_eq!((f.kind, f.line), (Kind::Manifest, Some(2)));
    assert!(f.message.contains("重复"), "{}", f.message);
}

#[test]
fn a_capability_used_but_not_declared_is_a_located_hint_and_tier_is_an_error() {
    let t = pkg(&same, "  const a = await ctx.ui.ask({ title: \"前缀\", fields: [{ key: \"p\", label: \"前缀\", type: \"text\", required: true }] });\n  return { type: \"text\", text: a.p + ctx.input.text };");
    let r = check_text(&t);
    assert!(r.accepted && r.runnable, "the importer accepts it; the run would stop at the call");
    let h = &hints(&r)[0];
    assert_eq!((h.kind, h.line, h.column), (Kind::Capability, Some(4), Some(col(&t, 4, "ctx.ui.ask"))));
    assert!(h.fix.contains("{\"op\":\"ui\"}"));
    // Declared but never called: least privilege.
    let t = pkg(&|m| m.replace("\"permissions\":[]", "\"permissions\":[{\"op\":\"ui\"}]"), "  return { type: \"text\", text: ctx.input.text };");
    let h = &hints(&check_text(&t))[0];
    assert_eq!((h.kind, h.field.as_deref()), (Kind::Capability, Some("/permissions/0")));
    // local.exec needs tier high: the importer refuses, located at /tier.
    let t = pkg(&|m| m.replace("\"permissions\":[]", "\"permissions\":[{\"op\":\"local.exec\",\"key\":\"toolA\"}]").replace("\"dependencies\":[]", r#""dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}]"#),
        "  const r = await ctx.local.exec({ key: \"toolA\", args: [], stdin: \"\" });\n  return { type: \"text\", text: r.stdout };");
    let r = check_text(&t);
    let f = &errors(&r)[0];
    assert_eq!((r.accepted, f.kind, f.code, f.field.as_deref(), f.column), (false, Kind::Capability, Some("PERMISSION_DENIED"), Some("/tier"), Some(col(&t, 2, "\"normal\""))));
    assert!(f.fix.contains("\"tier\":\"high\""));
}

#[test]
fn invalid_parameters_are_hinted_statically_and_explained_at_run_time() {
    let t = pkg(&|m| m.replace("\"permissions\":[]", "\"permissions\":[{\"op\":\"ui\"}]"), "  await ctx.ui.progress({ step: 1, total: 3 });\n  return { type: \"text\", text: ctx.input.text };");
    let h = &hints(&check_text(&t))[0];
    assert_eq!((h.kind, h.line, h.column), (Kind::Param, Some(4), Some(col(&t, 4, "{ step"))));
    assert!(h.message.contains("label") && h.fix.contains("{ step, total, label }"), "{} / {}", h.message, h.fix);
    let r = explain_run("ARG_INVALID", None, Some("ui.progress"), Some("/label"));
    assert_eq!((r.kind, r.field.as_deref()), (Kind::Param, Some("/label")));
    assert!(r.fix.contains("label"));
}

#[test]
fn a_return_of_the_wrong_type_is_hinted_where_it_is_and_explained_at_run_time() {
    let t = pkg(&|m| m.replace("\"copyText\"", "\"panel\""), "  return { type: \"text\", text: ctx.input.text };");
    let h = &hints(&check_text(&t))[0];
    assert_eq!((h.kind, h.line, h.column), (Kind::Result, Some(4), Some(col(&t, 4, "{ type"))));
    assert!(h.fix.contains("type: \"panel\"") && h.fix.contains("items"));
    let r = explain_run("RESULT_INVALID", Some("panel"), None, None);
    assert_eq!(r.kind, Kind::Result);
    assert!(r.fix.contains("items"));
}

#[test]
fn missing_or_mismatched_package_resources_are_located() {
    let data = "AAEC"; // three bytes
    let t = pkg(&|m| m.replace("\"normal\"", "\"high\"").replace("\"permissions\":[]", "\"permissions\":[{\"op\":\"local.exec\",\"key\":\"toolA\"}]")
        .replace("\"assets\":[]", &format!(r#""assets":[{{"key":"toolA","platform":"both","sha256":"{}","data":"{data}"}}]"#, "0".repeat(64))),
        "  const r = await ctx.local.exec({ key: \"toolA\", args: [], stdin: \"\" });\n  return { type: \"text\", text: r.stdout };");
    let f = &errors(&check_text(&t))[0];
    assert_eq!((f.kind, f.field.as_deref(), f.column), (Kind::Assets, Some("/assets/0/sha256"), Some(col(&t, 2, &format!("\"{}\"", "0".repeat(64))))));
    assert!(f.fix.contains("SHA-256"));
    // A program key with neither a tool dependency nor an asset.
    let t = pkg(&|m| m.replace("\"normal\"", "\"high\"").replace("\"permissions\":[]", "\"permissions\":[{\"op\":\"local.exec\",\"key\":\"toolA\"}]"),
        "  const r = await ctx.local.exec({ key: \"toolA\", args: [], stdin: \"\" });\n  return { type: \"text\", text: r.stdout };");
    let f = &errors(&check_text(&t))[0];
    assert_eq!((f.kind, f.field.as_deref()), (Kind::Assets, Some("/permissions/0")));
    assert!(f.fix.contains("\"kind\":\"tool\""));
    let r = explain_run("DEPENDENCY_MISSING", None, None, None);
    assert_eq!(r.kind, Kind::Assets);
}

#[test]
fn body_mistakes_name_the_token_and_the_fix() {
    let t = pkg(&same, "  const seen = new Set();\n  return { type: \"text\", text: ctx.input.text };");
    let f = &errors(&check_text(&t))[0];
    assert_eq!((f.kind, f.line, f.column), (Kind::Body, Some(4), Some(col(&t, 4, "Set"))));
    assert!(f.message.contains("Set") && f.fix.contains("Object.create(null)"));
    let t = trim().replace("async function run(ctx) {", "function helper() { return 1; }\nasync function run(ctx) {");
    let f = &errors(&check_text(&t))[0];
    assert_eq!((f.kind, f.line), (Kind::Header, Some(3)));
    let t = format!("{}const X = 1;\n", trim());
    let f = &errors(&check_text(&t))[0];
    assert_eq!(f.kind, Kind::Body);
    assert!(f.fix.contains("run 里面"), "{}", f.fix);
    let t = pkg(&same, "  return { type: \"text\", text: String(Date.now()) };");
    let f = &errors(&check_text(&t))[0];
    assert!(f.message.contains("Date") && f.fix.contains("设置"), "{}", f.fix);
}

#[test]
fn the_decision_is_always_the_importers() {
    // Every K5 sample and a spread of broken variants: accepted and the error code are
    // exactly what the real import + compatibility stages say.
    let mut corpus = k5();
    let t = trim();
    for (a, b) in [("script 1", "script 2"), ("\"copyText\"", "\"x\""), ("\"1.0.0\"", "\"1.0\""), ("trim()", "trim(Math.random())"), ("\"sdk\":\"1.0\"", "\"sdk\":\"2.0\""), ("{\"id\"", "{/*c*/\"id\"")] {
        corpus.push(t.replacen(a, b, 1));
    }
    corpus.push(format!("{t}\n\n"));
    corpus.push(t.replace('\n', "\r\n"));
    corpus.push(format!("\u{FEFF}{t}"));
    for text in &corpus {
        let r = check_text(text);
        let real = cs_contract::package::import_text(text, &cs_checks::Es2022Strict);
        assert_eq!(r.accepted, real.is_ok(), "{text}");
        match real {
            Ok(p) => {
                assert_eq!(r.digest.as_deref(), Some(p.digest.as_str()));
                assert_eq!(r.runnable, cs_contract::package::check_sdk(&p).is_ok());
            }
            Err(d) => assert_eq!(errors(&r)[0].code, Some(d.code.as_str())),
        }
    }
}

#[test]
fn the_offline_entry_never_runs_the_script_and_reports_in_text_and_json() {
    // No engine in the dependency graph of the check: it cannot run a script at all.
    let cargo = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    let deps = cargo.split("[dependencies]").nth(1).unwrap().split("\n[").next().unwrap();
    assert!(!deps.contains("cs-engine") && !deps.contains("rquickjs") && !deps.contains("cs-executor"), "{deps}");
    let dir = std::env::temp_dir().join(format!("cs-check-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let good = dir.join("good.vps");
    let bad = dir.join("bad.vps");
    // A body that would loop forever if anything ran it.
    std::fs::write(&good, pkg(&same, "  while (true) {}\n  return { type: \"text\", text: \"\" };")).unwrap();
    std::fs::write(&bad, trim().replace("\"copyText\"", "\"clipboardAll\"")).unwrap();
    let bin = env!("CARGO_BIN_EXE_cs-check");
    let ok = Command::new(bin).arg(&good).output().unwrap();
    assert_eq!(ok.status.code(), Some(0));
    let text = String::from_utf8(ok.stdout).unwrap();
    assert!(text.contains("可以导入，可以运行"), "{text}");
    let no = Command::new(bin).args(["--json"]).arg(&bad).output().unwrap();
    assert_eq!(no.status.code(), Some(1));
    let j = parse(String::from_utf8(no.stdout).unwrap().trim_end(), &ParseOptions::WIRE).unwrap();
    let file = &j.as_arr().unwrap()[0];
    assert_eq!(file.get("accepted"), Some(&Json::Bool(false)));
    let f0 = &file.get("findings").unwrap().as_arr().unwrap()[0];
    assert_eq!((f0.get("code"), f0.get("field"), f0.get("line")), (Some(&Json::str("FORMAT_INVALID")), Some(&Json::str("/output")), Some(&Json::Int(2))));
    // A repair prompt for an external AI: host facts and fixed templates only, no script text.
    let p = Command::new(bin).args(["--prompt"]).arg(&bad).output().unwrap();
    let prompt = String::from_utf8(p.stdout).unwrap();
    assert!(prompt.contains("第 2 行") && prompt.contains("copyText"), "{prompt}");
    for banned in ["clipboardAll", "local.trim", "去掉首尾空白", "async function", dir.to_str().unwrap()] { assert!(!prompt.contains(banned), "{banned} in {prompt}"); }
    assert_eq!(Command::new(bin).output().unwrap().status.code(), Some(2), "no file: usage");
    std::fs::remove_dir_all(&dir).unwrap();
}
