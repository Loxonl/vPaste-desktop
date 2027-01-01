#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use vp_contract::{AccessMode, Effect, Fault, FaultCode};
use vp_policy::{OnRevoke, Policy};
use vp_ports::*;

pub const CANDIDATE_TTL: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Checking,
    Held,
    Written,
    WrittenHistoryFailed,
    Saved,
    Purged,
}
pub struct Outputs {
    pub copy: bool,
    pub save: bool,
    pub history: bool,
}

struct Slot {
    data: Option<BlobRef>,
    state: State,
    attempt: u64,
}
struct Session {
    slot: Mutex<Slot>,
    key: CandidateKey,
    expires: Instant,
    policy: Arc<Policy>,
    stop: mpsc::Sender<()>,
}
pub struct Candidate {
    session: Arc<Session>,
    outputs: Outputs,
    baseline: Option<ClipEpoch>,
    issuer: WriteIssuer,
}
fn fault(code: FaultCode) -> Fault {
    delivery_fault(code, Effect::None)
}

impl OnRevoke for Session {
    fn revoke(&self) {
        let mut slot = self.slot.lock().unwrap();
        slot.data = None;
        slot.state = State::Purged;
        let _ = self.stop.send(());
    }
}
impl Session {
    fn check_at(&self, slot: &Slot, now: Instant) -> Result<AccessMode> {
        if now >= self.expires {
            return Err(fault(FaultCode::Timeout));
        }
        if slot.data.is_none() {
            return Err(fault(FaultCode::Revoked));
        }
        self.policy.current(self.key.grant_epoch)
    }
}
impl Drop for Candidate {
    fn drop(&mut self) {
        self.close()
    }
}

impl Candidate {
    /// The visible result session owns this handle independently of worker lifetime.
    /// Supply a wake baseline only when source and focus authorize automatic copy.
    pub fn open(
        key: CandidateKey,
        data: OutputData,
        outputs: Outputs,
        baseline: Option<ClipEpoch>,
        issuer: WriteIssuer,
        policy: Arc<Policy>,
    ) -> Result<Self> {
        Self::until(
            key,
            data,
            outputs,
            baseline,
            issuer,
            policy,
            Instant::now() + CANDIDATE_TTL,
        )
    }

    fn until(
        key: CandidateKey,
        data: OutputData,
        outputs: Outputs,
        baseline: Option<ClipEpoch>,
        issuer: WriteIssuer,
        policy: Arc<Policy>,
        expires: Instant,
    ) -> Result<Self> {
        policy.current(key.grant_epoch)?;
        let (stop, wake) = mpsc::channel();
        let session = Arc::new(Session {
            slot: Mutex::new(Slot {
                data: Some(Arc::new(data)),
                state: State::Ready,
                attempt: 0,
            }),
            key,
            expires,
            policy,
            stop,
        });
        let weak = Arc::downgrade(&session);
        session.policy.observe(key.grant_epoch, weak.clone())?;
        std::thread::Builder::new()
            .name("candidate-expiry".into())
            .spawn(move || {
                if matches!(
                    wake.recv_timeout(expires.saturating_duration_since(Instant::now())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    if let Some(s) = weak.upgrade() {
                        s.revoke()
                    }
                }
            })
            .map_err(|_| fault(FaultCode::Limit))?;
        Ok(Self {
            session,
            outputs,
            baseline,
            issuer,
        })
    }
    pub fn expires(&self) -> Instant {
        self.session.expires
    }
    pub fn state(&self) -> State {
        self.session.slot.lock().unwrap().state
    }
    /// Also called on source invalidation, discard or independent window close.
    pub fn close(&self) {
        self.session.revoke()
    }

    fn begin(&self, automatic: bool) -> Result<Attempt<'_>> {
        let mut slot = self.session.slot.lock().unwrap();
        let mode = self.session.check_at(&slot, Instant::now())?;
        if slot.state == State::Checking || (automatic && slot.state != State::Ready) {
            return Err(fault(FaultCode::Conflict));
        }
        slot.attempt = slot.attempt.checked_add(1).ok_or(fault(FaultCode::Limit))?;
        slot.state = State::Checking;
        Ok(Attempt {
            candidate: self,
            mode,
            completion: State::Held,
        })
    }
    pub async fn copy<P: OutputPort>(
        &self,
        port: &P,
        request: CopyConfirmation,
    ) -> Result<ClipboardOutcome> {
        let automatic = matches!(request, CopyConfirmation::Unattended);
        let mut attempt = self.begin(automatic)?;
        if !self.outputs.copy || !self.issuer.belongs_to(port.gate()) {
            return Err(fault(FaultCode::Denied));
        }
        let expected = match &request {
            CopyConfirmation::Explicit(click) => click.baseline(self.session.key)?,
            CopyConfirmation::Unattended
                if attempt.mode == AccessMode::EphemeralLocal || self.baseline.is_none() =>
            {
                return Ok(ClipboardOutcome::ConfirmationRequired)
            }
            CopyConfirmation::Unattended => self.baseline.unwrap(),
        };
        let proof = match P::Authorization::authorize(request) {
            Ok(p) => p,
            Err(outcome) => return Ok(outcome),
        };
        let (once, data) = attempt.issue(Destination::Copy(expected, !automatic))?;
        let outcome = port
            .compare_write(once, proof, expected, data, self.expires())
            .await?;
        if outcome == ClipboardOutcome::Written {
            attempt.completion = State::Written;
            if self.outputs.history && attempt.mode == AccessMode::Durable {
                // History has its own grant. Failure cannot undo the clipboard write.
                attempt.completion = State::WrittenHistoryFailed;
                if let Ok((ticket, blob)) = attempt.issue(Destination::History) {
                    if port
                        .history_once(DeliveryId(ticket), blob, self.expires())
                        .await
                        .is_ok()
                    {
                        attempt.completion = State::Written;
                    }
                }
            }
        }
        Ok(outcome)
    }
    pub async fn save_as(&self, port: &impl OutputPort) -> Result<WriteReport> {
        let mut attempt = self.begin(false)?;
        if attempt.mode != AccessMode::Durable
            || !self.outputs.save
            || !self.issuer.belongs_to(port.gate())
        {
            return Err(fault(FaultCode::Denied));
        }
        let kind = self
            .session
            .slot
            .lock()
            .unwrap()
            .data
            .as_ref()
            .ok_or(fault(FaultCode::Revoked))?
            .mime();
        let to = port.select_save(kind, self.expires()).await?;
        let (once, data) = attempt.issue(Destination::Save(to.0))?;
        let report = port.save(once, to, data, self.expires()).await?;
        attempt.completion = State::Saved;
        Ok(report)
    }
}

/// Dropping a pending future releases just the attempt. No automatic retry.
struct Attempt<'a> {
    candidate: &'a Candidate,
    mode: AccessMode,
    completion: State,
}
impl Attempt<'_> {
    fn issue(&self, target: Destination) -> Result<(WriteOnce, BlobRef)> {
        let session = &self.candidate.session;
        let slot = session.slot.lock().unwrap();
        session.check_at(&slot, Instant::now())?;
        let data = slot.data.as_ref().unwrap().clone();
        let attempt = slot.attempt;
        let live = session.clone();
        let once =
            self.candidate
                .issuer
                .issue(session.key, target, &data, session.expires, move || {
                    let slot = live.slot.lock().unwrap();
                    live.check_at(&slot, Instant::now())?;
                    if slot.state != State::Checking || slot.attempt != attempt {
                        return Err(fault(FaultCode::Stale));
                    }
                    Ok(())
                });
        Ok((once, data))
    }
}
impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        let mut slot = self.candidate.session.slot.lock().unwrap();
        if slot.state == State::Checking {
            slot.state = self.completion
        }
    }
}
