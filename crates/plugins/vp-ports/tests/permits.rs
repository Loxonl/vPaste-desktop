use serde::{de::DeserializeOwned, Serialize};
use static_assertions::assert_not_impl_any;
use vp_ports::{ReadOnce, ResolveOnce, SendOnce, WriteOnce};

#[test]
fn permits_cannot_be_copied_fabricated_or_serialized() {
    assert_not_impl_any!(ReadOnce: Clone, Copy, Default, Serialize, DeserializeOwned);
    assert_not_impl_any!(ResolveOnce: Clone, Copy, Default, Serialize, DeserializeOwned);
    assert_not_impl_any!(SendOnce: Clone, Copy, Default, Serialize, DeserializeOwned);
    assert_not_impl_any!(WriteOnce: Clone, Copy, Default, Serialize, DeserializeOwned);
}
