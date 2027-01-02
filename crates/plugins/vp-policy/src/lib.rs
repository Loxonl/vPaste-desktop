#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex, Weak};
use vp_contract::{AccessMode, Effect, Fault, FaultCode, Phase};

#[derive(Clone, Copy)]
pub enum Protection {
    Clear,
    Password,
    Protected,
    Unknown,
}

/// Host observations only. Missing protection evidence must be Unknown.
#[derive(Clone, Copy)]
pub struct SourceFacts {
    pub protection: Protection,
    pub paused: bool,
    pub excluded: bool,
    pub temporary: bool,
}

impl SourceFacts {
    pub fn mode(self) -> AccessMode {
        if !matches!(self.protection, Protection::Clear) {
            AccessMode::Denied
        } else if self.paused || self.excluded || self.temporary {
            AccessMode::EphemeralLocal
        } else {
            AccessMode::Durable
        }
    }
}

struct Snapshot {
    mode: AccessMode,
    epoch: i64,
    listeners: Vec<Weak<dyn OnRevoke>>,
}

/// Active result sessions must release content even without another user action.
pub trait OnRevoke: Send + Sync {
    fn revoke(&self);
}

/// One host-owned policy per active source. Updates invalidate even a
/// durable-to-durable change so resuming cannot reactivate old permits.
pub struct Policy(Arc<Mutex<Snapshot>>);

pub struct DurableAccess {
    current: Arc<Mutex<Snapshot>>,
    epoch: i64,
}

fn refused(code: FaultCode) -> Fault {
    Fault {
        code,
        subcode: None,
        phase: Phase::Start,
        effect: Effect::None,
    }
}

impl Policy {
    pub fn new(facts: SourceFacts, epoch: i64) -> Self {
        Self(Arc::new(Mutex::new(Snapshot {
            mode: facts.mode(),
            epoch,
            listeners: Vec::new(),
        })))
    }

    pub fn update(&self, facts: SourceFacts) {
        // A poisoned snapshot or exhausted epoch can never grant access.
        if let Ok(mut snapshot) = self.0.lock() {
            if let Some(next) = snapshot.epoch.checked_add(1) {
                snapshot.epoch = next;
                snapshot.mode = facts.mode();
            } else {
                snapshot.mode = AccessMode::Denied;
            }
            let listeners = std::mem::take(&mut snapshot.listeners);
            drop(snapshot);
            for listener in listeners.into_iter().filter_map(|w| w.upgrade()) {
                listener.revoke();
            }
        }
    }

    pub fn observe(&self, epoch: i64, listener: Weak<dyn OnRevoke>) -> Result<(), Fault> {
        let mut snapshot = self.0.lock().map_err(|_| refused(FaultCode::Denied))?;
        if snapshot.epoch != epoch {
            return Err(refused(FaultCode::Revoked));
        }
        snapshot.listeners.retain(|w| w.strong_count() != 0);
        snapshot.listeners.push(listener);
        Ok(())
    }

    pub fn current(&self, epoch: i64) -> Result<AccessMode, Fault> {
        let s = self.0.lock().map_err(|_| refused(FaultCode::Denied))?;
        if s.epoch != epoch {
            return Err(refused(FaultCode::Revoked));
        }
        if s.mode == AccessMode::Denied {
            return Err(refused(FaultCode::Denied));
        }
        Ok(s.mode)
    }

    pub fn durable(&self) -> Result<DurableAccess, Fault> {
        let epoch = self.0.lock().map_err(|_| refused(FaultCode::Denied))?.epoch;
        let access = DurableAccess {
            current: Arc::clone(&self.0),
            epoch,
        };
        access.check()?;
        Ok(access)
    }
}

impl DurableAccess {
    /// Only one content destination is authorized. Callers cannot select a child.
    pub const CONTENT_CHILD: u32 = 0;

    /// The final check is the handoff linearization point with Policy::update.
    pub fn check(&self) -> Result<i64, Fault> {
        let snapshot = self
            .current
            .lock()
            .map_err(|_| refused(FaultCode::Denied))?;
        match snapshot.mode {
            AccessMode::Denied => Err(refused(FaultCode::Denied)),
            AccessMode::EphemeralLocal => Err(Fault::TEMPORARY),
            AccessMode::Durable if snapshot.epoch != self.epoch => Err(refused(FaultCode::Revoked)),
            AccessMode::Durable => Ok(self.epoch),
        }
    }
}
