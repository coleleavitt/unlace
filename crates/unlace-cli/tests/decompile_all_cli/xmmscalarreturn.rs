//! x86-64 float returns in the low lane of `xmm0`.

use super::*;

/// The fixture's source, built twice by [`build`] (x86-64 gcc):
///
/// ```text
/// gcc -march=x86-64 -O3 -DXSR_O3 -o xmmscalarreturn_o3 xmmscalarreturn.c -lm
/// gcc -march=x86-64 -O2          -o xmmscalarreturn_o2 xmmscalarreturn.c -lm
/// ```
///
/// `-march=x86-64` keeps the SSE encodings: a gcc whose default is x86-64-v3
/// (Ubuntu's amd64v3 variant) emits VEX `vdivss`/`vsqrtsd`, which zero the
/// register above the lane instead of leaving it.
///
/// At -O3, `mad` vectorizes its second loop, so the body also writes all of
/// `xmm0`, and its result is a `divss` into the low lane; `sdev` is the same
/// for a `double`, ending in `sqrtsd` or a tail call to `sqrt`. At -O2, `hsum`'s
/// `xmm0` last held a lane of a horizontal sum before its `sqrtss`/`mulss`
/// result; `cpx`'s `float _Complex` packs the imaginary part into the upper lane
/// on purpose, and `divss` returns the whole `__m128` of
/// `_mm_div_ss(_mm_add_ps(a, b), b)`.
const SOURCE: &str = r#"#include <complex.h>
#include <math.h>
#include <stdio.h>
#include <xmmintrin.h>

#define KEEP __attribute__((noinline, noipa))

#ifdef XSR_O3
KEEP float mad(float *xs, int n) {
    float sum = 0;
    for (int i = 0; i < n; i++)
        sum += xs[i];
    float avg = sum / n;
    float msum = 0;
    for (int i = 0; i < n; i++)
        msum += fabs(xs[i] - avg);
    return msum / n;
}

KEEP double sdev(const double *x, int n) {
    double s = 0;
    for (int i = 0; i < n; i++)
        s += x[i] * x[i];
    double m = 0;
    for (int i = 0; i < n; i++)
        m += x[i];
    return sqrt(s / n - (m / n) * (m / n));
}

int main(void) {
    float f[3] = {1, 2, 3};
    double d[6] = {1, 2, 3, 4, 5, 7};
    printf("%f %f\n", mad(f, 3), sdev(d, 6));
    return 0;
}
#else
KEEP float hsum(const float *x, const float *y) {
    float d[4];
    for (int i = 0; i < 4; i++)
        d[i] = x[i] - y[i];
    float s = 0;
    for (int i = 0; i < 4; i++)
        s += d[i] * d[i];
    return sqrtf(s) / 2.0f;
}

KEEP float _Complex cpx(float a, float b, const float *v) {
    float s = v[0] + v[1];
    return (a * s) + I * (b / s);
}

KEEP __m128 divss(__m128 a, __m128 b) {
    return _mm_div_ss(_mm_add_ps(a, b), b);
}

int main(void) {
    float a[4] = {1, 2, 3, 4}, b[4] = {4, 3, 2, 1};
    float _Complex c = cpx(2, 3, a);
    float o[4];
    _mm_storeu_ps(o, divss(_mm_set_ps(1, 2, 3, 4), _mm_set_ps(5, 6, 7, 8)));
    printf("%f %f %f %f\n", hsum(a, b), crealf(c), cimagf(c), o[0]);
    return 0;
}
#endif
"#;

/// Build [`SOURCE`] at `opt`, with `defines`, into a fresh directory; `None`
/// when no x86-64 `gcc` runs here.
fn build(opt: &str, defines: &[&str], tag: &str) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("unlace-xmmscalar-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("xmmscalarreturn.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join(format!("xmmscalarreturn_{tag}"));
    let built = Command::new("gcc")
        .arg("-march=x86-64")
        .arg(opt)
        .args(defines)
        .arg("-o")
        .arg(&exe)
        .arg(&src)
        .arg("-lm")
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "gcc rejected the fixture:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    Some((dir, exe))
}

/// The printed text of the function `name` in a `decompile-all` listing.
fn function(listing: &str, name: &str) -> String {
    let text = callrettype_functions(listing, &[name]);
    assert!(!text.is_empty(), "`{name}` is missing:\n{listing}");
    text
}

/// A scalar SSE instruction writes the low 4 or 8 bytes of `xmm0` and leaves the
/// rest. When the body also writes the whole register (gcc -O3's vectorized
/// `mad` and `sdev`) or `xmm0` last held a lane of a horizontal sum (gcc -O2's
/// `hsum`), the RETURN read the whole register: `undefined16 mad(..)` returning
/// `*(unsigned __int128 *)v6`, `unsigned long hsum(..)` returning
/// `CONCAT44(v3,SQRT(v1) * 0.5f)`, which a caller reads from `rax`. Each returns
/// its `float` or `double`. A pair built on purpose, `cpx`'s `float _Complex`,
/// and the `__m128` of `_mm_div_ss(_mm_add_ps(a, b), b)`, whose upper lanes only
/// the return reads, keep the whole register.
#[test]
fn a_scalar_float_in_the_low_lane_of_xmm0_is_returned_as_that_lane() {
    let sp = specs();
    let Some((dir3, o3)) = build("-O3", &["-DXSR_O3"], "o3") else {
        eprintln!("xmmscalarreturn: no x86-64 gcc, skipped");
        return;
    };
    let Some((dir2, o2)) = build("-O2", &[], "o2") else {
        return;
    };
    let (stdout3, stderr, ok) =
        run_unlace(&["decomp_all", o3.to_str().unwrap(), "--sleighpath", &sp]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let (stdout2, stderr, ok) =
        run_unlace(&["decomp_all", o2.to_str().unwrap(), "--sleighpath", &sp]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let _ = std::fs::remove_dir_all(&dir3);
    let _ = std::fs::remove_dir_all(&dir2);

    for (listing, name, want) in [
        (&stdout3, "mad", "float mad("),
        (&stdout3, "sdev", "double sdev("),
        (&stdout2, "hsum", "float hsum("),
    ] {
        let text = function(listing, name);
        assert!(text.contains(want), "missing `{want}`:\n{text}");
        for bad in ["undefined16", "unsigned __int128"] {
            assert!(
                !text.contains(bad),
                "`{name}` still returns the whole register (`{bad}`):\n{text}"
            );
        }
        // `mad`'s loop broadcasts its mean with CONCAT44; only the returned
        // values must be the lane alone.
        for line in text
            .lines()
            .filter(|l| l.trim_start().starts_with("return"))
        {
            assert!(
                !line.contains("CONCAT") && !line.contains("ZEXT"),
                "`{name}` returns the lane joined to the bytes above it (`{line}`):\n{text}"
            );
        }
    }
    for name in ["cpx", "divss"] {
        let text = function(&stdout2, name);
        for narrowed in [format!("float {name}("), format!("double {name}(")] {
            assert!(
                !text.contains(&narrowed),
                "`{name}` lost the upper lanes it returns:\n{text}"
            );
        }
    }
}

/// The source of [`a_register_restored_to_its_incoming_value_is_not_returned`],
/// built with `clang -march=x86-64 -O3`.
const RESTORED_SOURCE: &str = r#"#include <math.h>
#include <stdio.h>
__attribute__((noinline)) double rate(const int *nums, int n) {
  int c = 0;
  for (int i = 0; i < n; i++)
    if (nums[i] == 0)
      c++;
  return round((double)c / n * 100) / 100;
}
int main(void) {
  int a[7] = {0, 1, 0, 3, 0, 5, 6};
  printf("%.2f\n", rate(a, 7));
  return 0;
}
"#;

/// (unlace `restoredreturn`) clang -O3 keeps the stack aligned around `rate`'s
/// call to `round` with `push %rax` ... `pop %rax`, so `rax` at the `ret` is
/// the caller's own value beside the `double` in `xmm0`. Once `xmm0`'s trial is
/// its eight-byte lane, the two tie, and the output fill-in took `rax`:
/// `unsigned long rate(..)` returning an uninitialized register. `rate`
/// returns its `double`.
#[test]
fn a_register_restored_to_its_incoming_value_is_not_returned() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("clang").arg("--version")).is_none()
    {
        eprintln!("restoredreturn: no x86-64 clang, skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-restored-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("rate.c");
    std::fs::write(&src, RESTORED_SOURCE).unwrap();
    let exe = dir.join("rate");
    let built = Command::new("clang")
        .args(["-march=x86-64", "-O3", "-o"])
        .arg(&exe)
        .arg(&src)
        .arg("-lm")
        .output()
        .expect("spawn clang");
    assert!(
        built.status.success(),
        "clang rejected the fixture:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let sp = specs();
    let (stdout, stderr, ok) =
        run_unlace(&["decomp_all", exe.to_str().unwrap(), "--sleighpath", &sp]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let text = function(&stdout, "rate");
    assert!(
        text.contains("double rate("),
        "`rate` lost its double:\n{text}"
    );
}
