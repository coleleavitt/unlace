//! Pins `resource_entries` against a fixture whose resource tree is known.
//! The expected records were read from the fixture's resource directory
//! (type, name, language, data RVA, data size) and cross-checked by an
//! independent walk of the raw directory bytes.

use object::read::pe::PeFile32;

use super::{PeResourceEntry, resource_entries, walk_directory};

fn record(type_id: u32, name_id: u32, language: u32, rva: u32, size: u32) -> PeResourceEntry {
    PeResourceEntry {
        type_id,
        name_id,
        language,
        rva,
        size,
    }
}

#[test]
fn stdcallpop_i386_resource_tree_is_flattened() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/stdcallpop_pe_i386.exe"
    );
    let data = std::fs::read(path).expect("fixture is readable");
    let file = PeFile32::parse(data.as_slice()).expect("fixture is a PE32 image");
    let got = resource_entries(&file, data.as_slice());
    assert_eq!(
        got,
        vec![
            record(3, 1, 1040, 39056, 744),
            record(5, 101, 1040, 37216, 868),
            record(5, 103, 1040, 38088, 964),
            record(14, 102, 1040, 39800, 20),
            record(16, 1, 1040, 39824, 856),
        ]
    );
}

/// Every entry of the root table points back at the root: without a visit budget the walk
/// would take 16^9 steps.
#[test]
fn a_table_that_points_at_itself_is_walked_in_bounded_time() {
    let entries = 16u16;
    let mut raw = vec![0u8; 16];
    raw[14..16].copy_from_slice(&entries.to_le_bytes());
    for id in 0..u32::from(entries) {
        raw.extend_from_slice(&id.to_le_bytes());
        raw.extend_from_slice(&0x8000_0000u32.to_le_bytes());
    }
    let dir = object::read::pe::ResourceDirectory::new(&raw);
    let root = dir.root().expect("a table");
    let started = std::time::Instant::now();
    assert!(walk_directory(dir, &root).is_empty());
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}
