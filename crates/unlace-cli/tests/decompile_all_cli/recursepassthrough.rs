//! A recursive call forwards the registers its caller never touched.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
int a[17], b[9], c[15], x[9];
__attribute__((noinline)) void Try(int i, int *q, int a[], int b[], int c[], int x[]) {
  int j = 0;
  *q = 0;
  while (!*q && j != 8) {
    j = j + 1;
    *q = 0;
    if (b[j] && a[i + j] && c[i - j + 7]) {
      x[i] = j;
      b[j] = 0;
      a[i + j] = 0;
      c[i - j + 7] = 0;
      if (i < 8) {
        Try(i + 1, q, a, b, c, x);
        if (!*q) {
          b[j] = 1;
          a[i + j] = 1;
          c[i - j + 7] = 1;
        }
      } else
        *q = 1;
    }
  }
}
int main(void) {
  int q = 0;
  for (int i = 0; i < 17; i++) a[i] = 1;
  for (int i = 0; i < 9; i++) b[i] = 1;
  for (int i = 0; i < 15; i++) c[i] = 1;
  Try(1, &q, b, a, c, x);
  printf("%d\n", q);
  return 0;
}
"#;

/// `Try` hands `rcx`, `r8` and `r9` (its fourth to sixth parameters) to itself
/// untouched, and gcc `-O2` keeps them in those registers across the call
/// (`-fipa-ra`: it knows its own body never writes them). The call's arguments
/// were found by the trial of each register; a register the call left alone is an
/// input at the call slot, no movement into a parameter, and was dropped, so the
/// recursion printed three arguments to a six-parameter function. The probe of
/// the callee's body, the one that tells which registers it writes, stopped at the
/// nested call it took for another function's; a call of the body to itself writes
/// nothing the walk has not seen.
#[test]
fn a_recursive_call_forwards_the_registers_it_leaves_alone() {
    if !cfg!(target_arch = "x86_64") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-recpass-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("try.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    let mut checked = 0;
    for (cc, opt) in [("gcc", "-O2"), ("gcc", "-O3"), ("clang", "-O3")] {
        if process::optional_output(Command::new(cc).arg("--version")).is_none() {
            continue;
        }
        let exe = dir.join(format!("try-{cc}{opt}"));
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
        let addr = nm
            .lines()
            .find(|l| l.ends_with(" T Try"))
            .and_then(|l| l.split_whitespace().next())
            .expect("Try in nm")
            .trim_start_matches('0')
            .to_string();
        let stripped = dir.join(format!("trys-{cc}{opt}"));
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
            &format!("0x{addr}"),
            "--sleighpath",
            &sp,
        ]);
        assert!(ok, "unlace decompile-project failed: {stderr}");
        let body = std::fs::read_to_string(project.join(format!("trys-{cc}{opt}.c"))).unwrap();
        let name = format!("sub_{addr}(");
        let mut from = 0;
        let mut self_calls = Vec::new();
        while let Some(at) = body[from..].find(&name) {
            let start = from + at + name.len();
            let (mut depth, mut args, mut empty) = (1i32, 1usize, true);
            for ch in body[start..].chars() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    ',' if depth == 1 => args += 1,
                    ' ' | '\n' => {}
                    _ => empty = false,
                }
            }
            self_calls.push(if empty { 0 } else { args });
            from = start;
        }
        // The first match is the definition's own parameter list.
        let (definition, calls) = self_calls.split_first().expect("the definition");
        assert_eq!(*definition, 6, "{cc} {opt}:\n{body}");
        for &args in calls {
            assert_eq!(args, 6, "{cc} {opt}: a recursive call drops arguments:\n{body}");
            checked += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    if cfg!(target_arch = "x86_64")
        && process::optional_output(Command::new("gcc").arg("--version")).is_some()
    {
        assert!(checked > 0, "no compiler's Try printed a recursive call");
    }
}
