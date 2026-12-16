use super::vector_lane;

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
