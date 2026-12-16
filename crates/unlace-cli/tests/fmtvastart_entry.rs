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

    caller call_xor, xor_printf
    caller call_mov, mov_printf
    caller call_cmov, cmov_printf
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
#[test]
fn a_hidden_slot_is_dead_only_where_the_entry_writes_all_of_it() {
    if process::optional_output(Command::new("gcc").arg("--version")).is_none() {
        return;
    }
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
