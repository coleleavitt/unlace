//! A double a callee only spills is still the call's first argument.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
#include <string.h>
__attribute__((noinline)) void put(double d, int i, char *p) {
  unsigned char b[8];
  memcpy(b, &d, 8);
  p[i] = '0' + (b[7] & 15);
}
__attribute__((noinline)) void put2(double d, int i, char *p) {
  char *q = (char *)&d;
  p[i] = '0' + (q[7] & 15);
}
__attribute__((noinline)) void row(double *a, int n, char *p) {
  for (int i = 0; i < n; i++)
    put(a[i], i, p);
}
__attribute__((noinline)) void row2(double *a, int n, char *p) {
  for (int i = 0; i < n; i++)
    put2(a[i], i, p);
}
int main(void) {
  double a[3] = {1.0, 2.0, 4.0};
  char p[4] = {0};
  row(a, 3, p);
  row2(a, 3, p);
  puts(p);
  return 0;
}
"#;

/// `put` takes `d` in `xmm0`, spills it with `movsd %xmm0,-0x18(%rbp)` and
/// reads the spill back through general registers, so its body never writes
/// `xmm0`. gcc -O0 hands each `double` over with `mov (%rax),%rax; movq
/// %rax,%xmm0`, a 16-byte write of `XMM0`. The callee-body probe called
/// `xmm0` a register the callee leaves alone, the call kept the caller's value
/// across it, and that value reached the function's own return as well, so the
/// argument trial read as shared and the call lost it:
/// `put(v1,a2)` with the callee declared `(int, unsigned long)`.
#[test]
fn a_double_the_callee_only_spills_is_still_passed() {
    if !cfg!(target_arch = "x86_64") {
        return;
    }
    if process::optional_output(Command::new("gcc").arg("--version")).is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-spilled-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("row.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("row");
    let built = Command::new("gcc")
        .args(["-O0", "-fno-stack-protector", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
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
    let address_of = |name: &str| {
        let suffix = format!(" T {name}");
        let hex = nm
            .lines()
            .find(|l| l.ends_with(&suffix))
            .and_then(|l| l.split_whitespace().next())
            .unwrap_or_else(|| panic!("{name} in nm"))
            .trim_start_matches('0');
        format!("0x{hex}")
    };
    let stripped = dir.join("rows");
    assert!(
        Command::new("strip")
            .arg("-o")
            .arg(&stripped)
            .arg(&exe)
            .status()
            .expect("spawn strip")
            .success()
    );
    let sp = specs();
    for (name, callee) in [("row", "put"), ("row2", "put2")] {
        // Stripped: the callee is declared from its call here, with the double.
        let project = dir.join(format!("project-{name}"));
        let (_, stderr, ok) = run_unlace(&[
            "decompile-project",
            stripped.to_str().unwrap(),
            "-o",
            project.to_str().unwrap(),
            "--addr",
            &address_of(name),
            "--sleighpath",
            &sp,
        ]);
        assert!(ok, "unlace decompile-project failed: {stderr}");
        let header = std::fs::read_to_string(project.join("rows.h")).unwrap();
        let declared = header
            .lines()
            .find(|l| l.starts_with("extern void sub_"))
            .unwrap_or_default();
        assert_eq!(
            declared.split_once('(').map(|(_, rest)| rest),
            Some("double,int,unsigned long);"),
            "{name} stripped: {declared}"
        );
        let stripped_callee = declared
            .trim_start_matches("extern void ")
            .split('(')
            .next()
            .unwrap();
        let code = std::fs::read_to_string(project.join("rows.c")).unwrap();
        let call = code
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("{stripped_callee}(")))
            .unwrap_or_else(|| panic!("no call of {stripped_callee}: {code}"));
        assert_eq!(
            call.trim(),
            format!("{stripped_callee}(*(double *)(a0 + v1 * 8L),v1,a2);"),
            "{name} stripped"
        );

        // Unstripped: the callee has a symbol, is declared with any arguments,
        // and the call still passes all three.
        let project = dir.join(format!("projectu-{name}"));
        let (_, stderr, ok) = run_unlace(&[
            "decompile-project",
            exe.to_str().unwrap(),
            "-o",
            project.to_str().unwrap(),
            "--addr",
            &address_of(name),
            "--sleighpath",
            &sp,
        ]);
        assert!(ok, "unlace decompile-project failed: {stderr}");
        let code = std::fs::read_to_string(project.join("row.c")).unwrap();
        let call = code
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("{callee}(")))
            .unwrap_or_else(|| panic!("no call of {callee}: {code}"));
        assert_eq!(
            call.trim(),
            format!("{callee}(*(double *)(a0 + v1 * 8L),v1,a2);"),
            "{name} unstripped"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
