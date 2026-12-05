//! A stack address is never equal to an address in the program image (unlace#1787).

use super::*;

const SOURCE: &str = r#"int g = 5;
int h;
int eq_data(void) {
  int x;
  int *p = &x;
  __asm__ volatile("" : "+r"(p));
  return p == &g;
}
int ne_bss(void) {
  int x;
  int *p = &x;
  __asm__ volatile("" : "+r"(p));
  return p != &h;
}
int lt_data(void) {
  int x;
  int *p = &x;
  __asm__ volatile("" : "+r"(p));
  return p < &g;
}
int main(void) { return eq_data() + ne_bss() + lt_data() + h; }
"#;

/// Build SOURCE with `cc opt`, strip it, and decompile `function` alone: the project's `.c`.
fn decompile_alone(cc: &str, opt: &str, function: &str, options: &[&str]) -> Option<String> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new(cc).arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!(
        "unlace-addrglobal-{}-{cc}{opt}-{function}-{}",
        std::process::id(),
        options.len()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("cmp.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("cmp");
    let built = Command::new(cc)
        .args([opt, "-fno-pie", "-no-pie", "-o"])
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
    let stripped = dir.join("cmps");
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
    let c = std::fs::read_to_string(project.join("cmps.c")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some(c)
}

/// `&x == &g` is false and `&x != &h` true, whether the global is initialised data (the load
/// image maps it) or `.bss` (a global symbol covers it).
#[test]
fn a_stack_address_never_equals_a_global_address() {
    for (cc, opt) in [("gcc", "-O0"), ("gcc", "-O2"), ("clang", "-O0"), ("clang", "-O2")] {
        for (function, want) in [("eq_data", "return 0;"), ("ne_bss", "return 1;")] {
            let Some(c) = decompile_alone(cc, opt, function, &[]) else {
                continue;
            };
            assert!(
                c.contains(want) && !c.contains("Stack0000"),
                "{cc} {opt} {function}:\n{c}"
            );
        }
    }
}

/// The order of a stack address against a global one depends on the process layout, so it
/// stays a comparison; and with the option off the equality is a comparison too.
#[test]
fn only_the_equalities_fold_and_only_with_the_option_on() {
    let Some(c) = decompile_alone("gcc", "-O0", "lt_data", &[]) else {
        return;
    };
    assert!(c.contains("Stack0000") && c.contains('<'), "{c}");
    let Some(c) = decompile_alone("gcc", "-O0", "eq_data", &["--option", "addrcompare", "off"])
    else {
        return;
    };
    assert!(c.contains("Stack0000") && c.contains("=="), "{c}");
}
