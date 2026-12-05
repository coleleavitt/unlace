//! Values wider than a register, and widths C has no integer for: the 128-bit literal,
//! the shift by the operand's width, and the ten bytes of an x87 `long double`.
//!
//! Each case is built from C, decompiled with `decompile-project`, and the printed C
//! is linked against a driver that compares every function with its source.

use super::*;

const SOURCE: &str = r#"
typedef unsigned __int128 u128;
typedef __int128 s128;
u128 wv_big(void) { return (u128)1 << 64; }
u128 wv_mix(void) { return ((u128)0x1234 << 64) | 0x56; }
s128 wv_sar(s128 x, int y) { return x >> y; }
u128 wv_shl(u128 x, int y) { return x << y; }
unsigned short wv_ldexp(long double x) {
  unsigned char b[16];
  __builtin_memcpy(b, &x, 16);
  return b[8] | (b[9] << 8);
}
unsigned long wv_ldman(long double x) {
  unsigned long m;
  __builtin_memcpy(&m, &x, 8);
  return m;
}
long double wv_ldmk(unsigned long m, unsigned short se) {
  long double x = 0;
  __builtin_memcpy(&x, &m, 8);
  __builtin_memcpy((char *)&x + 8, &se, 2);
  return x;
}
"#;

const FUNCTIONS: &str = "wv_big,wv_mix,wv_sar,wv_shl,wv_ldexp,wv_ldman,wv_ldmk";

const DRIVER: &str = r#"
#include <stdio.h>
typedef unsigned __int128 u128;
typedef __int128 s128;
u128 wv_big(void); u128 wv_mix(void); s128 wv_sar(s128, int); u128 wv_shl(u128, int);
unsigned short wv_ldexp(long double); unsigned long wv_ldman(long double);
long double wv_ldmk(unsigned long, unsigned short);
u128 r_big(void) { return (u128)1 << 64; }
u128 r_mix(void) { return ((u128)0x1234 << 64) | 0x56; }
s128 r_sar(s128 x, int y) { return x >> y; }
u128 r_shl(u128 x, int y) { return x << y; }
unsigned short r_ldexp(long double x) {
  unsigned char b[16];
  __builtin_memcpy(b, &x, 16);
  return b[8] | (b[9] << 8);
}
unsigned long r_ldman(long double x) {
  unsigned long m;
  __builtin_memcpy(&m, &x, 8);
  return m;
}
long double r_ldmk(unsigned long m, unsigned short se) {
  long double x = 0;
  __builtin_memcpy(&x, &m, 8);
  __builtin_memcpy((char *)&x + 8, &se, 2);
  return x;
}
int main(void) {
  int bad = 0;
  if (wv_big() != r_big()) { printf("big\n"); bad |= 1; }
  if (wv_mix() != r_mix()) { printf("mix\n"); bad |= 2; }
  s128 xs[] = { -5, 5, ((s128)-3 << 64) | 7, ((s128)0x7fff << 64) | 0x1234, (s128)1 << 100, -((s128)1 << 100) };
  int ys[] = { 0, 1, 7, 8, 63, 64, 65, 100, 127 };
  for (int i = 0; i < 6; i++)
    for (int j = 0; j < 9; j++) {
      if (wv_sar(xs[i], ys[j]) != r_sar(xs[i], ys[j])) { printf("sar %d %d\n", i, ys[j]); bad |= 4; }
      if (wv_shl((u128)xs[i], ys[j]) != r_shl((u128)xs[i], ys[j])) { printf("shl %d %d\n", i, ys[j]); bad |= 8; }
    }
  long double ls[] = { 1.5L, -2.25L, 0.0L, 3.14159265358979323846L, -1e300L };
  for (int i = 0; i < 5; i++) {
    if (wv_ldexp(ls[i]) != r_ldexp(ls[i])) { printf("ldexp %d\n", i); bad |= 16; }
    if (wv_ldman(ls[i]) != r_ldman(ls[i])) { printf("ldman %d\n", i); bad |= 32; }
    unsigned long m = r_ldman(ls[i]);
    unsigned short se = r_ldexp(ls[i]);
    long double a = wv_ldmk(m, se), b = r_ldmk(m, se);
    if (__builtin_memcmp(&a, &b, 10) != 0) { printf("ldmk %d\n", i); bad |= 64; }
  }
  printf(bad ? "FAIL %d\n" : "ok\n", bad);
  return bad;
}
"#;

/// [`SOURCE`] built by `cc` at `opt` as a shared object, decompiled, and the printed C
/// run against [`DRIVER`] under every compiler that runs here. Each entry is the
/// compiler and what the driver printed; empty when no x86-64 `cc` runs here.
fn run(cc: &str, opt: &str) -> Vec<(String, String)> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new(cc).arg("--version")).is_none()
    {
        return Vec::new();
    }
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let run_id = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "unlace-widevalues-{cc}-{opt}-{}-{run_id}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (src, drv, so, out) = (
        dir.join("wide.c"),
        dir.join("driver.c"),
        dir.join("wide.so"),
        dir.join("out"),
    );
    std::fs::write(&src, SOURCE).unwrap();
    std::fs::write(&drv, DRIVER).unwrap();
    let level = format!("-{opt}");
    let built = Command::new(cc)
        .args(["-shared", "-fPIC", "-w", level.as_str(), "-o"])
        .arg(&so)
        .arg(&src)
        .output()
        .expect("spawn the compiler");
    assert!(
        built.status.success(),
        "{cc} rejected the fixture:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let (_, stderr, ok) = run_unlace(&[
        "decompile-project",
        so.to_str().unwrap(),
        "--functions",
        FUNCTIONS,
        "-o",
        out.to_str().unwrap(),
        "--sleighpath",
        &specs(),
    ]);
    assert!(ok, "unlace decompile-project failed: {stderr}");
    let mut results = Vec::new();
    for tc in round_trip_compilers() {
        let exe = dir.join(format!("run-{tc}"));
        let linked = Command::new(tc)
            .args(["-std=gnu11", "-O1", "-w", "-I"])
            .arg(&out)
            .arg(out.join("wide.so.c"))
            .arg(&drv)
            .arg("-o")
            .arg(&exe)
            .output()
            .expect("spawn the compiler");
        assert!(
            linked.status.success(),
            "{tc} rejected the printed C ({cc} -{opt}):\n{}",
            String::from_utf8_lossy(&linked.stderr)
        );
        let ran = Command::new(&exe).output().expect("run the round trip");
        results.push((
            tc.to_string(),
            String::from_utf8_lossy(&ran.stdout).trim().to_string(),
        ));
    }
    let _ = std::fs::remove_dir_all(&dir);
    results
}

/// Every line the driver printed for `tags` names a function that returned a wrong value.
fn clean(cc: &str, opt: &str, tags: &[&str]) {
    for (tc, got) in run(cc, opt) {
        let wrong: Vec<&str> = got
            .lines()
            .filter(|line| tags.iter().any(|tag| line.split(' ').next() == Some(*tag)))
            .collect();
        assert!(
            wrong.is_empty(),
            "{cc} -{opt} decompiled, printed C built by {tc}: {wrong:?}\n{got}"
        );
    }
}

/// A 128-bit constant above `2^64` is no C literal: GCC truncates `0x10000000000000000`
/// and Clang refuses it, so `wv_big` returned zero or did not build. It prints as
/// `((unsigned __int128)0x1 << 0x40)`. Pinned by `wv_big` and `wv_mix`.
#[test]
fn a_128_bit_constant_is_an_int128_expression() {
    clean("gcc", "O1", &["big", "mix"]);
    clean("clang", "O1", &["big", "mix"]);
}

/// `x >> y` and `x << y` of an `__int128` shift the high word by `64 - y`, which is 64 at
/// `y == 0`; C leaves that undefined and the machine leaves the word in place, so the
/// result at `y == 0` carried the high word into the low. They print as two shifts.
#[test]
fn a_double_width_shift_by_zero_keeps_the_low_word() {
    clean("gcc", "O1", &["sar", "shl"]);
    clean("clang", "O0", &["sar", "shl"]);
}

/// The ten bytes of a `long double` are read and written as bits, not converted:
/// `(unsigned short)((undefined10)a6 >> 0x40)` converted the value to an integer, so
/// `wv_ldexp` returned its truncation instead of its sign and exponent word.
#[test]
fn the_bits_of_a_long_double_are_not_its_value() {
    let tags = ["ldexp", "ldman", "ldmk"];
    clean("gcc", "O1", &tags);
    clean("clang", "O0", &tags);
    clean("clang", "O1", &tags);
}
