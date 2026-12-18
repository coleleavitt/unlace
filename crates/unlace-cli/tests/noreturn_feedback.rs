//! A no-return verdict a library name brings reaches the wrappers of the named
//! function (`noreturnfeedback`).
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use crate::common;

use std::path::{Path, PathBuf};
use std::process::Command;

/// The exit stub has no symbol, so only `syscallwrappers` names it (`exit`), at
/// the commit, after `noreturn_propagate` has run; `bail` ends in a call to it
/// and is no-return only through that name. No CFI: with an FDE `noreturnfde`
/// would conclude `bail` from its extent alone.
const SOURCE: &str = "
    .text
    .globl _start
    .type _start, @function
_start:
    mov  (%rsp),%rdi
    call checker
    mov  %eax,%edi
    mov  $60,%eax
    syscall
    .size _start, .-_start

    .align 16
    .globl checker
    .type checker, @function
checker:
    cmp  $1,%rdi
    je   1f
    lea  7(%rdi),%rax
    ret
1:
    call bail
    .size checker, .-checker

    .align 16
    .globl bail
    .type bail, @function
bail:
    mov  $3,%edi
    call .Lquit
    .size bail, .-bail

    .align 16
    .globl after
    .type after, @function
after:
    mov  $9,%eax
    ret
    .size after, .-after

    .align 16
.Lquit:
    mov  $60,%eax
    syscall
    hlt
";

fn fixture() -> Option<PathBuf> {
    common::process::optional_output(Command::new("cc").arg("--version"))?;
    let source = common::scratch_file("noreturn-feedback", "S");
    let image = common::scratch_file("noreturn-feedback", "elf");
    std::fs::write(&source, SOURCE).unwrap();
    common::process::required_output(
        Command::new("cc")
            .args(["-nostdlib", "-static", "-no-pie", "-Wl,--build-id=none"])
            .arg(&source)
            .arg("-o")
            .arg(&image),
    );
    Some(image)
}

fn bail_line(image: &Path, feedback: &str) -> String {
    let (out, err, rc) = common::run_unlace(&[
        "decompile",
        image.to_str().unwrap(),
        "checker",
        "--mode",
        "aggressive",
        "--option",
        "noreturnfeedback",
        feedback,
    ]);
    assert_eq!(rc, 0, "{out}\n{err}");
    out.lines()
        .find(|line| line.contains("bail("))
        .unwrap_or_else(|| panic!("no call to bail:\n{out}"))
        .to_owned()
}

#[test]
fn a_syscall_named_exit_makes_its_wrapper_no_return() {
    let Some(image) = fixture() else { return };
    let on = bail_line(&image, "on");
    // The call's notes share one comment (`// tail-call, no-return`).
    let is_no_return = |line: &str| {
        line.split_once("//")
            .is_some_and(|(_, note)| note.split(',').any(|n| n.trim() == "no-return"))
    };
    assert!(is_no_return(&on), "{on}");
    let off = bail_line(&image, "off");
    assert!(!is_no_return(&off), "{off}");
}

#[test]
fn the_feedback_flags_the_wrapper_at_the_commit() {
    let Some(image) = fixture() else { return };
    let specs = vec![
        common::repo_root()
            .join("specs")
            .to_str()
            .unwrap()
            .to_owned(),
    ];
    for (feedback, expected) in [("on", true), ("off", false)] {
        let mut program =
            unlace_console::engine::bootstrap_from_object(image.to_str().unwrap(), "", &specs)
                .unwrap();
        for (option, value) in [("listing", "on"), ("noreturnfeedback", feedback)] {
            program.arch_mut().set_unlace_option(option, value).unwrap();
        }
        program.commit_pending_analysis().unwrap();
        let (_, addr) = program
            .function_entries()
            .find(|(name, _)| *name == "bail")
            .unwrap();
        assert_eq!(
            program
                .arch()
                .symboltab
                .function_is_no_return_across_scopes(addr),
            expected,
            "noreturnfeedback {feedback}"
        );
    }
}
