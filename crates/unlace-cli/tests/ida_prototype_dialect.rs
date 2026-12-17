//! A `prototype` directive in IDA's declaration dialect (`crates/unlace-console/src/idaproto.rs`):
//! the calling convention IDA prints on every x86-64 function, its integer names and argument
//! marks, the C library's type names, and `__usercall` register locations, on the fauxware
//! fixture's `authenticate(char *user, char *pass)`, which compares `pass` (RSI) first.

use crate::common::{fixture, run_unlace};

fn decompile_with(prototype: &str) -> String {
    let directive = format!("prototype authenticate {prototype}");
    let (stdout, stderr, code) = run_unlace(&[
        "decompile",
        &fixture("fauxware"),
        "authenticate",
        "--assert",
        &directive,
        "--assert-strict",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("rejected"), "{stderr}");
    stdout
}

#[test]
fn ida_conventions_integer_names_and_marks_are_read() {
    let out = decompile_with("long long __fastcall authenticate(_BYTE *user, char *__hidden pass)");
    assert!(
        out.contains("authenticate(unsigned char *user,char *pass)"),
        "{out}"
    );
}

#[test]
fn c_library_type_names_come_from_the_type_library() {
    let out = decompile_with("__int64 __fastcall authenticate(size_t n, __pid_t p)");
    assert!(out.contains("authenticate(size_t n,__pid_t p)"), "{out}");
}

#[test]
fn usercall_locations_place_the_parameters() {
    let out =
        decompile_with("int __usercall authenticate@<eax>(char *user@<rsi>, char *pass@<rdi>)");
    assert!(out.contains("strcmp(user,sneaky)"), "{out}");
}
