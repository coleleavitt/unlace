use super::*;

fn le(words: &[u16]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

#[test]
fn every_helper_is_named_at_its_entry() {
    let mut code = le(&[0x4770]);
    let mut expect = Vec::new();
    for (name, words) in HELPERS {
        expect.push((0x8000 + code.len() as u64, name));
        code.extend(le(words));
        code.extend(le(&[0xbf00]));
    }
    assert_eq!(scan_bytes(&code, 0x8000, false), expect);
}

#[test]
fn big_endian_code_matches_only_when_read_big_endian() {
    let code: Vec<u8> = HELPERS[0].1.iter().flat_map(|w| w.to_be_bytes()).collect();
    assert_eq!(
        scan_bytes(&code, 0, true),
        vec![(0, "__gnu_thumb1_case_uqi")]
    );
    assert!(scan_bytes(&code, 0, false).is_empty());
}

#[test]
fn odd_offset_one_changed_halfword_and_truncation_reject() {
    let mut code = vec![0];
    code.extend(le(HELPERS[0].1));
    assert!(scan_bytes(&code, 0, false).is_empty());
    let mut words = HELPERS[2].1.to_vec();
    words[3] = 0x0080;
    assert!(scan_bytes(&le(&words), 0, false).is_empty());
    let words = HELPERS[4].1;
    assert!(scan_bytes(&le(&words[..words.len() - 1]), 0, false).is_empty());
}

#[test]
fn stripped_cortex_m0_fixture_names_and_tags_every_helper() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thumb1case_le32");
    let bytes = std::fs::read(path).expect("fixture");
    let file = object::File::parse(&*bytes).expect("parse fixture");
    let mut out = AnalysisOutput::default();
    scan(&file, &mut out);
    let named: Vec<(u64, &str)> = out
        .symbols
        .iter()
        .map(|s| (s.addr, s.name.as_str()))
        .collect();
    assert_eq!(
        named,
        vec![
            (0x20198, "__gnu_thumb1_case_uqi"),
            (0x201aa, "__gnu_thumb1_case_sqi"),
            (0x201bc, "__gnu_thumb1_case_uhi"),
            (0x201d0, "__gnu_thumb1_case_shi"),
            (0x201e4, "__gnu_thumb1_case_si"),
        ]
    );
    assert_eq!(out.fid_names.len(), 5);
    assert_eq!(out.call_fixups.len(), 5);
    let tagged: Vec<u64> = out.call_fixups.iter().filter_map(|f| f.addr).collect();
    assert_eq!(tagged, vec![0x20198, 0x201aa, 0x201bc, 0x201d0, 0x201e4]);
}

#[test]
fn an_image_for_another_architecture_is_not_scanned() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thumb1case_le32");
    let mut bytes = std::fs::read(path).expect("fixture");
    bytes[18..20].copy_from_slice(&62u16.to_le_bytes());
    let Ok(file) = object::File::parse(&*bytes) else {
        return;
    };
    let mut out = AnalysisOutput::default();
    scan(&file, &mut out);
    assert!(out.symbols.is_empty() && out.call_fixups.is_empty());
}

#[test]
fn every_armcc_switch8_form_is_named_and_tagged_once() {
    let mut code = Vec::new();
    let mut expect = Vec::new();
    for (name, words) in HELPERS.iter().filter(|(n, _)| *n == "__ARM_common_switch8") {
        expect.push((0x1000 + code.len() as u64, *name));
        code.extend(le(words));
    }
    assert_eq!(expect.len(), 3);
    assert_eq!(scan_bytes(&code, 0x1000, false), expect);
}

fn le32(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

#[test]
fn every_arm_mode_helper_is_named_at_a_word_boundary() {
    let mut code = le32(&[0xe1a00000]);
    let mut expect = Vec::new();
    for (name, words) in ARM_HELPERS {
        expect.push((0x8000 + code.len() as u64, name));
        code.extend(le32(words));
    }
    assert_eq!(scan_bytes(&code, 0x8000, false), expect);
    let be: Vec<u8> = ARM_HELPERS[3]
        .1
        .iter()
        .flat_map(|w| w.to_be_bytes())
        .collect();
    assert_eq!(scan_bytes(&be, 0, true), [(0, "___switch32")]);
}

#[test]
fn an_arm_mode_helper_off_a_word_boundary_or_changed_is_not_named() {
    let mut code = vec![0, 0];
    code.extend(le32(ARM_HELPERS[0].1));
    assert!(scan_bytes(&code, 0, false).is_empty());
    let mut words = ARM_HELPERS[1].1.to_vec();
    words[2] = 0x37de1000;
    assert!(scan_bytes(&le32(&words), 0, false).is_empty());
}

/// Every helper this pass names is a call-fixup target of the compiler specs
/// an ARM image can load with, so a named helper's callers get the fixup.
#[test]
fn every_helper_is_a_fixup_target_of_the_arm_cspecs() {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../specs/Ghidra/Processors/ARM/data/languages"
    );
    let names: std::collections::BTreeSet<&str> = HELPERS
        .iter()
        .map(|(n, _)| *n)
        .chain(ARM_HELPERS.iter().map(|(n, _)| *n))
        .collect();
    for cspec in ["ARM.cspec", "ARM_v45.cspec", "ARM_apcs.cspec"] {
        let text = std::fs::read_to_string(format!("{dir}/{cspec}")).unwrap();
        for name in &names {
            assert!(
                text.contains(&format!("<target name=\"{name}\"/>")),
                "{cspec} has no fixup for {name}"
            );
        }
    }
}

/// A helper at an even address is found even in a section whose base is odd.
#[test]
fn alignment_is_of_the_address_not_the_section() {
    let (name, words) = HELPERS[0];
    let mut code = vec![0u8];
    code.extend(words.iter().flat_map(|w| w.to_le_bytes()));
    let hits = scan_bytes(&code, 0x1001, false);
    assert_eq!(hits, vec![(0x1002, name)]);
}
