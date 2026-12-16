//! (unlace `esprom`) One chip's ROM names and memory map per loaded file: a
//! later commit under another chip, or none, is refused instead of leaving the
//! first chip's names and volatile ranges beside the second's.
//!
//! Fixture: `esprom_esp32.bin`, built by `esprom_esp32.py`.

use std::path::PathBuf;

use unlace_console::engine::bootstrap_from_image_with_isa;
use unlace_decomp::esprom::{EspChip, EspRom};

#[test]
fn a_second_chip_is_refused_after_the_first_applied() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let specs = vec![root.join("specs").to_string_lossy().to_string()];
    let fixture = root.join("crates/unlace-analysis/tests/fixtures/esprom_esp32.bin");
    let mut prog = bootstrap_from_image_with_isa(fixture.to_str().unwrap(), "", &specs, None)
        .expect("bootstrap the fixture");
    prog.commit_pending_analysis()
        .expect("the image's own chip");
    prog.commit_pending_analysis().expect("the same chip again");
    prog.arch_mut()
        .unlace_options
        .set(EspRom::Chip(EspChip::Esp32C3));
    let err = prog.commit_pending_analysis().unwrap_err().to_string();
    assert!(
        err.contains("esp32") && err.contains("load the file again"),
        "{err}"
    );
    prog.arch_mut().unlace_options.set(EspRom::Off);
    assert!(prog.commit_pending_analysis().is_err());
}
