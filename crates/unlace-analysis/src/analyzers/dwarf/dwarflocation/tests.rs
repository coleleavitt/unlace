use super::*;

#[test]
fn member_offsets_accept_only_a_complete_constant_displacement() {
    for (bytes, expected) in [
        (&[0x23, 0x00][..], Some(0)),
        (&[0x23, 0x04][..], Some(4)),
        (&[0x23, 0x80, 0x01][..], Some(128)),
        (&[][..], None),
        (&[0x23][..], None),
        (&[0x23, 0x80][..], None),
        (&[0x23, 0x04, 0x06][..], None),
        (&[0x23, 0x04, 0x9f][..], None),
        (&[0x50][..], None),
    ] {
        assert_eq!(member_offset(bytes), expected, "{bytes:x?}");
    }
    let mut overflow = vec![0x23];
    overflow.extend([0xff; 9]);
    overflow.push(0x01);
    assert_eq!(member_offset(&overflow), None);
}

#[test]
fn frame_relative_constant_displacements_keep_the_exact_location() {
    for (bytes, expected) in [
        (&[0x91, 0x50][..], -48),
        (&[0x91, 0xff, 0x7e][..], -129),
        (&[0x91, 0xff, 0x00][..], 127),
        (&[0x91, 0x50, 0x23, 0x02][..], -46),
        (&[0x91, 0x50, 0x23, 0x04][..], -44),
        (&[0x91, 0x50, 0x23, 0x02, 0x23, 0x04][..], -42),
        (&[0x91, 0x00, 0x23, 0x80, 0x01][..], 128),
        (&[0x91, 0x7f, 0x23, 0x01][..], 0),
    ] {
        assert_eq!(frame_offset(bytes), Some(expected), "{bytes:x?}");
    }
}

#[test]
fn indirect_piece_value_and_malformed_locations_are_not_stack_objects() {
    for bytes in [
        &[][..],
        &[0x91][..],
        &[0x91, 0x80][..],
        &[0x91, 0x50, 0x23][..],
        &[0x91, 0x50, 0x23, 0x80][..],
        &[0x91, 0x50, 0x06][..],
        &[0x91, 0x50, 0x93, 0x04][..],
        &[0x91, 0x50, 0x9f][..],
        &[0x50][..],
        &[0x23, 0x02][..],
    ] {
        assert_eq!(frame_offset(bytes), None, "{bytes:x?}");
    }
    let mut oversized = vec![0x91, 0x00, 0x23];
    oversized.extend([0xff; 9]);
    oversized.push(0x01);
    assert_eq!(frame_offset(&oversized), None);
    oversized[3..].fill(0x80);
    assert_eq!(frame_offset(&oversized), None);
}

#[test]
fn classify_recognizes_each_location_form() {
    use Location::*;
    for (bytes, expected) in [
        (&[0x91, 0x50][..], Frame(-48)),
        (&[0x91, 0x50, 0x23, 0x04][..], Frame(-44)),
        (&[0x96, 0x91, 0x50, 0x96][..], Frame(-48)),
        (&[0x76, 0x10][..], Breg { reg: 6, offset: 16 }),
        (&[0x77, 0x08, 0x23, 0x08][..], Breg { reg: 7, offset: 16 }),
        (
            &[0x92, 0x21, 0x7c][..],
            Breg {
                reg: 33,
                offset: -4,
            },
        ),
        (&[0x9c][..], Cfa(0)),
        (&[0x9c, 0x23, 0x10][..], Cfa(16)),
        (&[0x50][..], Register(0)),
        (&[0x90, 0x21][..], Register(33)),
        (&[0x35, 0x9f][..], StackValue),
        (&[0x91, 0x50, 0x06, 0x9f][..], StackValue),
        (
            &[0x9e, 0x02, 0xaa, 0xbb][..],
            ImplicitValue(vec![0xaa, 0xbb]),
        ),
        (&[0xa3, 0x01, 0x55][..], EntryValue(vec![0x55])),
        (&[0xa3, 0x01, 0x55, 0x9f][..], EntryValue(vec![0x55])),
        (&[0xf3, 0x01, 0x55, 0x9f][..], EntryValue(vec![0x55])),
        (
            &[0xa0, 0x10, 0x00, 0x00, 0x00, 0x04][..],
            ImplicitPointer { die: 16, offset: 4 },
        ),
        (
            &[0xf2, 0x10, 0x00, 0x00, 0x00, 0x7c][..],
            ImplicitPointer {
                die: 16,
                offset: -4,
            },
        ),
        (
            &[0x50, 0x93, 0x04, 0x91, 0x50, 0x93, 0x04][..],
            Pieces(vec![(Some(Register(0)), 32), (Some(Frame(-48)), 32)]),
        ),
        (
            &[0x93, 0x04, 0x51, 0x93, 0x04][..],
            Pieces(vec![(None, 32), (Some(Register(1)), 32)]),
        ),
        (
            &[0x50, 0x9d, 0x03, 0x00][..],
            Pieces(vec![(Some(Register(0)), 3)]),
        ),
        (
            &[0x30, 0x9f, 0x93, 0x04][..],
            Pieces(vec![(Some(StackValue), 32)]),
        ),
    ] {
        assert_eq!(classify(bytes, 4), Some(expected), "{bytes:x?}");
    }
    let mut pointer = vec![0xa0];
    pointer.extend(0x20u64.to_le_bytes());
    pointer.push(0x00);
    assert_eq!(
        classify(&pointer, 8),
        Some(ImplicitPointer { die: 32, offset: 0 })
    );
}

#[test]
fn register_values_are_only_bare_register_contents() {
    assert_eq!(register_value(&[0x7c, 0x00, 0x9f], 4), Some(12));
    assert_eq!(register_value(&[0x92, 0x21, 0x00, 0x9f], 4), Some(33));
    assert_eq!(register_value(&[0x76, 0x08, 0x9f], 4), None);
    assert_eq!(register_value(&[0x7c, 0x00], 4), None);
    assert_eq!(register_value(&[0x7c, 0x00, 0x9f, 0x23, 0x01], 4), None);
    assert_eq!(register_value(&[0x50, 0x9f], 4), None);
}

#[test]
fn classify_rejects_malformed_and_unrepresentable_expressions() {
    for bytes in [
        &[][..],
        &[0x91][..],
        &[0x92, 0x21][..],
        &[0x9e, 0x04, 0xaa][..],
        &[0xa3, 0x02, 0x55][..],
        &[0x9f][..],
        &[0x30][..],
        &[0x91, 0x50, 0x06][..],
        &[0x91, 0x50, 0x91, 0x50][..],
        &[0x50, 0x23, 0x04][..],
        &[0x30, 0x9f, 0x23, 0x01][..],
        &[0xa3, 0x01, 0x55, 0x23, 0x01][..],
        &[0xa5, 0x06, 0x10][..],
        &[0x30, 0x93, 0x04][..],
        &[0x91, 0x50, 0x93, 0x04, 0x91, 0x50][..],
    ] {
        assert_eq!(classify(bytes, 4), None, "{bytes:x?}");
    }
    let mut overflow = vec![0x9c, 0x23];
    overflow.extend([0xff; 9]);
    overflow.push(0x01);
    assert_eq!(classify(&overflow, 4), None);
}

#[test]
fn stack_offsets_follow_the_frame_base_and_cfa() {
    use Location::*;
    for (location, base, base_reg, expected) in [
        (Frame(-48), Some(-16), None, Some(-64)),
        (Frame(-48), None, None, None),
        (Breg { reg: 6, offset: 16 }, Some(-16), Some(6), Some(0)),
        (Breg { reg: 7, offset: 16 }, Some(-16), Some(6), None),
        (Breg { reg: 6, offset: 16 }, None, Some(6), None),
        (Cfa(16), None, None, Some(24)),
        (Register(0), Some(0), Some(0), None),
        (StackValue, Some(0), None, None),
        (Frame(i64::MAX), Some(1), None, None),
    ] {
        assert_eq!(
            stack_offset(&location, base, base_reg, 8),
            expected,
            "{location:?}"
        );
    }
}
