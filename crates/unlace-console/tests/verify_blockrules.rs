//! End-to-end gates for the Hex-Rays block-rule counterparts `flattenjns`,
//! `setnz` and `u2freturn` (docs/spec/03 §3.4).
//!
//! Fixtures: `blockrules_x86_64_O0` and `blockrules_x86_64_O2` (gcc, unstripped;
//! source and commands in `blockrules_x86_64.c`). Each test decompiles one
//! function with its option off and on: off keeps the branch the compiler
//! wrote, on folds it.

use unlace_console::engine::{EntrySelector, bootstrap_from_object};
use unlace_console::project::decompile_targets;
use unlace_testkit::repo_root;

fn decompile(fixture: &str, func: &str, option: &str, on: bool) -> String {
    let root = repo_root();
    let spec_roots = vec![root.join("specs").to_str().unwrap().to_string()];
    let bin = root
        .join("crates/unlace-analysis/tests/fixtures")
        .join(fixture);
    let mut prog = bootstrap_from_object(bin.to_str().unwrap(), "", &spec_roots)
        .expect("bootstrap fixture with built processor specs");
    prog.arch_mut()
        .set_unlace_option(option, if on { "on" } else { "off" })
        .expect("the option is registered");
    prog.commit_pending_analysis().expect("analysis commit");
    let entry = prog
        .resolve_entry(&EntrySelector::Name(func.to_string()))
        .expect("the fixture defines the function");
    let funcs = decompile_targets(&mut prog, vec![entry], false, false, false);
    funcs[0].code.clone().unwrap_or_default()
}

fn has_branch(c: &str) -> bool {
    c.contains("if (")
}

#[test]
fn flattenjns_removes_the_sign_adjust_branch() {
    for fixture in ["blockrules_x86_64_O0", "blockrules_x86_64_O2"] {
        let off = decompile(fixture, "jns", "flattenjns", false);
        assert!(has_branch(&off), "{fixture} off keeps the branch:\n{off}");
        let on = decompile(fixture, "jns", "flattenjns", true);
        assert!(!has_branch(&on), "{fixture} on has no branch:\n{on}");
        assert!(on.contains("& 10"), "{fixture} on masks the addend:\n{on}");
    }
}

#[test]
fn flattenjns_leaves_the_division_to_pow2select() {
    let on = decompile("blockrules_x86_64_O2", "sdiv8", "flattenjns", true);
    assert!(on.contains("/ 8"), "x / 8 still reads as a division:\n{on}");
}

#[test]
fn setnz_folds_if_x_then_one() {
    let off = decompile("blockrules_x86_64_O0", "nz", "setnz", false);
    assert!(has_branch(&off), "off keeps the branch:\n{off}");
    let on = decompile("blockrules_x86_64_O0", "nz", "setnz", true);
    assert!(!has_branch(&on), "on has no branch:\n{on}");
    assert!(on.contains("!= 0"), "on tests the value:\n{on}");
}

#[test]
fn u2freturn_merges_the_two_returns() {
    for func in ["u2d", "u2f"] {
        let off = decompile("blockrules_x86_64_O2", func, "u2freturn", false);
        assert!(has_branch(&off), "{func} off keeps the sign test:\n{off}");
        let on = decompile("blockrules_x86_64_O2", func, "u2freturn", true);
        assert!(!has_branch(&on), "{func} on has one return:\n{on}");
        assert_eq!(on.matches("return").count(), 1, "{func}:\n{on}");
    }
}
