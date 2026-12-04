//! A negative constant whose magnitude C would type `unsigned int` prints in
//! decimal.

use super::*;

const SOURCE: &str = r#"long std_eqn(long num, long den, long quot, long rem) { return quot * (-0x7fffffffL - 1L) + rem == num; }
long scale(long q) { return q * (-0x7fffffffL - 1L) + 5; }
int below_min(long x) { return x < -0x80000000L; }
"#;

/// gcc torture's divconst-2 `std_eqn`: `quot * -0x80000000` reads, in C, as
/// `quot` times the `unsigned int` 0x80000000 converted to `long`, +2^31, so the
/// recompiled test aborted. The decimal literal is a signed `long`.
#[test]
fn a_negative_literal_past_int_max_is_decimal() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-intmin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("intmin.c");
    std::fs::write(&src, SOURCE).unwrap();
    let obj = dir.join("intmin.o");
    let built = Command::new("gcc")
        .args(["-O2", "-c", "-o"])
        .arg(&obj)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let (stdout, stderr, ok) = run_unlace(&[
        "decompile-all",
        obj.to_str().unwrap(),
        "--sleighpath",
        &specs(),
    ]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    assert!(!stdout.contains("-0x80000000"), "{stdout}");
    for want in [
        "a2 * -2147483648 == a0",
        "a0 * -2147483648 + 5",
        "a0 < -2147483648",
    ] {
        assert!(stdout.contains(want), "missing `{want}`:\n{stdout}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
