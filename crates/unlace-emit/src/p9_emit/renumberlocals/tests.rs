use super::*;

#[test]
fn synthetic_names_are_v_then_digits() {
    assert!(is_synthetic_local_name("v1"));
    assert!(is_synthetic_local_name("v12"));
    assert!(!is_synthetic_local_name("v"));
    assert!(!is_synthetic_local_name("vx1"));
    assert!(!is_synthetic_local_name("val2"));
    assert!(!is_synthetic_local_name("score_1"));
}

#[test]
fn renumbers_in_first_appearance_order() {
    let reserved = BTreeSet::new();
    let map = renumber_synthetic_locals(["v7", "score", "v3", "v7"], &reserved, &|_: &str| false);
    assert_eq!(map.get("v7").map(String::as_str), Some("v1"));
    assert_eq!(map.get("v3").map(String::as_str), Some("v2"));
    assert_eq!(map.get("score"), None);
    assert_eq!(map.len(), 2);
}

#[test]
fn skips_reserved_and_taken_spellings() {
    let reserved: BTreeSet<String> = ["v1".to_owned()].into_iter().collect();
    let map = renumber_synthetic_locals(["v9"], &reserved, &|name: &str| name == "v2");
    assert_eq!(map.get("v9").map(String::as_str), Some("v3"));
}

#[test]
fn sole_returned_synthetic_local_is_named_result() {
    let locals = [(1u32, "v7"), (2, "score"), (3, "v3")];
    let map = renumber_with_result(&locals, Some(1), &BTreeSet::new(), &|_: &str| false);
    assert_eq!(map.get("v7").map(String::as_str), Some("result"));
    assert_eq!(map.get("v3").map(String::as_str), Some("v1"));
    assert_eq!(map.get("score"), None);
}

#[test]
fn returned_name_that_is_not_synthetic_keeps_numbering() {
    let locals = [(1u32, "score"), (2, "v3")];
    let map = renumber_with_result(&locals, Some(1), &BTreeSet::new(), &|_: &str| false);
    assert_eq!(map.get("v3").map(String::as_str), Some("v1"));
    assert_eq!(map.get("score"), None);
}

#[test]
fn result_is_skipped_when_reserved() {
    let reserved: BTreeSet<String> = ["result".to_owned()].into_iter().collect();
    let locals = [(1u32, "v7")];
    let map = renumber_with_result(&locals, Some(1), &reserved, &|_: &str| false);
    assert_eq!(map.get("v7").map(String::as_str), Some("v1"));
}

#[test]
fn argument_register_carrier_in_no_param_function_is_v0() {
    let locals = [(1u32, "a2"), (2, "v5")];
    let map = renumber_with_carriers(&locals, None, true, &BTreeSet::new(), &|_: &str| false);
    assert_eq!(map.get("a2").map(String::as_str), Some("v0"));
    assert_eq!(map.get("v5").map(String::as_str), Some("v1"));
}

#[test]
fn argument_register_carrier_keeps_name_when_function_has_params() {
    let locals = [(1u32, "a2"), (2, "v5")];
    let map = renumber_with_carriers(&locals, None, false, &BTreeSet::new(), &|_: &str| false);
    assert_eq!(map.get("a2"), None);
    assert_eq!(map.get("v5").map(String::as_str), Some("v1"));
}

#[test]
fn only_the_first_argument_register_carrier_takes_v0() {
    let locals = [(1u32, "a2"), (2, "a3")];
    let map = renumber_with_carriers(&locals, None, true, &BTreeSet::new(), &|_: &str| false);
    assert_eq!(map.get("a2").map(String::as_str), Some("v0"));
    assert_eq!(map.get("a3"), None);
}

#[test]
fn carrier_is_left_alone_when_v0_is_reserved() {
    let reserved: BTreeSet<String> = ["v0".to_owned()].into_iter().collect();
    let locals = [(1u32, "a2")];
    let map = renumber_with_carriers(&locals, None, true, &reserved, &|_: &str| false);
    assert_eq!(map.get("a2"), None);
}
