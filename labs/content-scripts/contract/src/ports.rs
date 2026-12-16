//! Work order 02: platform ports.
//!
//! Every port answers with a [`Fact`]: done, explicitly refused with a Q4 code, or
//! unknown (CDR-02). Fakes are *closed by default*: an operation without a scripted
//! answer is refused with `CAPABILITY_MISSING`, never treated as success. Every call
//! is counted, including refused ones, so tests can assert "zero extra writes".

use crate::errors::Code;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fact<T> {
    Done(T),
    Refused(Code),
    /// The effect may or may not have happened; never retried automatically.
    Unknown,
}

impl<T> Fact<T> {
    pub fn is_done(&self) -> bool { matches!(self, Fact::Done(_)) }
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Fact<U> {
        match self { Fact::Done(t) => Fact::Done(f(t)), Fact::Refused(c) => Fact::Refused(c), Fact::Unknown => Fact::Unknown }
    }
}

// ---- value types shared by ports -------------------------------------------------

/// Identity of an external selection source at wake time (I2). Fields are opaque
/// test tokens here; native adapters fill real handles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceIdentity {
    pub source: String,
    pub focus_epoch: u64,
    pub protected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMeta { pub reference: String, pub name: String, pub size: u64, pub mime: String, pub digest: String }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputPayload { Text(String), Files(Vec<FileMeta>), Image { reference: String, width: u64, height: u64, mime: String } }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRecord { pub id: u64, pub revision: u64, pub payload: InputPayload, pub no_auto_egress: bool, pub source: String }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitOutcome { NewRecord(u64), Reused(u64) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision { Allow, AllowRemember, Deny, Cancel, Answer(crate::json::Json) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt { pub reference: String }

// ---- port traits ------------------------------------------------------------------

pub trait Clock { fn now_ms(&self) -> u64; }

pub trait SelectionPort {
    /// Minimal identity / protection query; never reads content.
    fn probe_identity(&self, wake: &str) -> Fact<SourceIdentity>;
    /// Attempt to read the selected content (counted even if discarded).
    fn read(&self, wake: &str) -> Fact<InputPayload>;
    /// Publish the candidate summary to the main panel.
    fn publish_summary(&self, wake: &str, summary: &str) -> Fact<()>;
}

pub trait HistoryPort {
    fn find_same_value(&self, payload: &InputPayload) -> Fact<Option<u64>>;
    /// One transaction: store the original (or verify reuse) together with the start marker.
    fn commit_start(&self, run: &str, payload: &InputPayload, reuse: Option<u64>) -> Fact<CommitOutcome>;
    fn query_start_marker(&self, run: &str) -> Fact<bool>;
    fn read_card(&self, id: u64, revision: u64) -> Fact<HistoryRecord>;
}

pub trait TargetPort {
    fn clipboard_epoch(&self) -> Fact<u64>;
    /// Conditional write: succeeds only if the clipboard is still at `expected_epoch`
    /// and the adapter can bind that condition to the actual commit.
    fn conditional_copy(&self, expected_epoch: u64, text: &str) -> Fact<u64>;
    fn conditional_replace(&self, target: &str, expected_epoch: u64, text: &str) -> Fact<()>;
}

pub trait FilePort {
    fn verify(&self, file: &FileMeta) -> Fact<()>;
    fn save_new(&self, suggested_name: &str, bytes: &[u8]) -> Fact<String>;
}

pub trait ConsentPort {
    /// A user-facing trusted decision (grant, send preview, ask form, save dialog).
    fn decide(&self, request_id: &str, kind: &str) -> Fact<Decision>;
}

pub trait WindowPort {
    fn open(&self, role: &str, run: &str) -> Fact<String>;
    fn show(&self, window: &str) -> Fact<()>;
    fn hide(&self, window: &str) -> Fact<()>;
}

pub trait ServicePort {
    fn translate(&self, service: &str, text: &str, to: &str) -> Fact<String>;
    fn mail_send(&self, service: &str, payload_digest: &str) -> Fact<Receipt>;
}

// ---- fakes ------------------------------------------------------------------------

#[derive(Default)]
pub struct FakeClock { now: Cell<u64> }
impl FakeClock {
    pub fn new(start_ms: u64) -> Self { FakeClock { now: Cell::new(start_ms) } }
    pub fn advance(&self, ms: u64) { self.now.set(self.now.get() + ms) }
    pub fn set(&self, ms: u64) { assert!(ms >= self.now.get(), "monotonic clock cannot go back"); self.now.set(ms) }
}
impl Clock for FakeClock { fn now_ms(&self) -> u64 { self.now.get() } }

/// Per-operation counters and scripted answers. Unscripted operations are refused.
#[derive(Default)]
pub struct Script {
    counts: RefCell<BTreeMap<&'static str, u64>>,
    answers: RefCell<BTreeMap<&'static str, VecDeque<Box<dyn std::any::Any>>>>,
    sticky: RefCell<BTreeMap<&'static str, Box<dyn Fn() -> Box<dyn std::any::Any>>>>,
}

impl Script {
    pub fn count(&self, op: &str) -> u64 { self.counts.borrow().get(op).copied().unwrap_or(0) }
    pub fn counts(&self) -> BTreeMap<&'static str, u64> { self.counts.borrow().clone() }
    /// Queue one answer for `op`.
    pub fn push<T: 'static>(&self, op: &'static str, fact: Fact<T>) {
        self.answers.borrow_mut().entry(op).or_default().push_back(Box::new(fact));
    }
    /// Answer every call to `op` the same way (after queued answers run out).
    pub fn always<T: Clone + 'static>(&self, op: &'static str, fact: Fact<T>) {
        self.sticky.borrow_mut().insert(op, Box::new(move || Box::new(fact.clone())));
    }
    pub fn call<T: 'static>(&self, op: &'static str) -> Fact<T> {
        *self.counts.borrow_mut().entry(op).or_insert(0) += 1;
        if let Some(q) = self.answers.borrow_mut().get_mut(op) {
            if let Some(b) = q.pop_front() {
                return *b.downcast::<Fact<T>>().expect("scripted answer has wrong type");
            }
        }
        if let Some(f) = self.sticky.borrow().get(op) {
            return *f().downcast::<Fact<T>>().expect("sticky answer has wrong type");
        }
        Fact::Refused(Code::CapabilityMissing)
    }
}

/// A fake platform implementing every port on top of one [`Script`].
#[derive(Default)]
pub struct FakePlatform { pub script: Script }

impl SelectionPort for FakePlatform {
    fn probe_identity(&self, _w: &str) -> Fact<SourceIdentity> { self.script.call("selection.probe") }
    fn read(&self, _w: &str) -> Fact<InputPayload> { self.script.call("selection.read") }
    fn publish_summary(&self, _w: &str, _s: &str) -> Fact<()> { self.script.call("selection.publish") }
}
impl HistoryPort for FakePlatform {
    fn find_same_value(&self, _p: &InputPayload) -> Fact<Option<u64>> { self.script.call("history.findSame") }
    fn commit_start(&self, _r: &str, _p: &InputPayload, _u: Option<u64>) -> Fact<CommitOutcome> { self.script.call("history.commitStart") }
    fn query_start_marker(&self, _r: &str) -> Fact<bool> { self.script.call("history.queryMarker") }
    fn read_card(&self, _i: u64, _v: u64) -> Fact<HistoryRecord> { self.script.call("history.readCard") }
}
impl TargetPort for FakePlatform {
    fn clipboard_epoch(&self) -> Fact<u64> { self.script.call("target.epoch") }
    fn conditional_copy(&self, _e: u64, _t: &str) -> Fact<u64> { self.script.call("target.copy") }
    fn conditional_replace(&self, _g: &str, _e: u64, _t: &str) -> Fact<()> { self.script.call("target.replace") }
}
impl FilePort for FakePlatform {
    fn verify(&self, _f: &FileMeta) -> Fact<()> { self.script.call("file.verify") }
    fn save_new(&self, _n: &str, _b: &[u8]) -> Fact<String> { self.script.call("file.saveNew") }
}
impl ConsentPort for FakePlatform {
    fn decide(&self, _r: &str, _k: &str) -> Fact<Decision> { self.script.call("consent.decide") }
}
impl WindowPort for FakePlatform {
    fn open(&self, _r: &str, _u: &str) -> Fact<String> { self.script.call("window.open") }
    fn show(&self, _w: &str) -> Fact<()> { self.script.call("window.show") }
    fn hide(&self, _w: &str) -> Fact<()> { self.script.call("window.hide") }
}
impl ServicePort for FakePlatform {
    fn translate(&self, _s: &str, _t: &str, _to: &str) -> Fact<String> { self.script.call("service.translate") }
    fn mail_send(&self, _s: &str, _d: &str) -> Fact<Receipt> { self.script.call("service.mailSend") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unscripted_calls_are_refused_and_counted() {
        let p = FakePlatform::default();
        assert_eq!(p.conditional_copy(17, "x"), Fact::Refused(Code::CapabilityMissing));
        assert_eq!(p.read("w1"), Fact::Refused(Code::CapabilityMissing));
        assert_eq!(p.mail_send("mail.demo", "d"), Fact::Refused(Code::CapabilityMissing));
        assert_eq!(p.script.count("target.copy"), 1);
        assert_eq!(p.script.count("selection.read"), 1);
        assert_eq!(p.script.count("service.mailSend"), 1);
        assert_eq!(p.script.count("target.replace"), 0);
    }

    #[test]
    fn scripted_answers_then_sticky_then_refuse() {
        let p = FakePlatform::default();
        p.script.push("target.epoch", Fact::Done(17u64));
        p.script.push("target.epoch", Fact::<u64>::Unknown);
        assert_eq!(p.clipboard_epoch(), Fact::Done(17));
        assert_eq!(p.clipboard_epoch(), Fact::Unknown);
        assert_eq!(p.clipboard_epoch(), Fact::Refused(Code::CapabilityMissing));
        p.script.always("target.epoch", Fact::Done(18u64));
        assert_eq!(p.clipboard_epoch(), Fact::Done(18));
        assert_eq!(p.clipboard_epoch(), Fact::Done(18));
        assert_eq!(p.script.count("target.epoch"), 5);
    }

    #[test]
    fn fake_clock_is_monotonic() {
        let c = FakeClock::new(0);
        c.advance(120_000);
        assert_eq!(c.now_ms(), 120_000);
        let r = std::panic::catch_unwind(|| { let c = FakeClock::new(5); c.set(4); });
        assert!(r.is_err());
    }
}
