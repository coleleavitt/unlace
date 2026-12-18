//! A `prototype` directive in IDA's declaration dialect (`crates/unlace-console/src/idaproto.rs`):
//! the calling convention IDA prints on every x86-64 function, its integer names and argument
//! marks, the C library's type names, and `__usercall` register locations, on the fauxware
//! fixture's `authenticate(char *user, char *pass)`, which compares `pass` (RSI) first.

use crate::common::{fixture, run_unlace};

fn decompile_with(prototype: &str) -> String {
    decompile_asserting("fauxware", "authenticate", &[], prototype)
}

fn decompile_asserting(binary: &str, function: &str, before: &[&str], prototype: &str) -> String {
    let directive = format!("prototype {function} {prototype}");
    let mut args = vec![
        "decompile".to_string(),
        fixture(binary),
        function.to_string(),
    ];
    for d in before.iter().copied().chain([directive.as_str()]) {
        args.extend(["--assert".to_string(), d.to_string()]);
    }
    args.push("--assert-strict".to_string());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (stdout, stderr, code) = run_unlace(&args);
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

/// An Objective-C method as IDA's macOS libraries spell it (`-[Class sel:]`, `SEL`, the
/// runtime's `NSInteger`-style names) on an arm64 Mach-O read without an IDA type library,
/// with enums of IDA's `unsigned__int8` base and of a signed base whose negative value IDA
/// writes as its unsigned bits.
#[test]
fn objc_methods_and_enum_bases_are_read_on_a_macho() {
    let (stdout, stderr, code) = run_unlace(&[
        "decompile",
        &fixture("macho_objc_arm64"),
        "0x1000005f0",
        "--assert",
        "typedef enum Mode : unsigned__int8 {ModeA = 0x0,ModeB = 0xFF};",
        "--assert",
        "typedef enum ErrCode : __int32 {ErrBad = 0xFFFFEB88,ErrOk = 0x0};",
        "--assert",
        "prototype 0x1000005f0 ErrCode __cdecl -[Greeter greet:](Greeter *self, SEL, Mode n)",
        "--assert-strict",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("rejected"), "{stderr}");
    assert!(
        stdout.contains("ErrCode -[Greeter greet:](Greeter *self,SEL a1,Mode n)"),
        "{stdout}"
    );
}

#[test]
fn usercall_locations_place_the_parameters() {
    let out =
        decompile_with("int __usercall authenticate@<eax>(char *user@<rsi>, char *pass@<rdi>)");
    assert!(out.contains("strcmp(user,sneaky)"), "{out}");
}

#[test]
fn a_usercall_typedef_names_the_type_without_its_locations() {
    let out = decompile_asserting(
        "fauxware",
        "authenticate",
        &["typedef typedef int (__usercall *cb_t)@<eax>(int a@<ecx>);"],
        "int authenticate(cb_t cb, char *pass)",
    );
    assert!(out.contains("authenticate(cb_t cb,char *pass)"), "{out}");
}

/// `tailcallee_fwd_aarch64`'s `target` compares its second argument (`w1`) with 4
/// and adds its first (`w0`) to a load; AArch64's registers are lower case.
#[test]
fn aarch64_usercall_locations_keep_the_targets_spelling() {
    let out = decompile_asserting(
        "tailcallee_fwd_aarch64",
        "target",
        &[],
        "long __usercall target@<x0>(long a@<x1>, long b@<x0>)",
    );
    assert!(out.contains("4 <= (int)a"), "{out}");
    assert!(out.contains("(int)b"), "{out}");
}

#[test]
fn a_nested_definition_that_does_not_parse_fails_the_declaration() {
    let (_, stderr, _) = run_unlace(&[
        "decompile",
        &fixture("fauxware"),
        "authenticate",
        "--assert",
        "typedef struct S9 { struct { NoSuchType x; } *child; };",
    ]);
    assert!(stderr.contains("rejected"), "{stderr}");
}

#[test]
fn a_class_only_declared_is_not_passed_by_value() {
    let (_, stderr, _) = run_unlace(&[
        "decompile",
        &fixture("fauxware"),
        "authenticate",
        "--assert",
        "prototype authenticate int authenticate(ns::Foo *p, ns::Foo x)",
    ]);
    assert!(
        stderr.contains("rejected") && stderr.contains("passed by value but has no definition"),
        "{stderr}"
    );
    let out = decompile_with("int authenticate(ns::Foo *p, char *pass)");
    assert!(out.contains("authenticate(ns__Foo *p,char *pass)"), "{out}");
}
