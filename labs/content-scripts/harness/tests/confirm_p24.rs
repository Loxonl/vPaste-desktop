//! P24-03: editing the send preview (recipients, subject, body) makes a new request and voids
//! every earlier confirmation. Old buttons on any replaced preview, a second click, and a
//! confirmation after the preview expired never hand over an old request; the fake mail
//! service receives exactly the last previewed request, once. Real executor child, shared host.
mod common;
use common::*;
use cs_contract::json::{encode_jcs, Json};
use cs_harness::*;
use cs_services::Behavior;

fn go(name: &str, previews: Vec<PreviewAct>) -> (Outcome, Vec<(cs_services::MailRequest, String)>) {
    let dir = fresh(&format!("p24-cf-{name}"));
    let mut c = Case::new(name, "周报正文");
    c.mode = RunMode::Real;
    c.bind = vec!["account".into()];
    c.mail = Some(Behavior::Answer);
    c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
    c.previews = previews;
    let (mut l, _) = live_fresh(&dir, &Combo { pkg: mail(), case: c.clone(), fault: None, store: StoreFirst::Nothing });
    let o = run_case(&mut l, &mail(), &c);
    let got = l.mail_received();
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
    (o, got)
}
fn st(o: &Outcome, s: &str) -> Vec<&'static str> { o.stages.iter().filter(|x| x.stage == s).map(|x| x.status).collect() }
fn last_preview(o: &Outcome) -> Json {
    o.stages.iter().filter(|s| s.stage == "preview" && (s.status == "shown" || s.status == "edited")).last().unwrap().detail.clone()
}

#[test]
fn p24_every_edit_voids_older_confirmations_and_the_service_gets_the_last_preview() {
    let edits = vec![
        PreviewAct::Edit(j(r#"{"to":["b@example.invalid"],"cc":["c@example.invalid"]}"#)),
        PreviewAct::StaleConfirm,
        PreviewAct::Edit(j(r#"{"subject":"周报（改）"}"#)),
        PreviewAct::StaleConfirm,
        PreviewAct::Edit(j(r#"{"body":"周报正文，已删去第二段"}"#)),
        PreviewAct::StaleConfirm,
        PreviewAct::DoubleConfirm,
    ];
    let (o, got) = go("three-edits", edits);
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "receipt"));
    // Each stale click tries every replaced preview so far: 1, then 2, then 3 refusals.
    assert_eq!(st(&o, "preview").iter().filter(|s| **s == "stale").count(), 1 + 2 + 3);
    assert_eq!(o.effects, ["notSubmitted", "notSubmitted", "notSubmitted", "accepted"]);
    assert_eq!(got.len(), 1, "one handover");
    let p = last_preview(&o);
    let m = &got[0].0;
    assert_eq!((m.to.clone(), m.cc.clone(), m.subject.as_str(), m.body.as_str()),
        (vec!["b@example.invalid".to_string()], vec!["c@example.invalid".to_string()], "周报（改）", "周报正文，已删去第二段"));
    assert_eq!(p.get("request").and_then(Json::as_str), Some("q4"));
    assert_eq!(encode_jcs(p.get("to").unwrap()), r#"["b@example.invalid"]"#);
    assert_eq!(got[0].1, "synthetic-account", "the host-chosen account, never a script value");
}

#[test]
fn p24_an_expired_or_cancelled_edited_preview_hands_over_nothing() {
    for (name, end_act, end) in [("expire", PreviewAct::Expire, "TIMEOUT"), ("cancel", PreviewAct::Cancel, "CANCELLED"), ("deny", PreviewAct::Deny, "PERMISSION_DENIED")] {
        let (o, got) = go(&format!("edit-then-{name}"), vec![PreviewAct::Edit(j(r#"{"subject":"改过"}"#)), end_act]);
        assert_eq!((o.end.as_str(), o.delivery, got.len()), (end, "none", 0), "{name}");
        assert!(o.effects.iter().all(|e| e == "notSubmitted"), "{name}: {:?}", o.effects);
    }
}

#[test]
fn p24_an_invalid_edit_leaves_the_shown_preview_as_the_one_that_goes() {
    let (o, got) = go("bad-edit", vec![PreviewAct::Edit(j(r#"{"body":""}"#)), PreviewAct::Edit(j(r#"{"attachments":[]}"#)), PreviewAct::Confirm]);
    assert_eq!(st(&o, "preview"), ["shown", "blocked", "blocked", "confirmed"]);
    assert_eq!((o.end.as_str(), got.len()), ("OK", 1));
    assert_eq!(got[0].0.body, "周报正文");
}

/// P24-03 (attachments): removing an attachment in the host's preview makes a new request; the
/// old preview's button (which would still carry both files) hands nothing over, and the fake
/// service receives exactly one request with the remaining file.
#[test]
fn p24_removing_an_attachment_voids_the_preview_that_had_it() {
    let m = r#"{"id":"example.mailfiles","name":"发送文件","description":"预览后把所选文件作为附件发送","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["files"],"output":"mailReceipt","permissions":[{"op":"mail.send","service":"mail.demo","types":["text","files"],"credential":"account"}],"settings":[{"key":"account","label":"邮箱账号凭据","type":"secret","required":true}],"dependencies":[],"assets":[]}"#;
    let pkg = format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  const f = ctx.input.files;\n  const receipt = await ctx.mail.send({{ service: \"mail.demo\", to: [\"a@example.invalid\"], cc: [], bcc: [], subject: \"文件\", body: \"见附件\", attachments: [f[0], f[1]] }});\n  return {{ type: \"receipt\", receipt }};\n}}\n");
    let files = ["a.txt", "b.txt"].iter().map(|n| CaseFile { name: n.to_string(), mime: "text/plain".into(), bytes: format!("content of {n}").into_bytes(), pages: None, actual: 1 }).collect();
    let mut c = Case::files("p24-remove-attachment", files);
    c.converter = ConverterChoice::None;
    c.mode = RunMode::Real;
    c.bind = vec!["account".into()];
    c.mail = Some(Behavior::Answer);
    c.previews = vec![PreviewAct::Edit(j(r#"{"removeAttachment":0}"#)), PreviewAct::StaleConfirm, PreviewAct::DoubleConfirm];
    let dir = fresh("p24-cf-attach");
    let (mut l, _) = live_fresh(&dir, &Combo { pkg: pkg.clone(), case: c.clone(), fault: None, store: StoreFirst::Nothing });
    let o = run_case(&mut l, &pkg, &c);
    let got = l.mail_received();
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "receipt"), "{:?}", o.error);
    let shown = o.stages.iter().find(|s| s.stage == "preview" && s.status == "shown").unwrap();
    assert_eq!(encode_jcs(shown.detail.get("attachments").unwrap()), r#"["a.txt","b.txt"]"#);
    assert_eq!(encode_jcs(last_preview(&o).get("attachments").unwrap()), r#"["b.txt"]"#);
    assert_eq!(st(&o, "preview").iter().filter(|s| **s == "stale").count(), 1, "the old preview's button did nothing");
    assert_eq!(o.effects, ["notSubmitted", "accepted"]);
    assert_eq!(got.len(), 1, "exactly one request reached the service");
    let names: Vec<String> = got[0].0.attachments.iter().map(|a| a.get("name").and_then(Json::as_str).unwrap().to_string()).collect();
    assert_eq!(names, ["b.txt"], "the request carries only what the last preview showed");
}
