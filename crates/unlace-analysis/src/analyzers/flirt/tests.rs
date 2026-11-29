use super::*;

/// A version-6 signature with one module: prefix `55 48 89 e5`, CRC over the
/// four bytes at offset 32, length 40, public `myfunc`.
const TINY: &str = "49444153474e0600000000000000000000000000000000000000000000000000000007000001000000746573746c6962010400554889e50004bc1628006d7966756e6300";

pub(super) fn tiny() -> Signature {
    Signature::parse(&tiny_bytes()).expect("tiny sig parses")
}

pub(super) fn tiny_bytes() -> Vec<u8> {
    (0..TINY.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&TINY[i..i + 2], 16).unwrap())
        .collect()
}

pub(super) fn code() -> Vec<u8> {
    let mut c = vec![0x55, 0x48, 0x89, 0xe5];
    c.extend([0u8; 28]);
    c.extend([0x90u8; 8]);
    c
}

fn pattern(bytes: &[u8], publics: &[&str]) -> flirtpat::FuncPattern {
    flirtpat::FuncPattern {
        bytes: bytes.iter().map(|b| Some(*b)).collect(),
        publics: publics.iter().map(|s| s.to_string()).collect(),
        refs: Vec::new(),
    }
}

#[test]
fn pattern_collisions_group_functions_that_share_a_pattern_but_not_a_name() {
    let body = [0x55u8, 0x48, 0x89, 0xe5, 0x90, 0x90];
    let unrelated = [0x31u8, 0xc0, 0xc3, 0x90, 0x90, 0x90];
    let patterns = vec![
        pattern(&body, &["alpha"]),
        pattern(&body, &["beta"]),
        pattern(&body, &["alpha"]),
        pattern(&unrelated, &["gamma"]),
    ];
    assert_eq!(
        flirtpat::pattern_collisions(&patterns),
        vec![vec!["alpha".to_string(), "beta".to_string()]]
    );
}

#[test]
fn parses_the_header_and_the_one_module() {
    let s = tiny();
    assert_eq!(s.header.library_name, "testlib");
    assert_eq!(s.header.pattern_len, 32);
    assert_eq!(s.modules.len(), 1);
    assert_eq!(s.modules[0].length, 40);
    assert_eq!(s.modules[0].publics[0].name, b"myfunc");
}

#[test]
fn startup_and_foreign_file_type_signatures_do_not_apply() {
    let mut h = vec![0u8; 41];
    h[..6].copy_from_slice(b"IDASGN");
    assert!(
        applies_to(&h, Some(18)),
        "an unset file-type mask applies to every file"
    );
    h[8..12].copy_from_slice(&(1u32 << 11).to_le_bytes());
    assert!(
        applies_to(&h, Some(11)) && !applies_to(&h, Some(18)),
        "a PE-only library is not tried on an ELF"
    );
    h[16] = 1;
    assert!(
        !applies_to(&h, Some(11)),
        "a startup signature names no function"
    );
}

#[test]
fn trie_crc_and_length_decide_the_match() {
    let s = tiny();
    let matcher = Matcher::new(&s, Endian::Little);
    let good = code();
    let m = matcher.match_at(&good);
    assert_eq!(m.len(), 1);
    assert_eq!(function_name(m[0], 32, false).as_deref(), Some("myfunc"));
    let mut bad_crc = good.clone();
    bad_crc[33] = 0xcc;
    assert!(matcher.match_at(&bad_crc).is_empty());
    let mut bad_prefix = good.clone();
    bad_prefix[1] = 0x00;
    assert!(matcher.match_at(&bad_prefix).is_empty());
    assert!(
        matcher.match_at(&good[..36]).is_empty(),
        "shorter than the module"
    );
}

#[test]
fn a_return_behind_a_landing_pad_is_a_bare_return() {
    use crate::listing::{FlowKind, FlowType, Insn};
    let insn = |addr: u64, len: u32, kind: FlowKind| Insn {
        addr,
        len,
        fall_through: (kind == FlowKind::Fallthrough).then_some(addr + u64::from(len)),
        flow: FlowType {
            kind,
            is_terminal: kind == FlowKind::Return,
            has_fallthrough: kind == FlowKind::Fallthrough,
            ..Default::default()
        },
        flows: Vec::new(),
        mnemonic: String::new().into(),
        operands: String::new(),
        pcode: None,
    };
    let bytes = [
        0xf3, 0x0f, 0x1e, 0xfa, 0xc3, 0xc3, 0xf3, 0x0f, 0x1e, 0xfa, 0x31, 0xc0, 0xc3,
    ];
    let listing = Listing::from_insns_for_test(
        vec![
            insn(0x1000, 4, FlowKind::Fallthrough),
            insn(0x1004, 1, FlowKind::Return),
            insn(0x1005, 1, FlowKind::Return),
            insn(0x1006, 4, FlowKind::Fallthrough),
            insn(0x100a, 2, FlowKind::Fallthrough),
            insn(0x100c, 1, FlowKind::Return),
        ],
        false,
    );
    let image = Image {
        spans: vec![(0x1000, &bytes)],
        x86_fields: true,
        pads: X86_PADS,
    };
    assert!(bare_return(&listing, &image, 0x1000), "endbr64; ret");
    assert!(bare_return(&listing, &image, 0x1005), "ret");
    assert!(
        !bare_return(&listing, &image, 0x1006),
        "endbr64; xor eax, eax; ret"
    );
    let other = Image {
        spans: vec![(0x1000, &bytes)],
        x86_fields: false,
        pads: &[],
    };
    assert!(
        !bare_return(&listing, &other, 0x1000),
        "no landing pads off x86 and AArch64"
    );
}

#[test]
fn matched_names_are_demangled() {
    assert_eq!(
        display_name("_RNvNtCsgEmfK2I1SDS_4core6option13expect_failed"),
        "core::option::expect_failed"
    );
    assert_eq!(
        display_name("j__RNvCsfLfy6EI15iL_7___rustc11___rdl_alloc"),
        "__rustc::j___rdl_alloc"
    );
    assert_eq!(display_name("_ZN3foo3barEv"), "foo::bar");
    assert_eq!(display_name("strlen"), "strlen");
    assert!(same_name(
        "core::option::expect_failed",
        "_RNvNtCsgEmfK2I1SDS_4core6option13expect_failed"
    ));
}

#[test]
fn names_compare_without_decorations() {
    assert!(same_name("_strlen", "strlen"));
    assert!(same_name("j___imp__CreateFileW@28", "CreateFileW"));
    assert!(!same_name("strlen", "strnlen"));
}

#[test]
fn reports_existing_matches_without_changing_rename_results() {
    let signature = tiny();
    let matcher = Matcher::new(&signature, Endian::Little);
    let bytes = code();
    let image = Image {
        spans: vec![(0x1000, &bytes)],
        x86_fields: true,
        pads: X86_PADS,
    };
    let listing = Listing::from_insns_for_test(Vec::new(), false);
    let matchers = [matcher];
    let expected = BTreeMap::from([(0x1000, "myfunc".into())]);
    for sites in [false, true] {
        assert_eq!(
            match_all(
                &matchers,
                &image,
                &listing,
                &[0x1000],
                HashMap::new(),
                sites
            ),
            expected
        );
        assert_eq!(
            accepted_matches(
                &matchers,
                &image,
                &listing,
                &[0x1000],
                HashMap::new(),
                sites
            ),
            expected
        );
        let existing = HashMap::from([(0x1000, "myfunc".into())]);
        assert!(
            match_all(
                &matchers,
                &image,
                &listing,
                &[0x1000],
                existing.clone(),
                sites
            )
            .is_empty()
        );
        assert_eq!(
            accepted_matches(&matchers, &image, &listing, &[0x1000], existing, sites),
            expected
        );
        let elsewhere = HashMap::from([(0x2000, "myfunc".into())]);
        assert!(
            accepted_matches(&matchers, &image, &listing, &[0x1000], elsewhere, sites).is_empty()
        );
    }
}

#[test]
fn reporting_does_not_resolve_identical_names_at_two_entries() {
    let signature = tiny();
    let matchers = [Matcher::new(&signature, Endian::Little)];
    let bytes = code();
    let image = Image {
        spans: vec![(0x1000, &bytes), (0x2000, &bytes)],
        x86_fields: true,
        pads: X86_PADS,
    };
    let listing = Listing::from_insns_for_test(Vec::new(), false);
    for sites in [false, true] {
        assert!(
            match_all(
                &matchers,
                &image,
                &listing,
                &[0x1000, 0x2000],
                HashMap::new(),
                sites
            )
            .is_empty()
        );
        assert!(
            accepted_matches(
                &matchers,
                &image,
                &listing,
                &[0x1000, 0x2000],
                HashMap::new(),
                sites
            )
            .is_empty()
        );
    }
}

#[test]
fn branch_out_of_a_function_is_variable_in_its_pattern() {
    use object::write::{Object, StandardSection, Symbol, SymbolSection};
    use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind, SymbolScope};

    // `f` calls `g` with a rel32 that depends on where the linker put `g`.
    let object_with_callee_at = |callee: usize| {
        let mut text = vec![0xCCu8; 0x80];
        text[..16].copy_from_slice(&[
            0x55, 0xE8, 0, 0, 0, 0, 0xC3, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90,
        ]);
        let disp = (callee as i64 - 6) as i32;
        text[2..6].copy_from_slice(&disp.to_le_bytes());
        text[callee] = 0xC3;
        let mut obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
        let section = obj.section_id(StandardSection::Text);
        let f = obj.append_section_data(section, &text, 16);
        for (name, value, size) in [(&b"f"[..], f, 16), (&b"g"[..], callee as u64, 1)] {
            obj.add_symbol(Symbol {
                name: name.to_vec(),
                value,
                size,
                kind: SymbolKind::Text,
                scope: SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Section(section),
                flags: SymbolFlags::None,
            });
        }
        obj.write().unwrap()
    };
    let pattern_of_f = |bytes: &[u8]| {
        let object = flirtpat::patterns_from_object(bytes).unwrap();
        object
            .patterns
            .into_iter()
            .find(|p| p.publics.first().map(String::as_str) == Some("f"))
            .unwrap()
    };

    let near = pattern_of_f(&object_with_callee_at(0x20)[..]);
    let far = pattern_of_f(&object_with_callee_at(0x40)[..]);
    assert_eq!(near.bytes, far.bytes);
    assert_eq!(&near.bytes[..2], &[Some(0x55), Some(0xE8)]);
    assert_eq!(&near.bytes[2..6], &[None::<u8>; 4]);
    assert_eq!(near.refs, vec![(2, "g".to_string())]);
}

#[test]
fn callee_named_resolves_a_reference_free_signature_at_its_target() {
    // A reference to a function no listing names resolves through that
    // function's own reference-free signature (`callee_named`), not through
    // the listing.
    let signature = tiny();
    let matchers = [Matcher::new(&signature, Endian::Little)];
    let bytes = code();
    let image = Image {
        spans: vec![(0x1000, &bytes)],
        x86_fields: true,
        pads: X86_PADS,
    };
    assert!(callee_named(&matchers, &image, 0x1000, "myfunc"));
    assert!(!callee_named(&matchers, &image, 0x1000, "othername"));
    assert!(!callee_named(&matchers, &image, 0x3000, "myfunc"));
}
