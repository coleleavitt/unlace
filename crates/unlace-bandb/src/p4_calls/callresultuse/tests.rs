use super::{Evidence, RuntimeEntry, runtime_entry, runtime_evidence};

#[test]
fn a_register_specific_entry_point_takes_the_register_in_its_name() {
    assert_eq!(
        runtime_entry("_objc_release_x19"),
        Some(RuntimeEntry {
            input: 19,
            result: Evidence::No
        })
    );
    assert_eq!(
        runtime_entry("swift_retain_x8"),
        Some(RuntimeEntry {
            input: 8,
            result: Evidence::Unknown
        })
    );
    assert_eq!(
        runtime_entry("_objc_retain_x22"),
        Some(RuntimeEntry {
            input: 22,
            result: Evidence::Unknown
        })
    );
}

#[test]
fn the_x0_entry_points_take_their_object_in_x0() {
    let x0 = |result| Some(RuntimeEntry { input: 0, result });
    assert_eq!(
        runtime_entry("_objc_retainAutoreleasedReturnValue"),
        x0(Evidence::Unknown)
    );
    assert_eq!(runtime_entry("swift_bridgeObjectRelease"), x0(Evidence::No));
    assert_eq!(
        runtime_entry("objc_msgSend$containsObject:"),
        x0(Evidence::Unknown)
    );
}

#[test]
fn other_names_are_not_runtime_entry_points() {
    assert_eq!(runtime_entry("objc_release_x+1"), None);
    assert_eq!(runtime_entry("objc_release_x29"), None);
    assert_eq!(runtime_entry("my_retain_x3"), None);
}

#[test]
fn a_register_specific_entry_point_takes_its_own_register() {
    let release = runtime_entry("_objc_release_x19").unwrap();
    assert_eq!(runtime_evidence(release, "x19"), Some(Evidence::Yes));
    assert_eq!(runtime_evidence(release, "x0"), Some(Evidence::No));
    assert_eq!(runtime_evidence(release, "x20"), None);
    let retain = runtime_entry("objc_retain").unwrap();
    assert_eq!(runtime_evidence(retain, "x0"), Some(Evidence::Yes));
}

#[test]
fn a_narrower_stated_input_is_the_result_registers_too() {
    use std::rc::Rc;
    use unlace_base::address::Address;
    use unlace_base::space::{AddrSpace, spacetype};
    let reg = Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "register",
        false,
        8,
        1,
        1,
        0,
        0,
        0,
    ));
    let x0 = Address::new(Rc::clone(&reg), 0x4000);
    let w0 = [(x0.clone(), 4, ())];
    let x1 = [(Address::new(reg, 0x4008), 8, ())];
    assert!(super::states_register(&w0, &x0, 8));
    assert!(!super::states_register(&x1, &x0, 8));
}
