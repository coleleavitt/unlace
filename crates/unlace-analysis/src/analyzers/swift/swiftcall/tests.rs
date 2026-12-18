use super::*;

#[test]
fn branch_targets_decode() {
    // bl #-0x10 at 0x1000; b #+8 at 0x2000.
    assert_eq!(branch26(0x1000, 0x97ff_fffc), 0x0ff0);
    assert_eq!(branch26(0x2000, 0x1400_0002), 0x2008);
    // call rel32 -0x20 at 0x3000.
    let call = [0xe8, 0xe0, 0xff, 0xff, 0xff];
    assert_eq!(rel32(0x3000, &call, 0), Some(0x2fe5));
}

fn member_of(symbol: &str) -> Option<(SelfIs, bool)> {
    let tree = demangle_swift_tree(symbol)?;
    let [entity] = tree.children.as_slice() else {
        return None;
    };
    member(entity).map(|(_, is, throws)| (is, throws))
}

#[test]
fn property_observers_take_self() {
    assert!(member_of("$s1m1KC1vSivw") == Some((SelfIs::Instance, false)));
    assert!(member_of("$s1m1KC1vSivW") == Some((SelfIs::Instance, false)));
    assert!(member_of("$s1m1SV1wSivW") == Some((SelfIs::Instance, false)));
    assert!(member_of("$s1m1gSivW").is_none());
}

#[test]
fn async_imports_are_named_both_ways() {
    let names = [
        "$sScTss5NeverORszABRs_rlE5yieldyyYaFZ",
        "$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZ",
        "$sSS9hasPrefixySbSSF",
        "swift_task_alloc",
    ];
    let found = async_imports(names.into_iter());
    let get = |n: &str| {
        found
            .iter()
            .find(|(name, _)| name == n)
            .map(|(_, throws)| *throws)
    };
    assert_eq!(get(names[0]), Some(false));
    assert_eq!(get(names[1]), Some(true));
    assert_eq!(get("Swift.Task.yield()"), Some(false));
    assert_eq!(get(names[2]), None);
    assert_eq!(found.len(), 4);
}

#[test]
fn imported_requirement_thunks_that_throw_bind() {
    let thunk =
        "$ss7DecoderP9container7keyedBys22KeyedDecodingContainerVyqd__Gqd__m_tKs9CodingKeyRd__lFTj";
    assert_eq!(
        throwing_import(thunk),
        Some(Imported::Member { maybe_self: false })
    );
    assert_eq!(
        throwing_import(
            "$ss7DecoderP9container7keyedBys22KeyedDecodingContainerVyqd__Gqd__m_ts9CodingKeyRd__lFTj"
        ),
        None
    );
}

fn binder<'t, 'a>(types: &'t Types<'a>) -> Binder<'t, 'a> {
    Binder {
        types,
        bound: BTreeMap::new(),
        declared: BTreeMap::new(),
        undeclared: BTreeSet::new(),
        class_bound: HashSet::new(),
        free: Vec::new(),
        stubs: HashSet::new(),
    }
}

fn entity(symbol: &str) -> NodeRef {
    let tree = demangle_swift_tree(symbol).unwrap();
    Rc::clone(tree.first().unwrap())
}

/// A pointer to `int8_t`, standing in for a `self` type.
fn some_self(types: &Types) -> Option<Rc<Datatype>> {
    let t = types
        .tf
        .get_base(8, unlace_decomp::dtype::type_metatype::TYPE_INT)
        .ok()?;
    types.tf.get_type_pointer(8, t, 1).ok()
}

fn param_names(d: &Declared) -> Vec<&str> {
    d.params.iter().map(|(n, _)| n.as_str()).collect()
}

#[test]
fn free_async_functions_and_their_partials_take_the_async_model() {
    super::super::swifttypes::tests::with_types(|types| {
        let f = types.namer.code[0].0;
        let regs = Registers::for_arch(object::Architecture::X86_64).unwrap();
        let symbols = [
            (f, "$s1m2fayS2iYaF".to_string()),
            (f + 0x10, "$s1m2fayS2iYaFTQ0_".to_string()),
        ];
        let mut out = AnalysisOutput::default();
        bind(types, &regs, &symbols, &[], &[], &mut out);
        let model = |a| {
            out.swift_types
                .models
                .iter()
                .find(|m| m.func_addr == a)
                .map(|m| m.model)
        };
        assert_eq!(model(f), Some(SWIFTASYNCCALL));
        assert_eq!(model(f + 0x10), Some(SWIFTASYNCCALL));
        let hints = |a| {
            out.swift_types
                .input_hints
                .iter()
                .filter(|h| h.func_addr == a)
                .map(|h| h.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(hints(f), ["async_context"]);
        assert_eq!(hints(f + 0x10), ["async_context"]);
        assert!(out.swift_types.no_self.contains(&f));
        assert!(out.swift_types.no_self.contains(&(f + 0x10)));
    });
}

#[test]
fn free_functions_alone_set_the_registers() {
    let no_types = |md: &mut super::super::descriptors::Metadata| {
        md.contexts.clear();
        md.conformances.clear();
    };
    super::super::swifttypes::tests::with_edited_types(no_types, |types| {
        let f = types.namer.code[0].0;
        let regs = Registers::for_arch(object::Architecture::X86_64).unwrap();
        let mut out = AnalysisOutput::default();
        bind(
            types,
            &regs,
            &[(f, "$s1m2ffyS2iF".to_string())],
            &[],
            &[],
            &mut out,
        );
        assert!(out.swift_types.models.is_empty());
        assert_eq!(
            out.swift_types.regs,
            Some((regs.self_reg, regs.error_reg, regs.async_reg))
        );
    });
}

#[test]
fn folded_functions_of_different_signatures_declare_none() {
    super::super::swifttypes::tests::with_types(|types| {
        let f = types.namer.code[0].0;
        let mut b = binder(types);
        b.symbols(
            &[
                (f, "$s1m2ffyS2iF".to_string()),
                (f, "$s1m2ffyS2iF".to_string()),
            ],
            true,
        );
        assert!(b.declared.contains_key(&f));
        b.symbols(&[(f + 4, "$s1m2fvyySiF".to_string())], true);
        assert!(b.declared.contains_key(&(f + 4)));
        b.symbols(&[(f, "$s1m2fvyySiF".to_string())], true);
        assert!(!b.declared.contains_key(&f));
        b.symbols(&[(f, "$s1m2ffyS2iF".to_string())], true);
        assert!(!b.declared.contains_key(&f));
    });
}

#[test]
fn static_members_and_witnesses_declare_through_their_wrapper() {
    super::super::swifttypes::tests::with_types(|types| {
        let b = binder(types);
        let self_t = some_self(types);
        let st = b
            .declared(
                &entity("$s1m1KC2styS2iFZ"),
                SelfIs::Metatype,
                false,
                self_t.clone(),
            )
            .unwrap();
        assert_eq!(param_names(&st), ["a0"]);
        assert!(st.swiftself.is_some());
        let w = b
            .declared(
                &entity("$s1m1KCAA1QA2aDP1qyS2iFTW"),
                SelfIs::Witness,
                false,
                self_t.clone(),
            )
            .unwrap();
        assert_eq!(param_names(&w), ["a0", "Self", "witness_table"]);
        let sw = b
            .declared(
                &entity("$s1m1KCAA1QA2aDP2sqyS2iFZTW"),
                SelfIs::Metatype,
                false,
                self_t,
            )
            .unwrap();
        assert_eq!(param_names(&sw), ["a0", "Self", "witness_table"]);
    });
}

#[test]
fn subscript_accessors_declare_their_indices() {
    super::super::swifttypes::tests::with_types(|types| {
        let b = binder(types);
        let self_t = some_self(types);
        let get = b
            .declared(
                &entity("$s1m1KCyS2icig"),
                SelfIs::Instance,
                false,
                self_t.clone(),
            )
            .unwrap();
        assert_eq!(param_names(&get), ["a0"]);
        assert_eq!(get.ret.get_size(), 8);
        let set = b
            .declared(&entity("$s1m1KCyS2icis"), SelfIs::Instance, false, self_t)
            .unwrap();
        assert_eq!(param_names(&set), ["value", "a0"]);
    });
}

#[test]
fn superclass_constraints_pass_no_witness_table() {
    let trailing = |symbol: &str| {
        let e = entity(symbol);
        function_signature(&e).unwrap().2
    };
    assert_eq!(
        trailing("$s1m1gySix_SitAA4BaseCRbzlF"),
        [("A".to_string(), true, None)]
    );
    assert_eq!(
        trailing("$s1m1hySix_SitAA1PRzlF"),
        [
            ("A".to_string(), true, None),
            ("A_P".to_string(), false, Some("m.P".to_string()))
        ]
    );
}

#[test]
fn async_imports_alone_set_the_registers() {
    let regs = Registers::for_arch(object::Architecture::Aarch64).unwrap();
    let mut out = AnalysisOutput::default();
    bind_async_imports(&regs, ["$sSS9hasPrefixySbSSF"].into_iter(), &mut out);
    assert!(out.swift_types.regs.is_none());
    bind_async_imports(
        &regs,
        ["$sScTss5NeverORszABRs_rlE5yieldyyYaFZ"].into_iter(),
        &mut out,
    );
    assert_eq!(
        out.swift_types.regs,
        Some((regs.self_reg, regs.error_reg, regs.async_reg))
    );
}

/// An async static member is async through its `static` wrapper: it takes the
/// async model and no locked declaration.
#[test]
fn an_async_static_member_takes_the_async_model() {
    super::super::swifttypes::tests::with_types(|types| {
        let f = types.namer.code[0].0;
        let mut b = binder(types);
        b.symbols(&[(f, "$s1m1KC2styS2iYaFZ".to_string())], true);
        assert_eq!(b.bound.get(&f).map(|x| x.model), Some(SWIFTASYNCCALL));
        assert!(!b.declared.contains_key(&f));
        assert!(is_async(&entity("$s1m1KC2styS2iYaFZ")));
        assert!(!is_async(&entity("$s1m1KC2styS2iFZ")));
    });
}

/// Two unnamed pointer types differ by what they point to.
#[test]
fn pointers_to_different_types_are_different_signatures() {
    super::super::swifttypes::tests::with_types(|types| {
        let base = |size| {
            types
                .tf
                .get_base(size, unlace_decomp::dtype::type_metatype::TYPE_INT)
                .unwrap()
        };
        let ptr = |t| types.tf.get_type_pointer(8, t, 1).unwrap();
        let declared = |param: Rc<Datatype>| Declared {
            params: vec![("a0".to_string(), param)],
            ret: types.tf.get_type_void().unwrap(),
            swiftself: None,
            exploded_self: None,
        };
        let to_int = declared(ptr(base(4)));
        let to_long = declared(ptr(base(8)));
        assert!(to_int.same_signature(&declared(ptr(base(4)))));
        assert!(!to_int.same_signature(&to_long));
    });
}
