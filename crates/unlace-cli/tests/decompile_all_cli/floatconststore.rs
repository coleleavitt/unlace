//! A float parameter stored beside a float literal the compiler wrote as an
//! integer move.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
__attribute__((noinline)) void store3(float *m, float x, float y, float z) {
  m[12] = x; m[13] = y; m[14] = z; m[0] = 1;
}
int main(void) {
  float m[16] = {0};
  store3(m, 1.5f, 2.5f, 3.5f);
  printf("%g %g %g %g\n", m[0], m[12], m[13], m[14]);
  return 0;
}
"#;

/// clang -O2 writes `m[0] = 1` as `movl $0x3f800000,(%rdi)`. That constant is
/// the float `1.0`, so the parameters stored through the same pointer stay
/// floats: they printed `unsigned int`, which C passes in `edi`..`edx`.
#[test]
fn a_float_literal_stored_as_an_integer_keeps_the_parameters_floats() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("clang").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-floatconst-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("store3.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("store3");
    let built = Command::new("clang")
        .args(["-O2", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn clang");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let sp = specs();
    let (stdout, stderr, ok) =
        run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let f = callrettype_functions(&stdout, &["store3"]);
    assert!(
        f.contains("store3(float a0,float a1,float a2,"),
        "the stored parameters are not floats:\n{f}"
    );
}
