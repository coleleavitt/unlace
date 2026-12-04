//! Return values recovered from a fixed object's address left in `rax`.

use super::*;

/// (unlace `movereturn`) `movereturn_lea_clang_O0_x86_64` and its
/// -O2 build (clang -fPIC): `touch` and `store_after_call` end by loading a
/// global's address with `lea sym(%rip),%rax` and storing through it, so `rax`
/// holds that address at the `ret` of two `void` functions. `fill` returns its
/// static buffer: at -O0 with a `lea` nothing else reads, at -O2 with the
/// `lea` it also indexes the buffer through.
#[test]
fn a_fixed_address_stored_through_is_no_return_value() {
    let sp = specs();
    for fixture in [
        "movereturn_lea_clang_O0_x86_64",
        "movereturn_lea_clang_O2_x86_64",
    ] {
        let path = repo_root()
            .join("crates/unlace-analysis/tests/fixtures")
            .join(fixture);
        let (stdout, stderr, ok) =
            run_unlace(&["decompile-all", path.to_str().unwrap(), "--sleighpath", &sp]);
        assert!(ok, "unlace decompile-all failed: {stderr}");
        for want in [
            "void touch(void)",
            "void store_after_call(void)",
            "char * fill(int a0)",
        ] {
            assert!(
                stdout.contains(want),
                "{fixture}: missing `{want}`:\n{stdout}"
            );
        }
    }
}
