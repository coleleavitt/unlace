use super::*;

#[test]
fn table_names_are_unique_and_runtime_spelled() {
    let mut names: Vec<&str> = RUNTIME.iter().map(|(n, _)| *n).collect();
    names.sort_unstable();
    let total = names.len();
    names.dedup();
    assert_eq!(names.len(), total, "a runtime entry point is listed twice");
    assert!(
        names
            .iter()
            .all(|n| n.starts_with("swift_") || n.starts_with("_swift_stdlib_"))
    );
}

#[test]
fn concurrency_table_is_sorted_and_apart_from_the_runtime_table() {
    let table = super::super::swiftconcurrency::CONCURRENCY;
    assert!(table.windows(2).all(|w| w[0].name < w[1].name));
    assert!(
        table
            .iter()
            .all(|e| RUNTIME.iter().all(|(n, _)| *n != e.name))
    );
    assert!(table.iter().all(|e| {
        e.context
            .is_none_or(|i| e.params.get(i).is_some_and(|p| p.0 == Ctx))
    }));
    let switch = table
        .iter()
        .find(|e| e.name == "swift_task_switch")
        .unwrap();
    assert_eq!(switch.context, Some(0));
    assert_eq!(switch.params.len(), 3);
}

#[test]
fn custom_rr_names_name_their_register() {
    assert_eq!(custom_rr_register("swift_retain_x19"), Some((true, 19)));
    assert_eq!(custom_rr_register("swift_release_x8"), Some((false, 8)));
    assert_eq!(
        custom_rr_register("swift_release_x0"),
        None,
        "x0 is the plain entry point"
    );
    assert_eq!(custom_rr_register("swift_retain_x16"), None, "call glue");
    assert_eq!(custom_rr_register("swift_retain_x18"), None, "reserved");
    assert_eq!(
        custom_rr_register("swift_retain_x29"),
        None,
        "the frame pointer"
    );
    assert_eq!(custom_rr_register("swift_retain"), None);
    assert_eq!(custom_rr_register("swift_retain_xa"), None);
    assert_eq!(
        custom_rr_register("swift_bridgeObjectRelease_x20"),
        Some((false, 20))
    );
    assert_eq!(
        custom_rr_register("swift_bridgeObjectRetain_x1"),
        Some((true, 1))
    );
    assert_eq!(
        custom_rr_register("swift_bridgeObjectRetain_x18"),
        None,
        "reserved"
    );
    assert_eq!(custom_rr_register("swift_retain_n_x1"), None);
    assert_eq!(CUSTOM_RR_REGISTERS.len(), 25);
}

fn factory(ptr: i32) -> unlace_decomp::dtype::TypeFactoryImpl {
    let types = unlace_decomp::dtype::TypeFactoryImpl::new();
    types.set_default_alignment_map();
    types.set_max_basetype_size(8);
    types.setup_sizes(Some(ptr), ptr, 4);
    types
        .set_core_type("char", 1, type_metatype::TYPE_INT, true)
        .unwrap();
    types.cache_core_types().unwrap();
    types
}

fn proto<'a>(protos: &'a [PrototypePieces], name: &str) -> &'a PrototypePieces {
    protos.iter().find(|p| p.name == name).unwrap()
}

#[test]
fn words_and_pairs_follow_the_pointer_size() {
    for ptr in [4, 8] {
        let tf = factory(ptr);
        let protos = prototypes(&tf, ptr);
        let alloc = proto(&protos, "swift_allocObject");
        assert_eq!(alloc.intypes[1].get_size(), ptr, "size_t on {ptr}-byte");
        let response = proto(&protos, "swift_getGenericMetadata")
            .outtype
            .clone()
            .unwrap();
        assert_eq!(response.get_size(), 2 * ptr);
        assert_eq!(response.get_field(1).unwrap().offset, ptr);
        let boxed = proto(&protos, "swift_allocBox").outtype.clone().unwrap();
        assert_eq!(boxed.get_size(), 2 * ptr);
    }
}

#[test]
fn type_name_functions_return_a_name_and_its_length() {
    let tf = factory(8);
    let protos = prototypes(&tf, 8);
    for name in ["swift_getTypeName", "swift_getMangledTypeName"] {
        let out = proto(&protos, name).outtype.clone().unwrap();
        assert_eq!(out.get_name(), "swift.TypeNamePair");
        assert_eq!(out.get_field(0).unwrap().name, "data");
        assert_eq!(out.get_field(1).unwrap().name, "length");
    }
}
