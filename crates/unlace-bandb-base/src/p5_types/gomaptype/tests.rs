// Tests for `gomaptype` (included into `mod tests` in gomaptype.rs).
//
// The resolution against a real harvested `type:map[K]V` symbol and the printed C are pinned
// end to end by `tests/stages/gh1142-gomaptypes.toml` (go1.24 swiss maps) and
// `tests/stages/gh1142-gomaptypes-buckets.toml` (go1.22 bucket maps).

use super::*;

#[test]
fn the_map_runtime_entries_that_return_a_slot() {
    for name in [
        "runtime.mapaccess1",
        "runtime.mapaccess1_fast32",
        "runtime.mapaccess1_fast64",
        "runtime.mapaccess1_faststr",
        "runtime.mapaccess2",
        "runtime.mapaccess2_fast64",
        "runtime.mapaccess2_faststr",
        "runtime.mapassign",
        "runtime.mapassign_fast32ptr",
        "runtime.mapassign_faststr",
    ] {
        assert!(is_map_slot_call(name), "{name}");
    }
}

#[test]
fn other_map_runtime_entries_and_lookalikes_refuse() {
    for name in [
        "runtime.mapdelete",
        "runtime.mapiterinit",
        "runtime.makemap",
        "runtime.mapclear",
        "runtime.mapassign.func1",
        "runtime.mapaccess1_faststr.abi0",
        "main.mapaccess1",
        "mapaccess1",
        "runtime.newobject",
    ] {
        assert!(!is_map_slot_call(name), "{name}");
    }
}

#[test]
fn the_element_is_what_follows_the_key_brackets() {
    assert_eq!(map_elem_spelling("map[string]main.point"), Some("main.point"));
    assert_eq!(map_elem_spelling("map[uint32]int64"), Some("int64"));
    assert_eq!(map_elem_spelling("map[[2]int]main.p"), Some("main.p"));
    assert_eq!(map_elem_spelling("map[string]map[int]x"), Some("map[int]x"));
    assert_eq!(map_elem_spelling("map[main.k[int]]*main.v"), Some("*main.v"));
}

#[test]
fn a_name_that_is_not_a_map_has_no_element() {
    assert_eq!(map_elem_spelling("main.point"), None);
    assert_eq!(map_elem_spelling("[]map[int]int"), None);
    assert_eq!(map_elem_spelling("map[string]"), None);
    assert_eq!(map_elem_spelling("map[string"), None);
}

#[test]
fn builtin_scalars_have_their_go_widths() {
    assert_eq!(builtin_scalar("int", 8), Some((8, type_metatype::TYPE_INT)));
    assert_eq!(builtin_scalar("int", 4), Some((4, type_metatype::TYPE_INT)));
    assert_eq!(builtin_scalar("uint16", 8), Some((2, type_metatype::TYPE_UINT)));
    assert_eq!(builtin_scalar("float32", 8), Some((4, type_metatype::TYPE_FLOAT)));
    assert_eq!(builtin_scalar("byte", 8), Some((1, type_metatype::TYPE_UINT)));
    assert_eq!(builtin_scalar("main.point", 8), None);
    assert_eq!(builtin_scalar("string", 8), None);
}
