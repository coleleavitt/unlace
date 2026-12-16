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
