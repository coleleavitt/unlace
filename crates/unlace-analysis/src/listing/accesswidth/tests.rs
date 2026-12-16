use super::*;

#[test]
fn an_object_at_the_top_of_memory_does_not_overflow() {
    let mut w = Widths::new(&[(u64::MAX - 3, 8)]);
    w.note(u64::MAX, 1, false);
    w.note(u64::MAX - 3, 1, false);
    assert_eq!(w.finish(), vec![(u64::MAX - 3, 1)]);
}

/// An access running past an object's end is no evidence of its element
/// width: a 4-byte read at +6 of an 8-byte object does not make it `int[2]`.
#[test]
fn an_access_past_the_end_does_not_reshape() {
    let mut w = Widths::new(&[(0x1000, 8)]);
    w.note(0x1000, 4, false);
    w.note(0x1006, 4, false);
    assert!(w.finish().is_empty());
    let mut w = Widths::new(&[(0x1000, 8)]);
    w.note(0x1000, 4, false);
    w.note(0x1004, 4, false);
    assert_eq!(w.finish(), vec![(0x1000, 4)]);
}

/// A `LOAD` counts as a data read only through the data space's id: the same
/// `mov eax, [0x2000]` names no target when another space is the data space.
#[test]
fn a_load_through_another_space_is_no_data_target() {
    use crate::listing::model::{FlowType, Insn};
    let (sleigh, ram, _) =
        crate::listing::decode::tests::x86_with(&[0xa1, 0x00, 0x20, 0x00, 0x00], false);
    let insn = Insn {
        addr: 0x1000,
        len: 5,
        fall_through: Some(0x1005),
        flow: FlowType::default(),
        flows: Vec::new(),
        mnemonic: String::new().into(),
        operands: String::new(),
        pcode: None,
    };
    let listing = crate::listing::Listing::from_parts_for_test(vec![insn], &[0x1000]);
    assert!(data_targets(&listing, &sleigh, &ram, &ram).contains(&0x2000));
    let other = Rc::clone(
        sleigh
            .base()
            .manager()
            .get_space_by_name("register")
            .expect("register space"),
    );
    assert!(!data_targets(&listing, &sleigh, &ram, &other).contains(&0x2000));
}
