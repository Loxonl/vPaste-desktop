//! Work order 50: the review gate for curated catalog entries (L2). Every first release and
//! every update, even one that only changes the description or a dependency, needs a passing
//! automatic gate and an independent signed human review of the same review unit. High tier
//! is never listed, and controlled conversion is accepted only through registered, reviewed
//! components. Nothing here runs a script: the trial record comes from an isolated runner.

use crate::sign::{envelope, Key, Role};
use cs_contract::json::{encode_jcs, Json};
use cs_contract::package::{check_sdk, import_bytes, Package};
use cs_contract::sha256_hex;

/// Three-part script version, compared numerically.
pub fn version(s: &str) -> Option<(u64, u64, u64)> {
    let p: Vec<u64> = s.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    (p.len() == 3).then(|| (p[0], p[1], p[2]))
}

/// One reviewed component the host offers (adapter, converter or registered application).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component { pub key: String, pub kind: &'static str, pub version: String, pub reviewed: bool }

/// A registered online service: fixed endpoint, policy revision and declared purpose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service { pub id: String, pub endpoint: String, pub policy: String, pub purpose: &'static str, pub op: &'static str }

/// The reviewed registry the gate checks against (licenses, components, services).
#[derive(Clone, Debug, Default)]
pub struct Registry { pub licenses: Vec<String>, pub components: Vec<Component>, pub services: Vec<Service> }

impl Registry {
    pub fn component(&self, key: &str) -> Option<&Component> { self.components.iter().find(|c| c.key == key) }
    pub fn service(&self, id: &str) -> Option<&Service> { self.services.iter().find(|s| s.id == id) }
}

/// What the author submits: the distribution bytes, the public source at a revision and
/// the submission notes (purpose, platform matrix, samples, output, permission reasons,
/// data flow, version difference, withdrawal contact).
#[derive(Clone, Debug)]
pub struct Submission {
    pub source: String,
    pub author: String,
    pub raw: Vec<u8>,
    pub source_revision: String,
    /// The file at `source_revision` in the public repository.
    pub public_source: Vec<u8>,
    pub license: String,
    pub notes: Vec<(&'static str, String)>,
}

pub const NOTE_KEYS: [&str; 8] = ["purpose", "platforms", "samples", "output", "permissionReasons", "dataFlow", "diff", "withdrawContact"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check { Format, Source, Privacy, Trial, Human, Publish }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding { pub check: Check, pub field: Option<String>, pub reason: &'static str }

#[derive(Clone, Debug)]
pub enum Verdict {
    /// Every automatic gate passed; the record is bound to the review unit.
    Passed { unit: Json, record: Json, package: Package },
    /// Refused, with the fields at fault.
    Rejected(Vec<Finding>),
    /// Held for manual re-check, never put in the public index.
    Quarantined(Vec<Finding>),
}

fn f(check: Check, field: Option<&str>, reason: &'static str) -> Finding { Finding { check, field: field.map(str::to_string), reason } }

/// Operations reachable as `ctx.<a>.<b>(` in the body, mapped to K3 permission ops.
const CALLS: [(&str, &str); 8] = [
    ("ctx.ui.ask", "ui"), ("ctx.ui.order", "ui"), ("ctx.ui.crop", "ui"),
    ("ctx.image.transform", "image.transform"), ("ctx.document.toPdf", "document.toPdf"),
    ("ctx.process.translate", "process.translate"), ("ctx.mail.send", "mail.send"), ("ctx.local.exec", "local.exec"),
];
/// Controlled operations and the registered component each needs.
const CONTROLLED: [(&str, &str); 2] = [("image.transform", "adapter.image"), ("document.toPdf", "adapter.document")];

/// Calls the body makes, by K3 op. A static read: aliases of `ctx` are caught by the
/// remaining-reference check (`ctx` used other than as `ctx.<known>`).
pub fn calls(body: &str) -> (Vec<&'static str>, bool) {
    let mut ops: Vec<&'static str> = Vec::new();
    for (pat, op) in CALLS { if body.contains(pat) && !ops.contains(&op) { ops.push(op); } }
    // Any other use of `ctx` that could reach an operation indirectly.
    let known = ["ctx.ui.", "ctx.image.", "ctx.document.", "ctx.process.", "ctx.mail.", "ctx.local.", "ctx.input", "ctx.settings", "ctx.platform", "run(ctx)"];
    let mut opaque = false;
    let mut i = 0;
    while let Some(p) = body[i..].find("ctx") {
        let at = i + p;
        let before = body[..at].chars().last();
        let word_start = !before.map(|c| c.is_alphanumeric() || c == '_' || c == '$').unwrap_or(false);
        let after = body[at + 3..].chars().next();
        let word_end = !after.map(|c| c.is_alphanumeric() || c == '_' || c == '$').unwrap_or(false);
        let ctx_word = word_start && word_end;
        let k = known.iter().any(|k| body[at..].starts_with(k) || (k.starts_with("run(") && body[..at + 3].ends_with("run(ctx")));
        if ctx_word && !k { opaque = true; }
        i = at + 3;
    }
    (ops, opaque)
}

/// Suspected hard-coded secrets (also blocks direct sharing, L1).
pub fn secret_like(text: &str) -> bool {
    let prefixes = ["sk-", "ghp_", "gho_", "xoxb-", "xoxp-", "AKIA", "AIza", "-----BEGIN"];
    for p in prefixes {
        let mut i = 0;
        while let Some(o) = text[i..].find(p) {
            let at = i + o;
            if p == "-----BEGIN" { if text[at..].starts_with("-----BEGIN") && text[at..].contains("PRIVATE KEY") { return true; } }
            else {
                let run = text[at + p.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').count();
                if run >= 16 { return true; }
            }
            i = at + p.len();
        }
    }
    // A long opaque literal assigned to a name that reads like a credential.
    let lower = text.to_ascii_lowercase();
    for name in ["token", "secret", "password", "apikey", "api_key", "passwd"] {
        let mut i = 0;
        while let Some(o) = lower[i..].find(name) {
            let at = i + o;
            let rest = &text[at + name.len()..];
            let rest = rest.trim_start_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace() || c == ':' || c == '=');
            let run = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || "+/=_-".contains(*c)).count();
            if run >= 20 { return true; }
            i = at + name.len();
        }
    }
    false
}

/// Machine-local paths that must not travel in a public package.
pub fn private_path(text: &str) -> bool {
    ["C:\\\\Users\\\\", "C:\\Users\\", "/Users/", "/home/", "%APPDATA%", "~/"].iter().any(|p| text.contains(p))
}

/// Not auditable: very long lines, dense escape sequences or huge opaque literals.
pub fn obfuscated(body: &str) -> bool {
    if body.lines().any(|l| l.chars().count() > 1000) { return true; }
    let escapes = body.matches("\\x").count() + body.matches("\\u").count();
    if escapes > 64 && escapes * 6 > body.len() / 4 { return true; }
    let mut run = 0;
    for c in body.chars() {
        if c.is_ascii_alphanumeric() || c == '+' || c == '/' { run += 1; if run > 400 { return true; } } else { run = 0; }
    }
    false
}

/// The full review unit (L2): any change to any field means a new review.
pub fn unit(sub: &Submission, pkg: &Package, reg: &Registry) -> Json {
    let m = &pkg.manifest;
    let mut components: Vec<Json> = Vec::new();
    for p in pkg.permissions() {
        let op = p.get("op").and_then(Json::as_str).unwrap_or("");
        if let Some((_, key)) = CONTROLLED.iter().find(|(o, _)| *o == op) {
            if let Some(c) = reg.component(key) { components.push(Json::obj([("key", Json::str(*key)), ("version", Json::str(c.version.clone()))])); }
        }
    }
    for d in m.get("dependencies").and_then(Json::as_arr).unwrap_or(&[]) {
        let k = d.get("key").and_then(Json::as_str).unwrap_or("");
        let v = reg.component(k).map(|c| c.version.clone()).unwrap_or_default();
        components.push(Json::obj([("key", Json::str(k)), ("version", Json::str(v))]));
    }
    let mut services: Vec<Json> = Vec::new();
    for p in pkg.permissions() {
        if let Some(sv) = p.get("service").and_then(Json::as_str) {
            let (e, pol) = reg.service(sv).map(|s| (s.endpoint.clone(), s.policy.clone())).unwrap_or_default();
            services.push(Json::obj([("endpoint", Json::str(e)), ("id", Json::str(sv)), ("policy", Json::str(pol))]));
        }
    }
    Json::obj([
        ("source", Json::str(sub.source.clone())),
        ("id", Json::str(pkg.id())),
        ("version", m.get("version").cloned().unwrap()),
        ("sourceRevision", Json::str(sub.source_revision.clone())),
        ("rawSha256", Json::str(sha256_hex(&sub.raw))),
        ("canonicalSha256", Json::str(pkg.digest.clone())),
        ("license", Json::str(sub.license.clone())),
        ("permissions", m.get("permissions").cloned().unwrap()),
        ("platforms", m.get("platforms").cloned().unwrap()),
        ("components", Json::Arr(components)),
        ("services", Json::Arr(services)),
    ])
}

pub fn unit_digest(unit: &Json) -> String { sha256_hex(encode_jcs(unit).as_bytes()) }

/// A synthetic-trial record from an isolated runner (no keys, no real clipboard, no
/// public-network side effects). Covered categories only prove the covered corpus.
pub const TRIAL: [&str; 6] = ["normal", "refusal", "limit", "error", "concurrency", "cancel"];

pub fn trial_ok(trial: &Json, digest: &str, has_previous: bool) -> Result<(), &'static str> {
    if trial.get("unit").and_then(Json::as_str) != Some(digest) { return Err("合成试验不是针对本受审单元"); }
    let env = trial.get("environment");
    for k in ["network", "secrets", "realClipboard"] {
        if env.and_then(|e| e.get(k)).and_then(Json::as_bool) != Some(false) { return Err("合成试验环境不隔离"); }
    }
    let cases = trial.get("cases").and_then(Json::as_arr).ok_or("合成试验缺记录")?;
    let mut need: Vec<&str> = TRIAL.to_vec();
    if has_previous { need.push("compat"); }
    for n in need {
        let hit: Vec<_> = cases.iter().filter(|c| c.get("category").and_then(Json::as_str) == Some(n)).collect();
        if hit.is_empty() { return Err("合成试验缺少必测类别"); }
        if hit.iter().any(|c| c.get("recorded").and_then(Json::as_bool) != Some(true)) { return Err("合成试验有未记录结果"); }
    }
    Ok(())
}

/// Previously published versions of the same source and id, with their raw digests.
pub struct History<'a> { pub published: &'a [(String, String)] }

/// The automatic gates, in order. Format and scope failures reject; source and
/// dependency doubts quarantine; privacy and boundary failures reject.
pub fn gate(sub: &Submission, reg: &Registry, prev: &History, trial: &Json, gate_version: &str) -> Verdict {
    use Check::*;
    // Format and scope.
    let pkg = match import_bytes(&sub.raw, &cs_checks::Es2022Strict) {
        Ok(p) => p,
        Err(d) => return Verdict::Rejected(vec![Finding { check: Format, field: d.field.or(Some("/".into())), reason: "格式不合规" }]),
    };
    let mut rej: Vec<Finding> = Vec::new();
    if check_sdk(&pkg).is_err() { rej.push(f(Format, Some("/sdk"), "宿主不支持该 SDK")); }
    let m = &pkg.manifest;
    if m.get("tier").and_then(Json::as_str) == Some("high") { rej.push(f(Format, Some("/tier"), "高权限脚本不收录")); }
    if pkg.has_op("local.exec") { rej.push(f(Format, Some("/permissions"), "任意命令不收录")); }
    if m.get("assets").and_then(Json::as_arr).map(|a| !a.is_empty()).unwrap_or(false) { rej.push(f(Format, Some("/assets"), "可执行随附物不收录")); }
    for (i, d) in m.get("dependencies").and_then(Json::as_arr).unwrap_or(&[]).iter().enumerate() {
        let kind = d.get("kind").and_then(Json::as_str).unwrap_or("");
        let key = d.get("key").and_then(Json::as_str).unwrap_or("");
        if kind == "tool" { rej.push(Finding { check: Format, field: Some(format!("/dependencies/{i}")), reason: "外部工具不收录" }); }
        if kind == "converter" && reg.component(key).map(|c| c.kind != "converter").unwrap_or(true) {
            rej.push(Finding { check: Format, field: Some(format!("/dependencies/{i}/key")), reason: "不是宿主登记的转换器，改名无效" });
        }
    }
    if obfuscated(&pkg.body) { rej.push(f(Format, Some("/body"), "代码不可审计")); }
    let ver = m.get("version").and_then(Json::as_str).and_then(version).unwrap();
    for (v, raw) in prev.published {
        let pv = version(v).unwrap();
        if pv == ver && *raw != sha256_hex(&sub.raw) { rej.push(f(Format, Some("/version"), "同一版本不能换包，请递增版本")); }
        else if pv >= ver && *raw != sha256_hex(&sub.raw) { rej.push(f(Format, Some("/version"), "版本必须高于已发布版本")); }
        else if pv == ver { rej.push(f(Format, Some("/version"), "该版本已发布")); }
    }
    let missing_note = NOTE_KEYS.iter().find(|k| sub.notes.iter().all(|(n, v)| n != *k || v.trim().is_empty()));
    if let Some(k) = missing_note { rej.push(Finding { check: Format, field: Some(format!("notes/{k}")), reason: "投稿说明不完整" }); }

    // Privacy and controlled boundary.
    if secret_like(&pkg.canonical) { rej.push(f(Privacy, Some("/body"), "疑似硬编码秘密")); }
    if private_path(&pkg.canonical) { rej.push(f(Privacy, Some("/body"), "含本机私有路径")); }
    let (used, opaque) = calls(&pkg.body);
    if opaque { rej.push(f(Privacy, Some("/body"), "能力引用无法静态核对")); }
    let declared: Vec<&str> = pkg.permissions().iter().filter_map(|p| p.get("op").and_then(Json::as_str)).collect();
    for u in &used { if !declared.contains(u) { rej.push(Finding { check: Privacy, field: Some("/permissions".into()), reason: "有未声明调用" }); break; } }
    for (i, d) in declared.iter().enumerate() {
        if !used.contains(d) { rej.push(Finding { check: Privacy, field: Some(format!("/permissions/{i}")), reason: "声明的权限没有实际调用" }); }
    }
    for (i, p) in pkg.permissions().iter().enumerate() {
        let op = p.get("op").and_then(Json::as_str).unwrap_or("");
        if let Some(sv) = p.get("service").and_then(Json::as_str) {
            match reg.service(sv) {
                None => rej.push(Finding { check: Privacy, field: Some(format!("/permissions/{i}/service")), reason: "未知服务用途" }),
                Some(s) if s.op != op => rej.push(Finding { check: Privacy, field: Some(format!("/permissions/{i}/service")), reason: "收件与处理服务混用" }),
                _ => {}
            }
        }
    }
    if !rej.is_empty() { return Verdict::Rejected(rej); }

    // Source and dependencies.
    let mut hold: Vec<Finding> = Vec::new();
    if !reg.licenses.contains(&sub.license) { hold.push(f(Source, Some("license"), "许可证不在可分发清单")); }
    if sha256_hex(&sub.public_source) != sha256_hex(&sub.raw) { hold.push(f(Source, Some("sourceRevision"), "公开源码不能重现分发字节")); }
    for (op, key) in CONTROLLED {
        if declared.contains(&op) && !reg.component(key).map(|c| c.reviewed).unwrap_or(false) {
            hold.push(Finding { check: Source, field: Some("/permissions".into()), reason: "受控转换组件未登记或未审" });
        }
    }
    for (i, d) in m.get("dependencies").and_then(Json::as_arr).unwrap_or(&[]).iter().enumerate() {
        let key = d.get("key").and_then(Json::as_str).unwrap_or("");
        let need = d.get("version").and_then(Json::as_str).and_then(version);
        match reg.component(key) {
            Some(c) if c.reviewed && version(&c.version) >= need => {}
            _ => hold.push(Finding { check: Source, field: Some(format!("/dependencies/{i}")), reason: "依赖不在已审登记表" }),
        }
    }
    if !hold.is_empty() { return Verdict::Quarantined(hold); }

    let u = unit(sub, &pkg, reg);
    let d = unit_digest(&u);
    if let Err(r) = trial_ok(trial, &d, !prev.published.is_empty()) { return Verdict::Rejected(vec![f(Trial, None, r)]); }
    let record = Json::obj([
        ("type", Json::str("auto")),
        ("unit", Json::str(d)),
        ("gate", Json::str(gate_version)),
        ("trial", Json::str(sha256_hex(encode_jcs(trial).as_bytes()))),
        ("checks", Json::Arr(["format", "source", "privacy", "trial"].iter().map(|c| Json::str(*c)).collect())),
    ]);
    Verdict::Passed { unit: u, record, package: pkg }
}

/// What a human reviewer must confirm item by item (L2).
pub const HUMAN_ITEMS: [&str; 5] = ["necessity", "promptTruthfulness", "networkPurpose", "conversionLimits", "platformEvidence"];
pub const REVIEW_KIND: &str = "review";

/// A signed human review of one unit (reviewer, date, source revision, digest, conclusion).
pub fn human_review(unit: &Json, reviewer: &str, date: &str, approve: bool, key: &Key) -> Json {
    let body = Json::obj([
        ("type", Json::str("human")),
        ("unit", Json::str(unit_digest(unit))),
        ("reviewer", Json::str(reviewer)),
        ("date", Json::str(date)),
        ("sourceRevision", unit.get("sourceRevision").cloned().unwrap()),
        ("canonicalSha256", unit.get("canonicalSha256").cloned().unwrap()),
        ("conclusion", Json::str(if approve { "approve" } else { "reject" })),
        ("items", Json::Arr(HUMAN_ITEMS.iter().map(|i| Json::str(*i)).collect())),
    ]);
    envelope(REVIEW_KIND, body, &[key])
}

/// Both reviews must point at the same unit; the human one must be signed by the review
/// role, by someone other than the author, approve, and cover every item.
pub fn reviews_agree(unit: &Json, auto: &Json, human: &Json, review_role: &Role, author: &str) -> Result<(), &'static str> {
    let d = unit_digest(unit);
    if auto.get("unit").and_then(Json::as_str) != Some(&d) { return Err("自动记录不是针对本受审单元"); }
    if !review_role.satisfied(REVIEW_KIND, human) { return Err("人工审核签名无效"); }
    let h = human.get("signed").unwrap();
    if h.get("unit").and_then(Json::as_str) != Some(&d) { return Err("人工审核不是针对本受审单元"); }
    if h.get("conclusion").and_then(Json::as_str) != Some("approve") { return Err("人工审核未通过"); }
    if h.get("reviewer").and_then(Json::as_str) == Some(author) { return Err("审核人不能是作者"); }
    let items: Vec<&str> = h.get("items").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).collect();
    if HUMAN_ITEMS.iter().any(|i| !items.contains(i)) { return Err("人工审核未逐项核实"); }
    Ok(())
}
