#![forbid(unsafe_code)]

use std::time::Instant;
use vp_contract::{Effect, FaultCode};
use vp_ports::*;

pub enum Format<'a> {
    Text(&'a str),
    Png(&'a [u8]),
    DibV5(&'a [u8]),
}

/// Only a successful OpenClipboard with a valid owner HWND yields this guard.
/// Drop closes it. Unknown/delayed sequence observations return None.
pub trait ClipboardLock {
    type Prepared;
    fn sequence(&self) -> Option<u32>;
    fn empty(&mut self) -> bool;
    fn set(&mut self, item: Self::Prepared) -> bool;
}
pub trait WindowsBackend: SaveBackend {
    type Prepared;
    type Lock<'a>: ClipboardLock<Prepared = Self::Prepared>
    where
        Self: 'a;
    fn sample(&self) -> Option<u32>;
    fn prepare(&self, format: Format<'_>) -> Result<Self::Prepared>;
    fn open(&self) -> Option<Self::Lock<'_>>;
}
pub struct Windows<B> {
    backend: B,
    gate: OutputGate,
}
impl<B: WindowsBackend> Windows<B> {
    pub fn bind(backend: B) -> (Self, WriteIssuer, NativeResultBar) {
        let (gate, issuer, bar) = OutputGate::bind();
        (Self { backend, gate }, issuer, bar)
    }
}
impl<B: WindowsBackend> OutputPort for Windows<B> {
    type Authorization = CopyConfirmation;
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
        Ok(ClipEpoch::Windows(
            self.backend.sample().unwrap_or_default(),
        ))
    }
    async fn compare_write(
        &self,
        once: WriteOnce,
        proof: CopyConfirmation,
        expected: ClipEpoch,
        data: PreparedFormats,
        deadline: Instant,
    ) -> Result<ClipboardOutcome> {
        let held = ClipboardOutcome::ConflictHeld {
            effect: Effect::None,
        };
        let ClipEpoch::Windows(seq) = expected else {
            return Ok(held);
        };
        let (primary, compat) = match data.as_ref() {
            OutputData::Text(s) => (self.backend.prepare(Format::Text(s))?, None),
            OutputData::Image { png, dib_v5 } => (
                self.backend.prepare(Format::Png(png))?,
                Some(self.backend.prepare(Format::DibV5(dib_v5))?),
            ),
        };
        let Some(mut lock) = self.backend.open() else {
            return Ok(held);
        };
        if let Err(outcome) = CopyConfirmation::check_locked_sequence(seq, lock.sequence()) {
            return Ok(outcome);
        }
        let click = match &proof {
            CopyConfirmation::Unattended => None,
            CopyConfirmation::Explicit(c) => Some(c),
        };
        self.gate.consume(
            once,
            &data,
            Destination::Copy(expected, click.is_some()),
            deadline,
            click,
        )?;
        let complete =
            lock.empty() && lock.set(primary) && compat.is_none_or(|item| lock.set(item));
        let after = lock.sequence();
        if !complete {
            return Err(delivery_fault(FaultCode::Partial, Effect::Possible));
        }
        // Our own formats can advance the sequence more than once.
        if !after.is_some_and(|n| n != 0 && n != seq) {
            return Ok(ClipboardOutcome::ConflictHeld {
                effect: Effect::Possible,
            });
        }
        Ok(ClipboardOutcome::Written)
    }
}
