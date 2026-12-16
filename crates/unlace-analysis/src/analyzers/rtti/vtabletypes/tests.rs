use super::*;

#[test]
fn method_names_come_from_the_mangled_symbol() {
    assert_eq!(method_name("_ZNK6Square4areaEi").as_deref(), Some("area"));
    assert_eq!(
        method_name("_ZN6SquareD0Ev").as_deref(),
        Some("deleting_dtor")
    );
    assert_eq!(method_name("_ZN6SquareD1Ev").as_deref(), Some("dtor"));
    assert_eq!(method_name("_ZThn16_N2MI2m2Ei").as_deref(), Some("m2"));
    assert_eq!(method_name("_ZTv0_n24_N2VD2vbEi").as_deref(), Some("vb"));
    assert_eq!(method_name("_ZN2ns3VecIiE4pushEi").as_deref(), Some("push"));
    assert_eq!(method_name("main"), None);
}

#[test]
fn loader_filled_slots_are_not_foldable_words() {
    let slots = [Some(1), Some(2), None, Some(3), None, None];
    assert_eq!(
        filled_runs(0x1000, &slots, 8),
        [(0x1000, 0x100f), (0x1018, 0x101f)]
    );
    assert!(filled_runs(0x1000, &[None], 8).is_empty());
}

#[test]
fn a_bases_virtual_edge_does_not_place_the_virtual_base_in_the_derived_class() {
    // B : virtual V puts V at 16 in a B object; D : B puts V at 40 in a D.
    let v = TypeInfo::for_test(0x10, "V", Vec::new(), Vec::new());
    let b = TypeInfo::for_test(0x20, "B", vec![(0x10, 16)], vec![(0x10, -24)]);
    let d = TypeInfo::for_test(0x30, "D", vec![(0x20, 0), (0x10, 40)], Vec::new());
    let by_addr: HashMap<u64, &TypeInfo> = [&v, &b, &d].into_iter().map(|t| (t.addr, t)).collect();
    let mut subs = subobjects(0x30, &by_addr);
    subs.sort_unstable();
    assert_eq!(subs, [(0x10, 40), (0x20, 0)]);
    assert_eq!(subobjects(0x20, &by_addr), [(0x10, 16)]);
}

#[test]
fn struct_names_are_innermost_and_template_free() {
    assert_eq!(struct_name("IShape"), "IShape");
    assert_eq!(struct_name("leveldb::TableBuilder"), "TableBuilder");
    assert_eq!(struct_name("ns::Vec<std::pair<int, int> >"), "Vec");
    assert_eq!(struct_name("(anonymous namespace)::Hidden"), "Hidden");
}
