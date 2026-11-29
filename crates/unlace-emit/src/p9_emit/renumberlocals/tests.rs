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
