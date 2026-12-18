use super::*;

#[test]
fn import_names_select_their_models() {
    assert_eq!(model_for("memcpy"), Some(Model::Memcpy));
    assert_eq!(model_for("_memmove"), Some(Model::Memcpy));
    assert_eq!(model_for("__memcpy_chk"), Some(Model::Memcpy));
    assert_eq!(model_for("malloc@GLIBC_2.2.5"), Some(Model::Malloc));
    assert_eq!(
        model_for("swift_bridgeObjectRetain"),
        Some(Model::ReturnArg0)
    );
    assert_eq!(
        model_for("Swift.String.uppercased()"),
        Some(Model::SwiftUpper)
    );
    assert_eq!(model_for("_$sSS9lowercasedSSyF"), Some(Model::SwiftLower));
    assert_eq!(model_for("___stack_chk_fail"), Some(Model::Fatal));
    assert_eq!(model_for("puts"), None);
}

#[test]
fn bitwise_operations_keep_the_bytes_they_can() {
    let mut a = Val::unknown(4, false, 0);
    a.set_byte(0, Some(0x41));
    let v = Val::known(0xff, 4);
    // AND with a known zero byte is zero whatever the other side holds.
    assert_eq!(a.byte(0).map(|x| x & v.byte(0).unwrap()), Some(0x41));
    assert!(!a.is_known());
    assert_eq!(Val::known(0x1234, 2).get(), Some(0x1234));
    assert_eq!(Val::known(0x1234, 2).resized(4).get(), None);
}

#[test]
fn synthetic_regions_are_named() {
    assert_eq!(region(STACK_TOP - 0x200), Some("stack"));
    assert_eq!(region(HEAP_BASE + 0x40), Some("heap"));
    assert_eq!(region(0x1000), None);
}
