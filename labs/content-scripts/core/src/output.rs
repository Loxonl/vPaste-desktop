//! Work order 24: output delivery (I4 write-back arbitration, C5 save arbitration).
//!
//! Everything here runs in the deliver phase, after a valid result. Two independent
//! versions are watched: the clipboard epoch (any change, even to identical text, is a
//! conflict) and the target binding (process instance, window, document, control, range,
//! original text, user switch generation). When either cannot be proven unchanged the host
//! keeps the result in its own window and never writes. Nothing here retries an unknown.
//!
//! The clipboard and targets below are synthetic stand-ins for platform adapters. They
//! model *what the host must be able to prove*; whether Windows or macOS can actually
//! prove it is a platform question recorded as a gap, not something these tests show.

use cs_contract::errors::{Code, Phase, WireError};

use crate::input::Origin;
use crate::run::{Eff, Handover, USER_WAIT_MS};

// ---------------------------------------------------------------- declared output (I4 pre-run)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output { CopyText, ReplaceText, Panel, SaveFile, MailReceipt }

/// What the user sees before starting. `needs_accept` means the only possible destination
/// differs from the declared one and the user must accept it before the run may start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Announce { pub text: &'static str, pub needs_accept: bool }

pub fn announce(output: Output, origin: Origin) -> Announce {
    match (output, origin) {
        (Output::ReplaceText, Origin::Selection) => Announce { text: "替换原选区，无法确认时在独立窗口显示", needs_accept: false },
        (Output::ReplaceText, _) => Announce { text: "没有可替换的原选区，只能在独立窗口显示结果", needs_accept: true },
        (Output::CopyText, _) => Announce { text: "复制到剪贴板，无法确认时在独立窗口显示", needs_accept: false },
        (Output::Panel, _) => Announce { text: "在独立窗口显示结果", needs_accept: false },
        (Output::SaveFile, _) => Announce { text: "由你选择新位置另存，不覆盖原件", needs_accept: false },
        (Output::MailReceipt, _) => Announce { text: "每封邮件确认后才发送，显示回执", needs_accept: false },
    }
}

// ---------------------------------------------------------------- synthetic clipboard

/// Who made a write, for the self-write filter. One value per host operation.
pub type OpId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit { Done(u64), Conflict, Unknown }

/// A clipboard whose epoch moves on every write, including a write of identical text.
#[derive(Clone, Debug)]
pub struct Clipboard {
    pub epoch: u64,
    pub text: String,
    /// Platform can make the write conditional on the epoch inside an exclusive section.
    pub conditional: bool,
    /// The host can reliably attach an ownership mark to its own write.
    pub reliable_mark: bool,
    /// Fault: the next conditional write cannot tell whether it landed (it did land).
    pub next_commit_unknown: bool,
    /// Another writer holds the shared queue right now.
    pub competing_write: bool,
    proven: Vec<(u64, OpId)>,
    pub unverified: Vec<(OpId, String)>,
    seen: u64,
    /// What the ordinary listener recorded (history), in order.
    pub recorded: Vec<String>,
}

impl Clipboard {
    pub fn new(epoch: u64, text: &str) -> Self {
        Clipboard { epoch, text: text.into(), conditional: true, reliable_mark: true, next_commit_unknown: false,
            competing_write: false, proven: Vec::new(), unverified: Vec::new(), seen: epoch, recorded: Vec::new() }
    }
    /// The user (or any other app) copies. Same text still moves the epoch.
    pub fn user_copy(&mut self, text: &str) { self.epoch += 1; self.text = text.into(); }

    /// Host write, only if the epoch is still `expected`. The ownership mark is published
    /// together with the new epoch, in the same protected section, or the write is refused.
    fn write_if(&mut self, expected: u64, text: &str, op: OpId) -> Commit {
        if !self.conditional || !self.reliable_mark || self.competing_write || self.epoch != expected { return Commit::Conflict; }
        self.epoch += 1;
        self.text = text.into();
        if self.next_commit_unknown {
            self.next_commit_unknown = false;
            // Evidence kept for checking later; the epoch is not claimed as ours.
            self.unverified.push((op, text.into()));
            return Commit::Unknown;
        }
        self.proven.push((self.epoch, op));
        Commit::Done(self.epoch)
    }

    /// One listener poll. Only a write proven to be the host's own is skipped; a stable new
    /// copy is handled once even if its text equals the host's. Transients between two
    /// polls are not promised.
    pub fn poll(&mut self) {
        if self.epoch == self.seen { return; }
        self.seen = self.epoch;
        if !self.proven.iter().any(|(e, _)| *e == self.epoch) { self.recorded.push(self.text.clone()); }
    }
}

// ---------------------------------------------------------------- synthetic edit target

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub process: u64,
    pub window: u64,
    pub document: u64,
    pub control: u64,
    pub range: (usize, usize),
    pub text: String,
    /// The user's switch generation: leaving and coming back moves it.
    pub switch_gen: u64,
    /// The adapter can bind all of the above to the actual edit commit.
    pub conditional_edit: bool,
    /// The only thing the adapter can do is send keystrokes blindly.
    pub blind_keys_only: bool,
    pub readable: bool,
}

// ---------------------------------------------------------------- write-back plan and decision

/// Fixed when the run starts (I4 + I2.1).
#[derive(Clone, Debug)]
pub struct Plan {
    pub output: Output,
    pub temporary: bool,
    pub origin: Origin,
    pub clipboard_epoch: u64,
    pub policy_revision: u64,
    /// Snapshot of the target for replaceText; None when there is no original selection.
    pub target: Option<Target>,
    pub registered_ms: u64,
}

/// Host facts at delivery time other than the clipboard and the target.
#[derive(Clone, Debug)]
pub struct Facts {
    pub policy_revision: u64,
    pub paused: bool,
    /// The user typed, clicked or otherwise acted in the target since the start.
    pub user_acted: bool,
    /// Focus/clipboard events were missed, so the history between start and now is unknown.
    pub events_missed: bool,
    pub now_ms: u64,
}

/// Longest time between registration and the conditional write before the target counts
/// as unknown. Provisional engineering value, not a product decision.
pub const MAX_WRITE_WAIT_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Temporary, Empty, Declared, ClipboardChanged, TargetChanged, UserActed, CompetingWrite,
    NoConditionalWrite, NoReliableMark, BlindKeysOnly, Unreadable, NoSelection, TooLate, EventsMissed,
    /// P17-05: the write-back's intent could not be made durable, so nothing was written and
    /// the result stays in the window (C5: a constrained action never runs unrecorded).
    RecordFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivered {
    Copied { epoch: u64 },
    Replaced,
    /// Kept in the result window. `note` is the success note shown, never a JS error.
    Panel { hold: Option<Hold>, note: Option<&'static str> },
    /// The write may have landed; evidence kept, nothing rewritten, nothing else skipped.
    Unknown,
    /// Policy changed before the write: no write-back at all.
    Revoked,
}

impl Delivered {
    pub fn delivery(&self) -> &'static str {
        match self { Delivered::Copied { .. } => "copied", Delivered::Replaced => "replaced", Delivered::Panel { .. } | Delivered::Unknown => "panel", Delivered::Revoked => "none" }
    }
    pub fn end(&self) -> Result<(), WireError> {
        match self { Delivered::Revoked => Err(WireError::new(Code::Revoked, Phase::Deliver)), _ => Ok(()) }
    }
    /// automaticWrites column: 1, 0, or null when it cannot be decided.
    pub fn automatic_writes(&self) -> Option<u32> {
        match self { Delivered::Copied { .. } | Delivered::Replaced => Some(1), Delivered::Unknown => None, _ => Some(0) }
    }
    /// The write-back row, if one was attempted.
    pub fn effect(&self) -> Option<Eff> {
        match self { Delivered::Copied { .. } | Delivered::Replaced => Some(Eff::Accepted), Delivered::Unknown => Some(Eff::Unknown), _ => None }
    }
}

fn panel(hold: Hold) -> Delivered {
    let note = match hold {
        Hold::ClipboardChanged | Hold::TargetChanged | Hold::UserActed | Hold::CompetingWrite | Hold::TooLate | Hold::EventsMissed => Some("TARGET_CHANGED"),
        _ => None,
    };
    Delivered::Panel { hold: Some(hold), note }
}

/// Deliver a valid text result. `text` is what the script returned for the declared output.
pub fn deliver_text(plan: &Plan, text: &str, op: OpId, facts: &Facts, clip: &mut Clipboard, target: Option<&mut Target>) -> Delivered {
    deliver_text_gated(plan, text, op, facts, clip, target, &mut || true)
}

/// P17-05: as [`deliver_text`], with `intent` asked right before the one write (after every
/// hold check). false: nothing is written and the result stays in the window.
pub fn deliver_text_gated(plan: &Plan, text: &str, op: OpId, facts: &Facts, clip: &mut Clipboard, target: Option<&mut Target>, intent: &mut dyn FnMut() -> bool) -> Delivered {
    // A pause or policy change *after* the start revokes write-back. A temporary run was
    // started under the pause on purpose and keeps its window.
    if facts.policy_revision != plan.policy_revision || (facts.paused && !plan.temporary) { return Delivered::Revoked; }
    match plan.output {
        Output::Panel | Output::SaveFile | Output::MailReceipt => return Delivered::Panel { hold: None, note: None },
        Output::CopyText | Output::ReplaceText => {}
    }
    if plan.temporary { return panel(Hold::Temporary); }
    if text.is_empty() { return panel(Hold::Empty); }
    if facts.events_missed { return panel(Hold::EventsMissed); }
    if facts.now_ms.saturating_sub(plan.registered_ms) > MAX_WRITE_WAIT_MS { return panel(Hold::TooLate); }
    if facts.user_acted { return panel(Hold::UserActed); }
    match plan.output {
        Output::CopyText => {
            if clip.epoch != plan.clipboard_epoch { return panel(Hold::ClipboardChanged); }
            if clip.competing_write { return panel(Hold::CompetingWrite); }
            if !clip.conditional { return panel(Hold::NoConditionalWrite); }
            if !clip.reliable_mark { return panel(Hold::NoReliableMark); }
            if !intent() { return panel(Hold::RecordFailed); }
            match clip.write_if(plan.clipboard_epoch, text, op) {
                Commit::Done(epoch) => Delivered::Copied { epoch },
                Commit::Conflict => panel(Hold::ClipboardChanged),
                Commit::Unknown => Delivered::Unknown,
            }
        }
        Output::ReplaceText => {
            let (Some(want), Some(t)) = (plan.target.as_ref(), target) else { return panel(Hold::NoSelection) };
            if plan.origin != Origin::Selection { return panel(Hold::NoSelection); }
            if !t.readable { return panel(Hold::Unreadable); }
            if t.blind_keys_only || !t.conditional_edit { return panel(Hold::BlindKeysOnly); }
            // The current clipboard is part of the binding too (I4 table).
            if clip.epoch != plan.clipboard_epoch { return panel(Hold::ClipboardChanged); }
            let same = t.process == want.process && t.window == want.window && t.document == want.document
                && t.control == want.control && t.range == want.range && t.text == want.text && t.switch_gen == want.switch_gen;
            if !same { return panel(Hold::TargetChanged); }
            let (a, b) = t.range;
            let (Some(head), Some(tail)) = (t.text.get(..a), t.text.get(b..)) else { return panel(Hold::Unreadable) };
            if !intent() { return panel(Hold::RecordFailed); }
            t.text = format!("{head}{text}{tail}");
            t.range = (a, a + text.len());
            Delivered::Replaced
        }
        _ => unreachable!(),
    }
}

// ---------------------------------------------------------------- explicit copy (new intent)

/// The user pressed "copy" in the result window and accepted the overwrite warning.
/// The current epoch is captured now; nothing from the original target or grant carries over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent { pub text: String, pub epoch: u64, pub op: OpId }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Explicit { Written { epoch: u64 }, Reconfirm { now: u64 }, Manual }

pub fn explicit_confirm(text: &str, op: OpId, clip: &Clipboard) -> Intent { Intent { text: text.into(), epoch: clip.epoch, op } }

/// Run the queued explicit copy. If the epoch moved after confirmation, even to identical
/// text, keep the new clipboard and the result and ask again. Without a reliable conditional
/// write or ownership mark, leave the text selectable for manual copying.
pub fn explicit_commit(intent: &Intent, clip: &mut Clipboard) -> Explicit {
    if !clip.conditional || !clip.reliable_mark { return Explicit::Manual; }
    if clip.epoch != intent.epoch { return Explicit::Reconfirm { now: clip.epoch }; }
    match clip.write_if(intent.epoch, &intent.text, intent.op) {
        Commit::Done(epoch) => Explicit::Written { epoch },
        Commit::Conflict => Explicit::Reconfirm { now: clip.epoch },
        Commit::Unknown => Explicit::Manual,
    }
}

// ---------------------------------------------------------------- save arbitration (C5)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage { Dialog, Chosen, Handed, Done }

/// The save action registered after a valid result. Its own deadline rules: while the
/// system dialog waits for the user, 120 s from registration with the run clock paused;
/// after handover only the run's remaining budget counts.
#[derive(Clone, Debug)]
pub struct Save {
    stage: Stage,
    registered_ms: u64,
    run_left_ms: u64,
    handed_ms: Option<u64>,
    lease: bool,
    input_replaced: bool,
    pub end: Option<Result<(), WireError>>,
    pub delivery: &'static str,
    pub effect: Eff,
    /// [handoffs, visible files created]; None means it cannot be decided (must be checked).
    pub handoffs: Option<u32>,
    pub files: Option<u32>,
    /// Whether the result store offers "choose a location again".
    pub reclaim: bool,
    pub ignored: u32,
    /// Times the chosen name already existed and the user was sent back to the dialog.
    pub conflicts: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskFail { BeforeHandover, AfterHandover }

impl Save {
    pub fn register(now_ms: u64, run_left_ms: u64) -> Self {
        Save { stage: Stage::Dialog, registered_ms: now_ms, run_left_ms, handed_ms: None, lease: true, input_replaced: false,
            end: None, delivery: "none", effect: Eff::Prepared, handoffs: Some(0), files: Some(0), reclaim: false, ignored: 0, conflicts: 0 }
    }
    pub fn ended(&self) -> bool { self.end.is_some() }
    pub fn end_str(&self) -> String {
        match &self.end { None => "running".into(), Some(Ok(())) => "OK".into(), Some(Err(e)) => e.code.as_str().into() }
    }
    pub fn deadline(&self) -> u64 {
        match self.handed_ms { Some(h) => h + self.run_left_ms, None => self.registered_ms + USER_WAIT_MS }
    }
    fn tick(&mut self, now: u64) -> bool {
        if self.ended() { return true; }
        if now >= self.deadline() { self.stop(Code::Timeout); }
        self.ended()
    }
    fn finish(&mut self, end: Result<(), WireError>, delivery: &'static str) {
        self.end = Some(end);
        self.delivery = delivery;
        self.stage = Stage::Done;
    }
    /// Cancel, timeout or revoke: the first one decides, per the C5 table.
    fn stop(&mut self, code: Code) {
        if self.ended() { return; }
        let err = Err(WireError::new(code, Phase::Deliver));
        if self.stage == Stage::Handed {
            // Possibly on disk: show "check first", never offer to save again.
            self.effect = Eff::Unknown;
            self.files = None;
            self.reclaim = false;
            self.finish(err, "none");
        } else {
            self.effect = Eff::NotSubmitted;
            let reclaim = self.lease && code != Code::Revoked;
            self.reclaim = reclaim;
            self.finish(err, if reclaim { "panel" } else { "none" });
        }
    }

    /// The pickup lease lapsed (original, product, session or policy no longer allow it).
    /// After the end this only removes the pickup entry; the locked end and delivery stay.
    pub fn lease_lost(&mut self, now: u64) { let _ = self.tick(now); self.lease = false; self.reclaim = false; }
    /// A same-name, different-content object replaced the original while choosing.
    pub fn input_replaced(&mut self, now: u64) { if !self.tick(now) { self.input_replaced = true; } }
    /// The host's recheck of the original before handing over.
    pub fn recheck(&mut self, now: u64) -> bool {
        if self.tick(now) { self.ignored += 1; return false; }
        if self.input_replaced {
            self.effect = Eff::NotSubmitted;
            self.finish(Err(WireError::new(Code::InputChanged, Phase::Deliver)), "none");
            return false;
        }
        true
    }
    pub fn cancel_dialog(&mut self, now: u64) { self.cancel(now) }
    pub fn cancel(&mut self, now: u64) { if !self.tick(now) { self.stop(Code::Cancelled); } else { self.ignored += 1; } }
    pub fn revoke(&mut self, now: u64) { if !self.tick(now) { self.stop(Code::Revoked); } else { self.ignored += 1; } }
    pub fn reach_deadline(&mut self) -> u64 { let d = self.deadline(); self.tick(d); d }

    pub fn choose(&mut self, now: u64) { if !self.tick(now) && self.stage == Stage::Dialog { self.stage = Stage::Chosen; } else { self.ignored += 1; } }
    /// The chosen name already exists in the chosen folder (C5 "冲突重选"): back to the
    /// dialog before anything is handed over. The credential stays unconsumed and the
    /// dialog keeps its deadline from registration; nothing is ever overwritten.
    pub fn conflict(&mut self, now: u64) {
        if !self.tick(now) && self.stage == Stage::Chosen { self.stage = Stage::Dialog; self.conflicts += 1; } else { self.ignored += 1; }
    }

    /// Consume the delivery credential and hand the product to the save proxy.
    pub fn handover(&mut self, now: u64, h: Handover) {
        if self.tick(now) || self.stage != Stage::Chosen { self.ignored += 1; return; }
        if !self.recheck(now) { return; }
        match h {
            Handover::Taken => {
                self.stage = Stage::Handed;
                self.handed_ms = Some(now);
                self.handoffs = Some(1);
                self.effect = Eff::Pending;
            }
            Handover::NotTaken => {
                self.effect = Eff::NotSubmitted;
                self.finish(Err(WireError::new(Code::StoreFailed, Phase::Deliver)), "none");
            }
            Handover::ThrewAfterConsume => {
                // Not even the takeover can be proven and nothing decided earlier.
                self.effect = Eff::Unknown;
                self.handoffs = None;
                self.files = None;
                self.finish(Err(WireError::new(Code::EffectUnknown, Phase::Deliver)), "none");
            }
        }
    }
    /// The proxy confirmed the write; this wins if nothing decided before it.
    pub fn written(&mut self, now: u64) {
        if self.tick(now) || self.stage != Stage::Handed { self.ignored += 1; return; }
        self.effect = Eff::Accepted;
        self.files = Some(1);
        self.finish(Ok(()), "saved");
    }
    /// A disk failure proven to have written nothing, with no earlier terminal cause.
    pub fn disk_failed(&mut self, now: u64, when: DiskFail) {
        if self.tick(now) { self.ignored += 1; return; }
        match when {
            DiskFail::AfterHandover if self.stage == Stage::Handed => { self.effect = Eff::Failed; self.handoffs = Some(1); self.files = Some(0); }
            DiskFail::BeforeHandover if self.stage != Stage::Handed => { self.effect = Eff::NotSubmitted; self.handoffs = Some(0); self.files = Some(0); }
            _ => { self.ignored += 1; return; }
        }
        self.finish(Err(WireError::new(Code::StoreFailed, Phase::Deliver)), "none");
    }
    /// Trusted evidence for the same task, request and payload: only corrects the row.
    pub fn late_written(&mut self) {
        if self.effect == Eff::Unknown && self.handoffs == Some(1) { self.effect = Eff::Accepted; self.files = Some(1); } else { self.ignored += 1; }
    }
    /// Anything after the end (a late cancel after OK, say) changes nothing.
    pub fn late(&mut self) { self.ignored += 1; }

    /// Only the panel branch may be picked up again, and only as a brand-new operation
    /// with its own registration and recheck.
    pub fn reclaim(&self, now_ms: u64, run_left_ms: u64, lease_still_valid: bool) -> Option<Save> {
        (self.reclaim && self.delivery == "panel" && lease_still_valid).then(|| Save::register(now_ms, run_left_ms))
    }
}
