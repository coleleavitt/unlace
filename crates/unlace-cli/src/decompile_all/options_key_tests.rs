use super::*;

fn identity() -> unlace_project::BinaryIdentity {
    unlace_project::BinaryIdentity {
        sha256: "00".repeat(32),
        path: None,
        size: None,
    }
}

/// `--isa` decides how ARM bytes decode and a raw image's `--entry` decides where
/// discovery starts, so a stored result set must not answer for another of either.
#[test]
fn the_options_key_covers_the_isa_and_the_entry_seeds() {
    let plain = options_key(&Args::serial(), &identity());
    let thumb = Args {
        isa: Some(ArmIsa::Thumb),
        ..Args::serial()
    };
    let arm = Args {
        isa: Some(ArmIsa::Arm),
        ..Args::serial()
    };
    let seeded = Args {
        entry_seeds: vec![EntrySelector::Numeric(0x4001)],
        ..Args::serial()
    };
    let keys = [
        plain,
        options_key(&thumb, &identity()),
        options_key(&arm, &identity()),
        options_key(&seeded, &identity()),
    ];
    let distinct: std::collections::BTreeSet<_> = keys.iter().collect();
    assert_eq!(distinct.len(), keys.len(), "{keys:?}");
}

/// A raw image is loaded from its `--addr` selectors as well as its `--entry` seeds, so
/// there they key the result set; on an object file they only select, and do not.
#[test]
fn a_raw_images_addr_seeds_key_the_result_set() {
    let raw = |addrs: Vec<EntrySelector>| Args {
        raw_image: true,
        addrs,
        ..Args::serial()
    };
    let object = |addrs: Vec<EntrySelector>| Args {
        addrs,
        ..Args::serial()
    };
    assert_ne!(
        options_key(&raw(vec![EntrySelector::Numeric(0x100)]), &identity()),
        options_key(&raw(vec![EntrySelector::Numeric(0x200)]), &identity())
    );
    assert_eq!(
        options_key(&object(vec![EntrySelector::Numeric(0x100)]), &identity()),
        options_key(&object(vec![EntrySelector::Numeric(0x200)]), &identity())
    );
}
