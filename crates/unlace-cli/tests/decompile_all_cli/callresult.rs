//! A function that ends on a call whose callee states a value returns it.

use super::*;

const SOURCE: &str = r#"#include <string.h>
__attribute__((noinline)) int f(char *x) { return strlen(x); }
int main(int argc, char **argv) { return f(argv[0]) == 0; }
"#;

/// gcc -O1 compiles `return strlen(x);` to `sub $8,%rsp; call strlen; add
/// $8,%rsp; ret`, the same bytes as `strlen(x);` in a `void` function, so a
/// single-function decompile, with no caller to read the result, printed
/// `void f(char *a0) { strlen(a0); }` and the recompiled function lost its
/// value. strlen's prototype states a `size_t` in `rax`, as Hex-Rays reads it.
#[test]
fn a_stated_call_result_before_the_epilogue_is_returned() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-callresult-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("cr.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("cr");
    let built = Command::new("gcc")
        .args(["-O1", "-o"])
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
    let f = nm
        .lines()
        .find(|l| l.ends_with(" T f"))
        .and_then(|l| l.split_whitespace().next())
        .expect("f in nm")
        .trim_start_matches('0')
        .to_string();
    let sp = specs();
    let (stdout, stderr, ok) = run_unlace(&[
        "decompile",
        exe.to_str().unwrap(),
        "--addr",
        &format!("0x{f}"),
        "--sleighpath",
        &sp,
    ]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile failed: {stderr}");
    assert!(stdout.contains("return strlen(a0);"), "{stdout}");
    assert!(!stdout.contains("void f("), "{stdout}");
}
