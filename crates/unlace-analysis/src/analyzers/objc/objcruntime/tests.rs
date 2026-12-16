use super::*;

#[test]
fn outlined_names_name_their_register() {
    assert_eq!(outlined_register("objc_retain_x19"), Some("x19"));
    assert_eq!(outlined_register("objc_release_x0"), Some("x0"));
    assert_eq!(
        outlined_register("objc_retain_x29"),
        None,
        "the frame pointer is never used"
    );
    assert_eq!(outlined_register("objc_retain"), None);
    assert_eq!(outlined_register("objc_retain_xa"), None);
}

#[test]
fn runtime_table_has_no_duplicate_and_decodable_shapes() {
    let mut seen = std::collections::HashSet::new();
    for (name, ret, args) in RUNTIME {
        assert!(seen.insert(*name), "{name} listed twice");
        for e in std::iter::once(ret).chain(args.iter()) {
            assert!(
                matches!(
                    e.as_bytes()[0],
                    b'@' | b'#' | b':' | b'*' | b'v' | b'B' | b'i' | b'q' | b'Q' | b'^'
                ),
                "{name}: {e}"
            );
        }
    }
}

#[test]
fn copy_struct_takes_an_unsigned_size() {
    let (_, _, args) = RUNTIME
        .iter()
        .find(|(n, _, _)| *n == "objc_copyStruct")
        .unwrap();
    assert_eq!(args[2], "Q");
}

/// The aggregate-result sends take the result buffer before the receiver.
#[test]
fn stret_sends_take_the_result_buffer_first() {
    let f = unlace_decomp::dtype::TypeFactoryImpl::new();
    f.set_default_alignment_map();
    f.set_max_basetype_size(8);
    f.setup_sizes(Some(8), 8, 4);
    let _ = f.cache_core_types();
    let tctx = TypeCtx::new(&f, 8, 1);
    for name in ["objc_msgSend_stret", "objc_msgSendSuper2_stret"] {
        let &(_, fixed) = VARIADIC.iter().find(|(n, _)| *n == name).unwrap();
        let p = variadic(name, fixed, &tctx).unwrap();
        assert_eq!(p.intypes.len(), 3, "{name}");
        assert_eq!(p.first_var_arg_slot, 3, "{name}");
    }
    assert!(VARIADIC.iter().any(|(n, _)| *n == "objc_msgSend_fpret"));
}
