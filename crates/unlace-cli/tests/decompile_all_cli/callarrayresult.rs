//! A callee outside the export that returns 16 bytes in `rdx:rax` is declared.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
struct pair { long a, b; };
__attribute__((noinline)) struct pair mk(long x) {
  struct pair p = { x, x + 1 };
  return p;
}
__attribute__((noinline)) long sum(long x) {
  struct pair p = mk(x);
  return p.a * 3 + p.b;
}
int main(void) {
  printf("%ld\n", sum(5));
  return 0;
}
"#;

/// `sum` calls `mk`, which hands back a `struct { long; long; }` in `rdx:rax`.
/// The call's result is a 16-byte array to the types, which C cannot return, so
/// the declaration of the unnamed callee was skipped and the body called an
/// undeclared `sub_<addr>`: an implicit declaration the compiler rejects when
/// `sum` is decompiled without `mk` (`--addr`).
#[test]
fn a_callee_returning_sixteen_bytes_is_declared_when_it_is_not_exported() {
    if !cfg!(target_arch = "x86_64") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-arrayres-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("pair.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    let mut checked = 0;
    for (cc, opt) in [("gcc", "-O1"), ("gcc", "-O2"), ("clang", "-O0")] {
        if process::optional_output(Command::new(cc).arg("--version")).is_none() {
            continue;
        }
        let exe = dir.join(format!("pair-{cc}{opt}"));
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
        let sum = nm
            .lines()
            .find(|l| l.ends_with(" T sum"))
            .and_then(|l| l.split_whitespace().next())
            .expect("sum in nm")
            .trim_start_matches('0')
            .to_string();
        let stripped = dir.join(format!("pairs-{cc}{opt}"));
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
            &format!("0x{sum}"),
            "--sleighpath",
            &sp,
        ]);
        assert!(ok, "unlace decompile-project failed: {stderr}");
        let body = std::fs::read_to_string(project.join(format!("pairs-{cc}{opt}.c"))).unwrap();
        if !body.contains("sub_") {
            // The compiler inlined `mk`: nothing is called.
            continue;
        }
        let header = std::fs::read_to_string(project.join(format!("pairs-{cc}{opt}.h"))).unwrap();
        let callee = header
            .lines()
            .find(|l| l.starts_with("extern ") && l.contains(" sub_"))
            .unwrap_or_default();
        assert!(
            callee.starts_with("extern undefined16 sub_") && callee.ends_with(");"),
            "{cc} {opt}: the callee is not declared as returning 16 bytes:\n{header}\n{body}"
        );
        checked += 1;
    }
    let _ = std::fs::remove_dir_all(&dir);
    if cfg!(target_arch = "x86_64")
        && process::optional_output(Command::new("gcc").arg("--version")).is_some()
    {
        assert!(checked > 0, "no compiler left the call to mk in sum");
    }
}
