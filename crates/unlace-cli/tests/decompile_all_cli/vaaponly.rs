//! The promoted `va_list ap` is declared when it is the only local a body has.

use super::*;

const SOURCE: &str = r#"#include <stdarg.h>
long sink;
__attribute__((noinline)) void drain(int n, ...) {
  va_list ap;
  va_start(ap, n);
  while (n-- > 0)
    sink = va_arg(ap, long);
  va_end(ap);
}
int main(void) { drain(3, 1L, 2L, 3L); return (int)sink - 3; }
"#;

/// The declaration of `ap` hangs on the body's other locals: `drain` has none
/// (`n` is a parameter and `sink` a global), so the printer returned before
/// it reached the declaration and printed `va_start(ap,a0);` for an undeclared
/// `ap`, which does not compile.
#[test]
fn a_body_with_no_other_local_still_declares_its_va_list() {
    if !cfg!(target_arch = "x86_64") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-vaaponly-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("va.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    let mut checked = 0;
    for (cc, opt) in [("gcc", "-O1"), ("gcc", "-O2"), ("clang", "-O1")] {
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
        let drain = callrettype_functions(&stdout, &["drain"]);
        assert!(drain.contains("drain("), "{cc} {opt}:\n{stdout}");
        if drain.contains("va_start(ap") {
            checked += 1;
            assert!(
                drain.contains("va_list ap;"),
                "{cc} {opt}: `ap` is used but not declared:\n{drain}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    if cfg!(target_arch = "x86_64")
        && process::optional_output(Command::new("gcc").arg("--version")).is_some()
    {
        assert!(checked > 0, "no compiler's drain printed a va_start(ap");
    }
}
