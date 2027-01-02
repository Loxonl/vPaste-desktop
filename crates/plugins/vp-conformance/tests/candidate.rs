use std::cell::{Cell, RefCell};
use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Instant;
use vp_contract::{Effect, FaultCode};
use vp_host::{Candidate, Outputs, State};
use vp_platform_mac::{Mac, Pasteboard};
use vp_platform_win::{ClipboardLock, Format, Windows, WindowsBackend};
use vp_policy::{Policy, Protection, SourceFacts};
use vp_ports::*;

const KEY: CandidateKey = CandidateKey {
    id: 1,
    run: 2,
    revision: 3,
    input_rev: 4,
    grant_epoch: 5,
};
const CLEAR: SourceFacts = SourceFacts {
    protection: Protection::Clear,
    paused: false,
    excluded: false,
    temporary: false,
};
const ALL: Outputs = Outputs {
    copy: true,
    save: true,
    history: false,
};
fn run<T>(f: impl Future<Output = T>) -> T {
    let Poll::Ready(value) = std::pin::pin!(f).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("unexpected suspension")
    };
    value
}
fn candidate(issuer: &WriteIssuer, policy: &Arc<Policy>, data: OutputData) -> Candidate {
    Candidate::open(
        KEY,
        data,
        ALL,
        Some(ClipEpoch::Windows(10)),
        issuer.clone(),
        policy.clone(),
    )
    .unwrap()
}
fn text() -> OutputData {
    OutputData::Text("result".into())
}
fn image() -> OutputData {
    OutputData::Image {
        png: vec![1, 2, 3],
        dib_v5: vec![4, 5, 6],
    }
}

#[derive(Default)]
struct Fake {
    trace: RefCell<Vec<&'static str>>,
    locked: Cell<bool>,
    busy: Cell<bool>,
    seq: Cell<Option<u32>>,
    post: Cell<Option<u32>>,
    fault: Cell<&'static str>,
    counts: RefCell<std::collections::VecDeque<i64>>,
    cleared: Cell<Option<i64>>,
    saved: RefCell<Vec<u8>>,
    png_sources: RefCell<Vec<*const u8>>,
    revoke: RefCell<Option<Arc<Policy>>>,
}
impl Fake {
    fn mark(&self, event: &'static str) {
        self.trace.borrow_mut().push(event);
    }
    fn revoke_if_requested(&self) {
        if let Some(p) = self.revoke.borrow_mut().take() {
            p.update(CLEAR)
        }
    }
}
impl SaveBackend for &Fake {
    fn record_once(&self, key: CandidateKey, _: &OutputData, _: Instant) -> Result<HistoryReceipt> {
        assert!(key == KEY);
        self.mark("history");
        if self.fault.get() == "history" {
            return Err(delivery_fault(FaultCode::StoreFailed, Effect::None));
        }
        Ok(HistoryReceipt)
    }
    async fn select_save(&self, _: Mime, _: Instant) -> Result<SaveTarget> {
        self.mark("pick");
        if self.fault.get() == "pending" {
            std::future::pending::<()>().await;
        }
        self.revoke_if_requested();
        if self.fault.get() == "cancel" {
            return Err(delivery_fault(FaultCode::Cancelled, Effect::None));
        }
        Ok(SaveTarget(9))
    }
    fn save_new(&self, to: SaveTarget, data: &[u8], _: Instant) -> Result<WriteReport> {
        assert_eq!(to.0, 9);
        self.mark("save");
        if self.fault.get() == "changed" {
            return Err(delivery_fault(FaultCode::Conflict, Effect::None));
        }
        *self.saved.borrow_mut() = data.to_vec();
        Ok(WriteReport)
    }
}
#[test]
fn history_is_separate_and_only_for_complete_durable_copies() {
    for (fault, paused, history) in [
        ("", false, true),
        ("history", false, true),
        ("text", false, false),
        ("", true, false),
    ] {
        let f = Fake::default();
        f.seq.set(Some(10));
        f.post.set(Some(11));
        f.fault.set(fault);
        let (port, issuer, bar) = Windows::bind(&f);
        let policy = Arc::new(Policy::new(SourceFacts { paused, ..CLEAR }, 5));
        let c = Candidate::open(
            KEY,
            text(),
            Outputs {
                history: true,
                ..ALL
            },
            None,
            issuer,
            policy,
        )
        .unwrap();
        let click = bar.copy_click(&port, KEY).unwrap();
        let result = run(c.copy(&port, CopyConfirmation::Explicit(click)));
        assert_eq!(f.trace.borrow().contains(&"history"), history);
        if fault == "text" {
            assert!(result.is_err());
            continue;
        }
        assert_eq!(result, Ok(ClipboardOutcome::Written));
        assert_eq!(
            c.state(),
            if fault == "history" {
                State::WrittenHistoryFailed
            } else {
                State::Written
            }
        );
    }
}
struct Locked<'a>(&'a Fake);
impl Drop for Locked<'_> {
    fn drop(&mut self) {
        assert!(self.0.locked.replace(false));
        self.0.mark("unlock");
    }
}
impl ClipboardLock for Locked<'_> {
    type Prepared = &'static str;
    fn sequence(&self) -> Option<u32> {
        assert!(self.0.locked.get());
        self.0.mark("check");
        self.0.revoke_if_requested();
        self.0.seq.get()
    }
    fn empty(&mut self) -> bool {
        assert!(self.0.locked.get());
        self.0.mark("empty");
        self.0.seq.set(self.0.post.get());
        self.0.fault.get() != "empty"
    }
    fn set(&mut self, item: Self::Prepared) -> bool {
        assert!(self.0.locked.get());
        self.0.mark(item);
        self.0.fault.get() != item
    }
}
impl WindowsBackend for &Fake {
    type Prepared = &'static str;
    type Lock<'a>
        = Locked<'a>
    where
        Self: 'a;
    fn sample(&self) -> Option<u32> {
        self.mark("sample");
        self.seq.get()
    }
    fn prepare(&self, format: Format<'_>) -> Result<Self::Prepared> {
        assert!(!self.locked.get());
        self.mark("prepare");
        Ok(match format {
            Format::Text(s) => {
                assert_eq!(s, "result");
                "text"
            }
            Format::Png(p) => {
                assert_eq!(p, [1, 2, 3]);
                self.png_sources.borrow_mut().push(p.as_ptr());
                "png"
            }
            Format::DibV5(p) => {
                assert_eq!(p, [4, 5, 6]);
                "dib"
            }
        })
    }
    fn open(&self) -> Option<Locked<'_>> {
        self.mark("open");
        if self.busy.get() {
            return None;
        }
        assert!(!self.locked.replace(true));
        Some(Locked(self))
    }
}
impl Pasteboard for &Fake {
    type Item = ();
    fn prepare(&self, _: &OutputData) -> Result<()> {
        self.mark("prepare");
        Ok(())
    }
    fn change_count(&self) -> i64 {
        self.mark("count");
        self.revoke_if_requested();
        self.counts.borrow_mut().pop_front().unwrap()
    }
    fn clear_contents(&self) -> Option<i64> {
        self.mark("clear");
        self.cleared.get()
    }
    fn write_item(&self, _: ()) -> bool {
        self.mark("write");
        self.fault.get() != "write"
    }
}

#[test]
fn windows_missing_lock_unknown_sequence_partial_and_unproven_writes_are_held() {
    for (busy, seq) in [
        (true, Some(10)),
        (false, None),
        (false, Some(0)),
        (false, Some(9)),
    ] {
        let f = Fake::default();
        let (port, issuer, _) = Windows::bind(&f);
        let c = candidate(&issuer, &Arc::new(Policy::new(CLEAR, 5)), text());
        f.busy.set(busy);
        f.seq.set(seq);
        assert_eq!(
            run(c.copy(&port, CopyConfirmation::Unattended)),
            Ok(ClipboardOutcome::ConflictHeld {
                effect: Effect::None
            })
        );
        assert!(!f.trace.borrow().contains(&"empty"));
        assert_eq!(c.state(), State::Held);
    }
    for fault in ["empty", "png", "dib", "unknown", "unchanged"] {
        let f = Fake::default();
        let (port, issuer, _) = Windows::bind(&f);
        let c = candidate(&issuer, &Arc::new(Policy::new(CLEAR, 5)), image());
        f.seq.set(Some(10));
        f.fault.set(fault);
        if fault == "unchanged" {
            f.post.set(Some(10))
        }
        let result = run(c.copy(&port, CopyConfirmation::Unattended));
        if matches!(fault, "unknown" | "unchanged") {
            assert_eq!(
                result,
                Ok(ClipboardOutcome::ConflictHeld {
                    effect: Effect::Possible
                })
            );
        } else {
            assert_eq!(
                result,
                Err(delivery_fault(FaultCode::Partial, Effect::Possible))
            );
        }
        assert_eq!(f.trace.borrow().contains(&"png"), fault != "empty");
        assert_eq!(
            f.trace.borrow().contains(&"dib"),
            !matches!(fault, "empty" | "png")
        );
        assert!(f.trace.borrow().ends_with(&["check", "unlock"]));
        assert_eq!(c.state(), State::Held);
        assert!(run(c.copy(&port, CopyConfirmation::Unattended)).is_err());
    }
}

#[test]
fn mac_explicit_proof_binds_adapter_and_revision_and_partial_effects_are_visible() {
    let f = Fake::default();
    let (port, issuer, bar) = Mac::bind(&f);
    let (other, _, other_bar) = Mac::bind(&f);
    let c = candidate(&issuer, &Arc::new(Policy::new(CLEAR, 5)), text());
    assert!(other_bar.copy_click(&port, KEY).is_err());
    *f.counts.borrow_mut() = vec![1, 1, 1, 1].into();
    let stale = bar
        .copy_click(&port, CandidateKey { revision: 9, ..KEY })
        .unwrap();
    assert!(run(c.copy(&port, CopyConfirmation::Explicit(stale))).is_err());
    let wrong = other_bar.copy_click(&other, KEY).unwrap();
    assert!(run(c.copy(&port, CopyConfirmation::Explicit(wrong))).is_err());
    assert!(!f.trace.borrow().contains(&"clear"));
    for cleared in [None, Some(2)] {
        f.cleared.set(cleared);
        f.fault.set("write");
        *f.counts.borrow_mut() = vec![1, 1, 2, 2].into();
        let click = bar.copy_click(&port, KEY).unwrap();
        assert_eq!(
            run(c.copy(&port, CopyConfirmation::Explicit(click))),
            Err(delivery_fault(FaultCode::Partial, Effect::Possible))
        );
        assert_eq!(c.state(), State::Held);
    }
}

#[test]
fn recheck_at_lock_clear_and_after_picker_blocks_revoked_output() {
    for action in ["windows", "mac", "picker"] {
        let f = Fake::default();
        let policy = Arc::new(Policy::new(CLEAR, 5));
        let (win, wi, _) = Windows::bind(&f);
        let (mac, mi, bar) = Mac::bind(&f);
        let c = candidate(if action == "mac" { &mi } else { &wi }, &policy, text());
        f.seq.set(Some(10));
        *f.counts.borrow_mut() = vec![7, 7].into();
        let click = bar.copy_click(&mac, KEY).unwrap();
        f.revoke.replace(Some(policy.clone()));
        let error = match action {
            "windows" => run(c.copy(&win, CopyConfirmation::Unattended)).unwrap_err(),
            "mac" => run(c.copy(&mac, CopyConfirmation::Explicit(click))).unwrap_err(),
            _ => run(c.save_as(&win)).unwrap_err(),
        };
        assert_eq!(error.effect, Effect::None);
        assert_eq!(c.state(), State::Purged);
        assert!(!f
            .trace
            .borrow()
            .iter()
            .any(|e| matches!(*e, "clear" | "empty" | "save")));
    }
}

#[test]
fn temporary_manual_copy_only_and_closed_or_denied_sessions_have_no_effects() {
    let f = Fake::default();
    let (port, issuer, bar) = Windows::bind(&f);
    let policy = Arc::new(Policy::new(
        SourceFacts {
            paused: true,
            ..CLEAR
        },
        5,
    ));
    let c = candidate(&issuer, &policy, text());
    assert_eq!(
        run(c.copy(&port, CopyConfirmation::Unattended)),
        Ok(ClipboardOutcome::ConfirmationRequired)
    );
    assert!(run(c.save_as(&port)).is_err());
    assert!(f.trace.borrow().is_empty());
    f.seq.set(Some(8));
    f.post.set(Some(9));
    let click = bar.copy_click(&port, KEY).unwrap();
    assert_eq!(
        run(c.copy(&port, CopyConfirmation::Explicit(click))),
        Ok(ClipboardOutcome::Written)
    );
    c.close();
    f.trace.borrow_mut().clear();
    assert!(run(c.copy(&port, CopyConfirmation::Unattended)).is_err());
    assert!(run(c.save_as(&port)).is_err());
    assert!(f.trace.borrow().is_empty());
    let denied = Arc::new(Policy::new(
        SourceFacts {
            protection: Protection::Unknown,
            ..CLEAR
        },
        5,
    ));
    assert!(Candidate::open(KEY, text(), ALL, None, issuer, denied).is_err());
}

#[test]
fn exclusive_attempt_picker_cancel_and_changed_target_never_consume_the_candidate() {
    let f = Fake::default();
    let (port, issuer, _) = Mac::bind(&f);
    let c = candidate(&issuer, &Arc::new(Policy::new(CLEAR, 5)), text());
    f.fault.set("pending");
    let mut picker = Box::pin(c.save_as(&port));
    assert!(picker
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    assert_eq!(run(c.save_as(&port)).unwrap_err().code, FaultCode::Conflict);
    drop(picker);
    assert_eq!(c.state(), State::Held);
    for fault in ["cancel", "changed"] {
        f.fault.set(fault);
        assert!(run(c.save_as(&port)).is_err());
        assert_eq!(c.state(), State::Held);
        assert!(f.saved.borrow().is_empty());
    }
    f.fault.set("");
    run(c.save_as(&port)).unwrap();
    assert_eq!(*f.saved.borrow(), b"result");
    assert_eq!(c.state(), State::Saved);
}

#[test]
fn win_conflict_retains_image_and_manual_click_resamples_without_rerun() {
    let f = Fake::default();
    let (port, issuer, bar) = Windows::bind(&f);
    let policy = Arc::new(Policy::new(CLEAR, 5));
    let c = candidate(&issuer, &policy, image());
    f.seq.set(Some(11));
    let held = Ok(ClipboardOutcome::ConflictHeld {
        effect: Effect::None,
    });
    assert_eq!(run(c.copy(&port, CopyConfirmation::Unattended)), held);
    assert_eq!(c.state(), State::Held);
    assert_eq!(
        *f.trace.borrow(),
        ["prepare", "prepare", "open", "check", "unlock"]
    );
    assert!(run(c.copy(&port, CopyConfirmation::Unattended)).is_err());
    f.trace.borrow_mut().clear();
    let click = bar.copy_click(&port, KEY).unwrap();
    f.seq.set(Some(12));
    assert_eq!(run(c.copy(&port, CopyConfirmation::Explicit(click))), held);
    assert!(!f.trace.borrow().contains(&"empty"));
    f.trace.borrow_mut().clear();
    f.post.set(Some(14));
    let click = bar.copy_click(&port, KEY).unwrap();
    assert_eq!(
        run(c.copy(&port, CopyConfirmation::Explicit(click))),
        Ok(ClipboardOutcome::Written)
    );
    assert_eq!(
        *f.trace.borrow(),
        [
            "sample", "prepare", "prepare", "open", "check", "empty", "png", "dib", "check",
            "unlock"
        ]
    );
    assert_eq!(c.state(), State::Written);
    // Three attempts re-prepare formats from the same immutable allocation.
    let sources = f.png_sources.borrow();
    assert_eq!(sources.as_slice(), [sources[0]; 3]);
    run(c.save_as(&port)).unwrap();
    assert_eq!(*f.saved.borrow(), [1, 2, 3]);
}

#[test]
fn mac_requires_a_bound_click_and_checks_ownership_through_write() {
    let f = Fake::default();
    let (port, issuer, bar) = Mac::bind(&f);
    let policy = Arc::new(Policy::new(CLEAR, 5));
    let c = candidate(&issuer, &policy, text());
    assert_eq!(
        run(c.copy(&port, CopyConfirmation::Unattended)),
        Ok(ClipboardOutcome::ConfirmationRequired)
    );
    assert!(f.trace.borrow().is_empty());
    assert_eq!(c.state(), State::Held);
    for (counts, returned, expected, writes) in [
        (vec![7, 8], Some(8), Some(Effect::None), 0),
        (vec![7, 7, 9], Some(9), Some(Effect::Possible), 0),
        (vec![7, 7, 9], Some(8), Some(Effect::Possible), 0),
        (vec![7, 7, 8, 9], Some(8), Some(Effect::Possible), 1),
        (vec![7, 7, 8, 8], Some(8), None, 1),
    ] {
        f.trace.borrow_mut().clear();
        *f.counts.borrow_mut() = counts.into();
        f.cleared.set(returned);
        let click = bar.copy_click(&port, KEY).unwrap();
        let outcome = run(c.copy(&port, CopyConfirmation::Explicit(click))).unwrap();
        assert_eq!(
            outcome,
            expected.map_or(ClipboardOutcome::Written, |effect| {
                ClipboardOutcome::ConflictHeld { effect }
            })
        );
        assert_eq!(
            f.trace.borrow().iter().filter(|e| **e == "write").count(),
            writes
        );
        assert_eq!(
            f.trace.borrow().contains(&"clear"),
            expected != Some(Effect::None)
        );
        assert!(f.counts.borrow().is_empty());
    }
}
