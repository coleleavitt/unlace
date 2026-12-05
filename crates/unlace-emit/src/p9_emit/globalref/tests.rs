//! (unlace `globalref`) Unit tests for the decision's pure parts over hand-built
//! `Datatype`s: the range lookup, the per-address type merge, and which direct
//! accesses the declared object may share its storage with.

use super::*;
use crate::dtype::flags;

fn core(size: i32, m: type_metatype, nm: &str) -> Rc<Datatype> {
    let mut t = Datatype::new_with_align(size, -1, m);
    t.name = nm.to_string();
    t.display_name = nm.to_string();
    t.id = Datatype::hash_name(nm);
    t.flags |= flags::coretype;
    Rc::new(t)
}

fn void() -> Rc<Datatype> {
    core(0, type_metatype::TYPE_VOID, "void")
}

fn direct(start: u64, size: u64, ty: Rc<Datatype>) -> Direct {
    Direct {
        vn: VarnodeId::default(),
        start,
        size,
        ty,
        unnamed: true,
        elem: false,
        stored: false,
        untyped: false,
    }
}

fn stored(start: u64, size: u64, ty: Rc<Datatype>) -> Direct {
    Direct {
        stored: true,
        ..direct(start, size, ty)
    }
}

/// One unnamed integer a function reads at a narrower width than it stores
/// it at (`uint64_t b; b &= c;` compiled to a 4-byte read and an 8-byte
/// store) is the wide object; the narrow read is its truncation. A narrow
/// store, an access from another start, a float, a big-endian image or the
/// option off keeps both widths.
#[test]
fn a_narrow_read_of_a_wider_global_truncates_it() {
    let uint = core(4, type_metatype::TYPE_UINT, "uint4");
    let ulong = core(8, type_metatype::TYPE_UINT, "uint8");
    let float = core(4, type_metatype::TYPE_FLOAT, "float4");
    let plan = |direct: Vec<Direct>| Plan {
        on: true,
        little_endian: true,
        direct,
        ..Plan::default()
    };
    let widened = plan(vec![
        direct(0x4018, 4, Rc::clone(&uint)),
        stored(0x4018, 8, Rc::clone(&ulong)),
    ]);
    assert!(
        widened
            .widened(0x4018, 4)
            .is_some_and(|t| Rc::ptr_eq(&t, &ulong))
    );
    assert!(
        widened.widened(0x4018, 8).is_none(),
        "the wide access itself"
    );
    assert_eq!(
        widened
            .direct_objects()
            .map(|(a, t, _)| (a, t.get_size()))
            .collect::<Vec<_>>(),
        vec![(0x4018, 8)],
        "the header declares only the wide object"
    );
    assert!(
        plan(vec![
            stored(0x4018, 4, Rc::clone(&uint)),
            stored(0x4018, 8, Rc::clone(&ulong)),
        ])
        .widened(0x4018, 4)
        .is_none(),
        "a narrow store"
    );
    assert!(
        plan(vec![
            direct(0x4018, 4, Rc::clone(&uint)),
            stored(0x4018, 8, Rc::clone(&ulong)),
            stored(0x401c, 4, Rc::clone(&uint)),
        ])
        .widened(0x4018, 4)
        .is_some_and(|t| Rc::ptr_eq(&t, &ulong)),
        "a piece inside the wide object is a view of it, which the header declares"
    );
    assert!(
        plan(vec![
            direct(0x4018, 4, Rc::clone(&uint)),
            stored(0x4018, 8, Rc::clone(&ulong)),
            direct(0x401c, 8, Rc::clone(&ulong)),
        ])
        .widened(0x4018, 4)
        .is_none(),
        "an access from another start that runs past the wide object"
    );
    assert!(
        plan(vec![
            direct(0x4018, 4, float),
            stored(0x4018, 8, Rc::clone(&ulong)),
        ])
        .widened(0x4018, 4)
        .is_none(),
        "a float read is not a truncation"
    );
    let mut big = plan(vec![
        direct(0x4018, 4, Rc::clone(&uint)),
        stored(0x4018, 8, Rc::clone(&ulong)),
    ]);
    big.little_endian = false;
    assert!(big.widened(0x4018, 4).is_none(), "big-endian");
    big.little_endian = true;
    big.on = false;
    assert!(big.widened(0x4018, 4).is_none(), "the option off");
}

/// The header declares the accesses the C printed: of the varnodes at one start, an
/// undefined word beside the float the C names is the float, and a start none of whose
/// accesses is printed keeps every one.
#[test]
fn the_printed_accesses_declare_the_object() {
    let unknown = core(4, type_metatype::TYPE_UNKNOWN, "undefined4");
    let float = core(4, type_metatype::TYPE_FLOAT, "float4");
    let uint = core(4, type_metatype::TYPE_UINT, "uint4");
    let mut keys: slotmap::SlotMap<VarnodeId, ()> = slotmap::SlotMap::with_key();
    let mut at = |d: Direct| Direct {
        vn: keys.insert(()),
        ..d
    };
    let word = at(stored(0x402c, 4, Rc::clone(&unknown)));
    let named = at(stored(0x402c, 4, Rc::clone(&float)));
    let other = at(direct(0x4030, 4, Rc::clone(&uint)));
    let (printed, other_vn) = (named.vn, other.vn);
    let plan = Plan {
        on: true,
        little_endian: true,
        direct: vec![word, named, other],
        ..Plan::default()
    };
    assert_eq!(
        plan.direct_objects().count(),
        3,
        "every varnode the plan saw"
    );
    let only_float = |vn: VarnodeId| vn == printed;
    let declared: Vec<_> = plan
        .printed_direct_objects(&only_float)
        .map(|(a, t, _)| (a, t.get_name().to_string()))
        .collect();
    assert_eq!(
        declared,
        vec![
            (0x402c, "float4".to_string()),
            (0x4030, "uint4".to_string())
        ],
        "the printed float; the start nothing printed keeps its access"
    );
    let both = |vn: VarnodeId| vn == printed || vn == other_vn;
    assert_eq!(plan.printed_direct_objects(&both).count(), 2);
    let all = |_: VarnodeId| true;
    let one: Vec<_> = plan
        .printed_direct_objects(&all)
        .map(|(a, t, _)| (a, t.get_name().to_string()))
        .collect();
    assert_eq!(
        one,
        vec![
            (0x402c, "float4".to_string()),
            (0x4030, "uint4".to_string())
        ],
        "one storage is one type: the better ranked of the two"
    );
}

/// A value a call carries along, or a read printed only as an explicit cast
/// (`v1 = (unsigned long)dat_4090;` beside `dat_4090 = p;`), is no second
/// type of the object: the header declares the store's pointer. A float
/// store, a read the body uses as it is, or one at another width keeps both.
#[test]
fn an_untyped_access_takes_the_other_access_type() {
    let unknown = core(8, type_metatype::TYPE_UNKNOWN, "undefined8");
    let unknown4 = core(4, type_metatype::TYPE_UNKNOWN, "undefined4");
    let pointer = core(8, type_metatype::TYPE_PTR, "ulong_ptr");
    let double = core(8, type_metatype::TYPE_FLOAT, "float8");
    let cast = |start, size, ty| Direct {
        untyped: true,
        ..direct(start, size, ty)
    };
    let plan = |direct: Vec<Direct>| Plan {
        on: true,
        little_endian: true,
        direct,
        ..Plan::default()
    };
    let declared = |p: &Plan| {
        p.direct_objects()
            .map(|(a, t, _)| (a, t.get_name().to_string()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        declared(&plan(vec![
            cast(0x4090, 8, Rc::clone(&unknown)),
            stored(0x4090, 8, Rc::clone(&pointer)),
        ])),
        vec![(0x4090, "ulong_ptr".to_string())]
    );
    assert_eq!(
        declared(&plan(vec![
            cast(0x4090, 8, Rc::clone(&unknown)),
            stored(0x4090, 8, double),
        ]))
        .len(),
        2,
        "a float object: the cast would convert its value"
    );
    assert_eq!(
        declared(&plan(vec![
            direct(0x4090, 8, Rc::clone(&unknown)),
            stored(0x4090, 8, Rc::clone(&pointer)),
        ]))
        .len(),
        2,
        "a read the body uses as it is"
    );
    assert_eq!(
        declared(&plan(vec![
            cast(0x4090, 4, unknown4),
            stored(0x4090, 8, Rc::clone(&pointer)),
        ]))
        .len(),
        2,
        "a read at another width"
    );
    assert_eq!(
        declared(&plan(vec![cast(0x4090, 8, unknown)])),
        vec![(0x4090, "undefined8".to_string())],
        "the only access is declared"
    );
}

#[test]
fn an_address_is_in_range_only_inside_a_section() {
    let ranges = [(0x2000u64, 0x2fffu64), (0x4040u64, 0x40bfu64)];
    assert!(in_ranges(&ranges, 0x2000));
    assert!(in_ranges(&ranges, 0x2fff));
    assert!(in_ranges(&ranges, 0x4070));
    assert!(!in_ranges(&ranges, 0x3000), "between two sections");
    assert!(!in_ranges(&ranges, 0x1));
    assert!(!in_ranges(&ranges, 0x40c0), "one past the last section");
    assert!(!in_ranges(&[], 0x2000));
}

#[test]
fn a_void_use_yields_to_the_one_type_the_function_names() {
    let uint = core(4, type_metatype::TYPE_UINT, "uint4");
    let seen = Seen::merge(
        Some(Seen::merge(None, void(), false)),
        Rc::clone(&uint),
        false,
    );
    assert!(matches!(&seen, Seen::One(t) if Rc::ptr_eq(t, &uint)));
    let seen = Seen::merge(Some(seen), void(), false);
    assert!(
        matches!(&seen, Seen::One(t) if Rc::ptr_eq(t, &uint)),
        "a later void use keeps it"
    );
    assert!(matches!(Seen::merge(None, void(), false), Seen::Void(_)));
}

#[test]
fn two_types_at_one_address_name_nothing() {
    let uint = core(4, type_metatype::TYPE_UINT, "uint4");
    let long = core(8, type_metatype::TYPE_INT, "int8");
    let seen = Seen::merge(Some(Seen::merge(None, uint, false)), long, false);
    assert!(matches!(seen, Seen::Conflict));
    assert!(
        Seen::merge(Some(Seen::Conflict), void(), false)
            .object()
            .is_none()
    );
}

/// (unlace `elemptr`) An unknown word and the unsigned word of its size are one
/// object, and the unsigned one names it; a byte, a signed word, or the same
/// pair without the option are two types.
#[test]
fn an_unknown_word_is_the_unsigned_word_it_is_read_beside() {
    let uint2 = core(2, type_metatype::TYPE_UINT, "uint2");
    let int2 = core(2, type_metatype::TYPE_INT, "int2");
    let unk2 = core(2, type_metatype::TYPE_UNKNOWN, "xunknown2");
    let seen = Seen::merge(
        Some(Seen::merge(None, Rc::clone(&unk2), true)),
        Rc::clone(&uint2),
        true,
    );
    assert!(matches!(&seen, Seen::One(t) if Rc::ptr_eq(t, &uint2)));
    let seen = Seen::merge(
        Some(Seen::merge(None, Rc::clone(&uint2), true)),
        Rc::clone(&unk2),
        true,
    );
    assert!(matches!(&seen, Seen::One(t) if Rc::ptr_eq(t, &uint2)));
    assert!(matches!(
        Seen::merge(Some(Seen::One(Rc::clone(&unk2))), int2, true),
        Seen::Conflict
    ));
    assert!(matches!(
        Seen::merge(Some(Seen::One(Rc::clone(&unk2))), Rc::clone(&uint2), false),
        Seen::Conflict
    ));
    let ubyte = core(1, type_metatype::TYPE_UINT, "uint1");
    let unk1 = core(1, type_metatype::TYPE_UNKNOWN, "xunknown1");
    assert!(matches!(
        Seen::merge(Some(Seen::One(unk1)), ubyte, true),
        Seen::Conflict
    ));
}

#[test]
fn a_direct_access_shares_storage_only_as_the_same_c_type() {
    let uint = core(4, type_metatype::TYPE_UINT, "uint4");
    let int = core(4, type_metatype::TYPE_INT, "int4");
    let unk = core(4, type_metatype::TYPE_UNKNOWN, "xunknown4");
    assert!(same_object(
        &direct(0x10, 4, Rc::clone(&uint)),
        0x10,
        4,
        &uint
    ));
    assert!(
        same_object(&direct(0x10, 4, Rc::clone(&unk)), 0x10, 4, &uint),
        "undefined4 is unsigned int"
    );
    assert!(
        !same_object(&direct(0x10, 4, Rc::clone(&int)), 0x10, 4, &uint),
        "signedness moves a compare"
    );
    assert!(!same_object(
        &direct(0x10, 4, Rc::clone(&unk)),
        0x10,
        4,
        &int
    ));
    assert!(
        !same_object(&direct(0x14, 4, Rc::clone(&uint)), 0x10, 4, &uint),
        "another start"
    );
    assert!(
        !same_object(&direct(0x10, 8, unk), 0x10, 4, &uint),
        "another width"
    );
    let ubyte = core(1, type_metatype::TYPE_UINT, "uint1");
    let unk1 = core(1, type_metatype::TYPE_UNKNOWN, "xunknown1");
    assert!(
        !same_object(&direct(0x10, 1, unk1), 0x10, 1, &ubyte),
        "a byte unknown may print as char"
    );
}

#[test]
fn only_overlapping_storage_is_a_direct_access() {
    let b = core(1, type_metatype::TYPE_INT, "int1");
    assert!(overlaps(&direct(0x13, 1, Rc::clone(&b)), 0x10, 8));
    assert!(
        overlaps(&direct(0x0c, 8, Rc::clone(&b)), 0x10, 1),
        "a wider read that starts below"
    );
    assert!(!overlaps(&direct(0x18, 1, Rc::clone(&b)), 0x10, 8));
    assert!(
        !overlaps(&direct(0x13, 1, b), 0x10, 1),
        "a byte past a one-byte object"
    );
}

#[test]
fn a_void_only_address_adopts_the_one_type_it_is_read_at() {
    let long = core(8, type_metatype::TYPE_INT, "int8");
    let mut plan = Plan::default();
    plan.direct.push(direct(0x40, 8, Rc::clone(&long)));
    assert!(
        plan.direct_type_at(0x40)
            .is_some_and(|t| Rc::ptr_eq(&t, &long))
    );
    assert!(plan.direct_type_at(0x48).is_none());
    plan.direct
        .push(direct(0x3c, 8, core(8, type_metatype::TYPE_UINT, "uint8")));
    assert!(
        plan.direct_type_at(0x40).is_none(),
        "a second access over it from another start"
    );
}

#[test]
fn the_option_parses_on_and_off_only() {
    assert!(OptionGlobalRef.apply("on").unwrap().0);
    assert!(!OptionGlobalRef.apply("off").unwrap().0);
    assert!(OptionGlobalRef.apply("maybe").is_err());
}

/// A pointer-typed constant `decide` refused is the address of the object the
/// function also reads directly, unless the function also reads the constant
/// as a number: then it keeps its value.
#[test]
fn a_direct_access_names_the_refused_address_unless_it_is_a_number() {
    let byte = core(1, type_metatype::TYPE_UINT, "uint1");
    let mut plan = Plan {
        on: true,
        direct: vec![direct(0x4018, 1, byte)],
        ..Plan::default()
    };
    assert!(plan.accesses_directly(0x4018));
    assert!(!plan.accesses_directly(0x4019), "not the object's start");
    plan.numeric.insert(0x4018);
    assert!(!plan.accesses_directly(0x4018));
    plan.numeric.clear();
    plan.on = false;
    assert!(!plan.accesses_directly(0x4018));
}
