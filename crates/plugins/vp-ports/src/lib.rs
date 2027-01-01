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
use vp_contract::Fault;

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

pub trait OutputPort {
    fn clipboard_epoch(&self) -> Result<ClipEpoch>;
    async fn compare_write(
        &self,
        once: WriteOnce,
        expected: ClipEpoch,
        data: PreparedFormats,
        deadline: Instant,
    ) -> Result<WriteReport>;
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
