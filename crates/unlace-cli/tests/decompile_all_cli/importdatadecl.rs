//! A data import the printed C names is declared in the export's header.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
__attribute__((noinline)) void warn_each(const char **lines, int n) {
  for (int i = 0; i < n; i++)
    fputs(lines[i], stderr);
}
int main(void) {
  const char *lines[] = {"a\n", "b\n"};
  warn_each(lines, 2);
  return 0;
}
"#;

/// clang -O2 -fPIC reads `stderr` through its GOT slot, and hoists the slot's
/// value out of the loop. The body named the slot (`stderr_ptr`), and the header
/// declared neither, so the export failed with `'stderr' undeclared`.
#[test]
fn a_data_import_read_through_its_slot_is_declared() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("clang").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-importdecl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("warn.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("warn");
    let built = Command::new("clang")
        .args(["-O2", "-fPIC", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn clang");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let project = dir.join("project");
    let sp = specs();
    let (_, stderr, ok) = run_unlace(&[
        "decompile-project",
        exe.to_str().unwrap(),
        "-o",
        project.to_str().unwrap(),
        "--sleighpath",
        &sp,
    ]);
    assert!(ok, "unlace decompile-project failed: {stderr}");
    let header = std::fs::read_to_string(project.join("warn.h")).unwrap();
    let code = std::fs::read_to_string(project.join("warn.c")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(header.contains("extern FILE *stderr;"), "{header}");
    assert!(!code.contains("stderr_ptr"), "{code}");
}
