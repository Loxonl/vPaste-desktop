use serde::{de::DeserializeOwned, Serialize};
use static_assertions::assert_not_impl_any;
use vp_contract::Effect;
use vp_ports::{
    ClipboardAuthorization, ClipboardCapability, ClipboardOutcome, CopyConfirmation,
    NativeCopyConfirmation, ReadOnce, ResolveOnce, SendOnce, WriteOnce,
};

#[test]
fn permits_cannot_be_copied_fabricated_or_serialized() {
    assert_not_impl_any!(ReadOnce: Clone, Copy, Default, Serialize, DeserializeOwned);
    assert_not_impl_any!(ResolveOnce: Clone, Copy, Default, Serialize, DeserializeOwned);
    assert_not_impl_any!(SendOnce: Clone, Copy, Default, Serialize, DeserializeOwned);
    assert_not_impl_any!(WriteOnce: Clone, Copy, Default, Serialize, DeserializeOwned);
    assert_not_impl_any!(NativeCopyConfirmation: Clone, Copy, Default, Serialize, DeserializeOwned);
}

#[test]
fn unattended_copies_require_locked_sequence_support() {
    assert_eq!(
        CopyConfirmation::CAPABILITY,
        ClipboardCapability::WindowsLocked
    );
    assert!(CopyConfirmation::authorize(CopyConfirmation::Unattended).is_ok());
    assert_eq!(
        NativeCopyConfirmation::CAPABILITY,
        ClipboardCapability::MacExplicitOnly
    );
    assert!(matches!(
        NativeCopyConfirmation::authorize(CopyConfirmation::Unattended),
        Err(ClipboardOutcome::ConfirmationRequired)
    ));
}

#[test]
fn conflicting_or_unknown_observations_hold_the_candidate() {
    let held = Err(ClipboardOutcome::ConflictHeld {
        effect: Effect::None,
    });
    assert_eq!(CopyConfirmation::check_locked_sequence(7, Some(7)), Ok(()));
    for observed in [None, Some(0), Some(8)] {
        assert_eq!(CopyConfirmation::check_locked_sequence(7, observed), held);
    }
    assert_eq!(CopyConfirmation::check_locked_sequence(0, Some(0)), held);
    assert_eq!(NativeCopyConfirmation::before_clear(7, 8), held);
    assert_eq!(NativeCopyConfirmation::before_clear(7, 7), Ok(()));
}

#[test]
fn own_clear_is_not_a_rival_write_or_proof_of_delivery() {
    assert_eq!(NativeCopyConfirmation::after_clear(7, 8, 8), Ok(()));
    for (before, returned, observed) in [(7, 8, 9), (7, 9, 9), (7, 7, 7), (i64::MAX, 0, 0)] {
        assert_eq!(
            NativeCopyConfirmation::after_clear(before, returned, observed),
            Err(ClipboardOutcome::ConflictHeld {
                effect: Effect::Possible
            })
        );
    }
}
