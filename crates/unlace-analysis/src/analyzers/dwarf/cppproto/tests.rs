use super::super::DieSnap;
use super::*;

fn factory() -> unlace_decomp::dtype::TypeFactoryImpl {
    let f = unlace_decomp::dtype::TypeFactoryImpl::new();
    f.set_default_alignment_map();
    f.set_max_basetype_size(8);
    f.setup_sizes(Some(8), 8, 4);
    let _ = f.cache_core_types();
    f
}

/// Locals of nested lexical blocks and inlined calls are collected, and a
/// shadowed name is suffixed as the name-only collector does.
#[test]
fn nested_and_inlined_locals_are_collected_with_unique_names() {
    let mut dies: BTreeMap<usize, DieSnap> = BTreeMap::new();
    let mut int = DieSnap::new(gimli::DW_TAG_base_type, 1);
    int.byte_size = Some(4);
    dies.insert(1, int);
    let var = |name: &str, fbreg: i64| {
        let mut v = DieSnap::new(gimli::DW_TAG_variable, 3);
        v.name = name.into();
        v.type_ref = Some(1);
        v.fbreg_location = Some(fbreg);
        v
    };
    dies.insert(10, var("i", -20));
    dies.insert(11, var("i", -24));
    dies.insert(12, var("t", -28));
    let mut block = DieSnap::new(gimli::DW_TAG_lexical_block, 2);
    block.children = vec![11];
    dies.insert(20, block);
    let mut inlined = DieSnap::new(gimli::DW_TAG_inlined_subroutine, 2);
    inlined.children = vec![12];
    dies.insert(21, inlined);
    let mut sub = DieSnap::new(gimli::DW_TAG_subprogram, 1);
    sub.children = vec![10, 20, 21];
    let types = factory();
    let mut out = Vec::new();
    collect_fbreg_locals(0x1000, &sub, &dies, &types, 1, 8, &mut out);
    let names: Vec<&str> = out.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["i", "i_2", "t"]);
}
