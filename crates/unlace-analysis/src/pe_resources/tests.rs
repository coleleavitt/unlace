//! Pins `resource_entries` against a fixture whose resource tree is known.
//! The expected records were read from the fixture's resource directory
//! (type, name, language, data RVA, data size) and cross-checked by an
//! independent walk of the raw directory bytes.

use object::read::pe::PeFile32;

use super::{PeResourceEntry, resource_entries};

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
