//! A `va_list` the function starts, and one it is handed, are `va_list`s.

use super::*;

const SOURCE: &str = r#"#include <stdarg.h>
#include <stdio.h>
__attribute__((noinline)) int g(int n, va_list ap) {
  int s = 0;
  for (int i = 0; i < n; i++)
    s += va_arg(ap, int);
  return s;
}
__attribute__((noinline)) int f(int n, ...) {
  va_list ap;
  va_start(ap, n);
  int r = g(n, ap);
  va_end(ap);
  return r;
}
int main(void) { printf("%d\n", f(3, 1, 2, 3)); return 0; }
"#;

/// gcc spills the `va_list` `f` starts to its frame and hands `g` its address.
/// The four fields printed as four locals, `va_start(&v1,a0)` of an
/// `unsigned int v1`, and `g`'s parameter as `void *`: neither compiles against
/// `<stdarg.h>`'s `va_start` and `va_arg`.
#[test]
fn a_va_list_prints_as_va_list() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-valist-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("va.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    for opt in ["-O0", "-O2"] {
        let exe = dir.join(format!("va{opt}"));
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
        let both = callrettype_functions(&stdout, &["g", "f"]);
        assert!(
            both.contains("va_list v1;"),
            "{opt}: `f`'s va_list:\n{both}"
        );
        assert!(both.contains("va_start(v1,a0);"), "{opt}:\n{both}");
        assert!(
            both.contains("g(int a0,va_list a1)"),
            "{opt}: `g`'s parameter:\n{both}"
        );
        let program = format!(
            "#include <stdarg.h>\n#include <stdio.h>\n{}\nint main(void) {{ printf(\"%d\\n\", f(3, 1, 2, 3)); return 0; }}\n",
            printed_functions(&stdout, &["g ", "f "])
        );
        for (cc, got) in compile_and_run_each(&format!("valist{opt}"), &program) {
            assert_eq!(
                got, "6",
                "{opt}, {cc}: the printed C computes something else:\n{program}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
