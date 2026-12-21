//! P3-02: J's side of one run, shared by the child process (`cs-executor`) and the
//! in-process unit path. The session only turns host bytes into J's answers; who carries the
//! bytes (a pipe to a child, or a function call) is the caller's business. J runs the
//! approved task and nothing else: it never decides delivery, never retries, never starts
//! a second run (one process per run, no pool).

use cs_contract::errors::{Code, Phase, WireError};
use cs_contract::json::Json;
use cs_contract::package::{import_text, StructuralOnly};
use cs_engine::{ops_for, Backend, Canceller, Runner, Step};
use cs_wire::session::{Exec, ExecEvent};
use cs_wire::MAX_BODY;

/// P49: the wire code tables this executor build can serve (printed by `--wire-versions`).
pub const WIRE_VERSIONS: &str = "1 1.1-lab";

/// Exit codes of the child (diagnostics only; the host decides from the stream, Q3).
pub mod exit {
    /// finish received: the run is over on both sides.
    pub const FINISHED: i32 = 0;
    /// J refused a host frame locally (bad frame, order, digest, SDK backstop) and closed.
    pub const CLOSED: i32 = 2;
    /// The host's end went away before finish.
    pub const HOST_GONE: i32 = 3;
    /// The engine broke outside the script: J closes without a frame it could stand behind.
    pub const ENGINE_BROKEN: i32 = 70;
    /// Startup problem (bad arguments).
    pub const USAGE: i32 = 64;
    /// A test fault hook ended the process on purpose.
    pub const FAULT: i32 = 86;
}

/// Lab-only fault hooks for the cross-process tests (P3-02). Each one makes the child misbehave
/// at a fixed point so the host's handling can be observed without sleeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    /// Exit right after hello, before ready (startup failure seen as early exit).
    ExitBeforeReady,
    /// Read hello and never answer (handshake timeout).
    HangAtHello,
    /// Exit right after start, before any frame (abnormal exit while running).
    ExitAfterStart,
    /// Write bytes that are not a wire 1 frame after start.
    GarbageAfterStart,
    /// Accept start and never run or answer (no response; host deadline decides).
    HangAfterStart,
    /// Send the first frame, then exit before the host answers (abnormal exit while waiting).
    ExitAfterFirstFrame,
}

impl Fault {
    pub fn parse(s: &str) -> Option<Fault> {
        Some(match s {
            "none" => Fault::None,
            "exit-before-ready" => Fault::ExitBeforeReady,
            "hang-at-hello" => Fault::HangAtHello,
            "exit-after-start" => Fault::ExitAfterStart,
            "garbage-after-start" => Fault::GarbageAfterStart,
            "hang-after-start" => Fault::HangAfterStart,
            "exit-after-first-frame" => Fault::ExitAfterFirstFrame,
            _ => return None,
        })
    }
}

/// What J does next with its side of the connection.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// Bytes for the host (exactly one wire frame, or garbage under a fault hook).
    Write(Vec<u8>),
    /// Close J's side and end the process with this code.
    Exit(i32),
}

/// One run on J's side.
pub struct Session<B: Backend> {
    exec: Exec,
    backend: Option<B>,
    runner: Option<Runner<B>>,
    fault: Fault,
    frames_out: u32,
    /// Content-free diagnostics (kinds, sizes, reasons); never bodies, inputs or settings.
    pub diag: Vec<String>,
}

/// Line 3 onwards of the canonical package text (the body the engine evaluates).
pub fn body_of(source: &str) -> String {
    let mut it = source.splitn(3, '\n');
    it.next(); it.next();
    it.next().unwrap_or("").to_string()
}

fn kind_of(frame: &[u8]) -> String {
    frame.get(4..).and_then(|b| cs_wire::decode_body(b).ok()).and_then(|v| v.get("kind").and_then(Json::as_str).map(String::from)).unwrap_or_else(|| "?".into())
}

impl<B: Backend> Session<B> {
    pub fn new(backend: B, run_id: &str, build: &str, fault: Fault) -> Self { Self::with_wire(backend, run_id, build, fault, cs_contract::errors::WireVer::V1) }
    /// P49: J for a session the host confirmed as wire 1.1 (experimental) by pairing. The only
    /// difference: a finish with STORE_FAILED in the call phase is a finish, not a bad frame.
    /// Either way finish ends the run at once: the pending call never settles, the script
    /// cannot catch it and go on, and nothing is retried.
    pub fn with_wire(backend: B, run_id: &str, build: &str, fault: Fault, ver: cs_contract::errors::WireVer) -> Self {
        Session { exec: Exec::with_wire(run_id, build, ver), backend: Some(backend), runner: None, fault, frames_out: 0, diag: Vec::new() }
    }

    /// The canceller of this run's engine, for the thread that watches the host's stream.
    pub fn canceller(&self) -> Canceller {
        match (&self.backend, &self.runner) {
            (Some(b), _) => b.canceller(),
            (None, Some(r)) => r.backend.canceller(),
            _ => unreachable!("a session always owns its engine"),
        }
    }

    fn note(&mut self, s: String) { self.diag.push(s); }

    fn write(&mut self, bytes: Vec<u8>, out: &mut Vec<Out>) {
        self.frames_out += 1;
        let k = kind_of(&bytes);
        self.note(format!("send kind={k} bytes={}", bytes.len()));
        out.push(Out::Write(bytes));
        if self.fault == Fault::ExitAfterFirstFrame && self.frames_out >= 2 {
            // frames_out 1 is ready; the first run frame is 2.
            self.note("fault exit-after-first-frame".into());
            out.push(Out::Exit(exit::FAULT));
        }
    }

    /// Turns the engine's steps into J's next frame (or nothing, or a close).
    fn absorb(&mut self, steps: Vec<Step>, out: &mut Vec<Out>) {
        match steps.as_slice() {
            [Step::Result(v)] => {
                let bytes = self.exec.result(v.clone()).expect("J may return");
                let bytes = if bytes.len() - 4 > MAX_BODY { self.exec.fail(WireError::new(Code::LimitExceeded, Phase::Run)) } else { bytes };
                self.write(bytes, out);
            }
            [Step::Call { op, args }] => { let b = self.exec.call(op, args.clone()).expect("J may call"); self.write(b, out); }
            [Step::Fail(e)] => { let b = self.exec.fail(*e); self.write(b, out); }
            [Step::HeapLimit] => { let b = self.exec.fail(WireError::new(Code::LimitExceeded, Phase::Run)); self.write(b, out); }
            [Step::Interrupted] => self.note("engine interrupted (deadline or cancel); nothing to send".into()),
            [Step::Idle] | [] => self.note("engine idle; nothing to send".into()),
            // Not attributable: never guessed as LIMIT_EXCEEDED. J closes its end; the host
            // records DISCONNECTED unless an earlier terminal is already locked (Q3, Q4).
            [Step::Broken(_)] => { self.note("engine broken; closing".into()); out.push(Out::Exit(exit::ENGINE_BROKEN)); }
            other => { self.note(format!("unexpected engine steps: {}", other.len())); out.push(Out::Exit(exit::ENGINE_BROKEN)); }
        }
    }

    /// Feed bytes from the host; returns what J sends or does, in order.
    pub fn on_bytes(&mut self, chunk: &[u8]) -> Vec<Out> {
        let mut out = Vec::new();
        for ev in self.exec.receive(chunk) {
            if out.iter().any(|o| matches!(o, Out::Exit(_))) { break; }
            match ev {
                ExecEvent::Hello => {
                    self.note("recv kind=hello".into());
                    match self.fault {
                        Fault::ExitBeforeReady => { self.note("fault exit-before-ready".into()); out.push(Out::Exit(exit::FAULT)); }
                        Fault::HangAtHello => self.note("fault hang-at-hello".into()),
                        _ => { let b = self.exec.ready(); self.write(b, &mut out); }
                    }
                }
                ExecEvent::SdkUnsupported => {
                    self.note("recv kind=hello sdk=unsupported; refusing".into());
                    let b = self.exec.sdk_unsupported();
                    self.write(b, &mut out);
                }
                ExecEvent::Start { source, input, settings, platform, run_ms, .. } => {
                    self.note(format!("recv kind=start runMs={run_ms} sourceBytes={}", source.len()));
                    match self.fault {
                        Fault::ExitAfterStart => { self.note("fault exit-after-start".into()); out.push(Out::Exit(exit::FAULT)); continue; }
                        Fault::HangAfterStart => { self.note("fault hang-after-start".into()); continue; }
                        Fault::GarbageAfterStart => { self.note("fault garbage-after-start".into()); out.push(Out::Write(vec![0xff, 0xff, 0xff, 0xff, b'x'])); continue; }
                        _ => {}
                    }
                    let ops = import_text(&source, &StructuralOnly).map(|p| ops_for(p.permissions())).unwrap_or_default();
                    let mut runner = Runner::new(self.backend.take().expect("one start per run"), run_ms as u64);
                    let steps = runner.start(&body_of(&source), &input, &settings, &platform, &ops);
                    self.runner = Some(runner);
                    self.absorb(steps, &mut out);
                }
                ExecEvent::Reply { seq, value } => {
                    self.note(format!("recv kind=reply seq={seq}"));
                    let steps = self.runner.as_mut().expect("started").reply(&value);
                    self.absorb(steps, &mut out);
                }
                ExecEvent::ServiceFailed { seq } => {
                    self.note(format!("recv kind=error seq={seq}"));
                    let steps = self.runner.as_mut().expect("started").service_failed();
                    self.absorb(steps, &mut out);
                }
                ExecEvent::Pending { seq } => self.note(format!("recv kind=pending seq={seq}")),
                ExecEvent::Ignored => self.note("recv replay ignored".into()),
                ExecEvent::Finish { end, .. } => { self.note(format!("recv kind=finish end={end}")); out.push(Out::Exit(exit::FINISHED)); }
                ExecEvent::Close => {
                    let why = self.exec.closed_reason.unwrap_or("?");
                    self.note(format!("closing: refused host frame ({why})"));
                    out.push(Out::Exit(exit::CLOSED));
                }
                ExecEvent::CleanEof => {}
            }
        }
        out
    }

    /// The host's end went away.
    pub fn on_eof(&mut self) -> i32 {
        let ev = self.exec.eof();
        self.note(format!("host stream ended ({ev:?})"));
        if ev == ExecEvent::CleanEof { exit::FINISHED } else { exit::HOST_GONE }
    }
}

/// Watches the host's byte stream for finish (or EOF) on the reader thread, so a running
/// engine is interrupted at once instead of after the script yields. Framing only; the
/// session still decides everything from the same bytes on the main thread.
pub struct FinishWatch { dec: cs_wire::Decoder }
impl Default for FinishWatch { fn default() -> Self { FinishWatch { dec: cs_wire::Decoder::new() } } }
impl FinishWatch {
    /// True when a finish frame completed in this chunk (or the stream is no longer framed).
    pub fn saw_finish(&mut self, chunk: &[u8]) -> bool {
        self.dec.push(chunk);
        loop {
            match self.dec.next() {
                Err(_) => return true,
                Ok(None) => return false,
                Ok(Some(b)) => {
                    if cs_wire::decode_body(&b).ok().and_then(|v| v.get("kind").and_then(Json::as_str).map(|k| k == "finish")).unwrap_or(false) { return true; }
                }
            }
        }
    }
}
