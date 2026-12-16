//! (unlace `formatcallees`) Whether a format function's hidden general slot is
//! dead at its entry: written whole before any read, which a same-register
//! `xor` and a 32-bit write (zero-extended into the 64-bit register) are and a
//! conditional `cmov` is not (`fmtvastart.rs (written_before_read)`).
use crate::common;
use common::process;
use std::process::Command;

/// Three format functions `f(const char *fmt, long hidden, ...)` whose
/// `va_start` stores `gp_offset` 16 (two named general registers), each
/// handling `rsi` differently at its entry, and a caller of each that passes
/// the format and two ints after the hidden slot.
const SOURCE: &str = r#"
    .macro body
    mov %rdx, 0x20(%rsp)
    mov %rcx, 0x28(%rsp)
    movl $0x10, (%rsp)
    movl $0x30, 4(%rsp)
    mov %rsi, %rax
    add $0xd8, %rsp
    ret
    .endm
    .macro caller name, callee
    .globl \name
    .type \name, @function
\name:
    sub $8, %rsp
    lea fmt(%rip), %rdi
    mov $7, %edx
    mov $9, %ecx
    xor %eax, %eax
    call \callee
    add $8, %rsp
    ret
    .endm

    .section .rodata
fmt:
    .asciz "a=%d b=%d\n"

    .text
    .globl xor_printf
    .type xor_printf, @function
xor_printf:
    xor %esi, %esi
    sub $0xd8, %rsp
    test %al, %al
    je 1f
    movaps %xmm0, 0x50(%rsp)
1:  body

    .globl mov_printf
    .type mov_printf, @function
mov_printf:
    mov %edi, %esi
    sub $0xd8, %rsp
    test %al, %al
    je 1f
    movaps %xmm0, 0x50(%rsp)
1:  body

    .globl cmov_printf
    .type cmov_printf, @function
cmov_printf:
    test %al, %al
    cmove %rdi, %rsi
    sub $0xd8, %rsp
    je 1f
    movaps %xmm0, 0x50(%rsp)
1:  body

    .globl ret_printf
    .type ret_printf, @function
ret_printf:
    test %al, %al
    je 2f
    movl $0x10, (%r8)
    ret
2:  movl $0x30, 4(%r8)
    ret

    .globl ovw_printf
    .type ovw_printf, @function
ovw_printf:
    test %al, %al
    movl $0x10, (%r8)
    mov %ecx, (%r8)
    movl $0x30, 4(%r8)
    ret

    caller call_xor, xor_printf
    caller call_mov, mov_printf
    caller call_cmov, cmov_printf
    caller call_ret, ret_printf
    caller call_ovw, ovw_printf
"#;

fn function<'a>(text: &'a str, name: &str) -> &'a str {
    let marker = format!("// Function: {name} @");
    text.split(&marker)
        .nth(1)
        .unwrap_or_else(|| panic!("no {name}:\n{text}"))
        .split("// Function:")
        .next()
        .unwrap()
}

/// A hidden slot zeroed by `xor %esi,%esi` or written by `mov %edi,%esi` is
/// dead, so its call passes only the format and the conversions; one a `cmove`
/// may leave alone stays an argument, the caller's own incoming `rsi`.
/// `SOURCE` assembled and linked by gcc, then `decomp_all`'s output.
fn decompile_source() -> String {
    let source = common::scratch_file("fmtvastart-entry", "s");
    let binary = source.with_extension("elf");
    std::fs::write(&source, SOURCE).unwrap();
    let built = Command::new("gcc")
        .args(["-nostdlib", "-static", "-no-pie", "-e", "call_xor", "-o"])
        .arg(&binary)
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let output = Command::new(env!("CARGO_BIN_EXE_unlace"))
        .arg("decomp_all")
        .arg(&binary)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_file(&binary);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

fn have_gcc() -> bool {
    process::optional_output(Command::new("gcc").arg("--version")).is_some()
}

#[test]
fn a_hidden_slot_is_dead_only_where_the_entry_writes_all_of_it() {
    if !have_gcc() {
        return;
    }
    let text = decompile_source();
    for (caller, callee) in [("call_xor", "xor_printf"), ("call_mov", "mov_printf")] {
        let body = function(&text, caller);
        assert!(
            body.contains(&format!("{callee}(\"a=%d b=%d\\n\",7,9);")),
            "{caller}: {body}"
        );
    }
    let body = function(&text, "call_cmov");
    assert!(
        body.contains("cmov_printf(\"a=%d b=%d\\n\",a1,7,9);"),
        "call_cmov: {body}"
    );
}

/// Two constants that look like a `gp_offset`/`fp_offset` pair but are no
/// `va_list`'s state no named slot: one pair is split by a `ret`, the other's
/// `gp_offset` is overwritten before the `fp_offset` store. The format stays the
/// last named parameter, so the conversions start right after it.
#[test]
fn constants_split_by_a_return_or_an_overwrite_are_no_va_start() {
    if !have_gcc() {
        return;
    }
    let text = decompile_source();
    for (caller, callee) in [("call_ret", "ret_printf"), ("call_ovw", "ovw_printf")] {
        let body = function(&text, caller);
        assert!(
            body.contains(&format!("{callee}(\"a=%d b=%d\\n\",a1,7);")),
            "{caller}: {body}"
        );
    }
}

/// Seven named integer arguments fill the six argument registers and put the
/// seventh on the stack: `gp_offset` stays 48 whatever the count, and the
/// `overflow_arg_area` `va_start` stores starts past the named stack argument,
/// so `last` is that seventh argument, not the sixth register. With a named
/// `double` too (in `xmm0`) the order of the last two is not known, so `last`
/// is left out rather than named wrong.
const NAMED_ON_STACK: &str = r#"
#include <stdarg.h>
__attribute__((noinline)) long vsum(va_list ap) { return va_arg(ap, long); }
long seven(long a, long b, long c, long d, long e, long f, long g, ...) {
    va_list ap;
    va_start(ap, g);
    long x = vsum(ap);
    va_end(ap);
    return x;
}
long mixed(long a, long b, long c, long d, long e, long f, long g, double z, ...) {
    va_list ap;
    va_start(ap, z);
    long x = vsum(ap);
    va_end(ap);
    return x;
}
long _start(void) { return seven(1, 2, 3, 4, 5, 6, 7, 8) + mixed(1, 2, 3, 4, 5, 6, 7, 1.5, 8); }
"#;

#[test]
fn a_named_argument_on_the_stack_is_va_starts_last() {
    if !have_gcc() {
        return;
    }
    let source = common::scratch_file("vastart-stack-named", "c");
    let binary = source.with_extension("elf");
    std::fs::write(&source, NAMED_ON_STACK).unwrap();
    let built = Command::new("gcc")
        .args([
            "-O1",
            "-nostdlib",
            "-static",
            "-no-pie",
            "-fno-stack-protector",
            "-o",
        ])
        .arg(&binary)
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let output = Command::new(env!("CARGO_BIN_EXE_unlace"))
        .arg("decomp_all")
        .arg(&binary)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_file(&binary);
    let text = String::from_utf8(output.stdout).unwrap();
    let body = function(&text, "seven");
    assert!(body.contains("a6,...)"), "{body}");
    assert!(body.contains("va_start(v1,a6);"), "{body}");
    let body = function(&text, "mixed");
    assert!(body.contains("va_start(v1);"), "{body}");
}
