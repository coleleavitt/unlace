//! The export's header tells GCC that signed arithmetic wraps, as the machine code does.

use super::*;

const SOURCE: &str = r#"__attribute__((noinline)) int wraps(int a) { return a + 4 < a; }
__attribute__((noinline)) int wraps_sub(int a) { return a - 4 > a; }
int main(int argc, char **argv) { (void)argv; return wraps(argc + 2147483643) + wraps_sub(argc - 2147483647 - 2); }
"#;

/// gcc torture's pr28651, 920612-1 and pr55137: the binary was built with signed
/// overflow wrapping, and GCC folds `a + 4 < a` to false at -O0 in the recompiled
/// export, so the compare disagreed at INT_MAX. The header's pragma restores it.
#[test]
fn the_header_makes_signed_overflow_wrap() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-wrapv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("wrapv.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("wrapv");
    let built = Command::new("gcc")
        .args(["-O1", "-fwrapv", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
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
    let header = std::fs::read_to_string(project.join("wrapv.h")).unwrap();
    assert!(
        header.contains("#pragma GCC optimize (\"wrapv\")"),
        "{header}"
    );
    // The recompiled `wraps` returns 1 for INT_MAX - 3 and above.
    let code = std::fs::read_to_string(project.join("wrapv.c")).unwrap();
    assert!(code.contains("wraps"), "{code}");
    std::fs::write(
        dir.join("driver.c"),
        "int wraps(int); int wraps_sub(int);\n\
         int main(void) { return (wraps(2147483644) & 1) == 1 && (wraps_sub(-2147483647 - 1) & 1) == 1 ? 0 : 1; }\n",
    )
    .unwrap();
    let linked = Command::new("gcc")
        .args(["-O0", "-w", "-Dmain=orig_main", "-I"])
        .arg(&project)
        .arg("-o")
        .arg(dir.join("recompiled"))
        .arg(dir.join("driver.c"))
        .arg(project.join("wrapv.c"))
        .output()
        .expect("spawn gcc");
    assert!(
        linked.status.success(),
        "{}\n{code}",
        String::from_utf8_lossy(&linked.stderr)
    );
    let ran = Command::new(dir.join("recompiled")).status().unwrap();
    assert!(ran.success(), "the recompiled wraps() disagrees at INT_MAX:\n{code}");
    let _ = std::fs::remove_dir_all(&dir);
}
