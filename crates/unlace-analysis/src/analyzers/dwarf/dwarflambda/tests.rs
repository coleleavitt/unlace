use super::super::cppproto::qualified_name;
use super::*;

fn die(tag: gimli::DwTag, name: &str, parent: Option<usize>, children: Vec<usize>) -> DieSnap {
    let mut d = DieSnap::new(tag, 0);
    d.name = name.into();
    d.parent = parent;
    d.children = children;
    d
}

/// `run` (subprogram) > a nameless closure class > its `operator()`.
fn lambda_dies() -> BTreeMap<usize, DieSnap> {
    BTreeMap::from([
        (0x10, die(gimli::DW_TAG_subprogram, "run", None, vec![0x20])),
        (
            0x20,
            die(gimli::DW_TAG_class_type, "", Some(0x10), vec![0x30]),
        ),
        (
            0x30,
            die(gimli::DW_TAG_subprogram, "operator()", Some(0x20), vec![]),
        ),
    ])
}

#[test]
fn a_closure_operator_takes_its_enclosing_function_as_scope() {
    let dies = lambda_dies();
    let op = &dies[&0x30];
    assert_eq!(qualified_name(op, &dies, true), "run::lambda::operator()");
    assert_eq!(qualified_name(op, &dies, false), "operator()");
}

#[test]
fn a_named_class_is_not_a_closure() {
    let mut dies = lambda_dies();
    dies.get_mut(&0x20).unwrap().name = "Account".into();
    let op = &dies[&0x30];
    assert!(!is_closure_class(&dies[&0x20], &dies));
    assert_eq!(qualified_name(op, &dies, true), "Account::operator()");
}

/// GCC 13 emits the closure as a nameless `DW_TAG_structure_type`, not a class.
#[test]
fn a_nameless_struct_with_a_call_operator_is_a_closure() {
    let mut dies = lambda_dies();
    dies.get_mut(&0x20).unwrap().tag = gimli::DW_TAG_structure_type;
    assert!(is_closure_class(&dies[&0x20], &dies));
    assert_eq!(
        qualified_name(&dies[&0x30], &dies, true),
        "run::lambda::operator()"
    );
}

#[test]
fn a_nameless_struct_without_a_call_operator_is_not_a_closure() {
    let mut dies = lambda_dies();
    dies.get_mut(&0x20).unwrap().tag = gimli::DW_TAG_structure_type;
    dies.get_mut(&0x30).unwrap().name = "helper".into();
    assert!(!is_closure_class(&dies[&0x20], &dies));
}

#[test]
fn the_closure_type_is_named_after_its_function() {
    let mut dies = lambda_dies();
    dies.get_mut(&0x20).unwrap().tag = gimli::DW_TAG_structure_type;
    assert_eq!(closure_type_name(&dies[&0x20], &dies), "run::lambda");
}

#[test]
fn a_function_with_two_lambdas_numbers_them_in_declaration_order() {
    let mut dies = lambda_dies();
    dies.get_mut(&0x10).unwrap().children = vec![0x20, 0x40];
    dies.insert(
        0x40,
        die(gimli::DW_TAG_structure_type, "", Some(0x10), vec![0x50]),
    );
    dies.insert(
        0x50,
        die(gimli::DW_TAG_subprogram, "operator()", Some(0x40), vec![]),
    );
    assert_eq!(closure_type_name(&dies[&0x20], &dies), "run::lambda");
    assert_eq!(closure_type_name(&dies[&0x40], &dies), "run::lambda_2");
    assert_eq!(
        qualified_name(&dies[&0x50], &dies, true),
        "run::lambda_2::operator()"
    );
}

#[test]
fn a_closure_outside_any_function_is_plain_lambda() {
    let mut dies = lambda_dies();
    dies.get_mut(&0x10).unwrap().tag = gimli::DW_TAG_namespace;
    assert_eq!(closure_type_name(&dies[&0x20], &dies), "lambda");
}

#[test]
fn only_the_call_operator_of_a_closure_is_a_closure_operator() {
    let mut dies = lambda_dies();
    dies.get_mut(&0x20).unwrap().tag = gimli::DW_TAG_structure_type;
    assert!(is_closure_operator(&dies[&0x30], &dies));
    dies.get_mut(&0x30).unwrap().name = "helper".into();
    assert!(!is_closure_operator(&dies[&0x30], &dies));
}
