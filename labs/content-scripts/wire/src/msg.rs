//! Q2 frame shapes. Every field exactly once, no optional extensions.

use cs_contract::errors::{Code, Phase, WireError, WireVer};
use cs_contract::json::Json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir { HostToExec, ExecToHost }

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    Hello { run_id: String, build: String, challenge: String },
    Ready { run_id: String, build: String, challenge: String },
    Start { run_id: String, mode: String, platform: String, source: String, package_digest: String, input: Json, settings: Json, max_calls: i64, run_ms: i64 },
    Call { run_id: String, seq: i64, op: String, args: Json },
    Reply { run_id: String, seq: i64, request_id: String, value: Json },
    Error { run_id: String, seq: i64, request_id: String, error: WireError },
    Lookup { run_id: String, seq: i64 },
    Pending { run_id: String, seq: i64, request_id: String },
    Result { run_id: String, value: Json },
    Fail { run_id: String, error: WireError },
    Finish { run_id: String, end: String, delivery: String, error: Option<WireError> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShapeError { UnknownKind, WrongDirection, MissingField(&'static str), ExtraField(String), BadField(&'static str) }

pub const DELIVERIES: [&str; 6] = ["none", "panel", "copied", "replaced", "saved", "receipt"];

pub fn is_hex(s: &str, n: usize) -> bool { s.len() == n && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }
fn is_build(s: &str) -> bool { !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') }

impl Msg {
    pub fn kind(&self) -> &'static str {
        match self {
            Msg::Hello { .. } => "hello", Msg::Ready { .. } => "ready", Msg::Start { .. } => "start",
            Msg::Call { .. } => "call", Msg::Reply { .. } => "reply", Msg::Error { .. } => "error",
            Msg::Lookup { .. } => "lookup", Msg::Pending { .. } => "pending", Msg::Result { .. } => "result",
            Msg::Fail { .. } => "fail", Msg::Finish { .. } => "finish",
        }
    }
    pub fn dir_of(kind: &str) -> Option<Dir> {
        Some(match kind {
            "hello" | "start" | "reply" | "error" | "pending" | "finish" => Dir::HostToExec,
            "ready" | "call" | "lookup" | "result" | "fail" => Dir::ExecToHost,
            _ => return None,
        })
    }
    pub fn run_id(&self) -> &str {
        match self {
            Msg::Hello { run_id, .. } | Msg::Ready { run_id, .. } | Msg::Start { run_id, .. } | Msg::Call { run_id, .. }
            | Msg::Reply { run_id, .. } | Msg::Error { run_id, .. } | Msg::Lookup { run_id, .. } | Msg::Pending { run_id, .. }
            | Msg::Result { run_id, .. } | Msg::Fail { run_id, .. } | Msg::Finish { run_id, .. } => run_id,
        }
    }

    /// Validate shape for a frame received travelling in `dir` (wire 1 code table).
    pub fn from_json(v: &Json, dir: Dir) -> Result<Msg, ShapeError> { Self::from_json_in(v, dir, WireVer::V1) }
    /// As `from_json`, with the code table of the session's confirmed wire version (P49).
    /// Frame kinds, fields and the handshake are the same in both.
    pub fn from_json_in(v: &Json, dir: Dir, ver: WireVer) -> Result<Msg, ShapeError> {
        let kind = v.get("kind").and_then(Json::as_str).ok_or(ShapeError::MissingField("kind"))?;
        let d = Msg::dir_of(kind).ok_or(ShapeError::UnknownKind)?;
        let fields: &[&'static str] = match kind {
            "hello" | "ready" => &["build", "challenge", "kind", "runId", "sdk", "wire"],
            "start" => &["input", "kind", "maxCalls", "mode", "packageDigest", "platform", "runId", "runMs", "settings", "source"],
            "call" => &["args", "kind", "op", "runId", "seq"],
            "reply" => &["kind", "requestId", "runId", "seq", "value"],
            "error" => &["error", "kind", "requestId", "runId", "seq"],
            "lookup" => &["kind", "runId", "seq"],
            "pending" => &["kind", "requestId", "runId", "seq"],
            "result" => &["kind", "runId", "value"],
            "fail" => &["error", "kind", "runId"],
            "finish" => &["delivery", "end", "error", "kind", "runId"],
            _ => unreachable!(),
        };
        let obj = v.as_obj().unwrap();
        for (k, _) in obj { if !fields.contains(&k.as_str()) { return Err(ShapeError::ExtraField(k.clone())); } }
        for f in fields { if v.get(f).is_none() { return Err(ShapeError::MissingField(f)); } }
        if d != dir { return Err(ShapeError::WrongDirection); }
        let st = |f: &'static str| v.get(f).and_then(Json::as_str).map(str::to_string).ok_or(ShapeError::BadField(f));
        let hex = |f: &'static str, n: usize| st(f).and_then(|s| if is_hex(&s, n) { Ok(s) } else { Err(ShapeError::BadField(f)) });
        let int = |f: &'static str, lo: i64, hi: i64| v.get(f).and_then(Json::as_int).filter(|n| *n >= lo && *n <= hi).ok_or(ShapeError::BadField(f));
        let run_id = hex("runId", 32)?;
        let werr = |f: &'static str| v.get(f).and_then(|x| WireError::from_json_in(x, ver)).ok_or(ShapeError::BadField(f));
        Ok(match kind {
            "hello" | "ready" => {
                if v.get("wire").and_then(Json::as_int) != Some(1) { return Err(ShapeError::BadField("wire")); }
                if v.get("sdk").and_then(Json::as_str).is_none() { return Err(ShapeError::BadField("sdk")); }
                let build = st("build")?; if !is_build(&build) { return Err(ShapeError::BadField("build")); }
                let challenge = hex("challenge", 32)?;
                if kind == "hello" { Msg::Hello { run_id, build, challenge } } else { Msg::Ready { run_id, build, challenge } }
            }
            "start" => {
                let mode = st("mode")?; if mode != "real" && mode != "simulation" { return Err(ShapeError::BadField("mode")); }
                let platform = st("platform")?; if platform != "windows" && platform != "macos" { return Err(ShapeError::BadField("platform")); }
                let input = v.get("input").filter(|x| x.as_obj().is_some()).cloned().ok_or(ShapeError::BadField("input"))?;
                let settings = v.get("settings").filter(|x| x.as_obj().is_some()).cloned().ok_or(ShapeError::BadField("settings"))?;
                Msg::Start { run_id, mode, platform, source: st("source")?, package_digest: hex("packageDigest", 64)?, input, settings,
                    max_calls: int("maxCalls", 1, 65535)?, run_ms: int("runMs", 1, 2_147_483_647)? }
            }
            "call" => {
                let args = v.get("args").filter(|a| a.as_obj().is_some() || a.as_arr().is_some()).cloned().ok_or(ShapeError::BadField("args"))?;
                let op = st("op")?; if op.is_empty() { return Err(ShapeError::BadField("op")); }
                Msg::Call { run_id, seq: int("seq", 1, 65535)?, op, args }
            }
            "reply" => Msg::Reply { run_id, seq: int("seq", 1, 65535)?, request_id: hex("requestId", 32)?, value: v.get("value").unwrap().clone() },
            "error" => {
                let error = werr("error")?;
                if error.code != Code::ServiceFailed || error.phase != Phase::Call { return Err(ShapeError::BadField("error")); }
                Msg::Error { run_id, seq: int("seq", 1, 65535)?, request_id: hex("requestId", 32)?, error }
            }
            "lookup" => Msg::Lookup { run_id, seq: int("seq", 1, 65535)? },
            "pending" => Msg::Pending { run_id, seq: int("seq", 1, 65535)?, request_id: hex("requestId", 32)? },
            "result" => Msg::Result { run_id, value: v.get("value").filter(|x| x.as_obj().is_some()).cloned().ok_or(ShapeError::BadField("value"))? },
            "fail" => Msg::Fail { run_id, error: werr("error")? },
            "finish" => {
                let end = st("end")?;
                let delivery = st("delivery")?; if !DELIVERIES.contains(&delivery.as_str()) { return Err(ShapeError::BadField("delivery")); }
                let e = v.get("error").unwrap();
                let error = if end == "OK" {
                    if !matches!(e, Json::Null) { return Err(ShapeError::BadField("error")); }
                    None
                } else {
                    let we = WireError::from_json_in(e, ver).ok_or(ShapeError::BadField("error"))?;
                    if we.code.as_str() != end { return Err(ShapeError::BadField("end")); }
                    Some(we)
                };
                Msg::Finish { run_id, end, delivery, error }
            }
            _ => unreachable!(),
        })
    }

    pub fn to_json(&self) -> Json {
        let mut f: Vec<(&'static str, Json)> = vec![("kind", Json::str(self.kind())), ("runId", Json::str(self.run_id()))];
        let s = Json::str;
        match self {
            Msg::Hello { build, challenge, .. } | Msg::Ready { build, challenge, .. } => {
                f.extend([("wire", Json::Int(1)), ("sdk", s("1.0")), ("build", s(build)), ("challenge", s(challenge))]);
            }
            Msg::Start { mode, platform, source, package_digest, input, settings, max_calls, run_ms, .. } => f.extend([
                ("mode", s(mode)), ("platform", s(platform)), ("source", s(source)), ("packageDigest", s(package_digest)),
                ("input", input.clone()), ("settings", settings.clone()), ("maxCalls", Json::Int(*max_calls)), ("runMs", Json::Int(*run_ms)),
            ]),
            Msg::Call { seq, op, args, .. } => f.extend([("seq", Json::Int(*seq)), ("op", s(op)), ("args", args.clone())]),
            Msg::Reply { seq, request_id, value, .. } => f.extend([("seq", Json::Int(*seq)), ("requestId", s(request_id)), ("value", value.clone())]),
            Msg::Error { seq, request_id, error, .. } => f.extend([("seq", Json::Int(*seq)), ("requestId", s(request_id)), ("error", error.to_json())]),
            Msg::Lookup { seq, .. } => f.push(("seq", Json::Int(*seq))),
            Msg::Pending { seq, request_id, .. } => f.extend([("seq", Json::Int(*seq)), ("requestId", s(request_id))]),
            Msg::Result { value, .. } => f.push(("value", value.clone())),
            Msg::Fail { error, .. } => f.push(("error", error.to_json())),
            Msg::Finish { end, delivery, error, .. } => f.extend([
                ("end", s(end)), ("delivery", s(delivery)), ("error", error.as_ref().map(|e| e.to_json()).unwrap_or(Json::Null)),
            ]),
        }
        Json::obj(f)
    }
}
