//! P8-04: the C5 rule "the system chooses a new destination; on a conflict choose again".
//! A name that already exists in the chosen folder sends the user back to the dialog
//! before anything is handed to the save proxy: nothing is overwritten, the credential is
//! not consumed, and the dialog keeps the deadline it had (120 s from registration).
use cs_core::output::*;
use cs_core::run::{Eff, Handover, USER_WAIT_MS};

const RUN_LEFT: u64 = 140_000;

#[test]
fn a_conflict_reopens_the_dialog_and_the_next_choice_saves() {
    let mut s = Save::register(0, RUN_LEFT);
    s.choose(1_000);
    s.conflict(1_000);
    assert!(!s.ended());
    // Handing over now would hand over a destination the user has not chosen.
    s.handover(1_500, Handover::Taken);
    assert_eq!((s.handoffs, s.ignored), (Some(0), 1));
    s.choose(2_000);
    s.handover(2_000, Handover::Taken);
    s.written(2_000);
    assert_eq!((s.end_str().as_str(), s.delivery, s.effect, s.handoffs, s.files), ("OK", "saved", Eff::Accepted, Some(1), Some(1)));
    assert_eq!(s.conflicts, 1);
}

#[test]
fn cancelling_after_a_conflict_keeps_the_product_pickable() {
    let mut s = Save::register(0, RUN_LEFT);
    s.choose(1_000);
    s.conflict(1_000);
    s.cancel_dialog(2_000);
    assert_eq!((s.end_str().as_str(), s.delivery, s.effect, s.handoffs, s.files, s.reclaim), ("CANCELLED", "panel", Eff::NotSubmitted, Some(0), Some(0), true));
    // Closing the result window ends the pickup; the end stays as it was.
    s.lease_lost(3_000);
    assert_eq!((s.end_str().as_str(), s.delivery, s.reclaim), ("CANCELLED", "panel", false));
    assert!(s.reclaim(4_000, RUN_LEFT, true).is_none());
}

#[test]
fn the_dialog_deadline_does_not_restart_on_a_conflict() {
    let mut s = Save::register(0, RUN_LEFT);
    s.choose(USER_WAIT_MS - 1);
    s.conflict(USER_WAIT_MS - 1);
    s.choose(USER_WAIT_MS);
    assert_eq!((s.end_str().as_str(), s.delivery, s.reclaim), ("TIMEOUT", "panel", true));
}

#[test]
fn a_conflict_outside_the_dialog_changes_nothing() {
    // Before any choice, after the handover, and after the end.
    let mut s = Save::register(0, RUN_LEFT);
    s.conflict(500);
    assert_eq!(s.conflicts, 0);
    s.choose(1_000);
    s.handover(1_000, Handover::Taken);
    s.conflict(1_100);
    s.written(1_200);
    assert_eq!((s.end_str().as_str(), s.conflicts), ("OK", 0));
    s.conflict(1_300);
    assert_eq!((s.conflicts, s.ignored), (0, 3));
}
