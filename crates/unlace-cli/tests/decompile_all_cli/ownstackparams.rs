//! A stack argument the function reads past a run of argument registers it
//! never reads is a parameter.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
__attribute__((noinline)) long pick(long first, int b, int c, int d, int e, int f, int g,
                                    int h, long last) {
  return last - first;
}
int main(void) { printf("%ld\n", pick(5, 0, 0, 0, 0, 0, 0, 0, 47)); return 0; }
"#;

/// `pick` reads `first` in `rdi` and `last` at `[rsp+0x18]` and none of the
/// five registers and two stack words between: the run of unread registers
/// vetoed the stack word, and `last` printed as a local nothing writes.
#[test]
fn a_stack_argument_past_unread_registers_is_a_parameter() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-stackparams-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("pick.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    for opt in ["-O0", "-O2"] {
        let exe = dir.join(format!("pick{opt}"));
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
        let pick = callrettype_functions(&stdout, &["pick"]);
        assert!(
            pick.contains(",long a8)"),
            "{opt}: `last` is the ninth parameter:\n{pick}"
        );
        assert!(
            !pick.contains("stack + 0x"),
            "{opt}: no stack argument is a local:\n{pick}"
        );
        let program = format!(
            "#include <stdio.h>\n{}\nint main(void) {{ printf(\"%ld\\n\", pick(5, 0, 0, 0, 0, 0, 0, 0, 47)); return 0; }}\n",
            printed_functions(&stdout, &["pick "])
        );
        for (cc, got) in compile_and_run_each(&format!("stackparams{opt}"), &program) {
            assert_eq!(
                got, "42",
                "{opt}, {cc}: the printed C computes something else:\n{program}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
