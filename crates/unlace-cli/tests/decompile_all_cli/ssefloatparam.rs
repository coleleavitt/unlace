//! A parameter the x86-64 convention passes in an SSE register is a float.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
#include <string.h>
__attribute__((noinline)) long bits(double x) { long r; memcpy(&r, &x, 8); return r >> 8; }
__attribute__((noinline)) int sign(double x) { unsigned long u; memcpy(&u, &x, 8); return (int)(u >> 63); }
__attribute__((noinline)) unsigned top(float x) { unsigned u; memcpy(&u, &x, 4); return u >> 23; }
__attribute__((noinline)) long same(double x) { long r; memcpy(&r, &x, 8); return r; }
int main(void) { printf("%ld %d %u %ld\n", bits(2.5), sign(-2.0), top(3.0f), same(1.0)); return 0; }
"#;

/// A body that only takes the double's bits apart typed it as an integer:
/// `bits(double x)` printed `long bits(long a0)`, which reads `rdi`, a register
/// no caller of the recompiled function sets. `same` hands the bits back in
/// `rax`: the return stays an integer, the bits of the double.
#[test]
fn a_double_whose_bits_the_body_reads_stays_a_double() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-ssefloat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("fb.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    for opt in ["-O0", "-O2"] {
        let exe = dir.join(format!("fb{opt}"));
        let built = Command::new("gcc")
            .args([opt, "-o"])
            .arg(&exe)
            .arg(&src)
            .output()
            .expect("spawn gcc");
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let (stdout, stderr, ok) =
            run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
        assert!(ok, "unlace decompile-all failed: {stderr}");
        let all = callrettype_functions(&stdout, &["bits", "sign", "top", "same"]);
        for want in [
            "bits(double a0)",
            "sign(double a0)",
            "top(float a0)",
            "unsigned long same(double a0)",
        ] {
            assert!(all.contains(want), "{opt}: no `{want}`:\n{all}");
        }
        let program = format!(
            "#include <stdio.h>\n{}\nint main(void) {{ printf(\"%ld %d %u %ld\\n\", bits(2.5), sign(-2.0), top(3.0f), same(1.0)); return 0; }}\n",
            printed_functions(&stdout, &["bits ", "sign ", "top ", "same "])
        );
        for (cc, got) in compile_and_run_each(&format!("ssefloat{opt}"), &program) {
            assert_eq!(
                got, "18018796555993088 1 128 4607182418800017408",
                "{opt}, {cc}: the printed C computes something else:\n{program}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
