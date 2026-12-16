use super::*;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

#[test]
fn both_variants_round_trip_edk2_tianocompress_output() {
    let plain = fixture("uefi_diskio_x64.efi");
    assert_eq!(
        decompress(&fixture("uefi_diskio_x64.tiano"), Variant::Tiano).unwrap(),
        plain
    );
    assert_eq!(
        decompress(&fixture("uefi_diskio_x64.eficomp"), Variant::Efi).unwrap(),
        plain
    );
    assert_eq!(
        decompress_either(&fixture("uefi_diskio_x64.tiano"), Variant::Efi).unwrap(),
        plain
    );
}

#[test]
fn a_truncated_stream_is_an_error() {
    let data = fixture("uefi_diskio_x64.tiano");
    assert!(decompress(&data[..data.len() / 2], Variant::Tiano).is_err());
}

#[test]
fn a_stream_needing_bytes_past_its_compressed_size_is_an_error() {
    let mut data = fixture("uefi_diskio_x64.tiano");
    let comp = u32::from_le_bytes(data[..4].try_into().unwrap());
    data[..4].copy_from_slice(&(comp - 16).to_le_bytes());
    assert!(decompress(&data, Variant::Tiano).is_err());
}

/// `(value, width)` fields packed most-significant bit first after an
/// EFI/Tiano size header.
fn stream(orig: u32, fields: &[(u32, u32)]) -> Vec<u8> {
    let mut bits = Vec::new();
    for &(v, n) in fields {
        bits.extend((0..n).rev().map(|i| (v >> i) & 1 == 1));
    }
    let body: Vec<u8> = bits
        .chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |a, (i, &b)| a | u8::from(b) << (7 - i))
        })
        .collect();
    let mut out = (body.len() as u32).to_le_bytes().to_vec();
    out.extend(orig.to_le_bytes());
    out.extend(body);
    out
}

#[test]
fn a_single_symbol_table_out_of_range_is_an_error() {
    let fields = |c: u32| [(1, 16), (0, 5), (0, 5), (0, 9), (c, 9), (0, 4), (0, 4)];
    assert_eq!(
        decompress(&stream(1, &fields(0x41)), Variant::Efi).unwrap(),
        b"A"
    );
    assert!(decompress(&stream(1, &fields(NC as u32)), Variant::Efi).is_err());
}
