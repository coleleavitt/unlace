//! A truth value an x86 function zero-extends itself is returned at the
//! width the binary extends it to.

use super::*;

const SOURCE: &str = r#"int is_one(int a) { return a == 1; }
int below(unsigned a, unsigned b) { return a < b; }
"#;

/// gcc `-O2` computes `xor %eax,%eax; cmp $1,%edi; sete %al`: the zero above
/// `al` is the `int` the source returns. Printed `bool`, a function compiled
/// from the C sets `al` alone and a caller reading `eax` reads what was there.
#[test]
fn a_zero_extended_truth_value_keeps_the_register() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-truthret-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("truth.c");
    std::fs::write(&src, SOURCE).unwrap();
    let obj = dir.join("truth.o");
    let built = Command::new("gcc")
        .args(["-O2", "-c", "-o"])
        .arg(&obj)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let (stdout, stderr, ok) = run_unlace(&[
        "decompile-all",
        obj.to_str().unwrap(),
        "--sleighpath",
        &specs(),
    ]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    for name in ["is_one", "below"] {
        let f = callrettype_functions(&stdout, &[name]);
        assert!(
            !f.contains(&format!("bool {name}(")),
            "{name} is no bool:\n{f}"
        );
        assert!(
            f.contains(&format!("unsigned long {name}(")),
            "{name}:\n{f}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
