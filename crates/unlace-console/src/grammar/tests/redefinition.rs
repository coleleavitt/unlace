//! A declaration that repeats a type the factory holds ([`super::super::redefinition`]).

use std::rc::Rc;

use unlace_base::error::UnlaceResult;
use unlace_decomp::dtype::{TypeFactory, TypeFactoryImpl, flags, type_metatype as meta};

use super::{factory, org};

fn parse(f: &TypeFactoryImpl, decl: &str) -> UnlaceResult<()> {
    super::super::parse_c(decl, f, org(), &[], |_, _| Ok(()))
}

fn error(f: &TypeFactoryImpl, decl: &str) -> String {
    parse(f, decl)
        .expect_err("the redefinition differs")
        .explain()
        .to_string()
}

#[test]
fn the_same_record_again_is_the_existing_record() {
    let f = factory();
    parse(&f, "struct pollfd { int4 fd; int2 events; int2 revents; };").unwrap();
    let before = f.find_by_name("pollfd").unwrap().unwrap();
    parse(&f, "struct pollfd { int4 fd; int2 events; int2 revents; };").unwrap();
    parse(&f, "struct pollfd { int4 a; int2 b; int2 c; };").unwrap();
    let after = f.find_by_name("pollfd").unwrap().unwrap();
    assert!(Rc::ptr_eq(&before, &after));
    assert_eq!(after.get_field(0).unwrap().name, "fd");
    parse(&f, "union sigval { int4 sival_int; void *sival_ptr; };").unwrap();
    parse(&f, "union sigval { int4 sival_int; void *sival_ptr; };").unwrap();
}

#[test]
fn a_record_that_points_at_itself_or_an_equal_typedef_is_the_same() {
    let f = factory();
    parse(&f, "typedef uint4 socklen_t;").unwrap();
    parse(&f, "typedef uint4 my_socklen;").unwrap();
    parse(
        &f,
        "struct addrinfo { int4 ai_flags; socklen_t ai_addrlen; struct addrinfo *ai_next; };",
    )
    .unwrap();
    parse(
        &f,
        "struct addrinfo { int4 ai_flags; my_socklen ai_addrlen; struct addrinfo *ai_next; };",
    )
    .unwrap();
}

#[test]
fn a_different_record_is_refused_with_what_differs() {
    let f = factory();
    parse(&f, "struct pollfd { int4 fd; int2 events; int2 revents; };").unwrap();
    let e = error(&f, "struct pollfd { int4 fd; int4 events; int2 revents; };");
    assert!(e.starts_with("Cannot redefine a completed record: struct pollfd: size: 12 here, 8 in the existing type"), "{e}");
    let e = error(
        &f,
        "struct pollfd { int4 fd; uint2 events; int2 revents; };",
    );
    assert!(
        e.contains("member 1 (events) type: uint2 here, int2 in the existing type"),
        "{e}"
    );
    let e = error(&f, "struct pollfd { int4 fd; int4 both; };");
    assert!(e.contains("members: 2 here, 3 in the existing type"), "{e}");
    let e = error(&f, "struct pollfd { int2 a; int2 b; int4 c; };");
    assert!(
        e.contains("member 0 (a) type: int2 here, int4 in the existing type"),
        "{e}"
    );
    assert_eq!(
        f.find_by_name("pollfd")
            .unwrap()
            .unwrap()
            .get_field(1)
            .unwrap()
            .field_type
            .get_size(),
        2
    );
}

#[test]
fn a_nested_difference_names_the_path_to_it() {
    let f = factory();
    parse(&f, "struct ts { int8 sec; int8 nsec; };").unwrap();
    parse(&f, "struct ts2 { int8 sec; float8 nsec; };").unwrap();
    parse(&f, "struct st { int4 mode; struct ts atim; };").unwrap();
    let e = error(&f, "struct st { int4 mode; struct ts2 atim; };");
    assert!(
        e.contains("member 1 (atim) member 1 (nsec) type: float8 here, int8 in the existing type"),
        "{e}"
    );
}

#[test]
fn a_body_for_a_name_held_as_a_typedef_of_the_same_union_is_accepted() {
    let f = factory();
    parse(&f, "union attr_u { char size[8]; int8 align; };").unwrap();
    parse(&f, "typedef union attr_u attr_t;").unwrap();
    parse(&f, "union attr_t { char size[8]; int8 align; };").unwrap();
    let e = error(&f, "struct attr_t { char size[8]; int8 align; };");
    assert!(
        e.starts_with("Identifier does not represent a struct as required: struct attr_t: type: struct of 16 bytes here, union attr_u of 8 bytes in the existing type"),
        "{e}"
    );
}

#[test]
fn a_typedef_repeated_for_an_equal_type_is_a_no_op() {
    let f = factory();
    parse(&f, "typedef uint4 __socklen_t;").unwrap();
    parse(&f, "typedef uint4 socklen_t;").unwrap();
    let before = f.find_by_name("socklen_t").unwrap().unwrap();
    parse(&f, "typedef __socklen_t socklen_t;").unwrap();
    assert!(Rc::ptr_eq(
        &before,
        &f.find_by_name("socklen_t").unwrap().unwrap()
    ));
    parse(&f, "struct sigset { uint8 val[16]; };").unwrap();
    parse(&f, "typedef struct sigset sigset_t;").unwrap();
    parse(&f, "struct other_sigset { uint8 bits[16]; };").unwrap();
    parse(&f, "typedef struct other_sigset sigset_t;").unwrap();
}

#[test]
fn a_typedef_of_a_different_type_is_refused_with_what_differs() {
    let f = factory();
    parse(&f, "typedef uint4 socklen_t;").unwrap();
    let e = error(&f, "typedef int4 socklen_t;");
    assert_eq!(
        e,
        "Trying to create typedef of existing type: socklen_t: type: int4 here, uint4 in the existing type"
    );
    let e = error(&f, "typedef int8 socklen_t;");
    assert!(
        e.ends_with("type: int8 here, uint4 in the existing type"),
        "{e}"
    );
    parse(&f, "struct opaque;").unwrap();
    parse(&f, "struct full { int4 a; };").unwrap();
    parse(&f, "typedef struct full handle_t;").unwrap();
    let e = error(&f, "typedef struct opaque handle_t;");
    assert!(
        e.ends_with("type: struct opaque (incomplete, members unknown) here, struct full of 4 bytes in the existing type"),
        "{e}"
    );
}

/// A `libctypes` shell is sized and left incomplete; a body for it completes
/// it, and a record holding it by value then sees the completion.
#[test]
fn a_body_completes_a_sized_opaque_shell_for_later_records() {
    let f = factory();
    let stub = f.get_type_struct("timespec").unwrap();
    f.set_fields_struct_raw(&stub, vec![], vec![], 16, 8, flags::type_incomplete)
        .unwrap();
    parse(&f, "struct timespec { int8 tv_sec; int8 tv_nsec; };").unwrap();
    let ts = f.find_by_name("timespec").unwrap().unwrap();
    assert!(!ts.is_incomplete());
    assert_eq!(ts.get_metatype(), meta::TYPE_STRUCT);
    parse(
        &f,
        "struct stat { int4 st_mode; struct timespec st_atim; };",
    )
    .unwrap();
    assert_eq!(f.find_by_name("stat").unwrap().unwrap().get_size(), 24);
}
