//! Float results the return recovery used to lose.

use super::*;

/// The source the tests build, with the compiler and level each needs.
const SOURCE: &str = r#"#include <complex.h>
#include <stdio.h>

struct mix { char c; float x; };

__attribute__((noinline)) double addmixed(const struct mix *p, long n) {
  double sum = 0;
  for (long i = 0; i < n; i++) {
    sum += (double)p[i].c;
    sum += p[i].x;
  }
  return sum;
}

__attribute__((noinline)) double pick(const double *b, int k) {
  if (k < 0)
    return -9999999.0;
  return b[k];
}

__attribute__((noinline)) _Complex double cmake(double a, double b) {
  _Complex double c = a + b * I;
  return c;
}

int main(int argc, char **argv) {
  (void)argv;
  struct mix m[3] = {{1, 0.5f}, {2, 0.25f}, {-3, 1.0f}};
  double b[2] = {1.5, 2.5};
  _Complex double c = cmake(3.0, 4.0);
  printf("%g %g %g %g %g\n", addmixed(m, 3), pick(b, argc - 1), pick(b, -argc), creal(c), cimag(c));
  return 0;
}
"#;

/// [`SOURCE`] built with `cc` at `opt` and decompiled whole; `None` when no
/// x86-64 `cc` runs here.
fn listing(cc: &str, opt: &str) -> Option<String> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new(cc).arg("--version")).is_none()
    {
        return None;
    }
    let dir =
        std::env::temp_dir().join(format!("unlace-floatret-{cc}-{opt}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("floatret.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("floatret");
    let built = Command::new(cc)
        .arg(format!("-{opt}"))
        .arg("-o")
        .arg(&exe)
        .arg(&src)
        .arg("-lm")
        .output()
        .expect("spawn the compiler");
    assert!(
        built.status.success(),
        "{cc} rejected the fixture:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let sp = specs();
    let (stdout, stderr, ok) =
        run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    Some(stdout)
}

/// (unlace `onlyOpUse` back edge) clang -O1 keeps `addmixed`'s sum in `xmm1`
/// and the next term in `xmm0`, which crosses the loop's back edge into `xmm1`:
/// both trials were refused and the function printed `void`.
#[test]
fn a_returned_register_that_reaches_another_only_around_a_loop_is_returned() {
    let Some(text) = listing("clang", "O1") else {
        return;
    };
    let f = callrettype_functions(&text, &["addmixed"]);
    assert!(
        f.contains("double addmixed("),
        "`addmixed` lost its double:\n{f}"
    );
}

/// (unlace `floatpoolconst`) gcc -O2 returns `-9999999.0` from `.rodata` on one
/// path and a double loaded from the buffer on the other; the unfolded read
/// left a global in the returned value and `pick` printed `unsigned long` with
/// `return dat_2018;`.
#[test]
fn a_float_literal_returned_from_read_only_memory_is_a_float() {
    let Some(text) = listing("gcc", "O2") else {
        return;
    };
    let f = callrettype_functions(&text, &["pick"]);
    assert!(f.contains("double pick("), "`pick` lost its double:\n{f}");
    assert!(
        f.contains("-9999999.0"),
        "`pick` returns the literal's bytes:\n{f}"
    );
}

/// (unlace `floatpairreturn`) gcc and clang -O0 return `cmake`'s `_Complex double`
/// in `xmm0:xmm1`, which printed `undefined16 cmake(..)`; it returns the
/// two-double structure, whose value the printed C computes.
#[test]
fn two_doubles_in_two_float_registers_are_returned_as_a_pair() {
    for cc in ["gcc", "clang"] {
        let Some(text) = listing(cc, "O0") else {
            continue;
        };
        let f = callrettype_functions(&text, &["cmake"]);
        assert!(
            f.contains("unlace_complex_double cmake("),
            "{cc}: `cmake` does not return the pair:\n{f}"
        );
        let src = format!(
            "#include <stdio.h>\ntypedef struct unlace_complex_double {{ double real; double imag; }} unlace_complex_double;\n{}\n\
             int main(void) {{\n  unlace_complex_double c = cmake(3.0, 4.0);\n  printf(\"%g %g\\n\", c.real, c.imag);\n  return 0;\n}}\n",
            printed_functions(&text, &["cmake "])
        );
        for (built_with, got) in compile_and_run_each(&format!("floatpair-{cc}"), &src) {
            assert_eq!(
                got, "3 4",
                "{cc}, {built_with}: the printed C computes something else:\n{src}"
            );
        }
    }
}
