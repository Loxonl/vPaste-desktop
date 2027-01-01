#![forbid(unsafe_code)]

use std::time::Instant;
use vp_contract::{Effect, FaultCode};
use vp_ports::*;

/// Main-thread backend. A prepared item contains all representations.
/// Serializing our calls cannot provide cross-process pasteboard CAS.
pub trait Pasteboard: SaveBackend {
    type Item;
    fn prepare(&self, data: &OutputData) -> Result<Self::Item>;
    fn change_count(&self) -> i64;
    fn clear_contents(&self) -> Option<i64>;
    fn write_item(&self, item: Self::Item) -> bool;
}
/// Bind on the AppKit main thread and keep the adapter on that thread.
/// ```compile_fail,E0277
/// fn transfer<B: vp_platform_mac::Pasteboard + Send + 'static>(mac: vp_platform_mac::Mac<B>) {
///     std::thread::spawn(move || drop(mac));
/// }
/// ```
pub struct Mac<B> {
    backend: B,
    gate: OutputGate,
    _main_thread: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl<B: Pasteboard> Mac<B> {
    pub fn bind(backend: B) -> (Self, WriteIssuer, NativeResultBar) {
        let (gate, issuer, bar) = OutputGate::bind();
        (
            Self {
                backend,
                gate,
                _main_thread: std::marker::PhantomData,
            },
            issuer,
            bar,
        )
    }
}
impl<B: Pasteboard> OutputPort for Mac<B> {
    type Authorization = NativeCopyConfirmation;
    fn gate(&self) -> &OutputGate {
        &self.gate
    }
    async fn history_once(
        &self,
        id: DeliveryId,
        data: BlobRef,
        deadline: Instant,
    ) -> Result<HistoryReceipt> {
        self.gate.history(&self.backend, id, data, deadline)
    }
    async fn select_save(&self, kind: Mime, deadline: Instant) -> Result<SaveTarget> {
        self.backend.select_save(kind, deadline).await
    }
    async fn save(
        &self,
        once: WriteOnce,
        to: SaveTarget,
        blob: BlobRef,
        deadline: Instant,
    ) -> Result<WriteReport> {
        self.gate.save(&self.backend, once, to, blob, deadline)
    }
    fn clipboard_epoch(&self) -> Result<ClipEpoch> {
        Ok(ClipEpoch::Mac(self.backend.change_count()))
    }
    async fn compare_write(
        &self,
        once: WriteOnce,
        click: NativeCopyConfirmation,
        expected: ClipEpoch,
        data: PreparedFormats,
        deadline: Instant,
    ) -> Result<ClipboardOutcome> {
        let ClipEpoch::Mac(count) = expected else {
            return Ok(ClipboardOutcome::ConflictHeld {
                effect: Effect::None,
            });
        };
        let item = self.backend.prepare(&data)?;
        if let Err(outcome) =
            NativeCopyConfirmation::before_clear(count, self.backend.change_count())
        {
            return Ok(outcome);
        }
        self.gate.consume(
            once,
            &data,
            Destination::Copy(expected, true),
            deadline,
            Some(&click),
        )?;
        let Some(owned) = self.backend.clear_contents() else {
            return Err(delivery_fault(FaultCode::Partial, Effect::Possible));
        };
        if let Err(outcome) =
            NativeCopyConfirmation::after_clear(count, owned, self.backend.change_count())
        {
            return Ok(outcome);
        }
        let written = self.backend.write_item(item);
        if self.backend.change_count() != owned {
            return Ok(ClipboardOutcome::ConflictHeld {
                effect: Effect::Possible,
            });
        }
        if !written {
            return Err(delivery_fault(FaultCode::Partial, Effect::Possible));
        }
        Ok(ClipboardOutcome::Written)
    }
}
