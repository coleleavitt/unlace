use super::{stored_big_endian, vector_lane};
use unlace_base::space::{AddrSpace, ConstantSpace, spacetype};

/// The low lane of a SUBPIECE at offset 0 is lane 0 on a little-endian target
/// and the last lane on a big-endian one; offsets count from the other end.
#[test]
fn a_big_endian_vector_numbers_its_lanes_from_the_top() {
    assert_eq!(vector_lane(4, 0, 4, false), 0);
    assert_eq!(vector_lane(4, 12, 4, false), 3);
    assert_eq!(vector_lane(4, 0, 4, true), 3);
    assert_eq!(vector_lane(4, 12, 4, true), 0);
    assert_eq!(vector_lane(2, 8, 8, true), 0);
}

/// A constant vector is read in the target's byte order: the constant space has
/// none of its own.
#[test]
fn a_constant_vector_takes_the_target_byte_order() {
    let reg = |big| AddrSpace::new(spacetype::IPTR_PROCESSOR, "register", big, 4, 1, 2, 0, 0, 0);
    let ram = |big| AddrSpace::new(spacetype::IPTR_PROCESSOR, "ram", big, 4, 1, 1, 0, 0, 0);
    let constant = ConstantSpace::new();
    assert!(stored_big_endian(Some(&reg(true)), Some(&ram(false))));
    assert!(!stored_big_endian(Some(&reg(false)), Some(&ram(true))));
    assert!(stored_big_endian(Some(&constant), Some(&ram(true))));
    assert!(!stored_big_endian(Some(&constant), Some(&ram(false))));
}
