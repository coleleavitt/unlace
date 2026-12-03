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
