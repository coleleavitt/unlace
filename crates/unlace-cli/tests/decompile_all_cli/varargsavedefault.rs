//! A variadic function whose `va_arg`s the compiler inlined reads its
//! register save area through a `va_list` it starts (option `varargsave`).

use super::*;

const SOURCE: &str = r#"#include <stdarg.h>
#include <stdio.h>
__attribute__((noinline)) long sum3(int n, ...) {
  va_list ap;
  va_start(ap, n);
  long a = va_arg(ap, long), b = va_arg(ap, long), c = va_arg(ap, long);
  va_end(ap);
  return n + a + b * 2 + c * 3;
}
__attribute__((noinline)) double dsum2(int n, ...) {
  va_list ap;
  va_start(ap, n);
  double a = va_arg(ap, double), b = va_arg(ap, double);
  va_end(ap);
  return n + a + b * 2;
}
int main(void) { printf("%ld %g\n", sum3(1, 2L, 3L, 4L), dsum2(1, 0.5, 0.25)); return 0; }
"#;

/// gcc `-O0` and clang `-O1` read each `va_arg` at an offset into the save
/// area the compiler already knows: `sum3` printed `long sum3(int a0)` reading
/// three uninitialized locals, and `dsum2` the register arguments as
/// `(double a0,double a1,int a2)`. The function is variadic, starts a
/// `va_list`, and reads the save area through it. clang `-O0` tests `al` before
/// it spills the integer registers (the spills sit in the block after the
/// vector spills), which the old match, spills in the entry block, did not
/// see: `sum3` printed `void sum3(void)` over uninitialized slots.
#[test]
fn inlined_va_args_read_the_save_area_of_a_started_va_list() {
    if !cfg!(target_arch = "x86_64") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-varargsave-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("va.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    for (cc, opt) in [("gcc", "-O0"), ("clang", "-O0"), ("clang", "-O1")] {
        if process::optional_output(Command::new(cc).arg("--version")).is_none() {
            continue;
        }
        let exe = dir.join(format!("va-{cc}{opt}"));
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
        let (stdout, stderr, ok) =
            run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
        assert!(ok, "unlace decompile-all failed: {stderr}");
        let both = callrettype_functions(&stdout, &["sum3", "dsum2"]);
        assert!(
            both.contains("sum3(") && both.contains(",...)"),
            "{cc} {opt}:\n{both}"
        );
        assert!(
            both.matches("va_start(").count() == 2,
            "{cc} {opt}:\n{both}"
        );
        let program = format!(
            "#include <stdarg.h>\n#include <stdio.h>\n{}\nint main(void) {{ printf(\"%ld %g\\n\", sum3(1, 2L, 3L, 4L), dsum2(1, 0.5, 0.25)); return 0; }}\n",
            printed_functions(&stdout, &["sum3 ", "dsum2 "])
        );
        for (compiler, got) in compile_and_run_each(&format!("varargsave-{cc}{opt}"), &program) {
            assert_eq!(
                got, "21 2",
                "{cc} {opt}, {compiler}: the printed C computes something else:\n{program}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
