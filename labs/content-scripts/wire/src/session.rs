//! Ordering rules of both ends (Q2/Q3). Each end records only what it observes itself.

use crate::codec::{decode_body, encode, Decoder};
use crate::msg::{Dir, Msg};
use cs_contract::errors::{allowed_in, executor_may_report, Code, Phase, WireError, WireVer};
use cs_contract::json::Json;
use std::collections::BTreeMap;

// ---- Host -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum HostEvent {
    Ready,
    /// A new call accepted; the host must answer it (reply / error / finish).
    Call { seq: i64, op: String, args: Json, request_id: String },
    /// Duplicate call or lookup: send these bytes back verbatim; no new action.
    Resend(Vec<u8>),
    Result(Json),
    Fail(WireError),
    /// The host locked a terminal observation (PROTOCOL_ERROR, DISCONNECTED, LIMIT_EXCEEDED).
    Locked(Code),
    CleanEof,
}

/// Why the host locked PROTOCOL_ERROR (for evidence; never sent on the wire).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    Frame, Body, Shape, RunId, Direction, Handshake, Order, SkippedSeq, SameSeqOtherPayload,
    ConcurrentCall, EarlyResult, SecondResult, LookupUnsent, LookupTwice, FailNotAllowed, Truncated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HState { Init, HelloSent, Ready, Running, Delivering, Finished }

struct CallRec { body: Vec<u8>, request_id: String, response: Option<Vec<u8>>, lookups: u32 }

/// Q2 handshake window (hello to a verified ready), host monotonic milliseconds.
pub const HANDSHAKE_MS: u64 = 5_000;

pub struct Host {
    pub run_id: String,
    build: String,
    challenge: String,
    state: HState,
    dec: Decoder,
    next_seq: i64,
    max_calls: i64,
    calls: BTreeMap<i64, CallRec>,
    outstanding: Option<i64>,
    locked: Option<Code>,
    /// The end sent in finish ("OK" or a code), kept apart from `locked` (P3 F-09).
    ended: Option<&'static str>,
    pub violation: Option<Violation>,
    request_ids: Box<dyn FnMut() -> String>,
    /// Counts for evidence.
    pub accepted_calls: u32,
    pub discarded_bytes: usize,
    /// P49: the code table of this session. V1 unless an explicit pairing confirmed both ends.
    ver: WireVer,
}

impl Host {
    pub fn new(run_id: &str, build: &str, challenge: &str, request_ids: Box<dyn FnMut() -> String>) -> Self {
        Host { run_id: run_id.into(), build: build.into(), challenge: challenge.into(), state: HState::Init, dec: Decoder::new(),
            next_seq: 1, max_calls: 0, calls: BTreeMap::new(), outstanding: None, locked: None, ended: None, violation: None,
            request_ids, accepted_calls: 0, discarded_bytes: 0, ver: WireVer::V1 }
    }
    /// P49: use the wire 1.1 experimental code table. Only after an explicit pairing test of
    /// this executor; before hello (the handshake itself is unchanged).
    pub fn set_wire(&mut self, ver: WireVer) { assert_eq!(self.state, HState::Init, "the code table is fixed before hello"); self.ver = ver; }
    pub fn wire(&self) -> WireVer { self.ver }
    /// Whether this session's code table lets the host send `e` in finish.
    pub fn may_send(&self, e: WireError) -> bool { allowed_in(self.ver, e.phase, e.code) }
    /// P49: the host could not confirm the intent of the outstanding call's action was durable
    /// and has not handed it over. Only a wire 1.1 session has a code for it; a wire 1 session
    /// gets None (E-P17-1 choice A: no frame, the host keeps the terminal to itself).
    pub fn store_failed_call(&mut self) -> Option<Vec<u8>> {
        if self.ver != WireVer::V11Lab || self.state != HState::Running || self.outstanding.is_none() { return None; }
        Some(self.finish(Some(WireError::new(Code::StoreFailed, Phase::Call)), "none"))
    }
    /// The code the host locked on (a violation, a timeout, a peer failure), if any. A
    /// finish does not lock; see [`Host::ended`].
    pub fn locked(&self) -> Option<Code> { self.locked }
    /// The end the host sent in finish: "OK" or the error code.
    pub fn ended(&self) -> Option<&'static str> { self.ended }
    /// Q2: the handshake gets [`HANDSHAKE_MS`] on H's monotonic clock from hello. Past it the
    /// host locks TIMEOUT (prepare) and never starts; a late ready is discarded.
    pub fn handshake_tick(&mut self, ms_since_hello: u64) -> Option<HostEvent> {
        if self.state != HState::HelloSent || ms_since_hello < HANDSHAKE_MS { return None; }
        let mut ev = Vec::new();
        self.lock(Code::Timeout, None, &mut ev);
        ev.pop()
    }
    pub fn phase(&self) -> Phase {
        match self.state {
            HState::Init | HState::HelloSent | HState::Ready => Phase::Prepare,
            HState::Running if self.outstanding.is_some() => Phase::Call,
            HState::Running => Phase::Run,
            HState::Delivering | HState::Finished => Phase::Deliver,
        }
    }

    pub fn hello(&mut self) -> Vec<u8> {
        assert_eq!(self.state, HState::Init);
        self.state = HState::HelloSent;
        encode(&Msg::Hello { run_id: self.run_id.clone(), build: self.build.clone(), challenge: self.challenge.clone() }.to_json())
    }
    pub fn start(&mut self, m: Msg) -> Vec<u8> {
        assert_eq!(self.state, HState::Ready);
        let Msg::Start { max_calls, .. } = &m else { panic!("start expected") };
        self.max_calls = *max_calls;
        self.state = HState::Running;
        encode(&m.to_json())
    }
    pub fn reply(&mut self, seq: i64, value: Json) -> Vec<u8> {
        let rid = self.settle(seq);
        let bytes = encode(&Msg::Reply { run_id: self.run_id.clone(), seq, request_id: rid, value }.to_json());
        self.calls.get_mut(&seq).unwrap().response = Some(bytes.clone());
        bytes
    }
    pub fn service_failed(&mut self, seq: i64) -> Vec<u8> {
        let rid = self.settle(seq);
        let bytes = encode(&Msg::Error { run_id: self.run_id.clone(), seq, request_id: rid, error: WireError::new(Code::ServiceFailed, Phase::Call) }.to_json());
        self.calls.get_mut(&seq).unwrap().response = Some(bytes.clone());
        bytes
    }
    fn settle(&mut self, seq: i64) -> String {
        assert_eq!(self.outstanding, Some(seq), "reply only to the outstanding call");
        self.outstanding = None;
        self.calls[&seq].request_id.clone()
    }
    /// The only termination notice. `None` for OK.
    pub fn finish(&mut self, end: Option<WireError>, delivery: &str) -> Vec<u8> {
        // Finished alone stops all further processing (receive and lock both check it), so a
        // finish never needs to write a lock reason of its own (F-09).
        self.state = HState::Finished;
        self.ended = Some(end.map(|e| e.code.as_str()).unwrap_or("OK"));
        let endstr = self.ended.unwrap().to_string();
        encode(&Msg::Finish { run_id: self.run_id.clone(), end: endstr, delivery: delivery.into(), error: end }.to_json())
    }

    fn lock(&mut self, code: Code, why: Option<Violation>, ev: &mut Vec<HostEvent>) {
        if self.locked.is_none() && self.state != HState::Finished {
            self.locked = Some(code);
            self.violation = why;
            ev.push(HostEvent::Locked(code));
        }
    }

    pub fn receive(&mut self, chunk: &[u8]) -> Vec<HostEvent> {
        let mut ev = Vec::new();
        if self.locked.is_some() || self.state == HState::Finished { self.discarded_bytes += chunk.len(); return ev; }
        self.dec.push(chunk);
        loop {
            if self.locked.is_some() { break; }
            match self.dec.next() {
                Err(_) => { self.lock(Code::ProtocolError, Some(Violation::Frame), &mut ev); break; }
                Ok(None) => break,
                Ok(Some(body)) => self.on_body(body, &mut ev),
            }
        }
        ev
    }

    pub fn eof(&mut self) -> HostEvent {
        if self.state == HState::Finished { return HostEvent::CleanEof; }
        if let Some(c) = self.locked { return HostEvent::Locked(c); }
        let mut ev = Vec::new();
        match self.dec.eof() {
            Err(_) => self.lock(Code::ProtocolError, Some(Violation::Truncated), &mut ev),
            Ok(()) => self.lock(Code::Disconnected, None, &mut ev),
        }
        ev.pop().unwrap()
    }

    fn on_body(&mut self, body: Vec<u8>, ev: &mut Vec<HostEvent>) {
        let v = match decode_body(&body) { Ok(v) => v, Err(_) => return self.lock(Code::ProtocolError, Some(Violation::Body), ev) };
        let m = match Msg::from_json_in(&v, Dir::ExecToHost, self.ver) {
            Ok(m) => m,
            Err(crate::msg::ShapeError::WrongDirection) => return self.lock(Code::ProtocolError, Some(Violation::Direction), ev),
            Err(_) => return self.lock(Code::ProtocolError, Some(Violation::Shape), ev),
        };
        if m.run_id() != self.run_id { return self.lock(Code::ProtocolError, Some(Violation::RunId), ev); }
        let pe = |s: &mut Self, why, ev: &mut Vec<HostEvent>| s.lock(Code::ProtocolError, Some(why), ev);
        match (self.state, m) {
            (HState::HelloSent, Msg::Ready { build, challenge, .. }) => {
                if build != self.build || challenge != self.challenge || v.get("sdk").and_then(Json::as_str) != Some("1.0") {
                    return pe(self, Violation::Handshake, ev);
                }
                self.state = HState::Ready;
                ev.push(HostEvent::Ready);
            }
            // Q2: an executor that cannot serve this SDK answers hello with prepare
            // SDK_UNSUPPORTED instead of ready, then waits for finish. Zero commits follow.
            (HState::HelloSent, Msg::Fail { error, .. }) if error == WireError::new(Code::SdkUnsupported, Phase::Prepare) => {
                self.lock(error.code, None, ev);
                ev.push(HostEvent::Fail(error));
            }
            (HState::HelloSent, _) => pe(self, Violation::Handshake, ev),
            (_, Msg::Fail { error, .. }) => {
                let ok = executor_may_report(error.phase, error.code)
                    || (error.code == Code::ProtocolError && error.phase == Phase::Call && self.outstanding.is_some());
                let phase_ok = match error.phase {
                    Phase::Prepare => self.state == HState::Ready,
                    Phase::Run => self.state == HState::Running && self.outstanding.is_none(),
                    Phase::Call => self.state == HState::Running,
                    _ => self.state == HState::Running,
                };
                if ok && phase_ok { self.lock(error.code, None, ev); ev.push(HostEvent::Fail(error)); } else { pe(self, Violation::FailNotAllowed, ev) }
            }
            (HState::Running, Msg::Call { seq, op, args, .. }) => {
                if let Some(rec) = self.calls.get(&seq) {
                    if rec.body != body { return pe(self, Violation::SameSeqOtherPayload, ev); }
                    let bytes = rec.response.clone().unwrap_or_else(|| self.pending_bytes(seq));
                    ev.push(HostEvent::Resend(bytes));
                    return;
                }
                if self.outstanding.is_some() { return pe(self, Violation::ConcurrentCall, ev); }
                if seq != self.next_seq { return pe(self, Violation::SkippedSeq, ev); }
                if seq > self.max_calls { return self.lock(Code::LimitExceeded, None, ev); }
                let request_id = (self.request_ids)();
                self.calls.insert(seq, CallRec { body, request_id: request_id.clone(), response: None, lookups: 0 });
                self.next_seq += 1;
                self.outstanding = Some(seq);
                self.accepted_calls += 1;
                ev.push(HostEvent::Call { seq, op, args, request_id });
            }
            (HState::Running, Msg::Lookup { seq, .. }) => {
                let Some(rec) = self.calls.get_mut(&seq) else { return pe(self, Violation::LookupUnsent, ev) };
                if let Some(r) = &rec.response { let r = r.clone(); ev.push(HostEvent::Resend(r)); return; }
                rec.lookups += 1;
                if rec.lookups > 1 { return pe(self, Violation::LookupTwice, ev); }
                let b = self.pending_bytes(seq);
                ev.push(HostEvent::Resend(b));
            }
            (HState::Running, Msg::Result { value, .. }) => {
                if self.outstanding.is_some() { return pe(self, Violation::EarlyResult, ev); }
                self.state = HState::Delivering;
                ev.push(HostEvent::Result(value));
            }
            (HState::Delivering, Msg::Result { .. }) => pe(self, Violation::SecondResult, ev),
            _ => pe(self, Violation::Order, ev),
        }
    }

    fn pending_bytes(&self, seq: i64) -> Vec<u8> {
        encode(&Msg::Pending { run_id: self.run_id.clone(), seq, request_id: self.calls[&seq].request_id.clone() }.to_json())
    }
}

// ---- Executor -------------------------------------------------------------------------

/// The SDK this executor serves, as named in hello ("major.minor"): same major, minor not newer.
pub fn sdk_supported(sdk: &str) -> bool {
    let mut it = sdk.splitn(2, '.');
    match (it.next().and_then(|m| m.parse::<u64>().ok()), it.next().and_then(|m| m.parse::<u64>().ok())) {
        (Some(maj), Some(min)) => maj == cs_contract::package::HOST_SDK.0 && min <= cs_contract::package::HOST_SDK.1,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExecEvent {
    Hello,
    /// hello named an SDK this executor cannot serve: answer with prepare SDK_UNSUPPORTED
    /// (never ready) and wait for finish (Q2).
    SdkUnsupported,
    Start { source: String, package_digest: String, input: Json, settings: Json, platform: String, mode: String, max_calls: i64, run_ms: i64 },
    Reply { seq: i64, value: Json },
    ServiceFailed { seq: i64 },
    Pending { seq: i64 },
    /// A replay of an already settled answer: ignored, the promise is not settled again.
    Ignored,
    Finish { end: String, delivery: String },
    /// Local refusal: close the connection, send nothing (no fail).
    Close,
    CleanEof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JState { AwaitHello, Ready, Running, Returned, Finished, Closed }

pub struct Exec {
    run_id: String,
    build: String,
    state: JState,
    dec: Decoder,
    next_seq: i64,
    outstanding: Option<i64>,
    settled: BTreeMap<i64, Vec<u8>>,
    challenge: Option<String>,
    pub closed_reason: Option<&'static str>,
    ver: WireVer,
}

impl Exec {
    pub fn new(run_id: &str, build: &str) -> Self { Self::with_wire(run_id, build, WireVer::V1) }
    /// P49: an executor started for a session whose host confirmed wire 1.1 by pairing.
    pub fn with_wire(run_id: &str, build: &str, ver: WireVer) -> Self {
        Exec { run_id: run_id.into(), build: build.into(), state: JState::AwaitHello, dec: Decoder::new(), next_seq: 1,
            outstanding: None, settled: BTreeMap::new(), challenge: None, closed_reason: None, ver }
    }
    pub fn wire(&self) -> WireVer { self.ver }
    pub fn is_closed(&self) -> bool { self.state == JState::Closed }
    pub fn has_outstanding(&self) -> bool { self.outstanding.is_some() }

    pub fn ready(&mut self) -> Vec<u8> {
        assert_eq!(self.state, JState::Ready);
        encode(&Msg::Ready { run_id: self.run_id.clone(), build: self.build.clone(), challenge: self.challenge.clone().unwrap() }.to_json())
    }
    /// A new call; refused locally (None) while another call is outstanding.
    pub fn call(&mut self, op: &str, args: Json) -> Option<Vec<u8>> {
        if self.state != JState::Running || self.outstanding.is_some() { return None; }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.outstanding = Some(seq);
        Some(encode(&Msg::Call { run_id: self.run_id.clone(), seq, op: op.into(), args }.to_json()))
    }
    pub fn lookup(&self, seq: i64) -> Vec<u8> { encode(&Msg::Lookup { run_id: self.run_id.clone(), seq }.to_json()) }
    pub fn result(&mut self, value: Json) -> Option<Vec<u8>> {
        if self.state != JState::Running || self.outstanding.is_some() { return None; }
        self.state = JState::Returned;
        Some(encode(&Msg::Result { run_id: self.run_id.clone(), value }.to_json()))
    }
    /// The prepare-phase refusal after an unsupported hello (Q2).
    pub fn sdk_unsupported(&mut self) -> Vec<u8> { self.fail(WireError::new(Code::SdkUnsupported, Phase::Prepare)) }
    pub fn fail(&mut self, error: WireError) -> Vec<u8> {
        self.state = JState::Returned;
        encode(&Msg::Fail { run_id: self.run_id.clone(), error }.to_json())
    }

    fn close(&mut self, why: &'static str, ev: &mut Vec<ExecEvent>) {
        if self.state != JState::Closed && self.state != JState::Finished {
            self.state = JState::Closed;
            self.closed_reason = Some(why);
            ev.push(ExecEvent::Close);
        }
    }

    pub fn receive(&mut self, chunk: &[u8]) -> Vec<ExecEvent> {
        let mut ev = Vec::new();
        if matches!(self.state, JState::Closed | JState::Finished) { return ev; }
        self.dec.push(chunk);
        loop {
            if matches!(self.state, JState::Closed | JState::Finished) { break; }
            match self.dec.next() {
                Err(_) => { self.close("frame", &mut ev); break; }
                Ok(None) => break,
                Ok(Some(b)) => self.on_body(b, &mut ev),
            }
        }
        ev
    }

    pub fn eof(&mut self) -> ExecEvent {
        match self.state {
            JState::Finished => ExecEvent::CleanEof,
            JState::Closed => ExecEvent::Close,
            _ => {
                let why = if self.dec.eof().is_err() { "truncated" } else { "eof" };
                let mut ev = vec![];
                self.close(why, &mut ev);
                ev.pop().unwrap()
            }
        }
    }

    fn on_body(&mut self, body: Vec<u8>, ev: &mut Vec<ExecEvent>) {
        let Ok(v) = decode_body(&body) else { return self.close("body", ev) };
        let Ok(m) = Msg::from_json_in(&v, Dir::HostToExec, self.ver) else { return self.close("shape", ev) };
        if m.run_id() != self.run_id { return self.close("runId", ev); }
        match (self.state, m) {
            (JState::AwaitHello, Msg::Hello { build, challenge, .. }) => {
                if build != self.build { return self.close("build", ev); }
                self.challenge = Some(challenge);
                if !sdk_supported(v.get("sdk").and_then(Json::as_str).unwrap_or("")) {
                    // Never ready: the only answer is the prepare failure, then finish.
                    self.state = JState::Returned;
                    ev.push(ExecEvent::SdkUnsupported);
                    return;
                }
                self.state = JState::Ready;
                ev.push(ExecEvent::Hello);
            }
            (JState::Ready, Msg::Start { source, package_digest, input, settings, platform, mode, max_calls, run_ms, .. }) => {
                if cs_contract::sha256_hex(source.as_bytes()) != package_digest { return self.close("digest", ev); }
                // F-10 backstop: the host checks the package SDK before start; if a start still
                // names one this executor cannot serve, J refuses and disconnects with no JS run.
                if let Ok(p) = cs_contract::package::import_text(&source, &cs_contract::package::StructuralOnly) {
                    if cs_contract::package::check_sdk(&p).is_err() { return self.close("sdk", ev); }
                }
                self.state = JState::Running;
                ev.push(ExecEvent::Start { source, package_digest, input, settings, platform, mode, max_calls, run_ms });
            }
            (s, Msg::Finish { end, delivery, .. }) if s != JState::AwaitHello => {
                self.state = JState::Finished;
                ev.push(ExecEvent::Finish { end, delivery });
            }
            (JState::Running, m @ (Msg::Reply { .. } | Msg::Error { .. } | Msg::Pending { .. })) => {
                let seq = match &m { Msg::Reply { seq, .. } | Msg::Error { seq, .. } | Msg::Pending { seq, .. } => *seq, _ => unreachable!() };
                if let Some(prev) = self.settled.get(&seq) {
                    // Same-seq same-answer replay is ignored; a different answer is a bad host frame.
                    if *prev == body || matches!(m, Msg::Pending { .. }) { ev.push(ExecEvent::Ignored); } else { self.close("conflict", ev); }
                    return;
                }
                if self.outstanding != Some(seq) { return self.close("seq", ev); }
                match m {
                    Msg::Pending { .. } => ev.push(ExecEvent::Pending { seq }),
                    Msg::Reply { value, .. } => { self.outstanding = None; self.settled.insert(seq, body); ev.push(ExecEvent::Reply { seq, value }); }
                    Msg::Error { .. } => { self.outstanding = None; self.settled.insert(seq, body); ev.push(ExecEvent::ServiceFailed { seq }); }
                    _ => unreachable!(),
                }
            }
            (JState::Returned, Msg::Reply { .. } | Msg::Error { .. } | Msg::Pending { .. }) => ev.push(ExecEvent::Ignored),
            _ => self.close("order", ev),
        }
    }
}
