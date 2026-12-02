//! (unlace `formatcallees`) A format function whose named parameters run past
//! the format keeps its callers' last argument, and the callee-first order
//! keeps the callee's return (#1842).

use super::*;

/// glibc's clang fortify path replaces `printf` with the static wrapper
/// `_ZL6printfPKcU17pass_object_size1z`, `printf(const char *fmt
/// pass_object_size(1), ...)`, whose hidden object-size parameter takes the
/// register after the format. Typed with the conversions right after the
/// format, every site printed its arguments one slot early and dropped the
/// last one, `score`'s result; the callee-first order then found that result
/// read by no caller and made `score` `void`, dead loop body and all. The
/// wrapper's own `va_start` says two general registers are named and its entry
/// overwrites the hidden one before reading it, so the site's conversions
/// follow the dead slot, which is no argument: the calls print as the source
/// wrote them, `score` keeps its `long`, and `main` does not gain the
/// caller's incoming `rsi` as a parameter.
#[test]
fn a_hidden_parameter_after_the_format_keeps_the_last_argument_and_the_callee_return() {
    let bin = repo_root()
        .join("crates/unlace-analysis/tests/fixtures/fortify_printf_clang_O2")
        .to_str()
        .unwrap()
        .to_string();
    let sp = specs();
    let (stdout, stderr, ok) = run_unlace(&["decompile-all", &bin, "--sleighpath", &sp]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    for want in [
        "long score(int *a0)",
        "return v1;",
        "printf(\"score:%d %ld\\n\",0xc,score(&v1));",
        "printf(\"none:%d %ld\\n\",0xd,score(v2));",
    ] {
        assert!(stdout.contains(want), "missing `{want}`:\n{stdout}");
    }
    assert!(
        !stdout.contains("void score("),
        "score lost its return:\n{stdout}"
    );
    assert!(
        !stdout.contains("main(long a0,"),
        "main took the hidden slot's register as a parameter:\n{stdout}"
    );
}
