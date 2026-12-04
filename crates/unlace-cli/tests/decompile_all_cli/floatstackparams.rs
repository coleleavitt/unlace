//! A double the caller passes on the stack follows a full set of vector
//! argument registers in the printed prototype.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
struct three { double x, y, z; };
__attribute__((noinline)) double sum3(struct three t, double k) { return t.x + t.y + t.z + k; }
int main(void) { struct three t = { 1.5, 2.5, 3.0 }; printf("%g\n", sum3(t, 0.5)); return 0; }
"#;

/// `sum3`'s structure is passed in memory and `k` in `xmm0`; the body reads
/// the three doubles at `[rsp+8]`, `[rsp+0x10]` and `[rsp+0x18]`. Printed after
/// `k` alone, a C compiler passes them in `xmm1`..`xmm3`; filled with unused
/// doubles up to `xmm7`, as Hex-Rays prints it, they stay on the stack. The
/// check calls the printed function through the source's own prototype.
#[test]
fn a_stack_double_follows_the_vector_registers() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-floatstack-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("sum3.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    for opt in ["-O0", "-O2"] {
        let exe = dir.join(format!("sum3{opt}"));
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
        let sum3 = callrettype_functions(&stdout, &["sum3"]);
        assert!(
            sum3.contains("double sum3(double a0,double a1,double a2,double a3,double a4,double a5,double a6,double a7,"),
            "{opt}: eight vector registers come first:\n{sum3}"
        );
        let program = format!(
            "#include <stdio.h>\nstruct three {{ double x, y, z; }};\n{}\nint main(void) {{ struct three t = {{ 1.5, 2.5, 3.0 }}; double (*f)(struct three, double) = (double (*)(struct three, double))sum3; printf(\"%g\\n\", f(t, 0.5)); return 0; }}\n",
            printed_functions(&stdout, &["sum3 "])
        );
        for (cc, got) in compile_and_run_each(&format!("floatstack{opt}"), &program) {
            assert_eq!(
                got, "7.5",
                "{opt}, {cc}: the printed C reads other arguments:\n{program}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
