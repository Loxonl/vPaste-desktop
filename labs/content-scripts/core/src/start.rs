//! P4 F-12 (05-core C3 items 2–4, decision P4-2): the one shared start-commit step.
//!
//! Every platform host (Windows, macOS) drives the start commit through `commit_start`, so
//! "busy" means the same thing everywhere:
//!
//! - The commit section is short and never waits for the write lock. When the store reports
//!   that the lock is not immediately available, the attempt has written nothing; the
//!   coordinator leaves the section and waits **outside** the arbiter (the host's
//!   `wait_outside`), holding no lock and blocking no UI, so a pause, revocation or cancel can
//!   be arbitrated while it waits.
//! - Before every attempt, including the first, the host re-checks in arbiter order: policy
//!   generation (pause, exclusions), permissions, the original input and its format, the
//!   script version, executor state, the deadline and cancel. If a change won, nothing is
//!   saved, started or released.
//! - The wait is bounded by the start's own deadline (and by cancel): no endless retry. A
//!   deadline reached while still busy ends as TIMEOUT (phase prepare).
//! - At most one commit succeeds per runId; the store refuses a second marker for the same run.
//! - An attempt whose outcome is unknown is settled by looking up the start marker, never by
//!   committing again. Disk failures and other refusals keep their own codes.
//!
//! The coordinator owns no clock and no store: the host supplies both, which keeps the logic
//! the same on both platforms and testable with a controllable clock.

use cs_contract::errors::Code;

/// What one attempt at the commit section returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attempt<S> {
    /// Committed (or, for a temporary run, accepted in memory).
    Committed(S),
    /// The write lock was not immediately available; nothing was written.
    Busy,
    /// Refused before the commit point with nothing written (REVOKED, INPUT_CHANGED,
    /// STORE_FAILED, ...).
    Refused(Code),
    /// The commit threw and its outcome is not known.
    Unknown,
}

/// What the start marker says after an unknown commit (C3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker { Committed, NotCommitted, Unreadable }

/// The single result of the start step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartOutcome<S> {
    /// Committed once; the run may be released.
    Started(S),
    /// Not started and nothing written; end with this code in the prepare phase.
    NotStarted(Code),
    /// The commit outcome was unknown and the marker was then read. The caller ends the run
    /// as COMMIT_UNKNOWN and never releases it or commits again.
    Uncertain(Marker),
}

/// Why the coordinator waited, for the evidence table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wait { pub from: u64, pub until: u64 }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartReport<S> {
    pub outcome: StartOutcome<S>,
    /// The deadline the step ran to (fixed when it was first entered; retries never move it).
    pub deadline: u64,
    /// Commit sections entered.
    pub attempts: u32,
    /// Attempts that found the lock busy.
    pub busy: u32,
    /// Waits outside the arbiter, in order.
    pub waits: Vec<Wait>,
}

/// The platform host's side of the start step.
pub trait StartHost {
    type Started;
    /// The host's monotonic clock, in ms.
    fn now(&self) -> u64;
    /// Arbitrated re-check before entering the commit section: generation, permissions,
    /// original input and format, version, executor state and cancel. `Err` means a change
    /// was arbitrated first; its code ends the start with nothing written.
    fn recheck(&mut self) -> Result<(), Code>;
    /// The short commit section. Must not wait for the write lock.
    fn try_commit(&mut self) -> Attempt<Self::Started>;
    /// Look the start marker up after an unknown commit.
    fn check_marker(&mut self) -> Marker;
    /// Wait outside the arbiter until `until` (or earlier, if something was arbitrated).
    /// Holds no lock; pauses and cancels are arbitrated meanwhile.
    fn wait_outside(&mut self, until: u64);
}

/// First retry delay and the cap of the doubling back-off, in ms.
pub const RETRY_FIRST_MS: u64 = 20;
pub const RETRY_MAX_MS: u64 = 500;

/// Run the start step until it commits once, is refused, becomes uncertain or reaches
/// `deadline` (TIMEOUT). The cancel check is part of `recheck`.
pub fn commit_start<H: StartHost>(h: &mut H, deadline: u64) -> StartReport<H::Started> {
    let mut report = StartReport { outcome: StartOutcome::NotStarted(Code::Timeout), deadline, attempts: 0, busy: 0, waits: Vec::new() };
    let mut delay = RETRY_FIRST_MS;
    loop {
        // Arbiter order: a change that won first, or a deadline already passed, decides.
        if let Err(c) = h.recheck() { report.outcome = StartOutcome::NotStarted(c); return report; }
        if h.now() >= deadline { report.outcome = StartOutcome::NotStarted(Code::Timeout); return report; }
        report.attempts += 1;
        match h.try_commit() {
            Attempt::Committed(s) => { report.outcome = StartOutcome::Started(s); return report; }
            Attempt::Refused(c) => { report.outcome = StartOutcome::NotStarted(c); return report; }
            Attempt::Unknown => { report.outcome = StartOutcome::Uncertain(h.check_marker()); return report; }
            Attempt::Busy => {
                report.busy += 1;
                let from = h.now();
                let until = from.saturating_add(delay).min(deadline);
                report.waits.push(Wait { from, until });
                h.wait_outside(until);
                delay = (delay * 2).min(RETRY_MAX_MS);
            }
        }
    }
}

/// G-P4-1 (P7-01): the lab's cap on how long the start commit may wait for the write lock, in
/// ms. An experimental value, kept internal and injectable through [`StartBudget`]; the product
/// value waits for measurements on both platforms.
pub const START_WAIT_CAP_MS: u64 = 10_000;

/// How long the start step may take.
///
/// - The cap is counted on the host's monotonic clock from the moment the step is first
///   entered (the first re-check of the commit coordination), not from the wake: the time the
///   user spent at the source before choosing a script is not charged to it.
/// - An earlier deadline the run already has (for example the start's own window) wins.
/// - The deadline is fixed once, at entry. Busy retries never refresh it.
/// - The script's own run budget (runMs) is a separate ledger that starts after the commit;
///   the wait here is never charged to it, and it is never charged here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartBudget {
    pub cap_ms: u64,
    /// An absolute deadline on the same clock that already applies, if any.
    pub earlier: Option<u64>,
}
impl Default for StartBudget { fn default() -> Self { StartBudget { cap_ms: START_WAIT_CAP_MS, earlier: None } } }
impl StartBudget {
    /// The single deadline for a step entered at `entered`.
    pub fn deadline(&self, entered: u64) -> u64 {
        let cap = entered.saturating_add(self.cap_ms);
        self.earlier.map_or(cap, |d| d.min(cap))
    }
}

/// [`commit_start`] with the deadline fixed from `budget` at the moment of entry.
pub fn commit_start_within<H: StartHost>(h: &mut H, budget: StartBudget) -> StartReport<H::Started> {
    let deadline = budget.deadline(h.now());
    commit_start(h, deadline)
}
