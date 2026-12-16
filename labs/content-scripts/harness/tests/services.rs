//! Work order 33 end to end: the K5 example.translate and example.mail on both engines
//! through the shared core, with fake services that live in this process only. The host's
//! own grant page, send preview, run ledger and receipt ledger decide every step:
//! refusal, return-to-edit, repeated confirmation, expiry and lost contact each end in
//! zero handovers or exactly one. Simulation frames are compared byte for byte with the
//! design's F01–F06, F09–F12 and F13–F15. Nothing is ever sent out of the process.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_harness::*;
use cs_services::Behavior;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn sample(id: &str) -> String {
    k5_samples(&design_dir()).into_iter().find(|s| s.contains(&format!("\"id\":\"{id}\""))).unwrap_or_else(|| panic!("{id} sample"))
}
fn mail_package() -> String { sample("example.mail") }
fn translate_package() -> String { sample("example.translate") }
fn variant(manifest: &str, body: &str) -> String { format!("// @vpaste-script 1\n// @manifest {manifest}\nasync function run(ctx) {{\n{body}\n}}\n") }
const TRANSLATE_M: &str = r#"{"id":"example.translatevariant","name":"翻译变体","description":"通过已配置的翻译服务处理文字","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"replaceText","permissions":[{"op":"process.translate","service":"translate.demo","types":["text"],"credential":"token"}],"settings":[{"key":"token","label":"翻译服务凭据","type":"secret","required":true}],"dependencies":[],"assets":[]}"#;
const MAIL_M: &str = r#"{"id":"example.mailvariant","name":"发信变体","description":"预览后通过已绑定的邮箱发送文字","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"mailReceipt","permissions":[{"op":"mail.send","service":"mail.demo","types":["text"],"credential":"account"}],"settings":[{"key":"account","label":"邮箱账号凭据","type":"secret","required":true}],"dependencies":[],"assets":[]}"#;
fn files_mail(types: &str, attachments: &str) -> String {
    let m = format!(r#"{{"id":"example.mailfiles","name":"发送文件","description":"预览后把所选文件作为附件发送","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["files"],"output":"mailReceipt","permissions":[{{"op":"mail.send","service":"mail.demo","types":{types},"credential":"account"}}],"settings":[{{"key":"account","label":"邮箱账号凭据","type":"secret","required":true}}],"dependencies":[],"assets":[]}}"#);
    variant(&m, &format!("  const f = ctx.input.files;\n  const receipt = await ctx.mail.send({{ service: \"mail.demo\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject: \"文件\", body: \"见附件\", attachments: {attachments} }});\n  return {{ type: \"receipt\", receipt }};"))
}
fn run(pkg: &str, case: &Case) -> Outcome { on_both_engines(pkg, case, "33") }
fn kinds(o: &Outcome) -> Vec<String> {
    o.frames.iter().map(|f| {
        let b = j(&f.body);
        let k = b.get("kind").and_then(Json::as_str).unwrap().to_string();
        match b.get("op").and_then(Json::as_str) { Some(op) => format!("{}:{k}:{op}", f.from), None => format!("{}:{k}", f.from) }
    }).collect()
}
fn statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn counts(o: &Outcome) -> String { encode_jcs(&o.counts_json()) }
fn frame_sha(id: &str) -> String { find(&load_vectors(&design_dir()).frames, id).get("sha256").and_then(Json::as_str).unwrap().to_string() }
fn draft() -> Answer { Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#)) }
fn once() -> Answer { Answer::Submit(Json::str("once")) }

fn mail_case(name: &str, mode: RunMode, previews: Vec<PreviewAct>) -> Case {
    let mut c = Case::new(name, "周报");
    c.mode = mode;
    c.answers = vec![draft()];
    c.previews = previews;
    if mode == RunMode::Real { c.bind = vec!["account".into()]; }
    c
}
fn translate_case(name: &str, input: &str, mode: RunMode, answers: Vec<Answer>) -> Case {
    let mut c = Case::new(name, input);
    c.mode = mode;
    c.answers = answers;
    if mode == RunMode::Real { c.bind = vec!["token".into()]; }
    c
}

// ---------------------------------------------------------------- mail

#[test]
fn mail_simulation_frames_match_the_design_byte_for_byte() {
    let o = run(&mail_package(), &mail_case("mail-sim", RunMode::Simulation, vec![PreviewAct::Confirm]));
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "receipt"));
    let ids = ["F01", "F02", "F03", "F04", "F05", "F06", "F09", "F10", "F11"];
    assert_eq!(o.frames.len(), ids.len(), "{:?}", kinds(&o));
    for (f, id) in o.frames.iter().zip(ids) { assert_eq!(f.sha256, frame_sha(id), "{id}: {}", f.body); }
    // One preview shown, no handover, nothing received, no real credential looked up.
    assert_eq!(counts(&o), "[1,1,0,1,0,0,0]");
    assert_eq!((o.effects.clone(), o.received), (vec!["accepted".to_string()], [0, 0]));
    assert_eq!(statuses(&o, "send"), ["simulated"]);
    assert_eq!(statuses(&o, "deliver"), ["simulated"]);
}

#[test]
fn mail_real_hands_over_once_and_aligns_with_the_simulation() {
    let real = run(&mail_package(), &mail_case("mail-real", RunMode::Real, vec![PreviewAct::Confirm]));
    let sim = run(&mail_package(), &mail_case("mail-real-sim", RunMode::Simulation, vec![PreviewAct::Confirm]));
    assert_eq!((real.end.as_str(), real.delivery), ("OK", "receipt"));
    assert_eq!(counts(&real), "[1,1,1,1,1,0,0]", "saved once, one preview, one delegation");
    assert_eq!((real.effects.clone(), real.received), (vec!["accepted".to_string()], [0, 1]));
    // The preview shows every recipient group, the subject, body and the host-chosen account.
    let p = &real.stages.iter().find(|s| s.stage == "preview").unwrap().detail;
    assert_eq!(encode_jcs(p), r#"{"account":"synthetic-account","attachments":[],"bcc":[],"body":"周报","cc":[],"request":"q1","subject":"分享文字","to":["a@example.invalid"]}"#);
    // The real start carries no credential: settings stay ordinary values only.
    assert!(real.frames[2].body.contains("\"settings\":{}"));
    assert!(!real.frames.iter().any(|f| f.body.contains("synthetic-account")));
    align(&real, &sim).unwrap();
}

#[test]
fn mail_real_without_a_binding_never_starts() {
    let mut c = mail_case("mail-unbound", RunMode::Real, vec![]);
    c.bind.clear();
    let o = run(&mail_package(), &c);
    assert_eq!(o.end, "CAPABILITY_MISSING");
    assert_eq!(counts(&o), "[1,0,0,0,0,0,0]");
    assert!(o.frames.is_empty() && o.received == [0, 0]);
}

#[test]
fn v4_simulation_accepted_refused_missing_deadline() {
    let cases: [(&str, Vec<PreviewAct>, Option<Behavior>, &str); 4] = [
        ("accepted", vec![PreviewAct::Confirm], Some(Behavior::Answer), "OK"),
        ("refused", vec![PreviewAct::Deny], Some(Behavior::Answer), "PERMISSION_DENIED"),
        ("adapterMissing", vec![], None, "CAPABILITY_MISSING"),
        ("deadline", vec![PreviewAct::Expire], Some(Behavior::Answer), "TIMEOUT"),
    ];
    for (name, previews, adapter, end) in cases {
        let mut c = mail_case(&format!("sim-{name}"), RunMode::Simulation, previews);
        c.mail = adapter;
        let o = run(&mail_package(), &c);
        assert_eq!(o.end, end, "{name}");
        // realCredentialReads 0, realEffects 0: nothing received, nothing saved or written.
        assert_eq!((o.received, o.counts[2], o.counts[4], o.counts[6]), ([0, 0], Some(0), Some(0), Some(0)), "{name}");
        if name != "accepted" { assert_eq!(o.delivery, "none", "{name}"); }
    }
}

#[test]
fn closing_the_preview_cancels_without_a_handover() {
    let o = run(&mail_package(), &mail_case("mail-cancel", RunMode::Simulation, vec![PreviewAct::Cancel]));
    assert_eq!((o.end.as_str(), o.delivery), ("CANCELLED", "none"));
    assert_eq!(o.frames.last().unwrap().sha256, frame_sha("F12"), "finish CANCELLED in the call phase");
    let o = run(&mail_package(), &mail_case("mail-cancel-real", RunMode::Real, vec![PreviewAct::Cancel]));
    assert_eq!(o.end, "CANCELLED");
    assert_eq!(counts(&o), "[1,1,1,1,0,0,0]");
    assert_eq!((o.effects.clone(), o.received), (vec!["notSubmitted".to_string()], [0, 0]));
}

#[test]
fn refusing_the_preview_is_permission_denied() {
    let o = run(&mail_package(), &mail_case("mail-deny", RunMode::Real, vec![PreviewAct::Deny]));
    assert_eq!(o.end, "PERMISSION_DENIED");
    assert_eq!(o.error.unwrap().to_json().get("phase").and_then(Json::as_str), Some("call"));
    assert_eq!((o.effects.clone(), o.received, o.counts[4]), (vec!["notSubmitted".to_string()], [0, 0], Some(0)));
}

#[test]
fn v3_mail_reconfirm_edit_makes_a_new_request_and_the_old_confirm_is_void() {
    let previews = vec![PreviewAct::Edit(j(r#"{"subject":"分享文字 2"}"#)), PreviewAct::StaleConfirm, PreviewAct::Confirm];
    let o = run(&mail_package(), &mail_case("mail-reconfirm", RunMode::Real, previews));
    let exp = find(&load_vectors(&design_dir()).traces, "mail-reconfirm").get("expect").unwrap().clone();
    assert_eq!(o.counts_json(), *exp.get("counts").unwrap());
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "receipt"));
    assert_eq!(o.effects, ["notSubmitted", "accepted"]);
    assert_eq!(statuses(&o, "preview"), ["shown", "edited", "stale", "confirmed"]);
    let edited = &o.stages.iter().find(|s| s.stage == "preview" && s.status == "edited").unwrap().detail;
    assert_eq!((edited.get("request").and_then(Json::as_str), edited.get("subject").and_then(Json::as_str)), (Some("q2"), Some("分享文字 2")));
    assert_eq!(o.received, [0, 1], "only the edited request was handed over");
}

#[test]
fn an_invalid_edit_is_blocked_in_the_form_and_the_preview_stays() {
    let previews = vec![PreviewAct::Edit(j(r#"{"to":[]}"#)), PreviewAct::Edit(j(r#"{"to":["x y@example.invalid"]}"#)), PreviewAct::Edit(j(r#"{"from":"me@example.invalid"}"#)), PreviewAct::Confirm];
    let o = run(&mail_package(), &mail_case("mail-edit-blocked", RunMode::Real, previews));
    assert_eq!(statuses(&o, "preview"), ["shown", "blocked", "blocked", "blocked", "confirmed"]);
    assert_eq!((o.end.as_str(), counts(&o)), ("OK", "[1,1,1,1,1,0,0]".to_string()));
}

#[test]
fn a_second_click_on_confirm_hands_over_nothing_more() {
    let o = run(&mail_package(), &mail_case("mail-double", RunMode::Real, vec![PreviewAct::DoubleConfirm]));
    assert_eq!((o.end.as_str(), o.counts[4], o.received), ("OK", Some(1), [0, 1]));
    assert_eq!(statuses(&o, "preview"), ["shown", "confirmed", "ignored"]);
}

#[test]
fn an_expired_preview_sends_nothing() {
    let o = run(&mail_package(), &mail_case("mail-expire", RunMode::Real, vec![PreviewAct::Expire]));
    assert_eq!((o.end.as_str(), o.delivery), ("TIMEOUT", "none"));
    assert_eq!((o.effects.clone(), o.received, o.counts[4]), (vec!["notSubmitted".to_string()], [0, 0], Some(0)));
}

#[test]
fn a_clear_rejection_and_lost_contact_are_never_retried() {
    let mut c = mail_case("mail-rejected", RunMode::Real, vec![PreviewAct::Confirm]);
    c.mail = Some(Behavior::Refuse);
    let o = run(&mail_package(), &c);
    assert_eq!((o.end.as_str(), o.delivery), ("SEND_REJECTED", "none"));
    assert_eq!((o.effects.clone(), o.received, o.counts[4]), (vec!["failed".to_string()], [0, 1], Some(1)));
    assert!(!kinds(&o).contains(&"J:result".to_string()), "the script never continues after a rejected send");
    let mut c = mail_case("mail-lost", RunMode::Real, vec![PreviewAct::Confirm]);
    c.mail = Some(Behavior::Silent);
    let o = run(&mail_package(), &c);
    assert_eq!(o.end, "EFFECT_UNKNOWN");
    assert_eq!((o.effects.clone(), o.received), (vec!["unknown".to_string()], [0, 1]));
}

#[test]
fn only_this_runs_own_receipt_is_a_valid_result() {
    let forged = variant(MAIL_M, "  await ctx.mail.send({ service: \"mail.demo\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject: \"分享文字\", body: ctx.input.text, attachments: [] });\n  return { type: \"receipt\", receipt: { ref: \"ffffffffffffffffffffffffffffffff\" } };");
    let panel = variant(MAIL_M, "  const receipt = await ctx.mail.send({ service: \"mail.demo\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject: \"分享文字\", body: ctx.input.text, attachments: [] });\n  return { type: \"panel\", items: [{ label: \"回执\", text: receipt.ref }] };");
    let extra = variant(MAIL_M, "  const receipt = await ctx.mail.send({ service: \"mail.demo\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject: \"分享文字\", body: ctx.input.text, attachments: [] });\n  return { type: \"receipt\", receipt, note: \"已发\" };");
    let none = variant(MAIL_M, "  return { type: \"receipt\", receipt: { ref: \"44444444444444444444444444444444\" } };");
    for (name, pkg, sent) in [("mail-forged", &forged, true), ("mail-invalid", &panel, true), ("mail-extra", &extra, true), ("mail-unsent", &none, false)] {
        let mut c = mail_case(name, RunMode::Real, if sent { vec![PreviewAct::Confirm] } else { vec![] });
        c.answers.clear();
        let o = run(pkg, &c);
        assert_eq!((o.end.as_str(), o.delivery), ("RESULT_INVALID", "none"), "{name}");
        // The accepted send stays on record as accepted; the bad return writes nothing.
        let exp: Vec<String> = if sent { vec!["accepted".into()] } else { vec![] };
        assert_eq!((o.effects.clone(), o.counts[6]), (exp, Some(0)), "{name}");
    }
}

#[test]
fn v4_output_scope_temporary_mail_sends_one_and_keeps_no_history() {
    let mut c = mail_case("mail-temporary", RunMode::Real, vec![PreviewAct::Confirm]);
    c.source = Source::UseOnce;
    c.paused = true;
    let o = run(&mail_package(), &c);
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "receipt"));
    // previews 1, delegations 1, historyAdds 0, automaticWrites 0.
    assert_eq!((o.counts[3], o.counts[4], o.counts[2], o.counts[6]), (Some(1), Some(1), Some(0), Some(0)));
}

#[test]
fn mail_arguments_are_checked_before_anything_is_shown() {
    let bad = [
        ("mail-to-empty", r#"to: [], cc: [], bcc: [], subject: "s", body: "b", attachments: []"#, "ARG_INVALID"),
        ("mail-display-name", r#"to: ["A <a@example.invalid>"], cc: [], bcc: [], subject: "s", body: "b", attachments: []"#, "ARG_INVALID"),
        ("mail-extra-key", r#"to: ["a@example.invalid"], cc: [], bcc: [], subject: "s", body: "b", attachments: [], from: "me@example.invalid""#, "ARG_INVALID"),
        ("mail-subject-newline", r#"to: ["a@example.invalid"], cc: [], bcc: [], subject: "s\nBcc: x@example.invalid", body: "b", attachments: []"#, "ARG_INVALID"),
        ("mail-forged-file", r#"to: ["a@example.invalid"], cc: [], bcc: [], subject: "s", body: "b", attachments: [{ mime: "text/plain", name: "x.txt", ref: "src-0001", size: 1 }]"#, "PERMISSION_DENIED"),
    ];
    for (name, args, code) in bad {
        let pkg = variant(MAIL_M, &format!("  const receipt = await ctx.mail.send({{ service: \"mail.demo\", {args} }});\n  return {{ type: \"receipt\", receipt }};"));
        let mut c = mail_case(name, RunMode::Real, vec![]);
        c.answers.clear();
        let o = run(&pkg, &c);
        assert_eq!(o.end, code, "{name}");
        assert_eq!((statuses(&o, "preview").len(), o.received, o.counts[3]), (0, [0, 0], Some(0)), "{name}: nothing shown, nothing sent");
    }
    // An undeclared service is refused the same way.
    let pkg = variant(MAIL_M, "  const receipt = await ctx.mail.send({ service: \"mail.other\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject: \"s\", body: \"b\", attachments: [] });\n  return { type: \"receipt\", receipt };");
    let mut c = mail_case("mail-undeclared", RunMode::Real, vec![]);
    c.answers.clear();
    assert_eq!(run(&pkg, &c).end, "PERMISSION_DENIED");
}

fn two_files() -> Vec<CaseFile> {
    ["a.txt", "b.txt"].iter().map(|n| CaseFile { name: n.to_string(), mime: "text/plain".into(), bytes: format!("content of {n}").into_bytes(), pages: None, actual: 1 }).collect()
}
fn files_case(name: &str) -> Case {
    let mut c = Case::files(name, two_files());
    c.converter = ConverterChoice::None;
    c.bind = vec!["account".into()];
    c.previews = vec![PreviewAct::Confirm];
    c
}

#[test]
fn v4_mail_subset_attachments_are_this_runs_files_each_at_most_once() {
    let o = run(&files_mail(r#"["text","files"]"#, "[f[1]]"), &files_case("mail-subset"));
    assert_eq!((o.end.as_str(), o.delivery, o.received), ("OK", "receipt", [0, 1]));
    let p = &o.stages.iter().find(|s| s.stage == "preview").unwrap().detail;
    assert_eq!(encode_jcs(p.get("attachments").unwrap()), r#"["b.txt"]"#, "the preview names every attachment");
    // Removing an attachment in the host's form is allowed; adding one is not possible.
    let mut c = files_case("mail-subset-remove");
    c.previews = vec![PreviewAct::Edit(j(r#"{"removeAttachment":0}"#)), PreviewAct::Confirm];
    let o = run(&files_mail(r#"["text","files"]"#, "[f[0], f[1]]"), &c);
    let edited = &o.stages.iter().find(|s| s.stage == "preview" && s.status == "edited").unwrap().detail;
    assert_eq!(encode_jcs(edited.get("attachments").unwrap()), r#"["b.txt"]"#);
    assert_eq!(o.effects, ["notSubmitted", "accepted"]);
    for (name, types, atts, code) in [
        ("mail-subset-twice", r#"["text","files"]"#, "[f[0], f[0]]", "ARG_INVALID"),
        ("mail-subset-forged", r#"["text","files"]"#, r#"[{ mime: "text/plain", name: "a.txt", ref: "src-0009", size: 14 }]"#, "ARG_INVALID"),
        ("mail-subset-altered", r#"["text","files"]"#, r#"[{ mime: "text/plain", name: "c.txt", ref: "src-0001", size: 14 }]"#, "ARG_INVALID"),
        ("mail-subset-undeclared", r#"["text"]"#, "[f[0]]", "PERMISSION_DENIED"),
    ] {
        let mut c = files_case(name);
        c.previews.clear();
        let o = run(&files_mail(types, atts), &c);
        assert_eq!((o.end.as_str(), o.received), (code, [0, 0]), "{name}");
    }
}

// ---------------------------------------------------------------- translate

#[test]
fn v1_translate_real_binds_a_fake_token_and_gets_friday() {
    let o = run(&translate_package(), &translate_case("translate-real", "周五交付", RunMode::Real, vec![once()]));
    assert_eq!(o.end, "OK");
    assert_eq!(kinds(&o), ["H:hello", "J:ready", "H:start", "J:call:process.translate", "H:reply", "J:result", "H:finish"]);
    assert!(o.frames[4].body.contains(r#""value":"Friday""#));
    // One grant shown, one handover; the token never reaches the script or a frame.
    assert_eq!((o.counts[3], o.counts[4], o.received), (Some(1), Some(1), [1, 0]));
    assert_eq!(o.effects, ["accepted"]);
    assert!(!o.frames.iter().any(|f| f.body.contains("synthetic-token")));
    assert_eq!(statuses(&o, "grant"), ["shown", "given"]);
    let sim = run(&translate_package(), &translate_case("translate-real-sim", "周五交付", RunMode::Simulation, vec![once()]));
    assert_eq!((sim.end.as_str(), sim.panel.as_deref(), sim.received, sim.counts[4]), ("OK", Some("Friday"), [0, 0], Some(0)));
    align(&o, &sim).unwrap();
}

#[test]
fn v1_translate_real_without_a_binding_never_starts() {
    let mut c = translate_case("translate-unbound", "周五交付", RunMode::Real, vec![]);
    c.bind.clear();
    let o = run(&translate_package(), &c);
    assert_eq!((o.end.as_str(), counts(&o)), ("CAPABILITY_MISSING", "[1,0,0,0,0,0,0]".to_string()));
    assert!(o.frames.is_empty());
}

#[test]
fn denying_or_closing_the_grant_hands_over_nothing() {
    for (name, a) in [("translate-deny", Answer::Submit(Json::str("deny"))), ("translate-close", Answer::Cancel)] {
        let o = run(&translate_package(), &translate_case(name, "周五交付", RunMode::Real, vec![a]));
        assert_eq!((o.end.as_str(), o.delivery), ("PERMISSION_DENIED", "none"), "{name}");
        assert_eq!((o.counts[3], o.counts[4], o.received, o.effects.len()), (Some(1), Some(0), [0, 0], 0), "{name}");
    }
}

#[test]
fn a_service_refusal_matches_f13_to_f15_in_both_modes() {
    for mode in [RunMode::Simulation, RunMode::Real] {
        let mut c = translate_case(&format!("translate-refused-{}", mode.as_str()), "周五交付", mode, vec![once()]);
        c.translate = Some(Behavior::Refuse);
        let o = run(&translate_package(), &c);
        assert_eq!((o.end.as_str(), o.delivery), ("SERVICE_FAILED", "none"));
        let n = o.frames.len();
        for (f, id) in o.frames[n - 3..].iter().zip(["F13", "F14", "F15"]) { assert_eq!(f.sha256, frame_sha(id), "{id}: {}", f.body); }
        assert_eq!(o.effects, ["failed"]);
        assert_eq!(o.received, if mode == RunMode::Real { [1, 0] } else { [0, 0] });
    }
}

#[test]
fn only_a_translate_failure_can_be_caught() {
    let pkg = variant(TRANSLATE_M, "  try {\n    const text = await ctx.process.translate({ service: \"translate.demo\", text: ctx.input.text, to: \"en\" });\n    return { type: \"text\", text };\n  } catch (e) {\n    return { type: \"text\", text: \"未翻译：\" + e.code };\n  }");
    let mut c = translate_case("translate-caught", "周五交付", RunMode::Real, vec![once()]);
    c.translate = Some(Behavior::Refuse);
    let o = run(&pkg, &c);
    assert_eq!(o.end, "OK");
    assert_eq!(kinds(&o), ["H:hello", "J:ready", "H:start", "J:call:process.translate", "H:error", "J:result", "H:finish"]);
    assert!(o.frames[5].body.contains("未翻译：SERVICE_FAILED"));
    assert_eq!((o.effects.clone(), o.received), (vec!["failed".to_string()], [1, 0]));
}

#[test]
fn lost_contact_after_the_handover_is_effect_unknown() {
    let mut c = translate_case("translate-lost", "周五交付", RunMode::Real, vec![once()]);
    c.translate = Some(Behavior::Silent);
    let o = run(&translate_package(), &c);
    assert_eq!((o.end.as_str(), o.effects.clone(), o.received), ("EFFECT_UNKNOWN", vec!["unknown".to_string()], [1, 0]));
    // A simulator that never answers only runs into the deadline; nothing was handed over.
    let mut c = translate_case("translate-lost-sim", "周五交付", RunMode::Simulation, vec![once()]);
    c.translate = Some(Behavior::Silent);
    let o = run(&translate_package(), &c);
    assert_eq!((o.end.as_str(), o.effects.clone(), o.received), ("TIMEOUT", vec!["notSubmitted".to_string()], [0, 0]));
}

#[test]
fn translate_arguments_and_adapter_are_checked_before_the_grant() {
    for (name, args, code) in [
        ("translate-undeclared", r#"service: "translate.other", text: ctx.input.text, to: "en""#, "PERMISSION_DENIED"),
        ("translate-language", r#"service: "translate.demo", text: ctx.input.text, to: "xx""#, "ARG_INVALID"),
        ("translate-extra", r#"service: "translate.demo", text: ctx.input.text, to: "en", model: "big""#, "ARG_INVALID"),
        ("translate-empty", r#"service: "translate.demo", text: " ", to: "en""#, "ARG_INVALID"),
    ] {
        let pkg = variant(TRANSLATE_M, &format!("  const text = await ctx.process.translate({{ {args} }});\n  return {{ type: \"text\", text }};"));
        let o = run(&pkg, &translate_case(name, "周五交付", RunMode::Real, vec![]));
        assert_eq!((o.end.as_str(), o.counts[3], o.received), (code, Some(0), [0, 0]), "{name}");
    }
    let mut c = translate_case("translate-missing", "周五交付", RunMode::Real, vec![]);
    c.translate = None;
    let o = run(&translate_package(), &c);
    assert_eq!((o.end.as_str(), o.counts[3], o.received), ("CAPABILITY_MISSING", Some(0), [0, 0]));
}

#[test]
fn a_grant_is_only_remembered_for_an_ordinary_verified_read() {
    let o = run(&translate_package(), &translate_case("translate-remember", "周五交付", RunMode::Real, vec![Answer::Submit(Json::str("remember"))]));
    assert_eq!((o.end.as_str(), statuses(&o, "grant")), ("OK", vec!["shown", "given"]));
    assert_eq!(o.stages.iter().find(|s| s.stage == "grant" && s.status == "given").unwrap().detail, Json::str("remember"));
    // A use-once read never carries a long-term grant: "remember" counts as this time only.
    let mut c = translate_case("translate-remember-temporary", "周五交付", RunMode::Real, vec![Answer::Submit(Json::str("remember"))]);
    c.source = Source::UseOnce;
    c.paused = true;
    let o = run(&translate_package(), &c);
    assert_eq!(o.stages.iter().find(|s| s.stage == "grant" && s.status == "given").unwrap().detail, Json::str("once"));
}

/// V4 "output-scope", the translate row: a history card has no selection to replace, so the
/// result can only go to the panel, and nothing is written automatically.
#[test]
fn v4_output_scope_translate_from_history_is_panel_only() {
    let v = find(&load_vectors(&design_dir()).boundaries, "output-scope").clone();
    let row = v.get("cases").unwrap().as_arr().unwrap().iter().find(|c| c.get("sample").and_then(Json::as_str) == Some("example.translate")).unwrap().clone();
    assert_eq!((row.get("origin").and_then(Json::as_str), row.get("mode").and_then(Json::as_str)), (Some("history"), Some("ordinary")));
    let mut c = translate_case("translate-history", "周五交付", RunMode::Real, vec![once()]);
    c.source = Source::Card;
    // Without the user's acceptance of the panel-only destination the run never starts.
    let refused = run(&translate_package(), &c);
    assert_eq!((refused.end.as_str(), refused.counts[1]), ("noRun", Some(0)));
    assert_eq!(statuses(&refused, "announce"), ["refused"]);
    c.accept_panel = true;
    let o = run(&translate_package(), &c);
    assert_eq!(statuses(&o, "announce"), ["accepted"]);
    assert_eq!(o.end, "OK");
    assert_eq!(o.delivery, row.get("delivery").and_then(Json::as_str).unwrap());
    assert_eq!(o.counts[6].map(i64::from), row.get("automaticWrites").and_then(Json::as_int));
    assert_eq!((o.clipboard.epoch, o.panel.as_deref()), (17, Some("Friday")));
}

/// V4 "output-scope", the mail row, checked against the vector's own numbers.
#[test]
fn v4_output_scope_mail_row_matches_the_vector() {
    let v = find(&load_vectors(&design_dir()).boundaries, "output-scope").clone();
    let row = v.get("cases").unwrap().as_arr().unwrap().iter().find(|c| c.get("sample").and_then(Json::as_str) == Some("example.mail")).unwrap().clone();
    assert_eq!((row.get("origin").and_then(Json::as_str), row.get("mode").and_then(Json::as_str)), (Some("selection"), Some("temporary")));
    let mut c = mail_case("mail-temporary-row", RunMode::Real, vec![PreviewAct::Confirm]);
    c.source = Source::UseOnce;
    c.paused = true;
    let o = run(&mail_package(), &c);
    let k = |name: &str| row.get(name).and_then(Json::as_int);
    assert_eq!(o.delivery, row.get("delivery").and_then(Json::as_str).unwrap());
    assert_eq!((o.counts[3].map(i64::from), o.counts[4].map(i64::from), o.counts[2].map(i64::from), o.counts[6].map(i64::from)), (k("previews"), k("delegations"), k("historyAdds"), k("automaticWrites")));
}
