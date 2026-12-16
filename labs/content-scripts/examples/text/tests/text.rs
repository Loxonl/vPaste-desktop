//! Work order 30: text examples on both engines through the shared harness.
//! Trim, a prefix ask (V4 "ask": single, multi, cancel, invalid), multiple results
//! (K5 local.compare), empty values and labels, and temporary processing that never
//! writes by itself. Every case also replays from its tape.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_examples_text::*;
use cs_fixtures::*;
use cs_harness::*;

fn run(pkg: &str, case: &Case) -> Outcome { on_both_engines(pkg, case, "30") }
fn ask_vector() -> Json { find(&load_vectors(&design_dir()).boundaries, "ask").clone() }
fn body(f: &FrameRec) -> Json { parse(&f.body, &ParseOptions::WIRE).unwrap() }
fn kinds(o: &Outcome) -> Vec<String> {
    o.frames.iter().map(|f| format!("{}:{}", f.from, body(f).get("kind").and_then(Json::as_str).unwrap())).collect()
}
fn frame<'a>(o: &'a Outcome, kind: &str) -> Json {
    o.frames.iter().map(body).find(|b| b.get("kind").and_then(Json::as_str) == Some(kind)).unwrap_or_else(|| panic!("no {kind} frame"))
}
fn rows(o: &Outcome) -> Vec<(String, String)> { o.items.iter().map(|i| (i.label.clone(), i.text.clone())).collect() }
fn stage_statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn counts(o: &Outcome) -> String { encode(&o.counts_json()) }
fn jcs(j: Option<&Json>) -> String { encode(j.expect("present")) }
fn with_answers(mut c: Case, a: Vec<Answer>) -> Case { c.answers = a; c }

// ---------------------------------------------------------------- trim

#[test]
fn trim_selection_and_temporary() {
    let pkg = k5("local.trim");
    let o = run(&pkg, &Case::new("trim", "  a  b  "));
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("OK", "copied", "a  b"));
    let mut c = Case::new("trim-once", "  a  b  ");
    c.source = Source::UseOnce;
    c.paused = true;
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery, o.panel.as_deref()), ("OK", "panel", Some("a  b")));
    assert_eq!((counts(&o).as_str(), o.clipboard.epoch, o.clipboard.text.as_str()), ("[1,1,0,0,0,0,0]", 17, "old"));
}

// ---------------------------------------------------------------- V4 ask

#[test]
fn ask_single_field_uses_answer_prefix() {
    let v = ask_vector();
    let single = v.get("single").unwrap();
    let pkg = package("example.prefix");
    let c = with_answers(Case::new("ask-single", single.get("input").and_then(Json::as_str).unwrap()), vec![Answer::Submit(single.get("user").unwrap().clone())]);
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "copied"));
    assert_eq!(o.clipboard.text, single.get("text").and_then(Json::as_str).unwrap());
    assert_eq!(kinds(&o), ["H:hello", "J:ready", "H:start", "J:call", "H:reply", "J:result", "H:finish"]);
    let call = frame(&o, "call");
    assert_eq!(call.get("op").and_then(Json::as_str), Some("ui.ask"));
    assert_eq!(jcs(call.get("args").unwrap().get("title")), jcs(v.get("title")));
    assert_eq!(jcs(call.get("args").unwrap().get("fields")), jcs(single.get("fields")));
    assert_eq!(jcs(frame(&o, "reply").get("value")), jcs(single.get("answer")));
    assert_eq!((o.asks, o.replies), (1, 1));
    assert_eq!(counts(&o), "[1,1,1,0,0,0,1]");
}

#[test]
fn ask_multi_keeps_false_and_empty_and_omits_absent() {
    let v = ask_vector();
    let multi = v.get("multi").unwrap();
    let c = with_answers(Case::new("ask-multi", "x"), vec![Answer::Submit(multi.get("user").unwrap().clone())]);
    let o = run(&package("example.askecho"), &c);
    assert_eq!(jcs(frame(&o, "call").get("args").unwrap().get("fields")), jcs(multi.get("fields")), "the lab script asks exactly V4's fields");
    assert_eq!(jcs(frame(&o, "reply").get("value")), jcs(multi.get("answer")));
    for k in multi.get("absent").and_then(Json::as_arr).unwrap() {
        assert!(frame(&o, "reply").get("value").unwrap().get(k.as_str().unwrap()).is_none());
    }
    // What the script itself sees: read by key, read-only, suffix not an own key.
    assert_eq!(rows(&o), [
        ("keepLines".into(), "boolean:false".into()), ("prefix".into(), "string:".into()), ("tone".into(), "string:自然".into()),
        ("frozen".into(), "true".into()), ("hasSuffix".into(), "false".into()),
    ] as [(String, String); 5]);
    assert_eq!((o.end.as_str(), o.delivery, counts(&o).as_str()), ("OK", "panel", "[1,1,1,0,0,0,0]"));
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str()), (17, "old"), "a panel never writes");
}

#[test]
fn ask_cancel_has_no_reply_and_no_later_call() {
    let exp = ask_vector().get("cancel").unwrap().clone();
    let o = run(&package("example.prefix"), &with_answers(Case::new("ask-cancel", "x"), vec![Answer::Cancel]));
    assert_eq!(o.end, exp.get("end").and_then(Json::as_str).unwrap());
    assert_eq!(o.delivery, exp.get("delivery").and_then(Json::as_str).unwrap());
    assert_eq!(o.replies as i64, exp.get("replyCount").and_then(Json::as_int).unwrap());
    assert_eq!(kinds(&o), ["H:hello", "J:ready", "H:start", "J:call", "H:finish"]);
    let calls_after = o.frames.iter().skip_while(|f| !f.body.contains("\"kind\":\"finish\"")).filter(|f| f.from == 'J').count();
    assert_eq!(calls_after as i64 + o.late_bytes_discarded as i64, exp.get("subsequentCalls").and_then(Json::as_int).unwrap());
    let fin = frame(&o, "finish");
    assert_eq!(fin.get("error").unwrap().get("phase").and_then(Json::as_str), Some("call"));
    assert_eq!((counts(&o).as_str(), o.clipboard.text.as_str()), ("[1,1,1,0,0,0,0]", "old"));
    assert!(o.clean_eof);
}

#[test]
fn ask_invalid_args_refused_before_asking() {
    let v = ask_vector();
    let multi = v.get("multi").unwrap();
    let fields = multi.get("fields").and_then(Json::as_arr).unwrap();
    let title = v.get("title").and_then(Json::as_str).unwrap();
    for (i, patch) in v.get("invalid").and_then(Json::as_arr).unwrap().iter().enumerate() {
        // Each variant replaces multi's prefix.label or tone.options.
        let (target, key) = if patch.get("label").is_some() { ("prefix", "label") } else { ("tone", "options") };
        let patched: Vec<Json> = fields.iter().map(|f| {
            if f.get("key").and_then(Json::as_str) != Some(target) { return f.clone(); }
            let Json::Obj(m) = f else { unreachable!() };
            Json::Obj(m.iter().map(|(k, x)| (k.clone(), if k == key { patch.get(key).unwrap().clone() } else { x.clone() })).collect())
        }).collect();
        let o = run(&ask_with(title, &Json::Arr(patched)), &Case::new(&format!("ask-invalid-{i}"), "x"));
        assert_eq!(o.end, v.get("invalidEnd").and_then(Json::as_str).unwrap(), "variant {i}");
        assert_eq!(o.error.unwrap().phase.as_str(), "call");
        assert_eq!((o.asks, o.replies, o.delivery), (0, 0, "none"), "variant {i}: nothing shown");
        assert_eq!(stage_statuses(&o, "ask"), ["refused"]);
        assert_eq!(counts(&o), "[1,1,1,0,0,0,0]");
    }
}

#[test]
fn ask_other_refusals() {
    let ok = r#"[{"key":"prefix","label":"前缀","type":"text","required":true}]"#;
    let cases = [
        ("blank-title", "  ", ok.to_string()),
        ("no-fields", "添加前缀", "[]".into()),
        ("secret-field", "添加前缀", r#"[{"key":"token","label":"凭据","type":"secret","required":true}]"#.into()),
        ("duplicate-key", "添加前缀", format!("[{0},{0}]", &ok[1..ok.len() - 1])),
        ("extra-field-key", "添加前缀", r#"[{"key":"prefix","label":"前缀","type":"text","required":true,"hint":"x"}]"#.into()),
        ("bad-default", "添加前缀", r#"[{"key":"tone","label":"语气","type":"choice","required":true,"options":["自然"],"default":"正式"}]"#.into()),
    ];
    for (name, title, fields) in cases {
        let f = parse(&fields, &ParseOptions::WIRE).unwrap();
        let o = run(&ask_with(title, &f), &Case::new(&format!("ask-{name}"), "x"));
        assert_eq!((o.end.as_str(), o.asks, o.delivery), ("ARG_INVALID", 0, "none"), "{name}");
    }
}

#[test]
fn ask_required_blank_blocks_until_a_real_value() {
    let c = with_answers(Case::new("ask-blocked", "x"), vec![
        Answer::Submit(parse(r#"{"prefix":"  "}"#, &ParseOptions::WIRE).unwrap()),
        Answer::Submit(parse(r#"{}"#, &ParseOptions::WIRE).unwrap()),
        Answer::Submit(parse(r#"{"prefix":"[B]","other":"1"}"#, &ParseOptions::WIRE).unwrap()),
        Answer::Submit(parse(r#"{"prefix":"[B]"}"#, &ParseOptions::WIRE).unwrap()),
    ]);
    let o = run(&package("example.prefix"), &c);
    assert_eq!(stage_statuses(&o, "ask"), ["shown", "blocked", "blocked", "blocked", "answered"]);
    assert_eq!((o.replies, o.clipboard.text.as_str()), (1, "[B]x"));
}

#[test]
fn ask_in_temporary_run_shows_panel_only() {
    let mut c = with_answers(Case::new("ask-once", "x"), vec![Answer::Submit(parse(r#"{"prefix":"[A]"}"#, &ParseOptions::WIRE).unwrap())]);
    c.source = Source::UseOnce;
    c.paused = true;
    let o = run(&package("example.prefix"), &c);
    assert_eq!((o.end.as_str(), o.delivery, o.panel.as_deref()), ("OK", "panel", Some("[A]x")));
    assert_eq!((counts(&o).as_str(), o.clipboard.epoch, o.clipboard.text.as_str()), ("[1,1,0,0,0,0,0]", 17, "old"));
}

#[test]
fn ask_real_and_simulation_align() {
    let user = parse(r#"{"prefix":"[A]"}"#, &ParseOptions::WIRE).unwrap();
    let real = run(&package("example.prefix"), &with_answers(Case::new("ask-real", "x"), vec![Answer::Submit(user.clone())]));
    let mut s = with_answers(Case::new("ask-sim", "x"), vec![Answer::Submit(user)]);
    s.mode = RunMode::Simulation;
    let sim = run(&package("example.prefix"), &s);
    align(&real, &sim).unwrap();
    assert_eq!(sim.panel.as_deref(), Some("[A]x"));
    let cancel_real = run(&package("example.prefix"), &with_answers(Case::new("ask-real-cancel", "x"), vec![Answer::Cancel]));
    let mut cs = with_answers(Case::new("ask-sim-cancel", "x"), vec![Answer::Cancel]);
    cs.mode = RunMode::Simulation;
    align(&cancel_real, &run(&package("example.prefix"), &cs)).unwrap();
}

// ---------------------------------------------------------------- multiple results

#[test]
fn compare_card_shows_two_rows_and_writes_nothing() {
    let mut c = Case::new("compare-card", "Ab");
    c.source = Source::Card;
    let o = run(&k5("local.compare"), &c);
    assert_eq!(rows(&o), [("大写".into(), "AB".into()), ("小写".into(), "ab".into())] as [(String, String); 2]);
    assert_eq!((o.end.as_str(), o.delivery, counts(&o).as_str()), ("OK", "panel", "[1,1,0,0,0,0,0]"));
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str()), (17, "old"));
    assert!(o.clipboard.recorded.is_empty());
}

#[test]
fn compare_simulation_aligns() {
    let real = run(&k5("local.compare"), &Case::new("compare-real", "Ab"));
    let mut s = Case::new("compare-sim", "Ab");
    s.mode = RunMode::Simulation;
    let sim = run(&k5("local.compare"), &s);
    align(&real, &sim).unwrap();
    assert_eq!(rows(&sim), rows(&real));
}

#[test]
fn panel_shapes_labels_and_empty_values() {
    let bad = [
        ("no-items", r#"{ type: "panel", items: [] }"#),
        ("blank-label", r#"{ type: "panel", items: [{ label: "  ", text: "a" }] }"#),
        ("empty-label", r#"{ type: "panel", items: [{ label: "", text: "a" }] }"#),
        ("control-label", r#"{ type: "panel", items: [{ label: "a\nb", text: "a" }] }"#),
        ("extra-item-key", r#"{ type: "panel", items: [{ label: "A", text: "a", copy: true }] }"#),
        ("missing-text", r#"{ type: "panel", items: [{ label: "A" }] }"#),
        ("number-text", r#"{ type: "panel", items: [{ label: "A", text: 1 }] }"#),
        ("extra-key", r#"{ type: "panel", items: [{ label: "A", text: "a" }], title: "x" }"#),
        ("text-shape", r#"{ type: "text", text: "a" }"#),
    ];
    for (name, expr) in bad {
        let o = run(&returning("panel", expr), &Case::new(&format!("panel-{name}"), "x"));
        assert_eq!((o.end.as_str(), o.delivery), ("RESULT_INVALID", "none"), "{name}");
        assert!(o.items.is_empty());
    }
    // An empty item text is a value, shown as empty.
    let o = run(&returning("panel", r#"{ type: "panel", items: [{ label: "空", text: "" }, { label: "原文", text: ctx.input.text }] }"#), &Case::new("panel-empty-text", "x"));
    assert_eq!(rows(&o), [("空".into(), "".into()), ("原文".into(), "x".into())] as [(String, String); 2]);
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "panel"));
    // A panel shape for a copyText script is RESULT_INVALID, not a silent panel.
    let o = run(&returning("copyText", r#"{ type: "panel", items: [{ label: "A", text: "a" }] }"#), &Case::new("copy-panel-shape", "x"));
    assert_eq!(o.end, "RESULT_INVALID");
    // An empty text for copyText is held in a panel rather than clearing the clipboard.
    let o = run(&returning("copyText", r#"{ type: "text", text: "" }"#), &Case::new("copy-empty", "x"));
    assert_eq!((o.delivery, o.clipboard.text.as_str(), o.counts[6]), ("panel", "old", Some(0)));
}

#[test]
fn panel_after_revocation_is_not_shown() {
    let mut c = Case::new("compare-revoked", "Ab");
    c.during = During::Revoke;
    let o = run(&k5("local.compare"), &c);
    assert_eq!((o.end.as_str(), o.delivery), ("REVOKED", "none"));
    assert!(o.items.is_empty());
}
