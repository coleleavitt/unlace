use super::*;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn a_whole_image_is_returned_untouched() {
    let bytes = fixture("macho_unwind_only_arm64");
    let (out, note) = clamp_out_of_file_ranges(bytes.clone());
    assert_eq!(out, bytes);
    assert!(note.is_none());
}

#[test]
fn a_truncated_image_parses_and_maps_after_the_clamp() {
    let mut bytes = fixture("macho_unwind_only_arm64");
    bytes.truncate(0x600);
    let (out, note) = clamp_out_of_file_ranges(bytes);
    let note = note.unwrap();
    assert!(
        note.contains("segment __TEXT") && note.contains("symbol table"),
        "{note}"
    );
    let file = object::File::parse(out.as_slice()).unwrap();
    for seg in object::Object::segments(&file) {
        object::ObjectSegment::data(&seg).unwrap();
    }
    for sec in object::Object::sections(&file) {
        object::ObjectSection::data(&sec).unwrap();
    }
}

#[test]
fn cryptid_one_is_named_and_zero_is_not() {
    let mut bytes = fixture("macho_unwind_only_arm64");
    assert!(encryption_note(&bytes).is_none());
    let (_, at, _) = commands(&bytes)
        .into_iter()
        .find(|c| c.0 == LC_SEGMENT_64)
        .unwrap();
    bytes[at..at + 4].copy_from_slice(&LC_ENCRYPTION_INFO_64.to_le_bytes());
    bytes[at + 8..at + 20].copy_from_slice(&[0, 0x40, 0, 0, 0, 0x40, 0, 0, 1, 0, 0, 0]);
    assert!(encryption_note(&bytes).unwrap().contains("cryptid 1"));
}

/// A 32-bit Mach-O with one `__TEXT` segment and one section, both claiming
/// 0x1000 file bytes the 256-byte file does not hold; `cmdsize` as given.
fn thin32(big: bool, cmdsize: u32) -> Vec<u8> {
    let mut b = vec![0u8; 256];
    let put = |b: &mut Vec<u8>, at: usize, v: u32| {
        let bytes = if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        };
        b[at..at + 4].copy_from_slice(&bytes);
    };
    put(&mut b, 0, MH_MAGIC);
    put(&mut b, 16, 1);
    put(&mut b, 20, 56 + 68);
    put(&mut b, 28, LC_SEGMENT);
    put(&mut b, 32, cmdsize);
    b[36..42].copy_from_slice(b"__TEXT");
    put(&mut b, 28 + 36, 0x1000);
    put(&mut b, 28 + 48, 1);
    let sect = 28 + 56;
    put(&mut b, sect + 36, 0x1000);
    b
}

#[test]
fn a_big_endian_image_is_clamped_in_its_own_byte_order() {
    let (bytes, note) = clamp_out_of_file_ranges(thin32(true, 56 + 68));
    assert!(note.is_some());
    assert_eq!(bytes[28 + 36..28 + 40], 256u32.to_be_bytes());
    assert_eq!(bytes[28 + 56 + 36..28 + 56 + 40], 256u32.to_be_bytes());
}

#[test]
fn a_segment_command_too_short_for_its_sections_is_left_alone() {
    let original = thin32(false, 56);
    let (bytes, note) = clamp_out_of_file_ranges(original.clone());
    assert_eq!((bytes, note), (original, None));
}
