use super::*;

#[test]
fn intel_hex_flattens_with_the_linear_base_and_entry() {
    let hex = ":020000040800F2\n:0400000001020304F2\n:04000500AABBCCDDE9\n:0400000508000101ED\n:00000001FF\n";
    let Some(Container::Flat(f)) = detect(hex.as_bytes()).unwrap() else {
        panic!()
    };
    assert_eq!(f.base, 0x0800_0000);
    assert_eq!(f.bytes, [1, 2, 3, 4, 0xff, 0xaa, 0xbb, 0xcc, 0xdd]);
    assert_eq!(f.entries, [0x0800_0101]);
}

#[test]
fn uimage_names_processor_base_and_thumb_entry() {
    let mut b = vec![0u8; 64];
    b[..4].copy_from_slice(&[0x27, 0x05, 0x19, 0x56]);
    b[12..16].copy_from_slice(&8u32.to_be_bytes());
    b[16..20].copy_from_slice(&0x8000u32.to_be_bytes());
    b[20..24].copy_from_slice(&0x8001u32.to_be_bytes());
    b[29] = 2;
    b.extend([0x70, 0x47, 0, 0, 0, 0, 0, 0]);
    let Some(Container::Flat(f)) = detect(&b).unwrap() else {
        panic!()
    };
    assert_eq!(
        (f.target.as_deref(), f.base, f.entries.as_slice(), f.thumb),
        (Some("ARM:LE:32:v7"), 0x8000, &[0x8000u64][..], true)
    );
}

#[test]
fn a_bios_image_maps_below_one_megabyte_with_tracked_segments() {
    let mut b = vec![0u8; 0x20000];
    b[0x1fff0..0x1fff5].copy_from_slice(&[0xea, 0x5b, 0xe0, 0x00, 0xf0]);
    let Some(Container::Flat(f)) = detect(&b).unwrap() else {
        panic!()
    };
    assert_eq!(
        (f.base, f.entries.as_slice(), f.bytes.len()),
        (0xe0000, &[0xffff0u64][..], 0x20000)
    );
    assert_eq!(
        f.asserts,
        [
            "register CS 0xf000 0xf0000+0x10000",
            "register CS 0xe000 0xe0000+0x10000"
        ]
    );
    assert_eq!(bios_flash(&b).unwrap().base, 0xfffe_0000);
    b[0x1fff0] = 0x90;
    b[0x1fff1] = 0x90;
    assert!(detect(&b).unwrap().is_none());
}

fn uimage_header(arch: u8, comp: u8, payload: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 64];
    b[..4].copy_from_slice(&[0x27, 0x05, 0x19, 0x56]);
    b[12..16].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    b[29] = arch;
    b[31] = comp;
    b.extend_from_slice(payload);
    b
}

#[test]
fn a_truncated_uimage_header_is_an_error() {
    let b = uimage_header(2, 0, &[]);
    assert_eq!(detect(&b[..28]).unwrap_err(), "short uImage header");
    assert_eq!(detect(&b[..30]).unwrap_err(), "short uImage header");
}

#[test]
fn a_gzip_uimage_past_the_span_limit_is_an_error() {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let chunk = vec![0u8; 1 << 20];
    for _ in 0..MAX_SPAN >> 20 {
        gz.write_all(&chunk).unwrap();
    }
    gz.write_all(&[0]).unwrap();
    let b = uimage_header(2, 1, &gz.finish().unwrap());
    assert!(detect(&b).unwrap_err().contains("larger than"));
}

#[test]
fn uimage_riscv_width_and_mips_order_come_from_the_code() {
    // addi a0,a0,1 and sw a0,0(sp): RV32I.
    let rv32: Vec<u8> = [0x0015_0513u32, 0x00a1_2023]
        .repeat(128)
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    // ld a0,0(sp), sd a0,8(sp), addiw a0,a0,1.
    let rv64: Vec<u8> = [0x0001_3503u32, 0x00a1_3423, 0x0015_051b]
        .repeat(16)
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let target = |arch, code: &[u8]| match detect(&uimage_header(arch, 0, code)).unwrap() {
        Some(Container::Flat(f)) => f.target,
        _ => panic!(),
    };
    assert_eq!(target(26, &rv32).as_deref(), Some("RISCV:LE:32:default"));
    assert_eq!(
        target(26, &rv32[..64]).as_deref(),
        Some("RISCV:LE:64:default"),
        "too little code to rule RV64 out"
    );
    assert_eq!(target(26, &rv64).as_deref(), Some("RISCV:LE:64:default"));
    assert_eq!(target(5, &[0; 16]), None);
    assert_eq!(
        target(5, &0x03e0_0008u32.to_le_bytes()).as_deref(),
        Some("MIPS:LE:32:default")
    );
}

#[test]
fn malformed_hex_records_are_not_containers() {
    assert_eq!(detect(b"S101FE\n").unwrap(), None);
    assert_eq!(detect(":0\u{e9}0\n".as_bytes()).unwrap(), None);
    assert_eq!(detect("S10\u{e9}0\n".as_bytes()).unwrap(), None);
}

fn bflt_header(bss_end: u32) -> Vec<u8> {
    let mut b = vec![0u8; 0x40];
    b[..4].copy_from_slice(b"bFLT");
    for (i, v) in [(1, 4u32), (2, 0x40), (3, 0x40), (4, 0x40), (5, bss_end)] {
        b[4 * i..4 * i + 4].copy_from_slice(&v.to_be_bytes());
    }
    b
}

#[test]
fn bflt_leaves_the_processor_unstated_and_bounds_its_bss() {
    let Some(Container::Flat(f)) = detect(&bflt_header(0x80)).unwrap() else {
        panic!()
    };
    assert_eq!((f.target, f.bytes.len()), (None, 0x80));
    assert!(f.note.is_some());
    assert!(detect(&bflt_header(u32::MAX)).unwrap_err().contains("bss"));
}

#[test]
fn an_mbn_wrapping_an_aarch64_elf64_is_embedded() {
    let mut b = vec![0u8; 0x28];
    b[4..8].copy_from_slice(&3u32.to_le_bytes());
    let mut elf = vec![0u8; 0x40];
    elf[..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2;
    elf[5] = 1;
    elf[18..20].copy_from_slice(&0xb7u16.to_le_bytes());
    b.extend_from_slice(&elf);
    assert!(matches!(
        detect(&b).unwrap(),
        Some(Container::Embedded { bytes, .. }) if bytes == elf
    ));
}

#[test]
fn the_bios_flash_alias_is_entered_at_the_reset_vector() {
    let mut b = vec![0u8; 0x20000];
    b[0x1fff0..0x1fff5].copy_from_slice(&[0xea, 0x5b, 0xe0, 0x00, 0xf0]);
    assert_eq!(bios_flash(&b).unwrap().entries, [0xffff_fff0]);
}

#[test]
fn srec_reads_s3_data_and_s7_entry() {
    let text = "S30900001000DEADBEEFAE\nS70500001000EA\n";
    let Some(Container::Flat(f)) = detect(text.as_bytes()).unwrap() else {
        panic!()
    };
    assert_eq!(
        (f.base, f.bytes.as_slice(), f.entries.as_slice()),
        (0x1000, &[0xde, 0xad, 0xbe, 0xef][..], &[0x1000u64][..])
    );
}
