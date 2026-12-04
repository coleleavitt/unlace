//! Return values recovered from a fixed object's address left in `rax`.

use super::*;

/// (unlace `movereturn`) `movereturn_lea_clang_O0_x86_64` (clang -O0 -fPIC):
/// `touch` and `store_after_call` end by loading a global's address with
/// `lea sym(%rip),%rax` and storing through it, so `rax` holds that address at
/// the `ret` of two `void` functions; `fill` ends `return str2;` with a `lea`
/// nothing else reads. Only `fill` returns the address.
#[test]
fn a_fixed_address_stored_through_is_no_return_value() {
    let sp = specs();
    let fixture =
        repo_root().join("crates/unlace-analysis/tests/fixtures/movereturn_lea_clang_O0_x86_64");
    let (stdout, stderr, ok) = run_unlace(&[
        "decompile-all",
        fixture.to_str().unwrap(),
        "--sleighpath",
        &sp,
    ]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    for want in [
        "void touch(void)",
        "void store_after_call(void)",
        "char * fill(int a0)",
    ] {
        assert!(stdout.contains(want), "missing `{want}`:\n{stdout}");
    }
}
