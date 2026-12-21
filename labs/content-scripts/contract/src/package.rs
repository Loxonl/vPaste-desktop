//! Work order 11: format 1 carrier (K1), manifest (K2) and package identity.
//! Import never executes anything. The ECMAScript static check is pluggable
//! (`BodyCheck`); the structural rules of K1 step 3 are always applied here.

use crate::errors::Code;
use crate::json::{self, Json, JsonErrorKind, ParseOptions, Spans};
use crate::sha256_hex;

pub const LIMIT_RAW: usize = 2_097_152;
pub const LIMIT_NORMALIZED: usize = 1_048_576;
pub const LIMIT_MANIFEST: usize = 262_144;
pub const LIMIT_DECODED_ASSETS: usize = 131_072;
pub const MAX_DEPTH: usize = 12;
pub const LINE1: &str = "// @vpaste-script 1";
pub const LINE2_PREFIX: &str = "// @manifest ";
pub const BODY_PREFIX: &str = "async function run(ctx) {";
pub const HOST_SDK: (u64, u64) = (1, 0);

/// Local diagnostic (Q4 whitelist: field, line, column). No payload, no stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: Code,
    pub field: Option<String>,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

impl Diagnostic {
    fn bare(code: Code) -> Self { Diagnostic { code, field: None, line: None, column: None } }
}

#[derive(Clone, Debug)]
pub struct Package {
    pub manifest: Json,
    /// First line + LF + "// @manifest " + JCS(manifest) + LF + body (body ends with LF).
    pub canonical: String,
    pub digest: String,
    pub body: String,
}

impl Package {
    pub fn id(&self) -> &str { self.manifest.get("id").and_then(Json::as_str).unwrap() }
    pub fn output(&self) -> &str { self.manifest.get("output").and_then(Json::as_str).unwrap() }
    pub fn permissions(&self) -> &[Json] { self.manifest.get("permissions").and_then(Json::as_arr).unwrap() }
    pub fn has_op(&self, op: &str) -> bool { self.permissions().iter().any(|p| p.get("op").and_then(Json::as_str) == Some(op)) }
}

/// ECMAScript 2022 strict-Script pre-parse of the body (no execution).
pub trait BodyCheck {
    /// Return the byte offset (into `body`) of the first violation, if any.
    fn check(&self, body: &str) -> Result<(), usize>;
}

/// Structural-only check, used until an AST checker is plugged in.
pub struct StructuralOnly;
impl BodyCheck for StructuralOnly { fn check(&self, _b: &str) -> Result<(), usize> { Ok(()) } }

/// Import from file bytes (transport protection applies to the raw bytes).
pub fn import_bytes(raw: &[u8], body_check: &dyn BodyCheck) -> Result<Package, Diagnostic> {
    if raw.len() > LIMIT_RAW { return Err(Diagnostic::bare(Code::LimitExceeded)); }
    let text = std::str::from_utf8(raw).map_err(|_| Diagnostic::bare(Code::FormatInvalid))?;
    import_text(text, body_check)
}

/// Import from pasted text (already a sequence of scalars).
pub fn import_text(text: &str, body_check: &dyn BodyCheck) -> Result<Package, Diagnostic> {
    if text.len() > LIMIT_RAW { return Err(Diagnostic::bare(Code::LimitExceeded)); }
    let t = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    // Bare CR check before folding CRLF.
    let bytes = t.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
            let folded = t[..i].replace("\r\n", "\n");
            return Err(at(&folded, folded.len(), Code::FormatInvalid, None));
        }
    }
    let mut n = t.replace("\r\n", "\n");
    if let Some((i, _)) = n.char_indices().find(|(_, c)| json::is_forbidden_scalar(*c)) {
        return Err(at(&n, i, Code::FormatInvalid, None));
    }
    if n.ends_with("\n\n") {
        let i = n.trim_end_matches('\n').len() + 1;
        return Err(at(&n, i, Code::FormatInvalid, None));
    }
    if !n.ends_with('\n') { n.push('\n'); }
    if n.len() > LIMIT_NORMALIZED { return Err(Diagnostic::bare(Code::LimitExceeded)); }

    // Line 1.
    let l1_end = n.find('\n').unwrap();
    if &n[..l1_end] != LINE1 { return Err(at(&n, 0, Code::FormatInvalid, None)); }
    // Line 2.
    let l2_start = l1_end + 1;
    // X-P25-1: a text with only line 1 has no line 2 at all; that is a format error at line
    // 2, column 1, not a crash.
    let l2_end = l2_start + n[l2_start..].find('\n').ok_or_else(|| at(&n, l2_start, Code::FormatInvalid, None))?;
    let line2 = &n[l2_start..l2_end];
    if !line2.starts_with(LINE2_PREFIX) { return Err(at(&n, l2_start, Code::FormatInvalid, None)); }
    let mstart = l2_start + LINE2_PREFIX.len();
    let mraw = &n[mstart..l2_end];
    if mraw.len() > LIMIT_MANIFEST { return Err(at(&n, mstart + LIMIT_MANIFEST, Code::LimitExceeded, None)); }
    if !mraw.starts_with('{') || !mraw.ends_with('}') { return Err(at(&n, mstart, Code::FormatInvalid, None)); }
    let (manifest, spans) = json::parse_with_spans(mraw, &ParseOptions::MANIFEST).map_err(|e| {
        let code = if e.kind == JsonErrorKind::TooDeep { Code::LimitExceeded } else { Code::FormatInvalid };
        at(&n, mstart + e.offset, code, None)
    })?;
    // Line 3 onward.
    let body = &n[l2_end + 1..];
    if !body.starts_with(BODY_PREFIX) { return Err(at(&n, l2_end + 1, Code::FormatInvalid, None)); }
    if !body.trim_end_matches('\n').ends_with('}') {
        return Err(at(&n, l2_end + 1 + body.trim_end_matches('\n').len().saturating_sub(1), Code::FormatInvalid, None));
    }
    if let Err(off) = body_check.check(body) { return Err(at(&n, l2_end + 1 + off, Code::FormatInvalid, None)); }

    // K2 structure.
    if let Err((code, ptr, pos)) = validate_manifest(&manifest, &spans) {
        let off = match pos { Pos::Value => spans.get(&ptr).map(|s| s.0), Pos::Close => spans.get(&parent(&ptr)).map(|s| s.1 - 1) };
        let mut d = match off { Some(o) => at(&n, mstart + o, code, None), None => Diagnostic::bare(code) };
        d.field = Some(ptr);
        return Err(d);
    }

    let jcs = json::encode_jcs(&manifest);
    if jcs.len() > LIMIT_MANIFEST { return Err(Diagnostic::bare(Code::LimitExceeded)); }
    let canonical = format!("{LINE1}\n{LINE2_PREFIX}{jcs}\n{body}");
    if canonical.len() > LIMIT_NORMALIZED { return Err(Diagnostic::bare(Code::LimitExceeded)); }
    let digest = sha256_hex(canonical.as_bytes());
    Ok(Package { manifest, canonical, digest, body: body.to_string() })
}

/// Compatibility stage (after format): SDK major equal, host minor ≥ declared.
pub fn check_sdk(pkg: &Package) -> Result<(), Code> {
    let s = pkg.manifest.get("sdk").and_then(Json::as_str).unwrap();
    let (maj, min) = s.split_once('.').unwrap();
    let (maj, min): (u64, u64) = (maj.parse().unwrap(), min.parse().unwrap());
    if maj == HOST_SDK.0 && min <= HOST_SDK.1 { Ok(()) } else { Err(Code::SdkUnsupported) }
}

fn parent(ptr: &str) -> String { ptr.rsplit_once('/').map(|(a, _)| a.to_string()).unwrap_or_default() }

fn at(text: &str, byte: usize, code: Code, field: Option<String>) -> Diagnostic {
    let (line, column) = json::line_col(text, byte);
    Diagnostic { code, field, line: Some(line), column: Some(column) }
}

// ---- K2 ---------------------------------------------------------------------------

pub enum Pos { Value, Close }
pub type VResult = Result<(), (Code, String, Pos)>;

fn bad(ptr: impl Into<String>) -> (Code, String, Pos) { (Code::FormatInvalid, ptr.into(), Pos::Value) }
fn missing(ptr: impl Into<String>) -> (Code, String, Pos) { (Code::FormatInvalid, ptr.into(), Pos::Close) }

/// Top-level manifest keys, all required. Public so author tools can tell an unknown key
/// from a bad value without restating the rules (P9-02).
pub const TOP: [&str; 13] = ["id", "name", "description", "version", "sdk", "platforms", "tier", "input", "output", "permissions", "settings", "dependencies", "assets"];
/// Every nested key some manifest object accepts (permissions, settings, dependencies,
/// assets). cs-checks ui_fixtures pins it to the `exact_keys` lists below and to author.js.
pub const NESTED_KEYS: [&str; 15] = ["op", "service", "types", "credential", "key", "label", "type", "required", "options", "default", "kind", "platform", "version", "sha256", "data"];

/// K2 dotted identifier, total length 2–64.
pub fn valid_id(s: &str) -> bool {
    if s.len() < 2 || s.len() > 64 { return false; }
    s.split('.').all(|seg| {
        let b = seg.as_bytes();
        if b.is_empty() || !b[0].is_ascii_lowercase() { return false; }
        let mut prev_dash = false;
        for &c in &b[1..] {
            match c {
                b'a'..=b'z' | b'0'..=b'9' => prev_dash = false,
                b'-' if !prev_dash => prev_dash = true,
                _ => return false,
            }
        }
        !prev_dash
    })
}

fn valid_num_seg(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'))
        && s.len() <= 10 && s.parse::<u64>().map(|v| v <= 2_147_483_647).unwrap_or(false)
}

pub fn valid_version(v: &Json) -> bool {
    v.as_str().map(|s| { let p: Vec<&str> = s.split('.').collect(); p.len() == 3 && p.iter().all(|x| valid_num_seg(x)) }).unwrap_or(false)
}

fn valid_sdk(v: &Json) -> bool {
    v.as_str().map(|s| { let p: Vec<&str> = s.split('.').collect(); p.len() == 2 && p.iter().all(|x| valid_num_seg(x)) }).unwrap_or(false)
}

/// Field / setting / dependency key rule.
pub fn valid_key(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 32 && b[0].is_ascii_alphabetic()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
        && !["constructor", "prototype", "__proto__"].contains(&s)
}

pub fn plain_text(v: &Json, max: usize) -> bool {
    v.as_str().map(|s| { let n = s.chars().count(); n >= 1 && n <= max && !s.trim().is_empty() && !s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}') }).unwrap_or(false)
}

fn exact_keys(o: &Json, ptr: &str, required: &[&str], optional: &[&str]) -> VResult {
    let m = o.as_obj().ok_or_else(|| bad(ptr))?;
    for (k, _) in m {
        if !required.contains(&k.as_str()) && !optional.contains(&k.as_str()) { return Err(bad(format!("{ptr}/{k}"))); }
    }
    for r in required {
        if o.get(r).is_none() { return Err(missing(format!("{ptr}/{r}"))); }
    }
    Ok(())
}

fn enum_set(v: &Json, ptr: &str, allowed: &[&str], nonempty: bool) -> Result<Vec<String>, (Code, String, Pos)> {
    let a = v.as_arr().ok_or_else(|| bad(ptr))?;
    if nonempty && a.is_empty() { return Err(bad(ptr)); }
    let mut seen = Vec::new();
    for (i, x) in a.iter().enumerate() {
        let s = x.as_str().filter(|s| allowed.contains(s)).ok_or_else(|| bad(format!("{ptr}/{i}")))?;
        if seen.iter().any(|y: &String| y == s) { return Err(bad(format!("{ptr}/{i}"))); }
        seen.push(s.to_string());
    }
    Ok(seen)
}

pub fn validate_manifest(m: &Json, _spans: &Spans) -> VResult {
    exact_keys(m, "", &TOP, &[])?;
    let s = |k: &str| m.get(k).unwrap();
    if !s("id").as_str().map(valid_id).unwrap_or(false) { return Err(bad("/id")); }
    if !plain_text(s("name"), 40) { return Err(bad("/name")); }
    if !plain_text(s("description"), 160) { return Err(bad("/description")); }
    if !valid_version(s("version")) { return Err(bad("/version")); }
    if !valid_sdk(s("sdk")) { return Err(bad("/sdk")); }
    let platforms = enum_set(s("platforms"), "/platforms", &["windows", "macos"], true)?;
    let tier = s("tier").as_str().filter(|t| *t == "normal" || *t == "high").ok_or_else(|| bad("/tier"))?;
    enum_set(s("input"), "/input", &["text", "image", "files"], true)?;
    let output = s("output").as_str().filter(|o| ["copyText", "replaceText", "panel", "saveFile", "mailReceipt"].contains(o)).ok_or_else(|| bad("/output"))?;

    // settings
    let settings = s("settings").as_arr().ok_or_else(|| bad("/settings"))?;
    let mut setting_keys: Vec<(&str, &str)> = Vec::new();
    for (i, st) in settings.iter().enumerate() {
        let p = format!("/settings/{i}");
        validate_field(st, &p, true)?;
        let k = st.get("key").unwrap().as_str().unwrap();
        if setting_keys.iter().any(|(x, _)| *x == k) { return Err(bad(format!("{p}/key"))); }
        setting_keys.push((k, st.get("type").unwrap().as_str().unwrap()));
    }

    // permissions
    let perms = s("permissions").as_arr().ok_or_else(|| bad("/permissions"))?;
    let mut seen: Vec<String> = Vec::new();
    let mut used_secrets: Vec<String> = Vec::new();
    let mut exec_keys: Vec<String> = Vec::new();
    let mut needs_high = false;
    let mut has_mail = false;
    for (i, pm) in perms.iter().enumerate() {
        let p = format!("/permissions/{i}");
        let op = pm.get("op").and_then(Json::as_str).ok_or_else(|| if pm.as_obj().is_some() && pm.get("op").is_none() { missing(format!("{p}/op")) } else { bad(format!("{p}/op")) })?;
        let uniq = match op {
            "ui" | "image.transform" | "document.toPdf" => { exact_keys(pm, &p, &["op"], &[])?; op.to_string() }
            "local.exec" => {
                exact_keys(pm, &p, &["op", "key"], &[])?;
                let k = pm.get("key").unwrap().as_str().filter(|k| valid_key(k)).ok_or_else(|| bad(format!("{p}/key")))?;
                exec_keys.push(k.to_string());
                needs_high = true;
                format!("local.exec#{k}")
            }
            "process.translate" | "mail.send" => {
                exact_keys(pm, &p, &["op", "service", "types", "credential"], &[])?;
                let svc = pm.get("service").unwrap().as_str().filter(|x| valid_id(x)).ok_or_else(|| bad(format!("{p}/service")))?;
                let types = enum_set(pm.get("types").unwrap(), &format!("{p}/types"), &["text", "files"], true)?;
                let ok_types = if op == "process.translate" { types == ["text"] } else { types.contains(&"text".to_string()) };
                if !ok_types { return Err(bad(format!("{p}/types"))); }
                let cred = pm.get("credential").unwrap().as_str().ok_or_else(|| bad(format!("{p}/credential")))?;
                if !setting_keys.iter().any(|(k, t)| *k == cred && *t == "secret") { return Err(bad(format!("{p}/credential"))); }
                if used_secrets.iter().any(|c| c == cred) { return Err(bad(format!("{p}/credential"))); }
                used_secrets.push(cred.to_string());
                if op == "mail.send" { has_mail = true; }
                format!("{op}#{svc}")
            }
            _ => return Err(bad(format!("{p}/op"))),
        };
        if seen.contains(&uniq) { return Err(bad(p)); }
        seen.push(uniq);
    }
    // Duplicate service under the same op is caught above (op#service unique).

    // dependencies
    let deps = s("dependencies").as_arr().ok_or_else(|| bad("/dependencies"))?;
    let mut dep_map: Vec<(String, String, Vec<String>)> = Vec::new(); // key, kind, platforms
    for (i, d) in deps.iter().enumerate() {
        let p = format!("/dependencies/{i}");
        exact_keys(d, &p, &["key", "kind", "platform", "version"], &[])?;
        let k = d.get("key").unwrap().as_str().filter(|k| valid_key(k)).ok_or_else(|| bad(format!("{p}/key")))?;
        let kind = d.get("kind").unwrap().as_str().filter(|x| ["application", "converter", "tool"].contains(x)).ok_or_else(|| bad(format!("{p}/kind")))?;
        let plat = d.get("platform").unwrap().as_str().filter(|x| ["windows", "macos", "both"].contains(x)).ok_or_else(|| bad(format!("{p}/platform")))?;
        if !valid_version(d.get("version").unwrap()) { return Err(bad(format!("{p}/version"))); }
        let expanded: Vec<String> = if plat == "both" { vec!["windows".into(), "macos".into()] } else { vec![plat.into()] };
        if let Some(e) = dep_map.iter_mut().find(|(key, _, _)| key == k) {
            if e.1 != kind || expanded.iter().any(|x| e.2.contains(x)) { return Err(bad(p)); }
            e.2.extend(expanded);
        } else {
            dep_map.push((k.to_string(), kind.to_string(), expanded));
        }
        if kind == "tool" { needs_high = true; }
    }
    for (i, (k, kind, ps)) in dep_map.iter().enumerate() {
        let mut a = ps.clone(); a.sort();
        let mut b = platforms.clone(); b.sort();
        if a != b { return Err(bad(format!("/dependencies/{i}"))); }
        if kind == "tool" && !exec_keys.contains(k) { return Err(bad(format!("/dependencies/{i}/key"))); }
    }

    // assets
    let assets = s("assets").as_arr().ok_or_else(|| bad("/assets"))?;
    let mut decoded_total = 0usize;
    let mut asset_keys: Vec<(String, String)> = Vec::new();
    for (i, a) in assets.iter().enumerate() {
        let p = format!("/assets/{i}");
        exact_keys(a, &p, &["key", "platform", "sha256", "data"], &[])?;
        let k = a.get("key").unwrap().as_str().filter(|k| valid_key(k)).ok_or_else(|| bad(format!("{p}/key")))?;
        let plat = a.get("platform").unwrap().as_str().filter(|x| ["windows", "macos", "both"].contains(x)).ok_or_else(|| bad(format!("{p}/platform")))?;
        let sha = a.get("sha256").unwrap().as_str().filter(|h| h.len() == 64 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))).ok_or_else(|| bad(format!("{p}/sha256")))?;
        let data = a.get("data").unwrap().as_str().ok_or_else(|| bad(format!("{p}/data")))?;
        let bytes = base64_strict(data).ok_or_else(|| bad(format!("{p}/data")))?;
        if sha256_hex(&bytes) != sha { return Err(bad(format!("{p}/sha256"))); }
        decoded_total += bytes.len();
        if decoded_total > LIMIT_DECODED_ASSETS { return Err((Code::LimitExceeded, format!("{p}/data"), Pos::Value)); }
        if dep_map.iter().any(|(dk, _, _)| dk == k) { return Err(bad(format!("{p}/key"))); }
        for pl in if plat == "both" { vec!["windows", "macos"] } else { vec![plat] } {
            if asset_keys.iter().any(|(ak, ap)| ak == k && ap == pl) { return Err(bad(format!("{p}/key"))); }
            asset_keys.push((k.to_string(), pl.to_string()));
        }
        if !exec_keys.iter().any(|e| e == k) { return Err(bad(format!("{p}/key"))); }
        needs_high = true;
    }
    for (i, k) in exec_keys.iter().enumerate() {
        let tool = dep_map.iter().any(|(dk, kind, _)| dk == k && kind == "tool");
        let asset = asset_keys.iter().any(|(ak, _)| ak == k);
        if !tool && !asset {
            // A local.exec permission must map one-to-one to a tool or asset.
            return Err(bad(format!("/permissions/{}", perm_index(perms, "local.exec", k).unwrap_or(i))));
        }
    }

    // Output / permission coupling.
    if has_mail != (output == "mailReceipt") { return Err(bad("/output")); }

    // Declared tier lower than what the package needs: import-time denial.
    if needs_high && tier == "normal" { return Err((Code::PermissionDenied, "/tier".into(), Pos::Value)); }
    Ok(())
}

fn perm_index(perms: &[Json], op: &str, key: &str) -> Option<usize> {
    perms.iter().position(|p| p.get("op").and_then(Json::as_str) == Some(op) && p.get("key").and_then(Json::as_str) == Some(key))
}

/// Settings and `ui.ask` fields share this rule (K2 / K3). `allow_secret` is false for ask.
pub fn validate_field(f: &Json, p: &str, allow_secret: bool) -> VResult {
    let ty = f.get("type").and_then(Json::as_str).unwrap_or("");
    let optional: &[&str] = match ty { "choice" => &["default", "options"], "secret" => &[], _ => &["default"] };
    exact_keys(f, p, &["key", "label", "type", "required"], optional)?;
    let k = f.get("key").unwrap().as_str().filter(|k| valid_key(k)).ok_or_else(|| bad(format!("{p}/key")))?;
    let _ = k;
    if !plain_text(f.get("label").unwrap(), 40) { return Err(bad(format!("{p}/label"))); }
    match ty {
        "text" | "boolean" | "choice" => {}
        "secret" if allow_secret => {}
        _ => return Err(bad(format!("{p}/type"))),
    }
    if f.get("required").and_then(Json::as_bool).is_none() { return Err(bad(format!("{p}/required"))); }
    if ty == "choice" {
        let opts = f.get("options").ok_or_else(|| missing(format!("{p}/options")))?;
        let a = opts.as_arr().filter(|a| !a.is_empty()).ok_or_else(|| bad(format!("{p}/options")))?;
        let mut seen: Vec<&str> = Vec::new();
        for (i, o) in a.iter().enumerate() {
            let s = o.as_str().filter(|s| !s.is_empty()).ok_or_else(|| bad(format!("{p}/options/{i}")))?;
            if seen.contains(&s) { return Err(bad(format!("{p}/options/{i}"))); }
            seen.push(s);
        }
        if let Some(d) = f.get("default") {
            if !d.as_str().map(|d| seen.contains(&d)).unwrap_or(false) { return Err(bad(format!("{p}/default"))); }
        }
    }
    if let Some(d) = f.get("default") {
        let ok = match ty { "text" => d.as_str().is_some(), "boolean" => d.as_bool().is_some(), "choice" => true, _ => false };
        if !ok { return Err(bad(format!("{p}/default"))); }
    }
    Ok(())
}

/// RFC 4648 standard alphabet with required padding; re-encoding must match.
pub fn base64_strict(s: &str) -> Option<Vec<u8>> {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if s.len() % 4 != 0 { return None; }
    let mut out = Vec::new();
    let b = s.as_bytes();
    for (ci, chunk) in b.chunks(4).enumerate() {
        let last = ci == b.len() / 4 - 1;
        let mut v = [0u32; 4];
        let mut pad = 0;
        for (i, &c) in chunk.iter().enumerate() {
            if c == b'=' {
                if !last || i < 2 { return None; }
                pad += 1; v[i] = 0;
            } else {
                if pad > 0 { return None; }
                v[i] = A.iter().position(|&x| x == c)? as u32;
            }
        }
        let n = (v[0] << 18) | (v[1] << 12) | (v[2] << 6) | v[3];
        out.push((n >> 16) as u8);
        if pad < 2 { out.push((n >> 8) as u8); }
        if pad < 1 { out.push(n as u8); }
    }
    // Canonical re-encoding check (rejects non-zero padding bits).
    if base64_encode(&out) != s { return None; }
    Some(out)
}

pub fn base64_encode(d: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(A[(n >> 18) as usize & 63] as char);
        s.push(A[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    s
}
