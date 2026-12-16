use super::*;

#[test]
fn pointers_are_read_at_every_byte_offset() {
    let mut bytes = vec![0u8; 3];
    bytes.extend(0x4000u64.to_le_bytes());
    assert!(words(&bytes, 8, false).any(|w| w == 0x4000));
}

/// A held address inside one large object that more than eight smaller
/// objects start within still dirties the large one.
#[test]
fn a_container_behind_many_nested_objects_is_dirtied() {
    let mut objects = vec![(0x1000, 0x2000)];
    objects.extend((0..12).map(|i| (0x1010 + i * 0x10, 0x1014 + i * 0x10)));
    objects.sort_unstable();
    let taken = BTreeSet::from([0x1500]);
    let dirty = held_reach(&objects, &taken, 8);
    assert!(dirty.contains(&(0x1000, 0x2000)));
}
