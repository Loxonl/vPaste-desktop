//! Work order 23: the run ledger and its arbiter (C3 states, C5 tables).
//!
//! One run, one outstanding call, one terminal decision that locks `end` and `delivery`
//! together. Every external action has its own row ordered by the arbiter, and late
//! evidence may only turn an `unknown` row into a definite one. Time is a monotonic
//! millisecond clock supplied by the caller; before any event is handled the deadline is
//! checked first. Waiting for the user pauses `runMs` and has its own 120 s deadline from
//! the moment the request is registered (queued, hidden or not yet shown included).

use cs_contract::errors::{Code, Phase, WireError};

pub const USER_WAIT_MS: u64 = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eff { Prepared, NotSubmitted, Pending, Accepted, Failed, Unknown }

#[derive(Clone, Debug)]
pub struct Action {
    /// Arbiter order of first registration (host only, not on the wire).
    pub order: u64,
    pub seq: i64,
    pub request: String,
    pub state: Eff,
    confirmed: bool,
    shown: bool,
    deadline: u64,
    /// P4 F-11c: a send (mail.send preview) as opposed to online processing or a tool.
    /// Only a send ends the call at once when the adapter proves it did not take it.
    send: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Wait { Form { seq: i64, deadline: u64 }, Preview { request: String }, EditForm { seq: i64, deadline: u64 } }

#[derive(Clone, Debug)]
pub struct Run {
    run_ms: u64,
    used_ms: u64,
    running_since: Option<u64>,
    outstanding: Option<i64>,
    wait: Option<Wait>,
    delivering: bool,
    next_order: u64,
    pub actions: Vec<Action>,
    /// None until the first terminal decision; then locked.
    pub end: Option<Result<(), WireError>>,
    pub delivery: &'static str,
    /// Trusted confirmations shown (first show only; reopen does not count).
    pub prompts: u32,
    /// Handovers to a service; None once a handover can no longer be counted (C5).
    pub delegations: Option<u32>,
    /// Tool starts (local.exec handovers); None once a start can no longer be counted.
    pub tool_starts: Option<u32>,
    /// Events dropped because they came after the end or were stale.
    pub ignored: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handover { Taken, NotTaken, ThrewAfterConsume }

impl Run {
    pub fn new(run_ms: u64, now: u64) -> Self {
        Run { run_ms, used_ms: 0, running_since: Some(now), outstanding: None, wait: None, delivering: false, next_order: 1,
            actions: Vec::new(), end: None, delivery: "none", prompts: 0, delegations: Some(0), tool_starts: Some(0), ignored: 0 }
    }

    pub fn ended(&self) -> bool { self.end.is_some() }
    pub fn end_str(&self) -> String {
        match &self.end { None => "running".into(), Some(Ok(())) => "OK".into(), Some(Err(e)) => e.code.as_str().into() }
    }
    pub fn effects(&self) -> Vec<Eff> { self.actions.iter().map(|a| a.state).collect() }

    fn phase(&self) -> Phase {
        if self.delivering { Phase::Deliver } else if self.outstanding.is_some() { Phase::Call } else { Phase::Run }
    }
    fn used(&self, now: u64) -> u64 { self.used_ms + self.running_since.map(|s| now.saturating_sub(s)).unwrap_or(0) }
    fn pause_clock(&mut self, now: u64) { if let Some(s) = self.running_since.take() { self.used_ms += now.saturating_sub(s); } }
    fn resume_clock(&mut self, now: u64) { if self.running_since.is_none() { self.running_since = Some(now); } }

    /// The deadline that applies right now.
    pub fn deadline(&self) -> u64 {
        match &self.wait {
            Some(Wait::Form { deadline, .. }) | Some(Wait::EditForm { deadline, .. }) => *deadline,
            Some(Wait::Preview { request }) => self.actions.iter().find(|a| &a.request == request).map(|a| a.deadline).unwrap(),
            None => self.running_since.map(|s| s + self.run_ms - self.used_ms).unwrap_or(u64::MAX),
        }
    }

    /// Deadline first: called before handling any event. Returns true if the run is over.
    fn tick(&mut self, now: u64) -> bool {
        if self.ended() { return true; }
        let over = match &self.wait { Some(_) => now >= self.deadline(), None => self.used(now) >= self.run_ms };
        if over { self.terminate(Code::Timeout, now); }
        self.ended()
    }

    /// The single terminal decision. Prepared rows become notSubmitted, pending become unknown.
    fn terminate(&mut self, code: Code, now: u64) {
        let phase = self.phase();
        // Review F-01: a code that is not legal in the derived phase means the caller lost the
        // phase it was reported in; it must use `fail_in`.
        debug_assert!(self.ended() || cs_contract::errors::allowed(phase, code), "{code:?} is not legal in {phase:?}; use fail_in");
        self.terminate_in(code, phase, now);
    }
    fn terminate_in(&mut self, code: Code, phase: Phase, now: u64) {
        if self.ended() { return; }
        self.end = Some(Err(WireError::new(code, phase)));
        self.delivery = "none";
        self.pause_clock(now);
        for a in &mut self.actions {
            a.state = match a.state { Eff::Prepared => Eff::NotSubmitted, Eff::Pending => Eff::Unknown, s => s };
        }
        self.wait = None;
    }

    fn accept_call(&mut self, seq: i64, now: u64) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        if self.outstanding.is_some() { self.terminate(Code::ProtocolError, now); return false; }
        self.outstanding = Some(seq);
        true
    }

    /// A call the host refuses after decoding (K3 args, unknown op): ends the run in the
    /// call phase without showing anything or replying.
    pub fn reject_call(&mut self, seq: i64, code: Code, now: u64) {
        if !self.accept_call(seq, now) { return; }
        self.terminate(code, now);
    }

    /// A host operation with no user wait and no external effect (image.transform with
    /// the controlled adapter, document conversion): only one call outstanding.
    pub fn call_local(&mut self, seq: i64, now: u64) -> bool { self.accept_call(seq, now) }
    pub fn local_done(&mut self, seq: i64, now: u64) -> bool {
        if self.tick(now) || self.outstanding != Some(seq) || self.wait.is_some() { self.ignored += 1; return false; }
        self.outstanding = None;
        true
    }
    /// A user question the host asks inside an outstanding local call (consent to drop
    /// transparency or frames). The run clock pauses as for a form.
    pub fn consent_wait(&mut self, seq: i64, now: u64) {
        if self.tick(now) || self.outstanding != Some(seq) { self.ignored += 1; return; }
        self.pause_clock(now);
        self.wait = Some(Wait::Form { seq, deadline: now + USER_WAIT_MS });
    }
    pub fn consent_given(&mut self, seq: i64, now: u64) -> bool {
        if self.tick(now) || self.wait != Some(Wait::Form { seq, deadline: self.deadline() }) { self.ignored += 1; return false; }
        self.wait = None;
        self.resume_clock(now);
        true
    }
    /// A valid result whose delivery another arbiter decided (C5 save): adopt its end and
    /// delivery as they are.
    pub fn conclude(&mut self, end: Result<(), WireError>, delivery: &'static str, now: u64) {
        if self.tick(now) { self.ignored += 1; return; }
        if self.outstanding.is_some() { self.terminate(Code::ProtocolError, now); return; }
        self.end = Some(end);
        self.delivery = delivery;
        self.pause_clock(now);
    }

    /// A host form (ui.ask etc.): not an external action, but a user wait.
    pub fn call_form(&mut self, seq: i64, now: u64) {
        if !self.accept_call(seq, now) { return; }
        self.pause_clock(now);
        self.wait = Some(Wait::Form { seq, deadline: now + USER_WAIT_MS });
    }
    pub fn answer_form(&mut self, seq: i64, now: u64) -> bool {
        if self.tick(now) || self.wait != Some(Wait::Form { seq, deadline: self.deadline() }) { self.ignored += 1; return false; }
        self.wait = None;
        self.outstanding = None;
        self.resume_clock(now);
        true
    }

    /// A send: register the prepared row and its preview, timed from registration.
    pub fn call_send(&mut self, seq: i64, request: &str, now: u64, show_now: bool) {
        if !self.accept_call(seq, now) { return; }
        self.register_preview(seq, request, now);
        if show_now { self.show(request, now); }
    }
    fn register_preview(&mut self, seq: i64, request: &str, now: u64) {
        self.pause_clock(now);
        self.actions.push(Action { order: self.next_order, seq, request: request.into(), state: Eff::Prepared, confirmed: false, shown: false, deadline: now + USER_WAIT_MS, send: true });
        self.next_order += 1;
        self.wait = Some(Wait::Preview { request: request.into() });
    }
    fn current(&mut self, request: &str) -> Option<&mut Action> {
        match &self.wait { Some(Wait::Preview { request: r }) if r == request => {}, _ => return None }
        self.actions.iter_mut().find(|a| a.request == request)
    }
    /// First display counts one prompt; reopening only rebuilds the view.
    pub fn show(&mut self, request: &str, now: u64) {
        if self.tick(now) { self.ignored += 1; return; }
        let mut first = false;
        if let Some(a) = self.current(request) { if !a.shown { a.shown = true; first = true; } }
        if first { self.prompts += 1; }
    }
    pub fn hide(&mut self, now: u64) { let _ = self.tick(now); }
    /// "Return to edit" in one step (form opened and submitted at the same instant).
    pub fn edit(&mut self, old: &str, new: &str, now: u64) {
        if self.begin_edit(old, now) { self.submit_edit(new, now); }
    }
    /// "Return to edit": the old preview ends unsubmitted at once and its confirmation is void.
    /// The edit form is its own wait, timed from its own registration (16-protocol, C5).
    pub fn begin_edit(&mut self, old: &str, now: u64) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        let Some(a) = self.current(old) else { self.ignored += 1; return false };
        a.state = Eff::NotSubmitted;
        let seq = a.seq;
        self.wait = Some(Wait::EditForm { seq, deadline: now + USER_WAIT_MS });
        true
    }
    /// The edited form is submitted: a new request on the same seq, its preview timed afresh.
    pub fn submit_edit(&mut self, new: &str, now: u64) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        let Some(Wait::EditForm { seq, .. }) = self.wait.clone() else { self.ignored += 1; return false };
        self.register_preview(seq, new, now);
        self.show(new, now);
        true
    }
    /// The user's confirmation ends the user wait; delegation then runs on runMs.
    pub fn confirm(&mut self, request: &str, now: u64) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        let Some(a) = self.current(request) else { self.ignored += 1; return false };
        if !a.shown { self.ignored += 1; return false; }
        a.confirmed = true;
        self.wait = None;
        self.resume_clock(now);
        true
    }
    pub fn cancel_preview(&mut self, request: &str, now: u64) {
        if self.tick(now) { self.ignored += 1; return; }
        // Review F-11 (P3-06): the edit form is still this step (same seq), so cancelling
        // it is an explicit cancel of the step (C5) and ends the run, not an ignored event.
        let editing = match &self.wait {
            Some(Wait::EditForm { seq, .. }) => self.actions.iter().rev().find(|a| a.seq == *seq).is_some_and(|a| a.request == request),
            _ => false,
        };
        if editing || self.current(request).is_some() { self.terminate(Code::Cancelled, now); } else { self.ignored += 1; }
    }
    /// Consume the exact permission once and hand over.
    pub fn delegate(&mut self, request: &str, now: u64, h: Handover) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        let Some(i) = self.actions.iter().position(|a| a.request == request && a.confirmed && a.state == Eff::Prepared) else { self.ignored += 1; return false };
        match h {
            Handover::Taken => { self.actions[i].state = Eff::Pending; self.delegations = self.delegations.map(|d| d + 1); }
            Handover::NotTaken => {
                self.actions[i].state = Eff::NotSubmitted;
                // P4 F-11c (decision P4-1, errata E-P4-1): a send the adapter provably did
                // not take ends the call now with SEND_REJECTED. Nothing was handed over, so
                // the row stays notSubmitted and the delegation count is unchanged. Online
                // processing keeps its rule (row notSubmitted, call waits for its deadline).
                if self.actions[i].send { self.terminate(Code::SendRejected, now); }
            }
            Handover::ThrewAfterConsume => {
                self.actions[i].state = Eff::Unknown;
                self.delegations = None;
                self.terminate(Code::EffectUnknown, now);
            }
        }
        true
    }
    /// The service confirmed receipt; the call settles and JS continues.
    pub fn accepted(&mut self, request: &str, now: u64) {
        if self.tick(now) { self.ignored += 1; return; }
        if let Some(a) = self.actions.iter_mut().find(|a| a.request == request && a.state == Eff::Pending) {
            a.state = Eff::Accepted;
            self.outstanding = None;
        } else { self.ignored += 1; }
    }
    /// Online processing (process.translate) once its scope is granted: no preview, so the
    /// row is registered already confirmed. Handover and acceptance work as for a send.
    /// If the call is already outstanding (a grant was asked inside it), it is not accepted twice.
    pub fn call_service(&mut self, seq: i64, request: &str, now: u64) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        if self.outstanding.is_some_and(|active| active != seq) {
            self.terminate(Code::ProtocolError, now);
            return false;
        }
        // A resumed call must have cleared consent and must not have an action yet.
        if self.wait.is_some() || self.actions.iter().any(|a| a.seq == seq || a.request == request) {
            self.ignored += 1;
            return false;
        }
        self.outstanding = Some(seq);
        self.actions.push(Action { order: self.next_order, seq, request: request.into(), state: Eff::Prepared, confirmed: true, shown: true, deadline: now + USER_WAIT_MS, send: false });
        self.next_order += 1;
        true
    }
    /// The service clearly refused the handed-over request: the row is failed. Only a
    /// translate refusal settles the call for JS to catch; a send refusal ends the run.
    pub fn service_refused(&mut self, request: &str, now: u64, catchable: bool) {
        if self.tick(now) { self.ignored += 1; return; }
        let Some(a) = self.actions.iter_mut().find(|a| a.request == request && a.state == Eff::Pending) else { self.ignored += 1; return };
        a.state = Eff::Failed;
        if catchable { self.outstanding = None; } else { self.terminate(Code::SendRejected, now); }
    }
    /// Contact lost after the handover, outcome unprovable: the row becomes unknown.
    pub fn service_lost(&mut self, request: &str, now: u64) {
        if self.tick(now) { self.ignored += 1; return; }
        if self.actions.iter().any(|a| a.request == request && a.state == Eff::Pending) { self.terminate(Code::EffectUnknown, now); } else { self.ignored += 1; }
    }
    /// The user refused the preview (as opposed to closing it): PERMISSION_DENIED.
    pub fn deny_preview(&mut self, request: &str, now: u64) {
        if self.tick(now) { self.ignored += 1; return; }
        if self.current(request).is_some() { self.terminate(Code::PermissionDenied, now); } else { self.ignored += 1; }
    }
    /// Simulation: the isolated simulator accepts a confirmed request. No handover is
    /// counted, because nothing real was handed over.
    pub fn simulated_accept(&mut self, request: &str, now: u64) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        let Some(a) = self.actions.iter_mut().find(|a| a.request == request && a.confirmed && a.state == Eff::Prepared) else { self.ignored += 1; return false };
        a.state = Eff::Accepted;
        self.outstanding = None;
        true
    }
    /// Simulation: the isolated simulator refuses a confirmed request. Nothing was handed
    /// over; a refused translation may be caught, a refused send ends the run.
    pub fn simulated_refuse(&mut self, request: &str, now: u64, catchable: bool) {
        if self.tick(now) { self.ignored += 1; return; }
        let Some(a) = self.actions.iter_mut().find(|a| a.request == request && a.confirmed && a.state == Eff::Prepared) else { self.ignored += 1; return };
        a.state = Eff::Failed;
        if catchable { self.outstanding = None; } else { self.terminate(Code::SendRejected, now); }
    }
    /// local.exec once trust, binding and version were rechecked for this call: the row is
    /// registered already confirmed (trust was the confirmation) and not yet started.
    pub fn call_tool(&mut self, seq: i64, request: &str, now: u64) -> bool {
        if !self.accept_call(seq, now) { return false; }
        self.actions.push(Action { order: self.next_order, seq, request: request.into(), state: Eff::Prepared, confirmed: true, shown: true, deadline: now + USER_WAIT_MS, send: false });
        self.next_order += 1;
        true
    }
    /// Hand the request to the bound tool. Taken counts one start; NotTaken (the object
    /// could not be launched) ends the call with DEPENDENCY_MISSING and nothing started;
    /// ThrewAfterConsume makes the start uncountable and the effect unknown.
    pub fn start_tool(&mut self, request: &str, now: u64, h: Handover) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        let Some(i) = self.actions.iter().position(|a| a.request == request && a.confirmed && a.state == Eff::Prepared) else { self.ignored += 1; return false };
        match h {
            Handover::Taken => { self.actions[i].state = Eff::Pending; self.tool_starts = self.tool_starts.map(|d| d + 1); }
            Handover::NotTaken => { self.actions[i].state = Eff::NotSubmitted; self.terminate(Code::DependencyMissing, now); }
            Handover::ThrewAfterConsume => {
                self.actions[i].state = Eff::Unknown;
                self.tool_starts = None;
                self.terminate(Code::EffectUnknown, now);
            }
        }
        true
    }
    /// The tool exited normally and both streams are valid: an ordinary reply. Exit 0
    /// leaves the row accepted, any other code failed. Neither is a success receipt.
    pub fn tool_exited(&mut self, request: &str, zero: bool, now: u64) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        let Some(a) = self.actions.iter_mut().find(|a| a.request == request && a.state == Eff::Pending) else { self.ignored += 1; return false };
        a.state = if zero { Eff::Accepted } else { Eff::Failed };
        self.outstanding = None;
        true
    }
    /// The tool ran but its output cannot be handed back (TOOL_FAILED, LIMIT_EXCEEDED) or it
    /// terminated abnormally: no reply, the run ends in the call phase. A non-zero exit
    /// leaves the row failed; exit 0 or an unknown exit cannot confirm success: unknown.
    pub fn tool_broken(&mut self, request: &str, code: Code, exit_zero: Option<bool>, now: u64) {
        if self.tick(now) { self.ignored += 1; return; }
        let Some(a) = self.actions.iter_mut().find(|a| a.request == request && a.state == Eff::Pending) else { self.ignored += 1; return };
        if exit_zero == Some(false) { a.state = Eff::Failed; }
        self.terminate(code, now);
    }
    /// Trusted, same run/request/payload evidence after the end: unknown → definite only.
    pub fn late_receipt(&mut self, request: &str, accepted: bool) {
        match self.actions.iter_mut().find(|a| a.request == request && a.state == Eff::Unknown) {
            Some(a) => a.state = if accepted { Eff::Accepted } else { Eff::Failed },
            None => self.ignored += 1,
        }
    }
    /// JS returned. `valid` is the K4 shape check against the declared output.
    pub fn result(&mut self, valid: bool, delivery: &'static str, now: u64) {
        if self.tick(now) { self.ignored += 1; return; }
        if self.outstanding.is_some() { self.terminate(Code::ProtocolError, now); return; }
        if !valid { self.delivering = true; self.terminate(Code::ResultInvalid, now); return; }
        self.end = Some(Ok(()));
        self.delivery = delivery;
        self.pause_clock(now);
    }
    /// Any other terminal failure reported for the run (executor fail, locked protocol error).
    pub fn fail(&mut self, code: Code, now: u64) { if !self.tick(now) { self.terminate(code, now); } }
    /// A failure whose phase was reported with it (an uncaught SERVICE_FAILED stays in `call`).
    pub fn fail_in(&mut self, code: Code, phase: Phase, now: u64) {
        if self.tick(now) { return; }
        self.terminate_in(code, phase, now);
    }
    pub fn cancel(&mut self, now: u64) { if !self.tick(now) { self.terminate(Code::Cancelled, now); } }
    pub fn revoke(&mut self, now: u64) { if !self.tick(now) { self.terminate(Code::Revoked, now); } }
    /// Jump the clock to whatever deadline applies and decide.
    pub fn reach_deadline(&mut self) -> u64 { let d = self.deadline(); self.tick(d); d }
}
