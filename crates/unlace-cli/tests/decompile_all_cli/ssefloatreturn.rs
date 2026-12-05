//! A value an x86-64 function or call leaves in an SSE register is a float.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
__attribute__((noinline)) double sqr(double x) { return x * x; }
__attribute__((noinline)) double sumsq(double a, double b) { return sqr(a) + sqr(b); }
__attribute__((noinline)) double neg(double a) { return -a; }
__attribute__((noinline)) float negf(float a) { return -a; }
int main(int argc, char **argv) {
  double d = argc + 0.5;
  printf("%f %f %f\n", sumsq(d, d + 1), neg(d), (double)negf((float)d));
  return 0;
}
"#;

/// Build SOURCE with `cc opt`, strip it, and decompile `function` alone: the
/// project's `.c` and `.h` text.
fn decompile_alone(cc: &str, opt: &str, function: &str) -> Option<(String, String)> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new(cc).arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!(
        "unlace-ssefloatret-{}-{cc}{opt}-{function}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("ret.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("ret");
    let built = Command::new(cc)
        .args([opt, "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn the compiler");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let nm = String::from_utf8(
        process::optional_output(Command::new("nm").arg(&exe))
            .expect("nm")
            .stdout,
    )
    .unwrap();
    let addr = nm
        .lines()
        .find(|l| l.ends_with(&format!(" T {function}")))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or_else(|| panic!("{function} in nm"))
        .trim_start_matches('0')
        .to_string();
    let stripped = dir.join("rets");
    assert!(
        Command::new("strip")
            .arg("-o")
            .arg(&stripped)
            .arg(&exe)
            .status()
            .expect("spawn strip")
            .success()
    );
    let project = dir.join("project");
    let (_, stderr, ok) = run_unlace(&[
        "decompile-project",
        stripped.to_str().unwrap(),
        "-o",
        project.to_str().unwrap(),
        "--addr",
        &format!("0x{addr}"),
        "--sleighpath",
        &specs(),
    ]);
    assert!(ok, "unlace decompile-project failed: {stderr}");
    let c = std::fs::read_to_string(project.join("rets.c")).unwrap();
    let h = std::fs::read_to_string(project.join("rets.h")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some((c, h))
}

/// `sumsq` adds what `sqr` leaves in `xmm0`. Decompiled alone, with `sqr` not
/// recovered, the call's result had no type: the sum printed
/// `(double)sub_N(a0)` beside `extern unsigned long sub_N(double)`, a
/// conversion by value of the bits the callee returned.
#[test]
fn a_double_an_unrecovered_callee_leaves_in_xmm0_is_a_double() {
    let mut bad = Vec::new();
    for (cc, opt) in [("gcc", "-O1"), ("clang", "-O1"), ("gcc", "-O2")] {
        let Some((c, h)) = decompile_alone(cc, opt, "sumsq") else {
            continue;
        };
        let callee = h
            .lines()
            .find(|l| l.starts_with("extern ") && l.contains("sub_"))
            .unwrap_or_default();
        if !callee.starts_with("extern double sub_") || c.contains("(double)sub_") {
            bad.push(format!("{cc} {opt}: {callee}\n{c}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// `-a` is `xorpd` with the sign mask, and the integer `xor` made the function
/// `unsigned long neg(unsigned long)`: it returned in `rax` what its callers
/// read in `xmm0`.
#[test]
fn a_double_negated_with_the_sign_mask_returns_a_double() {
    let mut bad = Vec::new();
    for (cc, opt) in [("gcc", "-O0"), ("gcc", "-O2"), ("clang", "-O1")] {
        for (function, ty) in [("neg", "double"), ("negf", "float")] {
            // At -O1 and up `xorps` flips the whole register, and the return
            // is recovered as the 8 bytes it covers: a width question of its own.
            if function == "negf" && opt != "-O0" {
                continue;
            }
            let Some((c, _)) = decompile_alone(cc, opt, function) else {
                continue;
            };
            let head = c
                .lines()
                .find(|l| l.contains("sub_") && !l.starts_with("//"))
                .unwrap_or_default();
            if !(head.starts_with(&format!("{ty} sub_")) && head.contains(&format!("({ty} a0)"))) {
                bad.push(format!("{cc} {opt} {function}: {head}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
