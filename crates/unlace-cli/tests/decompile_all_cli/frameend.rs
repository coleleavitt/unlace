//! A frame address no local covers is spelled from a declared local, not as an undeclared `Stack<hex>` name.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>

#define KEEP __attribute__((noinline, noipa))

KEEP float half(float x) { return x * 0.5f; }

KEEP void table(int n, float *e) {
    float h[26];
    float d = 4.0f;
    for (int i = 1; i <= 25; i++) {
        h[i] = 1.0f / (2.0f * half(3.14159f / d));
        d += d;
    }
    for (int i = 1; i <= 25; i++)
        e[i] = h[i] * n;
}

int main(void) {
    float e[26];
    table(2, e);
    printf("%f\n", e[3]);
    return 0;
}
"#;

/// A loop that walks `h` compares its pointer with the address one past `h`'s last
/// element, which gcc lays right before the stack-protector canary. The strip
/// of the canary leaves that address with no local, and it printed as
/// `(float *)&Stackffffffffffffffd0`, an identifier nothing declares (a C
/// compiler rejects the function). It is spelled from the local it ends:
/// `(float *)((char *)&v8 + 0x68)`.
#[test]
fn the_address_past_a_local_array_is_not_an_undeclared_identifier() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        eprintln!("frameend: no x86-64 gcc, skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-frameend-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("frameend.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("frameend");
    let built = Command::new("gcc")
        .args(["-O1", "-fstack-protector-strong", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "gcc rejected the fixture:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let sp = specs();
    let (stdout, stderr, ok) =
        run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let text = callrettype_functions(&stdout, &["table"]);
    assert!(!text.is_empty(), "`table` is missing:\n{stdout}");
    assert!(
        !text.contains("&Stack"),
        "`table` names a frame address no declaration backs:\n{text}"
    );
}
