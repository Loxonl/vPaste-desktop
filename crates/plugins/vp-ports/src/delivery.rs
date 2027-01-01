use super::*;
use std::sync::{Arc, Weak};
use vp_contract::{FaultCode, Phase};

pub fn delivery_fault(code: FaultCode, effect: Effect) -> Fault {
    Fault {
        code,
        phase: Phase::Deliver,
        effect,
        subcode: None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClipEpoch {
    Windows(u32),
    Mac(i64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CandidateKey {
    pub id: u128,
    pub run: u128,
    pub revision: u64,
    pub input_rev: u64,
    pub grant_epoch: i64,
}

/// Validated host output only. DIBV5 retains alpha; only PNG is exported.
pub enum OutputData {
    Text(String),
    Image { png: Vec<u8>, dib_v5: Vec<u8> },
}
pub type BlobRef = Arc<OutputData>;
pub type PreparedFormats = BlobRef;
pub enum Mime {
    Utf8,
    Png,
}
impl OutputData {
    pub fn mime(&self) -> Mime {
        match self {
            Self::Text(_) => Mime::Utf8,
            Self::Image { .. } => Mime::Png,
        }
    }
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(s) => s.as_bytes(),
            Self::Image { png, .. } => png,
        }
    }
}

/// Opaque native selection identity, never a path from plugin code.
pub struct SaveTarget(pub u64);
#[derive(Debug)]
pub struct WriteReport;
pub struct HistoryReceipt;
pub struct DeliveryId(pub WriteOnce);
pub trait SaveBackend {
    /// Deduplicate by immutable candidate identity across explicit re-copies.
    fn record_once(
        &self,
        key: CandidateKey,
        data: &OutputData,
        deadline: Instant,
    ) -> Result<HistoryReceipt>;
    async fn select_save(&self, kind: Mime, deadline: Instant) -> Result<SaveTarget>;
    /// Stage and verify beside the selected target. Recheck identity and publish
    /// without replacement, rejecting changes, expiration and partial writes.
    fn save_new(&self, target: SaveTarget, bytes: &[u8], deadline: Instant) -> Result<WriteReport>;
}

pub struct OutputGate(Arc<()>);
#[derive(Clone)]
pub struct WriteIssuer(Arc<()>);
pub struct NativeResultBar(Arc<()>);
pub struct NativeCopyConfirmation {
    scope: Arc<()>,
    key: CandidateKey,
    epoch: ClipEpoch,
}

impl NativeResultBar {
    /// Called synchronously from the trusted native replacement-confirmation click.
    pub fn copy_click(
        &self,
        port: &impl OutputPort,
        key: CandidateKey,
    ) -> Result<NativeCopyConfirmation> {
        if !Arc::ptr_eq(&self.0, &port.gate().0) {
            return Err(denied());
        }
        Ok(NativeCopyConfirmation {
            scope: self.0.clone(),
            key,
            epoch: port.clipboard_epoch()?,
        })
    }
}
impl NativeCopyConfirmation {
    pub fn baseline(&self, key: CandidateKey) -> Result<ClipEpoch> {
        if self.key != key {
            return Err(denied());
        }
        Ok(self.epoch)
    }
}

#[derive(PartialEq, Eq)]
pub enum Destination {
    Copy(ClipEpoch, bool),
    Save(u64),
    History,
}
pub struct WriteOnce {
    scope: Arc<()>,
    key: CandidateKey,
    target: Destination,
    data: Weak<OutputData>,
    expires: Instant,
    check: Box<dyn FnOnce() -> Result<()>>,
}
fn denied() -> Fault {
    delivery_fault(FaultCode::Denied, Effect::None)
}

impl WriteIssuer {
    pub fn belongs_to(&self, gate: &OutputGate) -> bool {
        Arc::ptr_eq(&self.0, &gate.0)
    }

    pub fn issue(
        &self,
        key: CandidateKey,
        target: Destination,
        data: &BlobRef,
        expires: Instant,
        check: impl FnOnce() -> Result<()> + 'static,
    ) -> WriteOnce {
        WriteOnce {
            scope: self.0.clone(),
            key,
            target,
            data: Arc::downgrade(data),
            expires,
            check: Box::new(check),
        }
    }
}
impl OutputGate {
    pub fn history(
        &self,
        backend: &impl SaveBackend,
        id: DeliveryId,
        blob: BlobRef,
        deadline: Instant,
    ) -> Result<HistoryReceipt> {
        let key = id.0.key;
        self.consume(id.0, &blob, Destination::History, deadline, None)?;
        backend.record_once(key, &blob, deadline)
    }
    pub fn save(
        &self,
        backend: &impl SaveBackend,
        once: WriteOnce,
        to: SaveTarget,
        blob: BlobRef,
        deadline: Instant,
    ) -> Result<WriteReport> {
        self.consume(once, &blob, Destination::Save(to.0), deadline, None)?;
        backend.save_new(to, blob.bytes(), deadline)
    }
    /// Composition root separates the adapter, host issuer and trusted native bar.
    pub fn bind() -> (Self, WriteIssuer, NativeResultBar) {
        let scope = Arc::new(());
        (
            Self(scope.clone()),
            WriteIssuer(scope.clone()),
            NativeResultBar(scope),
        )
    }
    /// Consume immediately before destructive work, inside the platform guard.
    pub fn consume(
        &self,
        once: WriteOnce,
        data: &BlobRef,
        target: Destination,
        deadline: Instant,
        click: Option<&NativeCopyConfirmation>,
    ) -> Result<()> {
        if !Arc::ptr_eq(&once.scope, &self.0)
            || once.target != target
            || !once.data.ptr_eq(&Arc::downgrade(data))
            || deadline != once.expires
        {
            return Err(denied());
        }
        match (target, click) {
            (Destination::Copy(epoch, true), Some(proof))
                if Arc::ptr_eq(&self.0, &proof.scope)
                    && proof.key == once.key
                    && proof.epoch == epoch => {}
            (Destination::Copy(_, false) | Destination::Save(_) | Destination::History, None) => {}
            _ => return Err(denied()),
        }
        if Instant::now() >= deadline {
            return Err(delivery_fault(FaultCode::Timeout, Effect::None));
        }
        (once.check)()
    }
}

#[test]
fn explicit_copy_supplies_the_required_native_proof() {
    let click = NativeCopyConfirmation {
        scope: Arc::new(()),
        key: CandidateKey {
            id: 1,
            run: 2,
            revision: 3,
            input_rev: 4,
            grant_epoch: 5,
        },
        epoch: ClipEpoch::Mac(2),
    };
    assert!(NativeCopyConfirmation::authorize(CopyConfirmation::Explicit(click)).is_ok());
}
