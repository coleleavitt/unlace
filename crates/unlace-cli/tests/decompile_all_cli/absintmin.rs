//! A conditional negate whose sign is tested stays a conditional negate; one
//! whose sign is not tested is `abs`.

use super::*;

const SOURCE: &str = r#"extern void abort(void);
__attribute__((noinline)) void checked(int i) {
  i = i > 0 ? i : -i;
  if (i < 0)
    return;
  abort();
}
__attribute__((noinline)) int plain(int i) { return i < 0 ? -i : i; }
"#;

/// gcc torture's pr23047 (`-fwrapv`): `f(INT_MIN)` takes the `i < 0` branch
/// because the negate wraps. Printed as `0 <= abs(a0)`, the recompiled C is
/// folded to an unconditional `abort()`, since `abs(INT_MIN)` is undefined.
#[test]
fn an_abs_result_whose_sign_is_tested_is_not_an_abs_call() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-absmin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("absmin.c");
    std::fs::write(&src, SOURCE).unwrap();
    let obj = dir.join("absmin.o");
    let built = Command::new("gcc")
        .args(["-O2", "-fwrapv", "-c", "-o"])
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
    let body = |name: &str| -> String {
        let at = stdout
            .find(&format!(" {name}("))
            .unwrap_or_else(|| panic!("{name} in {stdout}"));
        let rest = &stdout[at..];
        rest[..rest.find("\n}").unwrap_or(rest.len())].to_string()
    };
    let checked = body("checked");
    assert!(!checked.contains("abs("), "{checked}");
    assert!(checked.contains("-a0"), "{checked}");
    let plain = body("plain");
    assert!(plain.contains("abs(a0)"), "{plain}");
    let _ = std::fs::remove_dir_all(&dir);
}
