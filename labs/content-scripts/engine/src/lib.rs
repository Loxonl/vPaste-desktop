//! Work order 13: one executor contract, two engines in the same process (E06 comparison).
//! The SDK glue is a single trusted JS prelude shared by both engines; each backend only
//! provides evaluation, a job queue, a `post(text)` binding, an interrupt and a heap cap.

use cs_contract::errors::{Code, Phase, WireError};
use cs_contract::json::{self, Json, ParseOptions};
use std::time::{Duration, Instant};

#[cfg(feature = "quickjs")] pub mod quickjs;
#[cfg(feature = "v8")] pub mod v8engine;

pub const PRELUDE: &str = include_str!("../js/prelude.js");

#[derive(Debug, Clone, Copy)]
pub struct Limits { pub heap_bytes: usize, pub stack_bytes: usize }
impl Default for Limits { fn default() -> Self { Limits { heap_bytes: 64 << 20, stack_bytes: 1 << 20 } } }

/// What a backend reports after running until its job queue is empty.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Posts(Vec<String>),
    /// The deadline interrupt fired (uncatchable).
    Interrupted,
    /// The heap cap was hit and execution was terminated (uncatchable).
    HeapLimit,
    /// The backend failed outside the script (load error, internal error). Evidence only.
    Broken(String),
}

/// Stops a run from another thread (the host's cancel or revoke). After it fires the
/// current boot/settle returns Interrupted at the engine's next interrupt check; the host
/// decides the terminal code. Thread-safe and idempotent.
pub struct Canceller(Box<dyn Fn() + Send + Sync>);
impl Canceller {
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self { Canceller(Box::new(f)) }
    pub fn cancel(&self) { (self.0)() }
}

pub trait Backend {
    fn name(&self) -> &'static str;
    fn canceller(&self) -> Canceller;
    fn boot(&mut self, body: &str, input: &str, settings: &str, platform: &str, ops: &str, deadline: Instant) -> Outcome;
    fn settle(&mut self, kind: &str, text: &str, deadline: Instant) -> Outcome;
}

/// One executor-side event, in the order J would send it.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Call { op: String, args: Json },
    Result(Json),
    Fail(WireError),
    /// Nothing to send: the script awaits something that never settles.
    Idle,
    /// Interrupted at the deadline; the host decides TIMEOUT.
    Interrupted,
    /// Heap cap: J reports LIMIT_EXCEEDED in the active phase.
    HeapLimit,
    Broken(String),
}

pub fn ops_for(permissions: &[Json]) -> Vec<&'static str> {
    let mut out = Vec::new();
    for p in permissions {
        match p.get("op").and_then(Json::as_str) {
            Some("ui") => out.extend(["ui.ask", "ui.order", "ui.crop", "ui.progress"]),
            Some("image.transform") => out.push("image.transform"),
            Some("document.toPdf") => out.push("document.toPdf"),
            Some("process.translate") => out.push("process.translate"),
            Some("mail.send") => out.push("mail.send"),
            Some("local.exec") => if !out.contains(&"local.exec") { out.push("local.exec") },
            _ => {}
        }
    }
    out
}

/// J's side of a run. Its interrupt is a backstop on the script's own running time: only time
/// spent inside the engine (boot and each settle) counts, so a reply that took the user a long
/// time to give does not interrupt the script the moment it resumes (review F-02). The host
/// ledger (cs-core `Run`) stays the authority on TIMEOUT: it pauses runMs only while a user
/// decision is queued and keeps counting non-user IO (16-protocol Q2, 05-core C5).
pub struct Runner<B: Backend> { pub backend: B, pub run_ms: u64, used: Duration, pub calls: u32 }

impl<B: Backend> Runner<B> {
    pub fn new(backend: B, run_ms: u64) -> Self { Runner { backend, run_ms, used: Duration::ZERO, calls: 0 } }

    /// Runs one engine entry against what is left of runMs and adds its time to the total.
    fn timed(&mut self, f: impl FnOnce(&mut B, Instant) -> Outcome) -> Outcome {
        let t = Instant::now();
        let left = Duration::from_millis(self.run_ms).saturating_sub(self.used);
        let o = f(&mut self.backend, t + left);
        self.used += t.elapsed();
        o
    }

    /// Body is the canonical text from line 3 (the package body, final LF included).
    pub fn start(&mut self, body: &str, input: &Json, settings: &Json, platform: &str, ops: &[&str]) -> Vec<Step> {
        let ops_json = Json::Arr(ops.iter().map(|o| Json::str(*o)).collect());
        let (i, st, op) = (json::encode_jcs(input), json::encode_jcs(settings), json::encode_jcs(&ops_json));
        let o = self.timed(|b, d| b.boot(body, &i, &st, platform, &op, d));
        self.steps(o)
    }

    pub fn reply(&mut self, value: &Json) -> Vec<Step> {
        let v = json::encode_jcs(value);
        let o = self.timed(|b, d| b.settle("reply", &v, d));
        self.steps(o)
    }

    pub fn service_failed(&mut self) -> Vec<Step> {
        let o = self.timed(|b, d| b.settle("error", "", d));
        self.steps(o)
    }

    fn steps(&mut self, o: Outcome) -> Vec<Step> {
        match o {
            Outcome::Interrupted => vec![Step::Interrupted],
            Outcome::HeapLimit => vec![Step::HeapLimit],
            Outcome::Broken(s) => vec![Step::Broken(s)],
            Outcome::Posts(p) if p.is_empty() => vec![Step::Idle],
            Outcome::Posts(p) => p.iter().map(|t| self.decode(t)).collect(),
        }
    }

    fn decode(&mut self, text: &str) -> Step {
        let Ok(v) = json::parse(text, &ParseOptions::WIRE) else { return Step::Broken("post not strict JSON".into()) };
        match v.get("t").and_then(Json::as_str) {
            Some("call") => { self.calls += 1; Step::Call { op: v.get("op").and_then(Json::as_str).unwrap_or("").into(), args: v.get("args").cloned().unwrap_or(Json::Null) } }
            Some("result") => Step::Result(v.get("value").cloned().unwrap_or(Json::Null)),
            Some("fail") => {
                let code = v.get("code").and_then(Json::as_str).and_then(Code::parse);
                let phase = v.get("phase").and_then(Json::as_str).and_then(Phase::parse);
                match (code, phase) { (Some(c), Some(p)) => Step::Fail(WireError::new(c, p)), _ => Step::Broken("bad fail post".into()) }
            }
            _ => Step::Broken("unknown post".into()),
        }
    }
}

/// Wrap the package body for evaluation as a strict Script.
pub fn strict_body(body: &str) -> String { format!("\"use strict\";\n{body}") }
