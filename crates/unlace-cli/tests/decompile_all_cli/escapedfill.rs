//! Frame storage a callee reaches through one address is one array, and a stack
//! protector's canary stays out of the C (unlace `escapedfill`, `stackguard`).
//!
//! The fixtures are built from `escapedfill_x86_64.c` (the commands are in its header) and
//! stripped, so a callee is an unnamed `sub_` function whose reads the caller's C cannot see.

use super::*;

fn fixture(name: &str) -> String {
    repo_root()
        .join("crates/unlace-analysis/tests/fixtures")
        .join(name)
        .to_str()
        .unwrap()
        .to_string()
}

/// The lines of one function of `decompile-all` output, without blank lines.
fn body(stdout: &str, address: &str) -> Vec<String> {
    let head = format!("// Function: sub_{address} @ 0x{address}");
    let start = stdout
        .find(&head)
        .unwrap_or_else(|| panic!("no function at 0x{address}:\n{stdout}"));
    stdout[start..]
        .lines()
        .skip(1)
        .take_while(|l| !l.starts_with("// Function:"))
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn decompile(fixture_name: &str) -> String {
    decompile_with(fixture_name, &[])
}

fn decompile_with(fixture_name: &str, extra: &[&str]) -> String {
    let fixture = fixture(fixture_name);
    let sp = specs();
    let mut args = vec!["decompile-all", fixture.as_str(), "--sleighpath", sp.as_str()];
    args.extend_from_slice(extra);
    let (stdout, stderr, ok) = run_unlace(&args);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    stdout
}

const ON: [&str; 3] = ["--option", "escapedfill", "on"];

/// With the option off the same stores stay separate locals, which is what the default prints.
///
/// gcc -O2 writes ten bytes of a 100-byte buffer and passes its address to a callee
/// that reads the string: the eight-byte store and the two bytes after it are
/// the buffer's own bytes, not two locals, and the buffer reaches the canary slot.
/// The record after the head of `struct outer` is the same shape with one store.
#[test]
fn stores_before_a_call_are_bytes_of_the_array_the_call_gets() {
    let out = decompile_with("escapedfill_gcc_O2_x86_64", &ON);
    assert_eq!(
        body(&out, "1260"),
        [
            "void sub_1260(void)",
            "{",
            "  char v1 [104]; // stack - 0x78",
            "  *(unsigned long *)v1 = 0x6867666564636261;",
            "  *(unsigned short *)&v1[8] = 0x69;",
            "  sub_1250(v1);",
            "}",
        ]
    );
    assert_eq!(
        body(&out, "12b0"),
        [
            "void sub_12b0(void)",
            "{",
            "  char v1 [12]; // stack - 0x1c",
            "  *(unsigned int *)&v1[8] = 0x4030201;",
            "  sub_1250(v1);",
            "}",
        ]
    );
}

/// clang -O0 stores the four bytes one at a time into the second member of a
/// record whose address goes to the callee; they are bytes 8 to 11 of one array.
#[test]
fn byte_stores_after_the_escaped_address_join_its_array() {
    let out = decompile_with("escapedfill_clang_O0_x86_64", &ON);
    assert_eq!(
        body(&out, "1260"),
        [
            "void sub_1260(void)",
            "{",
            "  char v1 [12]; // stack - 0x1c",
            "  v1[8] = 1;",
            "  v1[9] = 2;",
            "  v1[10] = 3;",
            "  v1[0xb] = 4;",
            "  sub_11b0(v1);",
            "}",
        ]
    );
}

/// A narrow return value in the register the canary reload used (`mov -9(%rbp),%al`
/// over the `rax` the check compared) is the byte alone: the canary's upper bytes
/// were printed as a read of the thread pointer.
#[test]
fn a_narrow_return_does_not_carry_the_canary() {
    let out = decompile("escapedfill_clang_O0_x86_64");
    assert_eq!(
        body(&out, "1170"),
        ["char sub_1170(char a0)", "{", "  return a0;", "}"]
    );
}

/// A function that ends in a call that never returns has no epilogue check, so
/// nothing reads the canary the prologue stored: the store goes with the check.
#[test]
fn an_unread_canary_init_is_not_printed() {
    for (name, address) in [
        ("escapedfill_clang_O0_x86_64", "1330"),
        ("escapedfill_gcc_O2_x86_64", "1350"),
    ] {
        let out = decompile(name);
        let lines = body(&out, address);
        assert!(
            lines
                .iter()
                .all(|l| !l.contains("0x28") && !l.contains("fs_offset")),
            "{name}: the canary is read:\n{}",
            lines.join("\n")
        );
        assert!(
            lines.iter().any(|l| l.contains("exit(0); // no-return")),
            "{name}: lost the call:\n{}",
            lines.join("\n")
        );
    }
}

/// The option is off by default: the stores stay separate locals.
#[test]
fn escapedfill_is_off_by_default() {
    let out = decompile("escapedfill_gcc_O2_x86_64");
    let lines = body(&out, "1260");
    assert!(
        lines.iter().all(|l| !l.contains("char v1 [104]")),
        "{}",
        lines.join("\n")
    );
    let out = decompile_with("escapedfill_gcc_O2_x86_64", &["--mode", "aggressive"]);
    assert!(
        body(&out, "1260").iter().any(|l| l.contains("char v1 [104]")),
        "aggressive turns it on"
    );
}
