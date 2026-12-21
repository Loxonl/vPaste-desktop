//! Fake online services and the host's own checks around them (K3 `process.translate`,
//! `mail.send`; K4 `mailReceipt`).
//!
//! Nothing here opens a socket, a file or a process. The fakes keep what they "received"
//! in memory so tests can prove zero or exactly one delegation per confirmed request.
//!
//! * [`parse_translate`] / [`parse_mail`] check a call's arguments exactly: no extra keys,
//!   a declared and registered service, plain text, valid addresses, and attachments that
//!   are this run's own File objects, each at most once (V4 mailSubset).
//! * [`Preview`] is what the host shows before a send; editing it makes a new request.
//! * [`Receipts`] is the host's ledger of issued receipts. A `mailReceipt` result is only
//!   valid if it names the last accepted receipt of this run in the same mode.
//! * [`FakeTranslate`] and [`FakeMail`] answer, refuse, or go silent after the handover.

use cs_contract::errors::Code;
use cs_contract::json::{encode_jcs, Json};
use cs_contract::sha256_hex;

pub const TRANSLATE_TEXT_MAX: usize = 20_000;
pub const SUBJECT_MAX: usize = 200;
pub const BODY_MAX: usize = 100_000;
pub const RECIPIENTS_MAX: usize = 50;
/// Language codes the fake translate service publishes.
pub const LANGUAGES: &[&str] = &["en", "ja", "zh"];

fn exact(args: &Json, keys: &[&str]) -> Result<(), Code> {
    let o = args.as_obj().ok_or(Code::ArgInvalid)?;
    if o.len() != keys.len() || keys.iter().any(|k| args.get(k).is_none()) { return Err(Code::ArgInvalid); }
    Ok(())
}
/// Text the service may receive: non-empty, no control characters but newline and tab.
fn text_ok(s: &str, max: usize, multiline: bool) -> bool {
    let n = s.chars().count();
    n >= 1 && n <= max && !s.trim().is_empty() && !s.chars().any(|c| ((c as u32) < 0x20 && !(multiline && (c == '\n' || c == '\t'))) || c == '\u{7f}' || ('\u{80}'..='\u{9f}').contains(&c))
}
/// A deliberately small address check: one `@`, non-empty local part, a dotted domain,
/// no spaces, controls, angle brackets, commas or quotes (no display names, no lists).
pub fn address_ok(s: &str) -> bool {
    if s.len() > 254 || s.chars().any(|c| c.is_whitespace() || c.is_control() || "<>,;\"'()[]\\".contains(c)) { return false; }
    let Some((local, domain)) = s.split_once('@') else { return false };
    !local.is_empty() && local.len() <= 64 && !domain.contains('@') && domain.contains('.')
        && domain.split('.').all(|l| !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !l.starts_with('-') && !l.ends_with('-'))
}

// ---------------------------------------------------------------- translate

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslateRequest { pub service: String, pub text: String, pub to: String }
impl TranslateRequest {
    pub fn digest(&self) -> String { sha256_hex(encode_jcs(&self.to_json()).as_bytes()) }
    pub fn to_json(&self) -> Json { Json::obj(vec![("service", Json::str(&self.service)), ("text", Json::str(&self.text)), ("to", Json::str(&self.to))]) }
}

/// `ctx.process.translate({service,text,to})`. `declared` are the services the package
/// declared for this op.
pub fn parse_translate(args: &Json, declared: &[String]) -> Result<TranslateRequest, Code> {
    exact(args, &["service", "text", "to"])?;
    let service = args.get("service").and_then(Json::as_str).ok_or(Code::ArgInvalid)?;
    let text = args.get("text").and_then(Json::as_str).ok_or(Code::ArgInvalid)?;
    let to = args.get("to").and_then(Json::as_str).ok_or(Code::ArgInvalid)?;
    if !declared.iter().any(|d| d == service) { return Err(Code::PermissionDenied); }
    if !text_ok(text, TRANSLATE_TEXT_MAX, true) || !LANGUAGES.contains(&to) { return Err(Code::ArgInvalid); }
    Ok(TranslateRequest { service: service.into(), text: text.into(), to: to.into() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behavior {
    Answer, Refuse, Silent,
    /// P4 F-11c, sends only: the mail adapter proves it did not take the request (for
    /// example the account could not be opened), so the service never receives it.
    /// Translation keeps its own rules and has no such branch.
    NotTaken,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceOutcome<T> {
    Done(T), Refused, NoAnswer,
    /// P4 F-11c: the adapter proved it did not take the request. Nothing was handed over.
    NotTaken,
}

/// Synthetic translations. V1: "周五交付" to en gives "Friday".
/// `calls` (P17-03) counts every invocation of `handle`, whatever happens next: the adapter's
/// own observation, independent of the host's ledger and journal.
pub struct FakeTranslate { pub behavior: Behavior, pub received: Vec<(TranslateRequest, String)>, pub calls: u32 }
impl FakeTranslate {
    pub fn new(behavior: Behavior) -> Self { FakeTranslate { behavior, received: Vec::new(), calls: 0 } }
    pub fn answer_for(req: &TranslateRequest) -> String {
        match (req.text.as_str(), req.to.as_str()) {
            ("周五交付", "en") => "Friday".into(),
            ("春天", "en") => "Spring".into(),
            (t, to) => format!("[{to}] {t}"),
        }
    }
    /// The handover: the request and the credential reference reach the fake.
    pub fn handle(&mut self, req: &TranslateRequest, credential_ref: &str) -> ServiceOutcome<String> {
        self.calls += 1;
        self.received.push((req.clone(), credential_ref.into()));
        match self.behavior {
            Behavior::Answer => ServiceOutcome::Done(Self::answer_for(req)),
            Behavior::Refuse => ServiceOutcome::Refused,
            Behavior::Silent => ServiceOutcome::NoAnswer,
            Behavior::NotTaken => panic!("the not-taken branch is for sends only (P4 F-11c); translation keeps its own rules"),
        }
    }
}

// ---------------------------------------------------------------- mail

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailRequest {
    pub service: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body: String,
    /// Attachment File objects, in the order given (each one of this run's own).
    pub attachments: Vec<Json>,
}

impl MailRequest {
    pub fn to_json(&self) -> Json {
        let list = |v: &[String]| Json::Arr(v.iter().map(Json::str).collect());
        Json::obj(vec![("attachments", Json::Arr(self.attachments.clone())), ("bcc", list(&self.bcc)), ("body", Json::str(&self.body)), ("cc", list(&self.cc)),
            ("service", Json::str(&self.service)), ("subject", Json::str(&self.subject)), ("to", list(&self.to))])
    }
    pub fn digest(&self) -> String { sha256_hex(encode_jcs(&self.to_json()).as_bytes()) }
}

/// `ctx.mail.send({...})`. `declared` is (service, types) per declared mail permission;
/// `allowed_files` are this run's File objects (occurrences and derived files).
pub fn parse_mail(args: &Json, declared: &[(String, Vec<String>)], allowed_files: &[Json]) -> Result<MailRequest, Code> {
    exact(args, &["attachments", "bcc", "body", "cc", "service", "subject", "to"])?;
    let service = args.get("service").and_then(Json::as_str).ok_or(Code::ArgInvalid)?;
    let Some((_, types)) = declared.iter().find(|(s, _)| s == service) else { return Err(Code::PermissionDenied) };
    let group = |k: &str| -> Result<Vec<String>, Code> {
        let a = args.get(k).and_then(Json::as_arr).ok_or(Code::ArgInvalid)?;
        let v: Vec<String> = a.iter().map(|x| x.as_str().filter(|s| address_ok(s)).map(String::from)).collect::<Option<_>>().ok_or(Code::ArgInvalid)?;
        Ok(v)
    };
    let (to, cc, bcc) = (group("to")?, group("cc")?, group("bcc")?);
    if to.is_empty() || to.len() + cc.len() + bcc.len() > RECIPIENTS_MAX { return Err(Code::ArgInvalid); }
    let subject = args.get("subject").and_then(Json::as_str).filter(|s| text_ok(s, SUBJECT_MAX, false)).ok_or(Code::ArgInvalid)?;
    let body = args.get("body").and_then(Json::as_str).filter(|s| text_ok(s, BODY_MAX, true)).ok_or(Code::ArgInvalid)?;
    let atts = args.get("attachments").and_then(Json::as_arr).ok_or(Code::ArgInvalid)?;
    if !atts.is_empty() && !types.iter().any(|t| t == "files") { return Err(Code::PermissionDenied); }
    let mut seen = Vec::new();
    for a in atts {
        let enc = encode_jcs(a);
        // Only this run's own File objects, exactly as issued, each at most once.
        if !allowed_files.iter().any(|f| encode_jcs(f) == enc) || seen.contains(&enc) { return Err(Code::ArgInvalid); }
        seen.push(enc);
    }
    Ok(MailRequest { service: service.into(), to, cc, bcc, subject: subject.into(), body: body.into(), attachments: atts.to_vec() })
}

/// What the user sees before one send: every recipient group, subject, body and the
/// attachment names, plus the account chosen by the host (never chosen by the script).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview { pub request: String, pub mail: MailRequest, pub account: String }
impl Preview {
    pub fn to_json(&self) -> Json {
        let names = Json::Arr(self.mail.attachments.iter().map(|f| f.get("name").cloned().unwrap_or(Json::Null)).collect());
        let list = |v: &[String]| Json::Arr(v.iter().map(Json::str).collect());
        Json::obj(vec![("account", Json::str(&self.account)), ("attachments", names), ("bcc", list(&self.mail.bcc)), ("body", Json::str(&self.mail.body)),
            ("cc", list(&self.mail.cc)), ("request", Json::str(&self.request)), ("subject", Json::str(&self.mail.subject)), ("to", list(&self.mail.to))])
    }
    /// "Return to edit": the user changes fields in the host's own form. The result must
    /// pass the same checks; attachments can only be removed, never added.
    pub fn edited(&self, patch: &Json, new_request: &str) -> Result<Preview, Code> {
        let mut m = self.mail.clone();
        let o = patch.as_obj().ok_or(Code::ArgInvalid)?;
        for (k, v) in o {
            match k.as_str() {
                "to" | "cc" | "bcc" => {
                    let l: Vec<String> = v.as_arr().ok_or(Code::ArgInvalid)?.iter().map(|x| x.as_str().filter(|s| address_ok(s)).map(String::from)).collect::<Option<_>>().ok_or(Code::ArgInvalid)?;
                    match k.as_str() { "to" => m.to = l, "cc" => m.cc = l, _ => m.bcc = l }
                }
                "subject" => m.subject = v.as_str().filter(|s| text_ok(s, SUBJECT_MAX, false)).ok_or(Code::ArgInvalid)?.into(),
                "body" => m.body = v.as_str().filter(|s| text_ok(s, BODY_MAX, true)).ok_or(Code::ArgInvalid)?.into(),
                "removeAttachment" => {
                    let i = v.as_int().filter(|i| *i >= 0 && (*i as usize) < m.attachments.len()).ok_or(Code::ArgInvalid)? as usize;
                    m.attachments.remove(i);
                }
                _ => return Err(Code::ArgInvalid),
            }
        }
        if m.to.is_empty() || m.to.len() + m.cc.len() + m.bcc.len() > RECIPIENTS_MAX { return Err(Code::ArgInvalid); }
        Ok(Preview { request: new_request.into(), mail: m, account: self.account.clone() })
    }
}

/// The fake mail service: accepts, rejects, or goes silent after taking the request.
/// `calls` (P17-03): every invocation of `handle`, taken or not (independent counter).
pub struct FakeMail { pub behavior: Behavior, pub received: Vec<(MailRequest, String)>, pub calls: u32 }
impl FakeMail {
    pub fn new(behavior: Behavior) -> Self { FakeMail { behavior, received: Vec::new(), calls: 0 } }
    pub fn handle(&mut self, m: &MailRequest, account_ref: &str) -> ServiceOutcome<()> {
        self.calls += 1;
        // P4 F-11c: a request the adapter did not take never reaches the service.
        if self.behavior == Behavior::NotTaken { return ServiceOutcome::NotTaken; }
        self.received.push((m.clone(), account_ref.into()));
        match self.behavior {
            Behavior::Answer => ServiceOutcome::Done(()),
            Behavior::Refuse => ServiceOutcome::Refused,
            Behavior::Silent => ServiceOutcome::NoAnswer,
            Behavior::NotTaken => unreachable!(),
        }
    }
}

// ---------------------------------------------------------------- receipts

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptMode { Real, Simulated }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt { pub reference: String, pub run: String, pub request: String, pub mode: ReceiptMode, pub payload: String }

/// The host's receipt ledger. Receipts are opaque references the host issues only after
/// the service (or, in a simulation, the isolated simulator) accepted the exact request.
#[derive(Clone, Debug, Default)]
pub struct Receipts { issued: Vec<Receipt> }
impl Receipts {
    pub fn issue(&mut self, r: Receipt) -> Json {
        let v = Json::obj(vec![("ref", Json::str(&r.reference))]);
        self.issued.push(r);
        v
    }
    pub fn all(&self) -> &[Receipt] { &self.issued }
    /// K4 `mailReceipt`: exactly `{type:"receipt", receipt:{ref}}` naming the last receipt
    /// issued in this run and mode. Anything else (forged, earlier, other run or mode) fails.
    pub fn check_result(&self, v: &Json, run: &str, mode: ReceiptMode) -> bool {
        let Some(o) = v.as_obj() else { return false };
        if o.len() != 2 || v.get("type").and_then(Json::as_str) != Some("receipt") { return false; }
        let Some(r) = v.get("receipt") else { return false };
        if r.as_obj().map(|o| o.len()) != Some(1) { return false; }
        let Some(reference) = r.get("ref").and_then(Json::as_str) else { return false };
        match self.issued.iter().rev().find(|x| x.run == run && x.mode == mode) {
            Some(last) => last.reference == reference,
            None => false,
        }
    }
}
