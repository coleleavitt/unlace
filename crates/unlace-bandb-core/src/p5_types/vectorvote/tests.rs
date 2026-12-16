//! Tests for the vector-type vote (unlace `vectorvote`).

use super::*;

use crate::dtype::{TypeFactory, TypeFactoryImpl};

/// A factory with 8-byte pointers and the core types the constructors need.
fn factory() -> TypeFactoryImpl {
    let f = TypeFactoryImpl::new();
    f.set_default_alignment_map();
    f.set_max_basetype_size(8);
    f.set_core_type("undefined", 1, type_metatype::TYPE_UNKNOWN, false)
        .unwrap();
    f.set_core_type("undefined8", 8, type_metatype::TYPE_UNKNOWN, false)
        .unwrap();
    f.set_core_type("char", 1, type_metatype::TYPE_INT, true)
        .unwrap();
    f.set_core_type("float", 4, type_metatype::TYPE_FLOAT, false)
        .unwrap();
    f.cache_core_types().unwrap();
    f
}

/// `__m128d` outranks the `undefined1[16]` a 16-byte LOAD or STORE asks for, in
/// either order and behind a pointer, where plain `typeOrder` ranks the array first.
#[test]
fn a_vector_type_outranks_the_byte_array_of_its_size() {
    let f = factory();
    let vec = f
        .get_base_named(16, type_metatype::TYPE_UNKNOWN, "__m128d")
        .unwrap();
    let bytes = f.get_base(16, type_metatype::TYPE_UNKNOWN).unwrap();
    assert_eq!(bytes.get_metatype(), type_metatype::TYPE_ARRAY);
    assert!(bytes.type_order(&vec).unwrap() < 0);
    assert!(type_order(true, &vec, &bytes) < 0);
    assert!(type_order(true, &bytes, &vec) > 0);
    let pvec = f.get_type_pointer(8, Rc::clone(&vec), 1).unwrap();
    let pbytes = f.get_type_pointer(8, Rc::clone(&bytes), 1).unwrap();
    assert!(type_order(true, &pvec, &pbytes) < 0);
    assert!(type_order(true, &pbytes, &pvec) > 0);
}

/// With the option off the order is upstream's: the byte array ranks first.
#[test]
fn the_option_off_keeps_type_order() {
    let f = factory();
    let vec = f
        .get_base_named(16, type_metatype::TYPE_UNKNOWN, "__m128i")
        .unwrap();
    let bytes = f.get_base(16, type_metatype::TYPE_UNKNOWN).unwrap();
    assert!(type_order(false, &vec, &bytes) > 0);
    assert!(type_order(false, &bytes, &vec) < 0);
}

/// Only a vector type's name counts: an opaque type of the same size named
/// otherwise keeps `typeOrder`.
#[test]
fn only_vector_names_are_vector_types() {
    let f = factory();
    let other = f
        .get_base_named(16, type_metatype::TYPE_UNKNOWN, "opaque16")
        .unwrap();
    let bytes = f.get_base(16, type_metatype::TYPE_UNKNOWN).unwrap();
    assert_eq!(order(&other, &bytes), None);
    for name in [
        "__m128",
        "__m128d",
        "__m128i",
        "__m256",
        "__m512i",
        "int32x4_t",
    ] {
        assert!(crate::avxintrin::is_vector_type_name(name), "{name}");
    }
    for name in ["__m128di", "__m64", "__m1280", "m128"] {
        assert!(!crate::avxintrin::is_vector_type_name(name), "{name}");
    }
}

/// Every other pair keeps `typeOrder`: a typed array, a different size, and a
/// pointer against a non-pointer.
#[test]
fn other_pairs_keep_type_order() {
    let f = factory();
    let vec = f
        .get_base_named(16, type_metatype::TYPE_UNKNOWN, "__m128")
        .unwrap();
    let floats = f
        .get_type_array(4, f.get_base(4, type_metatype::TYPE_FLOAT).unwrap())
        .unwrap();
    assert_eq!(order(&vec, &floats), None);
    let wide = f.get_base(32, type_metatype::TYPE_UNKNOWN).unwrap();
    assert_eq!(order(&vec, &wide), None);
    // A pointer to the vector against a placeholder array of the pointer's size.
    let pvec = f.get_type_pointer(8, Rc::clone(&vec), 1).unwrap();
    let bytes8 = f
        .get_type_array(8, f.get_base(1, type_metatype::TYPE_UNKNOWN).unwrap())
        .unwrap();
    assert!(is_placeholder(&bytes8));
    assert_eq!(order(&pvec, &bytes8), None);
    assert_eq!(order(&bytes8, &pvec), None);
    assert_eq!(
        type_order(true, &floats, &vec),
        floats.type_order(&vec).unwrap()
    );
}

/// `lvarvote`'s winner replaces the fold's type, except where the fold picked a
/// vector type and the vote the placeholder array of its size (with the rule
/// on): two 16-byte LOADs asking for `undefined1[16]` outvote one intrinsic.
#[test]
fn the_vote_does_not_replace_a_vector_type_with_its_placeholder() {
    let f = factory();
    let vec = f
        .get_base_named(16, type_metatype::TYPE_UNKNOWN, "__m128d")
        .unwrap();
    let bytes = f.get_base(16, type_metatype::TYPE_UNKNOWN).unwrap();
    let float = f.get_base(4, type_metatype::TYPE_FLOAT).unwrap();
    assert!(!vote_replaces(true, Some(&vec), &bytes));
    assert!(vote_replaces(false, Some(&vec), &bytes));
    assert!(vote_replaces(true, Some(&bytes), &vec));
    assert!(vote_replaces(true, Some(&float), &bytes));
    assert!(vote_replaces(true, None, &bytes));
}
