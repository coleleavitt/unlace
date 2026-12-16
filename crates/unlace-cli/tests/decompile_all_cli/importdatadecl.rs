//! A data import the printed C names is printed as the import, not as its GOT slot.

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
/// value out of the loop. The body named the slot (`stderr_ptr`) rather than
/// the import.
#[test]
fn a_data_import_read_through_its_slot_is_named_as_the_import() {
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
    let sp = specs();
    let (stdout, stderr, ok) =
        run_unlace(&["decomp_all", exe.to_str().unwrap(), "--sleighpath", &sp]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    assert!(!stdout.contains("stderr_ptr"), "{stdout}");
    assert!(
        stdout
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|token| token == "stderr"),
        "the import is named: {stdout}"
    );
}
