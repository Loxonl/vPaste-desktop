//! P9-01: `ctx.ui.progress({step,total,label})` is in the SDK (07-sdk K3, the generation
//! spec) and in the engine's `ui` surface, but the lab host answered it with
//! CAPABILITY_MISSING. The host now checks it (core::k4::progress) and replies `null`;
//! a bad call ends the run with ARG_INVALID in the call phase and is never shown.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_harness::*;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn run(pkg: &str, c: &Case) -> Outcome { on_both_engines(pkg, c, "84") }
fn statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn package(body: &str) -> String {
    let m = r#"{"id":"example.progress","name":"逐行加编号","description":"逐行处理并报告进度","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[{"op":"ui"}],"settings":[],"dependencies":[],"assets":[]}"#;
    let p = format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n");
    cs_contract::package::import_text(&p, &cs_checks::Es2022Strict).expect("the progress sample imports");
    p
}

#[test]
fn progress_is_shown_and_answered_with_null() {
    let body = "  const lines = ctx.input.text.split(\"\\n\");\n  const out = [];\n  for (let i = 0; i < lines.length; i++) {\n    const r = await ctx.ui.progress({ step: i, total: lines.length, label: \"处理中\" });\n    if (r !== null) throw new Error(\"progress must answer null\");\n    out.push((i + 1) + \". \" + lines[i]);\n  }\n  await ctx.ui.progress({ step: lines.length, total: lines.length, label: \"完成\" });\n  return { type: \"text\", text: out.join(\"\\n\") };";
    let o = run(&package(body), &Case::new("progress-ok", "甲\n乙\n丙"));
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("OK", "copied", "1. 甲\n2. 乙\n3. 丙"));
    assert_eq!(statuses(&o, "progress"), ["shown"; 4]);
    let last = o.stages.iter().filter(|s| s.stage == "progress").last().unwrap();
    assert_eq!(last.detail, j(r#"{"label":"完成","step":3,"total":3}"#));
    // Progress is not a question: no form is counted, nothing waits on the user.
    assert_eq!(o.asks, 0);
}

#[test]
fn a_bad_progress_call_ends_with_arg_invalid_and_is_not_shown() {
    for (name, args, ptr) in [
        ("step-over", r#"{ step: 4, total: 3, label: "x" }"#, "/step"),
        ("step-negative", r#"{ step: -1, total: 3, label: "x" }"#, "/step"),
        ("total-zero", r#"{ step: 0, total: 0, label: "x" }"#, "/total"),
        ("label-blank", r#"{ step: 0, total: 1, label: "  " }"#, "/label"),
        ("label-long", r#"{ step: 0, total: 1, label: "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一" }"#, "/label"),
        ("extra-key", r#"{ step: 0, total: 1, label: "x", color: "red" }"#, "/"),
        ("missing-label", r#"{ step: 0, total: 1 }"#, "/"),
    ] {
        let body = format!("  await ctx.ui.progress({args});\n  return {{ type: \"text\", text: \"never\" }};");
        let o = run(&package(&body), &Case::new(&format!("progress-{name}"), "x"));
        assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("ARG_INVALID", "none", "old"), "{name}");
        assert_eq!(statuses(&o, "progress"), ["refused"], "{name}");
        let d = &o.stages.iter().find(|s| s.stage == "progress").unwrap().detail;
        assert_eq!(d.get("field"), Some(&Json::str(ptr)), "{name}");
    }
}
