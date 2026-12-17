#[test]
fn nesting_counts_the_deepest_bracket() {
    assert_eq!(super::nesting("int f(void (*cb)(int a[4]))"), 3);
    assert_eq!(super::nesting("struct s { int a; };"), 1);
    assert_eq!(super::nesting(")))"), 0);
}

#[test]
fn a_record_without_its_definition_is_not_passed_by_value() {
    use std::rc::Rc;

    use unlace_decomp::dtype::{Datatype, DatatypeKind, flags, type_metatype};
    use unlace_decomp::fspec::PrototypePieces;

    let mut shell = Datatype::new_with_align(0, 1, type_metatype::TYPE_STRUCT);
    shell.name = "bits".into();
    shell.display_name = "bits".into();
    shell.flags |= flags::type_incomplete;
    shell.kind = DatatypeKind::Struct {
        field: vec![],
        bitfield: vec![],
    };
    let shell = Rc::new(shell);
    let mut ptr = Datatype::new_with_align(8, 8, type_metatype::TYPE_PTR);
    ptr.kind = DatatypeKind::Pointer {
        ptrto: Rc::clone(&shell),
        spaceid: None,
        truncate: None,
        wordsize: 1,
    };
    let by_pointer = PrototypePieces {
        intypes: vec![Rc::new(ptr)],
        ..Default::default()
    };
    assert_eq!(crate::idaproto::check_by_value(&by_pointer), Ok(()));
    let returned = PrototypePieces {
        outtype: Some(Rc::clone(&shell)),
        ..Default::default()
    };
    assert_eq!(
        crate::idaproto::check_by_value(&returned),
        Err("bits is passed by value but has no definition".to_string())
    );
}

/// A `.fid` declaration's calling convention travels with its prototype.
#[test]
fn a_named_convention_is_declared_with_the_prototype() {
    use std::rc::Rc;

    use unlace_analysis::pass::FidProtoFact;
    use unlace_base::address::Address;

    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let specs = vec![root.join("specs").to_string_lossy().to_string()];
    let bin = root.join("tests/fixtures/fid/prog");
    let mut prog = crate::engine::bootstrap_from_object(bin.to_str().unwrap(), "", &specs).unwrap();
    let space = prog
        .arch()
        .manage()
        .get_default_code_space()
        .unwrap()
        .clone();
    let entry = 0x4017c0;
    let addr = Address::new(Rc::clone(&space), entry);
    let name = prog.ensure_function_symbol(addr.clone()).unwrap();
    super::apply(
        &mut prog,
        &space,
        vec![FidProtoFact {
            addr: entry,
            name: name.clone(),
            prototype: format!("int MSABI {name}(int a)"),
            typedefs: Rc::from(Vec::new()),
        }],
    );
    let model = prog.arch().function_prototype_model_at(&addr).unwrap();
    assert_eq!(model.get_name(), "MSABI");
}
