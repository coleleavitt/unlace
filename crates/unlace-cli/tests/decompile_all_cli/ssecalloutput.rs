//! A double a call returns in `xmm0` is read when the caller wrote all of `xmm0` before the call
//! (unlace#1839).

use super::*;

const SOURCE: &str = r#"__attribute__((noinline)) double id(double a) { return a; }
double plus_one(long x) {
  double d;
  __builtin_memcpy(&d, &x, 8);
  return id(d) + 1.0;
}
double times_two(long x) {
  double d;
  __builtin_memcpy(&d, &x, 8);
  double e = id(d);
  return e * 2.0;
}
int main(int argc, char **argv) { return (int)(plus_one(argc) + times_two(argc)); }
"#;

/// Build SOURCE with `cc opt`, strip it, and decompile `function` alone: the project's `.c`.
fn decompile_alone(cc: &str, opt: &str, function: &str, options: &[&str]) -> Option<String> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new(cc).arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!(
        "unlace-ssecallout-{}-{cc}{opt}-{function}-{}",
        std::process::id(),
        options.len()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("out.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("out");
    let built = Command::new(cc)
        .args([opt, "-fno-inline", "-fno-pie", "-no-pie", "-o"])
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
    let stripped = dir.join("outs");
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
    let c = std::fs::read_to_string(project.join("outs.c")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some(c)
}

/// `movq %rax,%xmm0; call id` writes all sixteen bytes of `xmm0` and the call returns the low
/// eight in it: the sum reads the call's result, not a variable no op assigns, and the call is not
/// a statement of its own whose result is dropped.
#[test]
fn a_double_a_call_returns_after_a_whole_xmm0_write_is_read() {
    let mut bad = Vec::new();
    for (cc, opt) in [("gcc", "-O0"), ("gcc", "-O2"), ("clang", "-O0"), ("clang", "-O2")] {
        for function in ["plus_one", "times_two"] {
            let Some(c) = decompile_alone(cc, opt, function, &[]) else {
                continue;
            };
            let dropped = c.lines().any(|l| {
                let l = l.trim();
                l.starts_with("sub_") && l.ends_with(");")
            });
            let read = c.lines().any(|l| {
                let l = l.trim();
                (l.starts_with("return ") || l.contains("= (double)sub_") || l.contains("= sub_"))
                    && l.contains("sub_")
            });
            if dropped || !read {
                bad.push(format!("{cc} {opt} {function}:\n{c}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// `calloverlap off` is the old verdict, so the default is what recovers the result.
#[test]
fn with_calloverlap_off_the_result_is_still_dropped() {
    let Some(c) = decompile_alone("gcc", "-O0", "plus_one", &["--option", "calloverlap", "off"])
    else {
        return;
    };
    assert!(
        c.lines().any(|l| {
            let l = l.trim();
            l.starts_with("sub_") && l.ends_with(");")
        }),
        "{c}"
    );
}
