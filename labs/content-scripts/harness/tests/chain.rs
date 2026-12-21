//! P8-05: document, online and tool steps chained in one script, on both engines plus
//! replay, with every simulated step labelled as such.
//! - Order → PDF → mail with the PDF attached: simulation (simulated converter, simulated
//!   send, nothing received), real with no converter (refused at the PDF step, nothing
//!   sent), real with the stand-in converter (one send, the derived file attached).
//! - Scopes do not stand in for each other: file names are a scope of their own on the
//!   grant page, a path never reaches the script, and file bodies cannot be handed to the
//!   translation service at all; a new category (an answer) is asked for again.
//! - Tool output never reaches an online service: see tool.rs
//!   `tool_output_cannot_be_sent_to_an_online_service`, kept there.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_harness::*;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn run(pkg: &str, c: &Case) -> Outcome { on_both_engines(pkg, c, "82") }
fn statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn detail<'a>(o: &'a Outcome, name: &str, status: &str) -> &'a Json { &o.stages.iter().find(|s| s.stage == name && s.status == status).unwrap().detail }
fn counts(o: &Outcome) -> String { encode_jcs(&o.counts_json()) }
fn package(id: &str, input: &str, perms: &str, output: &str, settings: &str, body: &str) -> String {
    let m = format!(r#"{{"id":"{id}","name":"串联样例","description":"串联文档与在线步骤","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["{input}"],"output":"{output}","permissions":{perms},"settings":{settings},"dependencies":[],"assets":[]}}"#);
    let p = format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n");
    cs_contract::package::import_text(&p, &cs_checks::Es2022Strict).expect("the chain sample imports");
    p
}
const ACCOUNT: &str = r#"[{"key":"account","label":"邮箱账号凭据","type":"secret","required":true}]"#;
const TOKEN: &str = r#"[{"key":"token","label":"翻译服务凭据","type":"secret","required":true}]"#;
fn pdf_then_mail() -> String {
    package("example.chainpdfmail", "files", r#"[{"op":"ui"},{"op":"document.toPdf"},{"op":"mail.send","service":"mail.demo","types":["text","files"],"credential":"account"}]"#, "mailReceipt", ACCOUNT,
        "  const files = await ctx.ui.order(ctx.input.files);\n  const file = await ctx.document.toPdf({ files });\n  const receipt = await ctx.mail.send({ service: \"mail.demo\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject: \"合并文件\", body: \"见附件\", attachments: [file] });\n  return { type: \"receipt\", receipt };")
}
fn abc() -> Vec<CaseFile> {
    [("A", "one.png"), ("B", "one.png"), ("C", "three.png")].iter().map(|(l, n)| CaseFile {
        name: n.to_string(), mime: "image/png".into(), bytes: format!("png-bytes-of-{l}").into_bytes(), pages: Some(1), actual: 1 }).collect()
}
fn order(s: &str) -> Answer { Answer::Submit(Json::Arr(s.chars().map(|c| Json::str(source_ref((c as u8 - b'A') as usize))).collect())) }
fn chain_case(name: &str, mode: RunMode, conv: ConverterChoice) -> Case {
    let mut c = Case::files(name, abc());
    c.mode = mode;
    c.converter = conv;
    c.answers = vec![order("CAB")];
    c.previews = vec![PreviewAct::Confirm];
    if mode == RunMode::Real { c.bind = vec!["account".into()]; }
    c
}

#[test]
fn simulated_chain_is_labelled_at_every_step_and_sends_nothing() {
    let o = run(&pdf_then_mail(), &chain_case("chain-sim", RunMode::Simulation, ConverterChoice::StandIn(None)));
    assert_eq!((o.end.as_str(), o.delivery, o.received, o.counts[4]), ("OK", "receipt", [0, 0], Some(0)));
    assert_eq!(detail(&o, "start", "done"), &j(r#"{"mode":"simulation"}"#));
    assert_eq!(detail(&o, "pdf", "accepted").get("converter"), Some(&Json::str("simulated")));
    // The simulated product says what it is in its type and name, never "application/pdf".
    let file = detail(&o, "pdf", "verified").get("file").unwrap();
    assert_eq!((file.get("mime"), file.get("name")), (Some(&Json::str("text/x-vpaste-simulated-pdf")), Some(&Json::str("document.sim.txt"))));
    assert_eq!(encode_jcs(detail(&o, "preview", "shown").get("attachments").unwrap()), r#"["document.sim.txt"]"#);
    assert_eq!(statuses(&o, "send"), ["simulated"]);
    assert_eq!(statuses(&o, "deliver"), ["simulated"]);
    for s in ["probe", "read", "publish", "commit"] { assert_eq!(statuses(&o, s), ["skipped"], "{s}"); }
}

#[test]
fn a_missing_real_converter_stops_the_chain_before_anything_is_sent() {
    let o = run(&pdf_then_mail(), &chain_case("chain-no-converter", RunMode::Real, ConverterChoice::None));
    assert_eq!((o.end.as_str(), o.delivery, o.received, counts(&o)), ("CAPABILITY_MISSING", "none", [0, 0], "[1,1,1,0,0,0,0]".to_string()));
    assert_eq!(o.error.unwrap().phase.as_str(), "call");
    assert_eq!(statuses(&o, "pdf"), ["refused"]);
    assert!(statuses(&o, "preview").is_empty(), "no send preview is ever shown");
    assert!(o.effects.is_empty());
}

#[test]
fn real_chain_with_the_stand_in_converter_sends_once_with_the_derived_file() {
    let o = run(&pdf_then_mail(), &chain_case("chain-stand-in", RunMode::Real, ConverterChoice::StandIn(None)));
    assert_eq!((o.end.as_str(), o.delivery, o.received, o.counts[4]), ("OK", "receipt", [0, 1], Some(1)));
    assert_eq!(detail(&o, "pdf", "accepted").get("converter"), Some(&Json::str("stand-in")), "the stand-in is named, never passed off as a real library");
    assert_eq!(encode_jcs(detail(&o, "preview", "shown").get("attachments").unwrap()), r#"["document.pdf"]"#);
    assert_eq!(o.effects, ["accepted"]);
    // Cancelling the preview: nothing is sent and the derived file stays local.
    let mut c = chain_case("chain-stand-in-back", RunMode::Real, ConverterChoice::StandIn(None));
    c.previews = vec![PreviewAct::Cancel];
    let o = run(&pdf_then_mail(), &c);
    assert_eq!((o.end.as_str(), o.received, o.counts[4]), ("CANCELLED", [0, 0], Some(0)));
}

fn names_translator(body: &str) -> String {
    package("example.trnames", "files", r#"[{"op":"ui"},{"op":"process.translate","service":"translate.demo","types":["text"],"credential":"token"}]"#, "panel", TOKEN, body)
}
const NAMES: &str = "  const t = await ctx.process.translate({ service: \"translate.demo\", text: ctx.input.files.map((f) => f.name).join(\"\\n\"), to: \"en\" });\n  return { type: \"panel\", items: [{ label: \"译名\", text: t }] };";
fn scope_case(name: &str, answers: Vec<Answer>) -> Case {
    let mut c = Case::files(name, abc());
    c.converter = ConverterChoice::None;
    c.bind = vec!["token".into()];
    c.answers = answers;
    c
}
fn scope(o: &Outcome, nth: usize) -> String {
    encode_jcs(o.stages.iter().filter(|s| s.stage == "grant" && s.status == "shown").nth(nth).expect("a grant page").detail.get("scope").expect("the page names its scope"))
}

#[test]
fn file_names_are_their_own_scope_and_a_new_category_is_asked_again() {
    let o = run(&names_translator(NAMES), &scope_case("scope-file-names", vec![Answer::Submit(Json::str("remember"))]));
    assert_eq!((o.end.as_str(), o.received), ("OK", [1, 0]));
    // The page says file names, not "selected text"; the token setting is never part of it.
    assert_eq!(scope(&o, 0), r#"["fileNameAttrs"]"#);
    let twice = "  const a = await ctx.process.translate({ service: \"translate.demo\", text: ctx.input.files[0].name, to: \"en\" });\n  const n = await ctx.ui.ask({ title: \"备注\", fields: [{ key: \"note\", label: \"备注\", type: \"text\", required: true }] });\n  const b = await ctx.process.translate({ service: \"translate.demo\", text: n.note, to: \"en\" });\n  return { type: \"panel\", items: [{ label: \"1\", text: a }, { label: \"2\", text: b }] };";
    let o = run(&names_translator(twice), &scope_case("scope-then-answer", vec![Answer::Submit(Json::str("remember")), Answer::Submit(j(r#"{"note":"周五"}"#)), Answer::Submit(Json::str("once"))]));
    assert_eq!(statuses(&o, "grant"), ["shown", "given", "shown", "given"]);
    assert_eq!(scope(&o, 1), r#"["answer","fileNameAttrs","serviceResult:translate.demo"]"#);
    // Denying the widened scope ends the run before the second request.
    let o = run(&names_translator(twice), &scope_case("scope-then-answer-deny", vec![Answer::Submit(Json::str("remember")), Answer::Submit(j(r#"{"note":"周五"}"#)), Answer::Submit(Json::str("deny"))]));
    assert_eq!((o.end.as_str(), o.received), ("PERMISSION_DENIED", [1, 0]));
}

#[test]
fn a_path_never_reaches_the_script_and_file_bodies_cannot_be_sent_for_translation() {
    let o = run(&names_translator(NAMES), &scope_case("scope-no-path", vec![Answer::Submit(Json::str("once"))]));
    let start = o.frames.iter().find(|f| f.body.contains("\"kind\":\"start\"")).unwrap();
    let files = j(&start.body).get("input").and_then(|i| i.get("files")).cloned().unwrap();
    for f in files.as_arr().unwrap() {
        let Json::Obj(kv) = f else { panic!("a file object") };
        assert_eq!(kv.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["mime", "name", "ref", "size"], "leaf name and attributes only");
        let name = f.get("name").and_then(Json::as_str).unwrap();
        assert!(!name.contains('/') && !name.contains('\\'), "{name}");
    }
    // The translation service takes text only: a manifest asking it to take files is
    // refused at import, so file bodies have no way to it.
    let m = r#"{"id":"example.trbodies","name":"翻译文件","description":"把文件交给翻译","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["files"],"output":"panel","permissions":[{"op":"process.translate","service":"translate.demo","types":["text","files"],"credential":"token"}],"settings":[],"dependencies":[],"assets":[]}"#;
    let p = format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  return {{ type: \"panel\", items: [] }};\n}}\n");
    let e = cs_contract::package::import_text(&p, &cs_checks::Es2022Strict).unwrap_err();
    assert_eq!((e.code.as_str(), e.field.as_deref()), ("FORMAT_INVALID", Some("/permissions/0/types")));
    // A derived file is content: it may only leave as a declared mail attachment.
    let undeclared = package("example.chainundeclared", "files", r#"[{"op":"ui"},{"op":"document.toPdf"},{"op":"mail.send","service":"mail.demo","types":["text"],"credential":"account"}]"#, "mailReceipt", ACCOUNT,
        "  const files = await ctx.ui.order(ctx.input.files);\n  const file = await ctx.document.toPdf({ files });\n  const receipt = await ctx.mail.send({ service: \"mail.demo\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject: \"合并文件\", body: \"见附件\", attachments: [file] });\n  return { type: \"receipt\", receipt };");
    let mut c = chain_case("chain-attachment-undeclared", RunMode::Real, ConverterChoice::StandIn(None));
    c.previews.clear();
    let o = run(&undeclared, &c);
    assert_eq!((o.end.as_str(), o.received, o.counts[4]), ("PERMISSION_DENIED", [0, 0], Some(0)));
}
