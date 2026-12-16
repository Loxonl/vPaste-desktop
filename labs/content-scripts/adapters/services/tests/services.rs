//! Work order 33: the fake services and the host's own checks around them, in isolation.
//! K3 argument checks (exact keys, declared service, plain text, addresses, attachment
//! subset), the send preview and its edits, the receipt ledger's K4 check, and the fakes'
//! record of what they received. Nothing here touches a network, file or process.
use cs_contract::errors::Code;
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_services::*;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn demo() -> Vec<String> { vec!["translate.demo".into()] }
fn mail_decl(types: &[&str]) -> Vec<(String, Vec<String>)> { vec![("mail.demo".into(), types.iter().map(|t| t.to_string()).collect())] }
fn file(r: &str, name: &str) -> Json { j(&format!(r#"{{"mime":"text/plain","name":"{name}","ref":"{r}","size":3}}"#)) }
fn mail_args(extra: &str) -> Json {
    j(&format!(r#"{{"attachments":[],"bcc":[],"body":"周报","cc":[],"service":"mail.demo","subject":"分享文字","to":["a@example.invalid"]{extra}}}"#))
}

#[test]
fn translate_arguments_are_exact() {
    let ok = parse_translate(&j(r#"{"service":"translate.demo","text":"周五交付","to":"en"}"#), &demo()).unwrap();
    assert_eq!((ok.service.as_str(), ok.text.as_str(), ok.to.as_str()), ("translate.demo", "周五交付", "en"));
    assert_eq!(FakeTranslate::answer_for(&ok), "Friday");
    let multi = parse_translate(&j(r#"{"service":"translate.demo","text":"第一行\n第二行\t尾","to":"ja"}"#), &demo());
    assert!(multi.is_ok(), "newlines and tabs are plain text");
    for (args, code) in [
        (r#"{"service":"translate.demo","text":"a","to":"en","model":"x"}"#, Code::ArgInvalid),
        (r#"{"service":"translate.demo","text":"a"}"#, Code::ArgInvalid),
        (r#"{"service":"translate.demo","text":"a","to":"xx"}"#, Code::ArgInvalid),
        (r#"{"service":"translate.demo","text":"","to":"en"}"#, Code::ArgInvalid),
        (r#"{"service":"translate.demo","text":"  ","to":"en"}"#, Code::ArgInvalid),
        (r#"{"service":"translate.demo","text":"a\u0000b","to":"en"}"#, Code::ArgInvalid),
        (r#"{"service":"translate.demo","text":"a\u0085b","to":"en"}"#, Code::ArgInvalid),
        (r#"{"service":"translate.demo","text":1,"to":"en"}"#, Code::ArgInvalid),
        (r#"["translate.demo","a","en"]"#, Code::ArgInvalid),
        (r#"{"service":"translate.other","text":"a","to":"en"}"#, Code::PermissionDenied),
    ] {
        assert_eq!(parse_translate(&j(args), &demo()), Err(code), "{args}");
    }
    let long = "字".repeat(TRANSLATE_TEXT_MAX + 1);
    assert_eq!(parse_translate(&Json::obj(vec![("service", Json::str("translate.demo")), ("text", Json::str(&long)), ("to", Json::str("en"))]), &demo()), Err(Code::ArgInvalid));
}

#[test]
fn addresses_are_single_plain_mailboxes() {
    for good in ["a@example.invalid", "first.last+tag@sub.example.invalid", "x@a-b.example"] { assert!(address_ok(good), "{good}"); }
    for bad in ["", "a", "@example.invalid", "a@", "a@localhost", "a@@example.invalid", "a b@example.invalid", "A <a@example.invalid>",
        "a@example.invalid,b@example.invalid", "a@-x.example", "a@x-.example", "a@example..invalid", "\"a\"@example.invalid", "a@example.invalid\n"] {
        assert!(!address_ok(bad), "{bad:?}");
    }
}

#[test]
fn mail_arguments_are_exact_and_attachments_are_a_subset() {
    let m = parse_mail(&mail_args(""), &mail_decl(&["text"]), &[]).unwrap();
    assert_eq!(encode_jcs(&m.to_json()), r#"{"attachments":[],"bcc":[],"body":"周报","cc":[],"service":"mail.demo","subject":"分享文字","to":["a@example.invalid"]}"#);
    assert_eq!(m.digest().len(), 64);
    let files = [file("src-0001", "a.txt"), file("src-0002", "b.txt")];
    let with = |atts: &str| j(&format!(r#"{{"attachments":{atts},"bcc":[],"body":"b","cc":[],"service":"mail.demo","subject":"s","to":["a@example.invalid"]}}"#));
    let ok = parse_mail(&with(&format!("[{}]", encode_jcs(&files[1]))), &mail_decl(&["text", "files"]), &files).unwrap();
    assert_eq!(ok.attachments, vec![files[1].clone()]);
    // Each at most once, exactly as issued, only with a files type declared.
    let twice = format!("[{0},{0}]", encode_jcs(&files[0]));
    assert_eq!(parse_mail(&with(&twice), &mail_decl(&["text", "files"]), &files), Err(Code::ArgInvalid));
    assert_eq!(parse_mail(&with(&format!("[{}]", encode_jcs(&file("src-0003", "c.txt")))), &mail_decl(&["text", "files"]), &files), Err(Code::ArgInvalid));
    assert_eq!(parse_mail(&with(&format!("[{}]", encode_jcs(&file("src-0001", "renamed.txt")))), &mail_decl(&["text", "files"]), &files), Err(Code::ArgInvalid));
    assert_eq!(parse_mail(&with(&format!("[{}]", encode_jcs(&files[0]))), &mail_decl(&["text"]), &files), Err(Code::PermissionDenied));
    for (args, code) in [
        (mail_args(r#","from":"me@example.invalid""#), Code::ArgInvalid),
        (j(r#"{"attachments":[],"bcc":[],"body":"b","cc":[],"service":"mail.demo","subject":"s","to":[]}"#), Code::ArgInvalid),
        (j(r#"{"attachments":[],"bcc":["bad"],"body":"b","cc":[],"service":"mail.demo","subject":"s","to":["a@example.invalid"]}"#), Code::ArgInvalid),
        (j(r#"{"attachments":[],"bcc":[],"body":"b","cc":[],"service":"mail.demo","subject":"s\nBcc: x@example.invalid","to":["a@example.invalid"]}"#), Code::ArgInvalid),
        (j(r#"{"attachments":[],"bcc":[],"body":"","cc":[],"service":"mail.demo","subject":"s","to":["a@example.invalid"]}"#), Code::ArgInvalid),
        (j(r#"{"attachments":{},"bcc":[],"body":"b","cc":[],"service":"mail.demo","subject":"s","to":["a@example.invalid"]}"#), Code::ArgInvalid),
        (j(r#"{"attachments":[],"bcc":[],"body":"b","cc":[],"service":"mail.other","subject":"s","to":["a@example.invalid"]}"#), Code::PermissionDenied),
    ] {
        assert_eq!(parse_mail(&args, &mail_decl(&["text"]), &[]), Err(code), "{}", encode_jcs(&args));
    }
    let many = Json::Arr((0..=RECIPIENTS_MAX).map(|i| Json::str(format!("p{i}@example.invalid"))).collect());
    let big = Json::obj(vec![("attachments", Json::Arr(vec![])), ("bcc", Json::Arr(vec![])), ("body", Json::str("b")), ("cc", Json::Arr(vec![])),
        ("service", Json::str("mail.demo")), ("subject", Json::str("s")), ("to", many)]);
    assert_eq!(parse_mail(&big, &mail_decl(&["text"]), &[]), Err(Code::ArgInvalid));
}

#[test]
fn an_edit_makes_a_new_request_that_passes_the_same_checks() {
    let files = [file("src-0001", "a.txt"), file("src-0002", "b.txt")];
    let mut m = parse_mail(&mail_args(""), &mail_decl(&["text", "files"]), &files).unwrap();
    m.attachments = files.to_vec();
    let p = Preview { request: "q1".into(), mail: m, account: "synthetic-account".into() };
    assert_eq!(encode_jcs(&p.to_json()), r#"{"account":"synthetic-account","attachments":["a.txt","b.txt"],"bcc":[],"body":"周报","cc":[],"request":"q1","subject":"分享文字","to":["a@example.invalid"]}"#);
    let e = p.edited(&j(r#"{"subject":"分享文字 2","cc":["c@example.invalid"],"removeAttachment":0}"#), "q2").unwrap();
    assert_eq!((e.request.as_str(), e.mail.subject.as_str(), e.mail.cc.clone(), e.mail.attachments.len()), ("q2", "分享文字 2", vec!["c@example.invalid".to_string()], 1));
    assert_eq!(e.account, p.account, "the script never picks the account and an edit cannot either");
    assert_ne!(e.mail.digest(), p.mail.digest());
    for patch in [r#"{"to":[]}"#, r#"{"to":["x y@example.invalid"]}"#, r#"{"subject":""}"#, r#"{"removeAttachment":2}"#, r#"{"addAttachment":{}}"#, r#"{"account":"other"}"#, "[]"] {
        assert!(p.edited(&j(patch), "q2").is_err(), "{patch}");
    }
}

#[test]
fn only_the_last_receipt_of_this_run_and_mode_is_a_valid_result() {
    let mut r = Receipts::default();
    let ret = |reference: &str| j(&format!(r#"{{"receipt":{{"ref":"{reference}"}},"type":"receipt"}}"#));
    assert!(!r.check_result(&ret("aaaa"), "run-1", ReceiptMode::Real), "nothing issued yet");
    let v = r.issue(Receipt { reference: "4444".into(), run: "run-1".into(), request: "q1".into(), mode: ReceiptMode::Real, payload: "d1".into() });
    assert_eq!(encode_jcs(&v), r#"{"ref":"4444"}"#);
    assert!(r.check_result(&ret("4444"), "run-1", ReceiptMode::Real));
    assert!(!r.check_result(&ret("4444"), "run-2", ReceiptMode::Real), "another run");
    assert!(!r.check_result(&ret("4444"), "run-1", ReceiptMode::Simulated), "a real receipt is no simulated result");
    assert!(!r.check_result(&ret("5555"), "run-1", ReceiptMode::Real), "forged");
    for bad in [r#"{"receipt":{"ref":"4444"},"type":"receipt","note":"x"}"#, r#"{"receipt":{"ref":"4444","extra":1},"type":"receipt"}"#,
        r#"{"receipt":"4444","type":"receipt"}"#, r#"{"receipt":{"ref":"4444"},"type":"text"}"#, r#"{"type":"receipt"}"#, "null"] {
        assert!(!r.check_result(&j(bad), "run-1", ReceiptMode::Real), "{bad}");
    }
    r.issue(Receipt { reference: "6666".into(), run: "run-1".into(), request: "q2".into(), mode: ReceiptMode::Real, payload: "d2".into() });
    assert!(!r.check_result(&ret("4444"), "run-1", ReceiptMode::Real), "an earlier receipt is not the result");
    assert!(r.check_result(&ret("6666"), "run-1", ReceiptMode::Real));
    r.issue(Receipt { reference: "7777".into(), run: "run-1".into(), request: "q3".into(), mode: ReceiptMode::Simulated, payload: "d3".into() });
    assert!(r.check_result(&ret("6666"), "run-1", ReceiptMode::Real), "a simulated receipt never replaces the real one");
    assert!(r.check_result(&ret("7777"), "run-1", ReceiptMode::Simulated));
    assert_eq!(r.all().len(), 3);
}

#[test]
fn the_fakes_record_exactly_what_they_were_handed() {
    let req = parse_translate(&j(r#"{"service":"translate.demo","text":"春天","to":"en"}"#), &demo()).unwrap();
    let mut t = FakeTranslate::new(Behavior::Answer);
    assert_eq!(t.handle(&req, "synthetic-token"), ServiceOutcome::Done("Spring".into()));
    let mut t2 = FakeTranslate::new(Behavior::Refuse);
    assert_eq!(t2.handle(&req, "synthetic-token"), ServiceOutcome::Refused);
    let mut t3 = FakeTranslate::new(Behavior::Silent);
    assert_eq!(t3.handle(&req, "synthetic-token"), ServiceOutcome::NoAnswer);
    assert_eq!((t.received.len(), t.received[0].1.as_str()), (1, "synthetic-token"));
    let m = parse_mail(&mail_args(""), &mail_decl(&["text"]), &[]).unwrap();
    let mut f = FakeMail::new(Behavior::Answer);
    assert_eq!(f.handle(&m, "synthetic-account"), ServiceOutcome::Done(()));
    assert_eq!(f.received, vec![(m, "synthetic-account".to_string())]);
    let other = parse_translate(&j(r#"{"service":"translate.demo","text":"你好","to":"ja"}"#), &demo()).unwrap();
    assert_eq!(FakeTranslate::answer_for(&other), "[ja] 你好");
}

/// Review P2-D6 F-13 (P3-06). The edited preview is not re-authorised because nothing the
/// authorisation reads can change in an edit: `Policy::need` reads op, service, origin,
/// input kind and the run's categories, and `parse_mail` reads service, declared types and
/// the run's own files. An edit can only change recipients, subject and body, or remove an
/// attachment. This pins that claim: every accepted edit re-parses through `parse_mail`
/// with the original declaration and files to exactly the edited request, and any patch
/// that touches the service, the account or adds a file is refused.
#[test]
fn an_accepted_edit_passes_parse_mail_again_and_never_touches_what_authorisation_reads() {
    let files = [file("src-0001", "a.txt"), file("src-0002", "b.txt")];
    let decl = mail_decl(&["text", "files"]);
    let args = j(r#"{"attachments":[{"mime":"text/plain","name":"a.txt","ref":"src-0001","size":3},{"mime":"text/plain","name":"b.txt","ref":"src-0002","size":3}],"bcc":[],"body":"周报","cc":[],"service":"mail.demo","subject":"分享文字","to":["a@example.invalid"]}"#);
    let m = parse_mail(&args, &decl, &files).unwrap();
    let p = Preview { request: "q1".into(), mail: m, account: "synthetic-account".into() };
    let as_args = |m: &MailRequest| {
        let list = |v: &[String]| Json::Arr(v.iter().map(Json::str).collect());
        Json::obj(vec![("attachments", Json::Arr(m.attachments.clone())), ("bcc", list(&m.bcc)), ("body", Json::str(&m.body)), ("cc", list(&m.cc)),
            ("service", Json::str(&m.service)), ("subject", Json::str(&m.subject)), ("to", list(&m.to))])
    };
    for patch in [r#"{"to":["b@example.invalid"]}"#, r#"{"cc":["c@example.invalid"],"bcc":["d@example.invalid"]}"#, r#"{"subject":"改"}"#,
                  r#"{"body":"新正文"}"#, r#"{"removeAttachment":1}"#, r#"{"removeAttachment":0,"to":["e@example.invalid"]}"#] {
        let e = p.edited(&j(patch), "q2").unwrap();
        assert_eq!(e.mail.service, p.mail.service, "{patch}: the service is what authorisation reads");
        assert_eq!(e.account, p.account, "{patch}");
        assert!(e.mail.attachments.iter().all(|a| p.mail.attachments.contains(a)), "{patch}: attachments only shrink");
        assert_eq!(parse_mail(&as_args(&e.mail), &decl, &files), Ok(e.mail.clone()), "{patch}: the edit passes the same checks again");
        assert_ne!(e.mail.digest(), p.mail.digest(), "{patch}: the edit is a different payload, so a new confirmation is required");
    }
    for patch in [r#"{"service":"mail.other"}"#, r#"{"account":"x"}"#, r#"{"attachments":[]}"#, r#"{"addAttachment":0}"#] {
        assert_eq!(p.edited(&j(patch), "q2").map(|_| ()), Err(Code::ArgInvalid), "{patch}");
    }
}
