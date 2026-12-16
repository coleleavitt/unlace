//! (unlace) A segmented ESP application image has no contiguous object view: its
//! container file is not the image, so mapping it at the load base would put the
//! header and segment table where code is loaded.
//!
//! Fixture: `esprom_esp32.bin`, built by `esprom_esp32.py`.

use std::path::PathBuf;

use unlace_console::engine::bootstrap_from_image_with_isa;

#[test]
fn a_segmented_esp_image_gets_no_view_of_its_container() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let specs = vec![root.join("specs").to_string_lossy().to_string()];
    let fixture = root.join("crates/unlace-analysis/tests/fixtures/esprom_esp32.bin");
    let prog = bootstrap_from_image_with_isa(fixture.to_str().unwrap(), "", &specs, None)
        .expect("bootstrap the fixture");
    assert!(prog.object_view().is_none());
}
