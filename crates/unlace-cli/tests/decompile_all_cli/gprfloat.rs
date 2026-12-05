//! A float the code reads out of a general register is an integer parameter.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
union U { float f; int i; };
__attribute__((noinline)) float twice(union U u) { return u.f * 2.0f; }
__attribute__((noinline)) int eq(double d0, union U u, int n) { return u.f == 2.5f && n == 3 && d0 == 1.0; }
int main(int argc, char **argv) {
  union U u; u.f = 1.25f + argc - 1;
  printf("%g %d\n", twice(u), eq(1.0, (union U){ .f = 2.5f }, 2 + argc));
  return 0;
}
"#;

/// `union U` is passed in `edi`: C passes a `float` in an SSE register, so a `float
/// a0` that is read from `edi` declares a parameter the caller never set.
#[test]
fn a_float_a_caller_passes_in_a_general_register_is_an_integer_parameter() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("clang").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-gprfloat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("gf.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("gf");
    let built = Command::new("clang")
        .args(["-O1", "-s", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn clang");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let (stdout, stderr, ok) = run_unlace(&[
        "decompile-all",
        exe.to_str().unwrap(),
        "--sleighpath",
        &specs(),
    ]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    assert!(stdout.contains("(unsigned int a0)"), "{stdout}");
    assert!(
        !stdout.contains("(float a0)"),
        "a float read from edi is not an xmm0 parameter:\n{stdout}"
    );
    assert!(stdout.contains("(double a0,unsigned int a1,int a2)"), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}
