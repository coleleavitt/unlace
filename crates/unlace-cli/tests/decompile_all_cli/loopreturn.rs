//! A value a loop carries and returns is returned (option `loopreturn`, unlace#1814).

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
struct node { struct node *next; int v; };
__attribute__((noinline)) int amax(const int *a, int n) {
  int m = a[0];
  for (int i = 1; i < n; i++)
    if (a[i] > m)
      m = a[i];
  return m;
}
__attribute__((noinline)) int amin(const int *a, int n) {
  int m = a[0];
  for (int i = 1; i < n; i++)
    if (a[i] < m)
      m = a[i];
  return m;
}
__attribute__((noinline)) struct node *rev(struct node *h) {
  struct node *p = 0;
  while (h) {
    struct node *n = h->next;
    h->next = p;
    p = h;
    h = n;
  }
  return p;
}
__attribute__((noinline)) unsigned divmod(unsigned *limbs, unsigned d) {
  unsigned long r = 0;
  for (int i = 7; i >= 0; i--) {
    unsigned long cur = (r << 32) | limbs[i];
    limbs[i] = cur / d;
    r = cur % d;
  }
  return r;
}
__attribute__((noinline)) void fill(int *a, int n, int v) {
  for (int i = 0; i < n; i++)
    a[i] = v;
}
__attribute__((noinline)) void total(const int *a, int n, int *out) {
  int s = 0;
  for (int i = 0; i < n; i++)
    s += a[i];
  *out = s;
}
int main(int argc, char **argv) {
  int a[8] = {1, 5, 3, argc, 7, 2, 0, 4};
  unsigned l[8] = {9, 8, 7, 6, 5, 4, 3, (unsigned)argc};
  struct node n[3] = {{&n[1], 1}, {&n[2], 2}, {0, 3}};
  int s = 0;
  fill(a, argc, 1);
  total(a, 8, &s);
  printf("%d %d %d %u %d\n", amax(a, 8), amin(a, 8), s, divmod(l, 7), rev(n)->v);
  return 0;
}
"#;

/// Build SOURCE with `cc opt`, strip it, and decompile `function` alone: the
/// project's `.c` text.
fn decompile_alone(cc: &str, opt: &str, function: &str, options: &[&str]) -> Option<String> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new(cc).arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!(
        "unlace-loopret-{}-{cc}{opt}-{function}-{}",
        std::process::id(),
        options.len()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("loop.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("loop");
    let built = Command::new(cc)
        .args([opt, "-fno-inline", "-o"])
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
        .find(|l| l.ends_with(&format!(" T {function}")))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or_else(|| panic!("{function} in nm"))
        .trim_start_matches('0')
        .to_string();
    let stripped = dir.join("loops");
    assert!(
        Command::new("strip")
            .arg("-o")
            .arg(&stripped)
            .arg(&exe)
            .status()
            .expect("spawn strip")
            .success()
    );
    let project = dir.join("project");
    let sp = specs();
    let addr = format!("0x{addr}");
    let mut args = vec![
        "decompile-project",
        stripped.to_str().unwrap(),
        "-o",
        project.to_str().unwrap(),
        "--addr",
        &addr,
        "--sleighpath",
        &sp,
    ];
    args.extend_from_slice(options);
    let (_, stderr, ok) = run_unlace(&args);
    assert!(ok, "unlace decompile-project failed: {stderr}");
    let c = std::fs::read_to_string(project.join("loops.c")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some(c)
}

/// The type the decompiled function is declared to return: the text before its `sub_` name.
fn returns(c: &str) -> &str {
    let line = c
        .lines()
        .find(|l| l.contains(" sub_") && l.contains('(') && !l.starts_with("//"))
        .unwrap_or_else(|| panic!("no function line in:\n{c}"));
    line.split("sub_").next().unwrap().trim()
}

/// A running maximum or minimum, a list reversal and a remainder carried through a
/// division each use the register they return inside the loop, and printed `void`.
#[test]
fn a_value_a_loop_carries_and_returns_is_returned() {
    let mut bad = Vec::new();
    for (cc, opt) in [("gcc", "-O2"), ("clang", "-O1"), ("clang", "-O2")] {
        for function in ["amax", "amin", "rev", "divmod"] {
            let Some(c) = decompile_alone(cc, opt, function, &[]) else {
                continue;
            };
            if returns(&c) == "void" {
                bad.push(format!("{cc} {opt} {function}:\n{c}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// With the option off the same functions keep upstream's verdict, so the option is what
/// returns the value.
#[test]
fn with_loopreturn_off_a_running_maximum_prints_void() {
    let Some(c) = decompile_alone("clang", "-O2", "amax", &["--option", "loopreturn", "off"])
    else {
        return;
    };
    assert_eq!(returns(&c), "void", "{c}");
}

/// A void loop's scratch register is not a result: a fill's counter, and a total that is
/// stored after the loop.
#[test]
fn a_void_loops_scratch_register_is_not_returned() {
    let mut bad = Vec::new();
    for (cc, opt) in [("gcc", "-O2"), ("clang", "-O1"), ("clang", "-O2")] {
        for function in ["fill", "total"] {
            let Some(c) = decompile_alone(cc, opt, function, &[]) else {
                continue;
            };
            if returns(&c) != "void" {
                bad.push(format!("{cc} {opt} {function}:\n{c}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
