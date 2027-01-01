//! Internal host interfaces. No production ticket issuer exists in this scaffold.
//!
//! A second submission fails even if the first future was dropped.
//! ```compile_fail,E0382
//! use vp_ports::{InputPort, ReadOnce};
//! fn replay(input: &impl InputPort, permit: ReadOnce, deadline: std::time::Instant) {
//!     drop(input.freeze(permit, deadline));
//!     drop(input.freeze(permit, deadline));
//! }
//! ```
//!
//! ```compile_fail
//! let forged = vp_ports::SendOnce { _private: () };
//! ```
#![forbid(unsafe_code)]
// Static dispatch allows thread-affine adapters without requiring Send futures.
#![allow(async_fn_in_trait)]

use std::time::Instant;
use vp_contract::{Effect, Fault};

pub type Result<T> = std::result::Result<T, Fault>;

// Keep system references opaque until their owning adapters define lifetimes.
macro_rules! opaque {
    ($($name:ident),+ $(,)?) => {
        $(pub struct $name { _private: () })+
    };
}

opaque!(ReadOnce, ResolveOnce, SendOnce, WriteOnce);
opaque!(Shortcut, EntryId, Registration, UserGesture, Wake);
opaque!(
    Protection,
    FrozenSource,
    PickerLease,
    HostOnlyRows,
    ConfirmedOrder,
    FrozenSet,
    RevisionSet,
    Facts
);
opaque!(
    ClipEpoch,
    PreparedFormats,
    WriteReport,
    Mime,
    SaveTarget,
    BlobRef,
    DeliveryId,
    HistoryReceipt
);
opaque!(WorkerKind, Limits, OwnedWorker, KillHandle, ExitProof);
opaque!(
    Pair,
    EngineStatus,
    EngineLease,
    FrozenText,
    Cancel,
    ResultRef
);
opaque!(
    CanonicalQuery,
    Resolution,
    PinnedPeer,
    SealedRequest,
    TransportReceipt
);
opaque!(CredentialScope, NativeSecret, SecretRef, SecretLease);
opaque!(
    ShellSpec,
    ViewInstance,
    FrozenPreview,
    NativeDecision,
    RenderFrame,
    CloseReason
);

pub trait TriggerPort {
    fn register(&self, binding: Shortcut, target: EntryId) -> Result<Registration>;
    fn capture(&self, event: UserGesture, deadline: Instant) -> Result<Wake>;
    fn release(&self, reg: Registration) -> Result<()>;
}

pub trait InputPort {
    async fn probe(&self, wake: Wake, deadline: Instant) -> Result<Protection>;
    async fn freeze(&self, grant: ReadOnce, deadline: Instant) -> Result<FrozenSource>;
    async fn recent(
        &self,
        session: PickerLease,
        limit: u16,
        deadline: Instant,
    ) -> Result<HostOnlyRows>;
    async fn snapshot(&self, selection: ConfirmedOrder, deadline: Instant) -> Result<FrozenSet>;
    async fn recheck(&self, expected: &RevisionSet, deadline: Instant) -> Result<Facts>;
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ClipboardCapability {
    WindowsLocked,
    MacExplicitOnly,
}

/// Both non-written outcomes release only this attempt. Hold the candidate
/// for a new user action with a fresh epoch and ticket. Never retry silently.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ClipboardOutcome {
    Written,
    ConflictHeld { effect: Effect },
    ConfirmationRequired,
}

// Only the trusted native result bar can attest to a fresh, explicit copy click.
opaque!(NativeCopyConfirmation);

pub enum CopyConfirmation {
    Unattended,
    Explicit(NativeCopyConfirmation),
}

mod sealed {
    pub trait Authorization {}
    impl Authorization for super::CopyConfirmation {}
    impl Authorization for super::NativeCopyConfirmation {}
}

/// Select the adapter's required proof before issuing a WriteOnce.
pub trait ClipboardAuthorization: sealed::Authorization + Sized {
    const CAPABILITY: ClipboardCapability;
    fn authorize(request: CopyConfirmation) -> std::result::Result<Self, ClipboardOutcome>;
}

impl ClipboardAuthorization for CopyConfirmation {
    const CAPABILITY: ClipboardCapability = ClipboardCapability::WindowsLocked;

    fn authorize(request: CopyConfirmation) -> std::result::Result<Self, ClipboardOutcome> {
        Ok(request)
    }
}

impl ClipboardAuthorization for NativeCopyConfirmation {
    const CAPABILITY: ClipboardCapability = ClipboardCapability::MacExplicitOnly;

    fn authorize(request: CopyConfirmation) -> std::result::Result<Self, ClipboardOutcome> {
        match request {
            CopyConfirmation::Explicit(click) => Ok(click),
            CopyConfirmation::Unattended => Err(ClipboardOutcome::ConfirmationRequired),
        }
    }
}

#[test]
fn explicit_copy_supplies_the_required_native_proof() {
    let click = NativeCopyConfirmation { _private: () };
    assert!(NativeCopyConfirmation::authorize(CopyConfirmation::Explicit(click)).is_ok());
}

impl CopyConfirmation {
    /// Windows only. Read GetClipboardSequenceNumber under OpenClipboard,
    /// then keep that lock through final ticket validation and all format writes.
    pub fn check_locked_sequence(
        expected: u32,
        observed: Option<u32>,
    ) -> std::result::Result<(), ClipboardOutcome> {
        if expected != 0 && observed == Some(expected) {
            Ok(())
        } else {
            Err(ClipboardOutcome::ConflictHeld {
                effect: Effect::None,
            })
        }
    }
}

impl NativeCopyConfirmation {
    /// NSPasteboard has no cross-process CAS. On the main thread, recheck
    /// the click's baseline immediately before clearContents().
    pub fn before_clear(expected: i64, observed: i64) -> std::result::Result<(), ClipboardOutcome> {
        if expected >= 0 && observed == expected {
            Ok(())
        } else {
            Err(ClipboardOutcome::ConflictHeld {
                effect: Effect::None,
            })
        }
    }

    /// Allow only our own single ownership change and a matching changeCount
    /// readback. A gap can hide a rival write. Success only permits proceeding.
    pub fn after_clear(
        before: i64,
        returned: i64,
        observed: i64,
    ) -> std::result::Result<(), ClipboardOutcome> {
        if before >= 0 && before.checked_add(1) == Some(returned) && observed == returned {
            Ok(())
        } else {
            Err(ClipboardOutcome::ConflictHeld {
                effect: Effect::Possible,
            })
        }
    }
}

pub trait OutputPort {
    /// Windows uses CopyConfirmation. macOS requires NativeCopyConfirmation
    /// from the lightweight native AppKit result bar even for windowless runs.
    type Authorization: ClipboardAuthorization;
    fn clipboard_epoch(&self) -> Result<ClipEpoch>;
    /// Apply the platform checks above. On Mac recheck ownership after writing
    /// the prepared item too. Report Written only on complete success. Partial or
    /// uncertain writes return a Fault with the observed effect and retain the candidate.
    ///
    /// ```compile_fail,E0308
    /// use vp_ports::*;
    /// fn unattended(port: &impl OutputPort<Authorization = NativeCopyConfirmation>,
    ///     once: WriteOnce, epoch: ClipEpoch, data: PreparedFormats) {
    ///     drop(port.compare_write(once, CopyConfirmation::Unattended, epoch, data, std::time::Instant::now()));
    /// }
    /// ```
    ///
    /// ```compile_fail,E0382
    /// use vp_ports::*;
    /// fn replay(port: &impl OutputPort<Authorization = CopyConfirmation>, once: WriteOnce,
    ///     first: ClipEpoch, second: ClipEpoch, a: PreparedFormats, b: PreparedFormats) {
    ///     let deadline = std::time::Instant::now();
    ///     drop(port.compare_write(once, CopyConfirmation::Unattended, first, a, deadline));
    ///     drop(port.compare_write(once, CopyConfirmation::Unattended, second, b, deadline));
    /// }
    /// ```
    async fn compare_write(
        &self,
        once: WriteOnce,
        authorization: Self::Authorization,
        expected: ClipEpoch,
        data: PreparedFormats,
        deadline: Instant,
    ) -> Result<ClipboardOutcome>;
    async fn select_save(&self, kind: Mime, deadline: Instant) -> Result<SaveTarget>;
    async fn save(
        &self,
        once: WriteOnce,
        to: SaveTarget,
        blob: BlobRef,
        deadline: Instant,
    ) -> Result<WriteReport>;
    async fn history_once(
        &self,
        delivery: DeliveryId,
        data: BlobRef,
        deadline: Instant,
    ) -> Result<HistoryReceipt>;
}

pub trait SandboxPort {
    async fn spawn(
        &self,
        kind: WorkerKind,
        limits: Limits,
        deadline: Instant,
    ) -> Result<OwnedWorker>;
    fn terminate(&self, worker: &KillHandle) -> Result<()>;
    async fn reap(&self, worker: OwnedWorker, deadline: Instant) -> Result<ExitProof>;
}

pub trait EnginePort {
    fn status(&self, pair: Pair) -> Result<EngineStatus>;
    async fn translate(
        &self,
        lease: EngineLease,
        pair: Pair,
        text: FrozenText,
        deadline: Instant,
        cancel: Cancel,
    ) -> Result<ResultRef>;
}

pub trait NetworkPort {
    async fn resolve(
        &self,
        permit: ResolveOnce,
        q: CanonicalQuery,
        deadline: Instant,
        cancel: Cancel,
    ) -> Result<Resolution>;
    async fn send_once(
        &self,
        permit: SendOnce,
        peer: PinnedPeer,
        req: SealedRequest,
        deadline: Instant,
        cancel: Cancel,
    ) -> Result<TransportReceipt>;
}

pub trait VaultPort {
    async fn bind(
        &self,
        scope: CredentialScope,
        input: NativeSecret,
        deadline: Instant,
    ) -> Result<SecretRef>;
    async fn checkout(
        &self,
        key: SecretRef,
        scope: CredentialScope,
        deadline: Instant,
    ) -> Result<SecretLease>;
    async fn revoke(&self, key: SecretRef, deadline: Instant) -> Result<()>;
}

pub trait ShellPort {
    async fn open(&self, spec: ShellSpec, deadline: Instant) -> Result<ViewInstance>;
    async fn confirm(&self, preview: FrozenPreview, deadline: Instant) -> Result<NativeDecision>;
    async fn present(
        &self,
        view: ViewInstance,
        frame: RenderFrame,
        deadline: Instant,
    ) -> Result<()>;
    fn invalidate(&self, view: ViewInstance, reason: CloseReason) -> Result<()>;
}
