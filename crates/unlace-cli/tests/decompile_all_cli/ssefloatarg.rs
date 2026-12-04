//! A value an x86-64 call passes in an SSE register is a float.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
#include <string.h>
__attribute__((noinline)) void put(double d, int i, char *p) {
  unsigned char b[8];
  memcpy(b, &d, 8);
  p[i] = '0' + (b[7] & 15);
}
__attribute__((noinline)) void row(double *a, int n, char *p) {
  for (int i = 0; i < n; i++)
    put(a[i], i, p);
}
int main(void) {
  double a[3] = {1.0, 2.0, 4.0};
  char p[4] = {0};
  row(a, 3, p);
  puts(p);
  return 0;
}
"#;

/// Polybench's `print_array` loads each `double` and hands it to
/// `print_element(double, int, char *)` in `xmm0`. Decompiled on its own, with
/// the callee not recovered, the load's integer type declared the callee
/// `put(unsigned long, int, char *)`, so the recompiled caller passed the value
/// in `rdi` and every later argument one register on.
#[test]
fn a_double_passed_in_xmm0_to_an_unrecovered_callee_is_a_double() {
    if !cfg!(target_arch = "x86_64") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-ssearg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("row.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    for (cc, opt) in [("gcc", "-O2"), ("clang", "-O0")] {
        if process::optional_output(Command::new(cc).arg("--version")).is_none() {
            continue;
        }
        let exe = dir.join(format!("row-{cc}{opt}"));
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
        let nm = String::from_utf8(
            process::optional_output(Command::new("nm").arg(&exe))
                .expect("nm")
                .stdout,
        )
        .unwrap();
        let row = nm
            .lines()
            .find(|l| l.ends_with(" T row"))
            .and_then(|l| l.split_whitespace().next())
            .expect("row in nm")
            .trim_start_matches('0')
            .to_string();
        let stripped = dir.join(format!("rows-{cc}{opt}"));
        assert!(
            Command::new("strip")
                .arg("-o")
                .arg(&stripped)
                .arg(&exe)
                .status()
                .expect("spawn strip")
                .success()
        );
        let project = dir.join(format!("project-{cc}{opt}"));
        let (_, stderr, ok) = run_unlace(&[
            "decompile-project",
            stripped.to_str().unwrap(),
            "-o",
            project.to_str().unwrap(),
            "--addr",
            &format!("0x{row}"),
            "--sleighpath",
            &sp,
        ]);
        assert!(ok, "unlace decompile-project failed: {stderr}");
        let header = std::fs::read_to_string(project.join(format!("rows-{cc}{opt}.h"))).unwrap();
        let callee = header
            .lines()
            .find(|l| l.starts_with("extern void sub_"))
            .unwrap_or_default();
        assert!(callee.contains("(double,"), "{cc} {opt}: {callee}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
