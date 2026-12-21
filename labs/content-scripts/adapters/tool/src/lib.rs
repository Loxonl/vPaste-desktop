//! The host's proxy for `local.exec` (K3) and high-permission trust (S4), with a scripted
//! fake tool. Work order 34.
//!
//! Nothing here starts a process, opens a file or reaches the network. The fake tool only
//! returns the exit code and stream bytes a test scripted for it, and remembers what it
//! "received" so tests can prove zero or one start. A tool result is never a success
//! receipt: the receipt ledger of `cs-services` never learns about tools.
//!
//! * [`resolve`] maps every `local.exec` key to a manually bound tool (publisher, version,
//!   executable fingerprint) or to an asset of the package, for the current platform. An
//!   unbound key, an object older than the declared minimum, or a version that cannot be
//!   compared is not ready (`DEPENDENCY_MISSING`). Nothing is ever searched for by name.
//! * [`TrustRecord`] is everything S4 binds trust to. Any change of one field voids the
//!   trust and the host shows the difference again ([`TrustStore::check`]).
//! * [`parse_exec`] checks `{key,args,stdin}` exactly; arguments stay a list and stdin
//!   stays separate, so a selection is never spliced into a command line.
//! * [`settle`] turns what the tool did into the host's decision: a normal exit with two
//!   valid streams is an ordinary reply (exit code 1 included); a stream that is not
//!   strict UTF-8 is `TOOL_FAILED`, an over-long one `LIMIT_EXCEEDED`. Neither is cut
//!   short and passed off as complete.

use cs_contract::errors::Code;
use cs_contract::json::{encode_jcs, Json};
use cs_contract::sha256_hex;

/// The host's fixed notice on the trust preview (S4). Not script-controlled.
pub const NOTICE: &str = "此脚本可启动外部程序。程序可能读取其他文件或联网发送，vPaste 无法拦截每一次发送。只运行你信任并核对过的版本。";
/// Each stream is read up to this many raw bytes (07 工具流).
pub const STREAM_MAX: usize = 64 * 1024;
/// Lab limits on one call's arguments (not fixed by the design; see PROGRESS D-34-4).
pub const ARGS_MAX: usize = 64;
pub const ARG_BYTES_MAX: usize = 4096;
pub const STDIN_MAX: usize = 64 * 1024;

// ---------------------------------------------------------------- versions

/// A three-segment version (the manifest rule, each segment at most 2147483647), or None
/// when it cannot be compared reliably.
pub fn version(s: &str) -> Option<(u64, u64, u64)> {
    if !cs_contract::package::valid_version(&Json::str(s)) { return None; }
    let n: Vec<u64> = s.split('.').map(|x| x.parse().unwrap()).collect();
    Some((n[0], n[1], n[2]))
}

// ---------------------------------------------------------------- binding

/// A tool the user bound by hand to a package key on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: String,
    pub platform: String,
    pub publisher: String,
    pub version: String,
    /// SHA-256 of the executable content as checked at binding time.
    pub fingerprint: String,
    /// What the host resolved it to (for the preview only; never handed to JS).
    pub object: String,
}

/// What one `local.exec` key runs on this platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source { Tool(Binding), Asset { key: String, digest: String } }
impl Source {
    pub fn key(&self) -> &str { match self { Source::Tool(b) => &b.key, Source::Asset { key, .. } => key } }
    pub fn fingerprint(&self) -> &str { match self { Source::Tool(b) => &b.fingerprint, Source::Asset { digest, .. } => digest } }
    pub fn to_json(&self) -> Json {
        match self {
            Source::Tool(b) => Json::obj(vec![("fingerprint", Json::str(&b.fingerprint)), ("key", Json::str(&b.key)), ("kind", Json::str("tool")), ("object", Json::str(&b.object)),
                ("publisher", Json::str(&b.publisher)), ("version", Json::str(&b.version))]),
            Source::Asset { key, digest } => Json::obj(vec![("fingerprint", Json::str(digest)), ("key", Json::str(key)), ("kind", Json::str("asset"))]),
        }
    }
}

/// Why a key is not ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap { pub key: String, pub why: &'static str }
impl Gap { pub fn code(&self) -> Code { Code::DependencyMissing } }

fn on(platform_field: &str, platform: &str) -> bool { platform_field == "both" || platform_field == platform }

/// Every `local.exec` key of the manifest on `platform`, resolved against the user's
/// bindings and the package's own assets. The first key that is not ready stops it.
pub fn resolve(manifest: &Json, platform: &str, bindings: &[Binding]) -> Result<Vec<Source>, Gap> {
    let arr = |k: &str| manifest.get(k).and_then(Json::as_arr).map(|a| a.to_vec()).unwrap_or_default();
    let s = |j: &Json, k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let mut out = Vec::new();
    for p in arr("permissions").iter().filter(|p| p.get("op").and_then(Json::as_str) == Some("local.exec")) {
        let key = s(p, "key");
        let gap = |why| Gap { key: key.clone(), why };
        if let Some(a) = arr("assets").iter().find(|a| s(a, "key") == key && on(&s(a, "platform"), platform)) {
            out.push(Source::Asset { key: key.clone(), digest: s(a, "sha256") });
            continue;
        }
        let Some(d) = arr("dependencies").iter().find(|d| s(d, "key") == key && s(d, "kind") == "tool" && on(&s(d, "platform"), platform)).cloned() else {
            return Err(gap("platform"));
        };
        let Some(b) = bindings.iter().find(|b| b.key == key && b.platform == platform) else { return Err(gap("unbound")) };
        match (version(&b.version), version(&s(&d, "version"))) {
            (Some(have), Some(need)) if have >= need => out.push(Source::Tool(b.clone())),
            (Some(_), Some(_)) => return Err(gap("tooOld")),
            _ => return Err(gap("incomparable")),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- trust (S4)

/// Everything high-permission trust is bound to. Equality of every field is required.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustRecord {
    pub install: String,
    pub source: String,
    pub id: String,
    pub version: String,
    pub package_digest: String,
    /// Asset digests of the package (all platforms), sorted.
    pub assets: Vec<String>,
    pub platform: String,
    /// Resolved local.exec sources: key, kind, publisher, version, fingerprint; sorted.
    pub tools: Vec<(String, String, String, String, String)>,
    /// Declared permissions as `op#key` / `op#service` / `op`, sorted.
    pub permissions: Vec<String>,
}

impl TrustRecord {
    pub fn new(install: &str, source: &str, manifest: &Json, package_digest: &str, platform: &str, resolved: &[Source]) -> Self {
        let s = |j: &Json, k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let arr = |k: &str| manifest.get(k).and_then(Json::as_arr).map(|a| a.to_vec()).unwrap_or_default();
        let mut assets: Vec<String> = arr("assets").iter().map(|a| format!("{}@{}:{}", s(a, "key"), s(a, "platform"), s(a, "sha256"))).collect();
        assets.sort();
        let mut tools: Vec<_> = resolved.iter().map(|r| match r {
            Source::Tool(b) => (b.key.clone(), "tool".into(), b.publisher.clone(), b.version.clone(), b.fingerprint.clone()),
            Source::Asset { key, digest } => (key.clone(), "asset".into(), String::new(), String::new(), digest.clone()),
        }).collect();
        tools.sort();
        let mut permissions: Vec<String> = arr("permissions").iter().map(|p| {
            let op = s(p, "op");
            match (p.get("key").and_then(Json::as_str), p.get("service").and_then(Json::as_str)) {
                (Some(k), _) => format!("{op}#{k}"), (_, Some(sv)) => format!("{op}#{sv}"), _ => op,
            }
        }).collect();
        permissions.sort();
        TrustRecord { install: install.into(), source: source.into(), id: s(manifest, "id"), version: s(manifest, "version"), package_digest: package_digest.into(),
            assets, platform: platform.into(), tools, permissions }
    }

    /// Names of the fields that differ, in a fixed order.
    pub fn diff(&self, other: &TrustRecord) -> Vec<&'static str> {
        let mut d = Vec::new();
        if self.install != other.install { d.push("install"); }
        if self.source != other.source { d.push("source"); }
        if self.id != other.id { d.push("id"); }
        if self.version != other.version { d.push("version"); }
        if self.package_digest != other.package_digest { d.push("packageDigest"); }
        if self.assets != other.assets { d.push("assets"); }
        if self.platform != other.platform { d.push("platform"); }
        if self.tools != other.tools { d.push("tools"); }
        if self.permissions != other.permissions { d.push("permissions"); }
        d
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustState {
    Trusted,
    /// Never trusted on this installation.
    New,
    /// Trusted before, but these fields changed: show the difference and ask again.
    Changed(Vec<&'static str>),
}

/// The host's trust ledger: one trusted record per installation identity. Default: none.
#[derive(Default, Debug)]
pub struct TrustStore { records: Vec<TrustRecord> }
impl TrustStore {
    pub fn check(&self, r: &TrustRecord) -> TrustState {
        match self.records.iter().find(|t| t.install == r.install) {
            None => TrustState::New,
            Some(t) if t == r => TrustState::Trusted,
            Some(t) => TrustState::Changed(t.diff(r)),
        }
    }
    /// The user chose "trust" on the preview: this exact record replaces the old one.
    pub fn trust(&mut self, r: TrustRecord) {
        self.records.retain(|t| t.install != r.install);
        self.records.push(r);
    }
    pub fn revoke(&mut self, install: &str) { self.records.retain(|t| t.install != install); }
}

// ---------------------------------------------------------------- the call

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecRequest { pub key: String, pub args: Vec<String>, pub stdin: String }
impl ExecRequest {
    pub fn to_json(&self) -> Json { Json::obj(vec![("args", Json::Arr(self.args.iter().map(Json::str).collect())), ("key", Json::str(&self.key)), ("stdin", Json::str(&self.stdin))]) }
    pub fn digest(&self) -> String { sha256_hex(encode_jcs(&self.to_json()).as_bytes()) }
}

/// `ctx.local.exec({key,args,stdin})`. `declared` are the package's local.exec keys.
pub fn parse_exec(args: &Json, declared: &[String]) -> Result<ExecRequest, Code> {
    let o = args.as_obj().ok_or(Code::ArgInvalid)?;
    if o.len() != 3 || ["key", "args", "stdin"].iter().any(|k| args.get(k).is_none()) { return Err(Code::ArgInvalid); }
    let key = args.get("key").and_then(Json::as_str).ok_or(Code::ArgInvalid)?;
    let list = args.get("args").and_then(Json::as_arr).ok_or(Code::ArgInvalid)?;
    let stdin = args.get("stdin").and_then(Json::as_str).ok_or(Code::ArgInvalid)?;
    if !declared.iter().any(|d| d == key) { return Err(Code::PermissionDenied); }
    let mut out = Vec::with_capacity(list.len());
    for a in list {
        let s = a.as_str().ok_or(Code::ArgInvalid)?;
        // An argv entry can never carry NUL; nothing is joined into a command line.
        if s.contains('\0') { return Err(Code::ArgInvalid); }
        if s.len() > ARG_BYTES_MAX { return Err(Code::LimitExceeded); }
        out.push(s.to_string());
    }
    if out.len() > ARGS_MAX || stdin.len() > STDIN_MAX { return Err(Code::LimitExceeded); }
    Ok(ExecRequest { key: key.into(), args: out, stdin: stdin.into() })
}

/// What the fake tool does when the host hands a request over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolScript {
    /// A normal exit with these raw stream bytes.
    Exit { code: i32, stdout: Vec<u8>, stderr: Vec<u8> },
    /// Terminated abnormally (killed, crashed): whether it finished cannot be confirmed.
    Crash,
    /// The bound object could not be launched: nothing was taken over.
    NotStarted,
    /// Taken over, then contact was lost: outcome unknown.
    Lost,
    /// Taken over and never answers until the run's deadline.
    Silent,
}

/// The scripted stand-in. It never runs anything; it only records the request.
/// `calls` (P17-04): every invocation of `handle`, started or not (independent counter).
pub struct FakeTool { pub script: ToolScript, pub received: Vec<(ExecRequest, String)>, pub calls: u32 }
impl FakeTool {
    pub fn new(script: ToolScript) -> Self { FakeTool { script, received: Vec::new(), calls: 0 } }
    /// The handover. `fingerprint` is what the host verified just before it.
    pub fn handle(&mut self, req: &ExecRequest, fingerprint: &str) -> ToolScript {
        self.calls += 1;
        if self.script != ToolScript::NotStarted { self.received.push((req.clone(), fingerprint.into())); }
        self.script.clone()
    }
}

/// Both streams within limits and strict UTF-8, or why not. Limits are checked first:
/// reading stops at the limit, so an over-long stream is never decoded in part.
pub fn decode_streams(stdout: &[u8], stderr: &[u8]) -> Result<(String, String), Code> {
    if stdout.len() > STREAM_MAX || stderr.len() > STREAM_MAX { return Err(Code::LimitExceeded); }
    let o = std::str::from_utf8(stdout).map_err(|_| Code::ToolFailed)?;
    let e = std::str::from_utf8(stderr).map_err(|_| Code::ToolFailed)?;
    Ok((o.into(), e.into()))
}

/// The host's decision on what the tool did after the handover.
#[derive(Clone, Debug, PartialEq)]
pub enum Settle {
    /// An ordinary reply `{exitCode,stdout,stderr}`. `zero` says whether the action row is
    /// accepted (exit 0) or failed (any other code). Neither is a success receipt.
    Reply { value: Json, zero: bool },
    /// No reply; the run ends with `code` in the call phase. `exit_zero` is Some(true)
    /// when the tool did exit 0 (row unknown, since the output cannot be confirmed),
    /// Some(false) for a non-zero exit (row failed), None when the exit is unknown.
    Fail { code: Code, exit_zero: Option<bool> },
    NotStarted,
    Lost,
    Silent,
}

pub fn settle(s: &ToolScript) -> Settle {
    match s {
        ToolScript::Exit { code, stdout, stderr } => match decode_streams(stdout, stderr) {
            Ok((o, e)) => Settle::Reply { value: Json::obj(vec![("exitCode", Json::Int(*code as i64)), ("stderr", Json::str(e)), ("stdout", Json::str(o))]), zero: *code == 0 },
            Err(c) => Settle::Fail { code: c, exit_zero: Some(*code == 0) },
        },
        ToolScript::Crash => Settle::Fail { code: Code::ToolFailed, exit_zero: None },
        ToolScript::NotStarted => Settle::NotStarted,
        ToolScript::Lost => Settle::Lost,
        ToolScript::Silent => Settle::Silent,
    }
}

/// Hex decoding for vector bytes (`stdoutHex`, `stderrHex`).
pub fn hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 { return None; }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}
