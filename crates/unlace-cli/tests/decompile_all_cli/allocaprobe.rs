//! A stack-clash allocation in gcc -O0 form is `alloca(n)`, not a probe loop on the stack pointer.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
#include <string.h>

__attribute__((noinline)) void vla(const char *s, unsigned long n) {
    char buf[n + 12];
    memcpy(buf, s, n);
    buf[n] = 0;
    puts(buf);
}

int main(void) {
    vla("hello", 5);
    return 0;
}
"#;

/// `gcc -O0 -fstack-clash-protection` allocates `char buf[n + 12]` a page at a time.
/// The size is rounded with a division, `(n + 27) / 16 * 16`; a loop at its head
/// (`cmp rsp,rdx; je`) lowers the stack pointer a page and probes it until it
/// reaches `rsp - (size & -4096)`; `size & 0xfff` is subtracted after it and probed
/// again. That printed as `for (v5 = &v4; v5 != ... - (v2 & 0xfffffffffffff000);
/// v5 = &v5[-0x200]) { v5[-1] = v5[-1]; }` and the buffer as pointer arithmetic
/// on the loop's variable. It is one allocation of the rounded size.
#[test]
fn a_stack_clash_vla_at_o0_is_one_alloca() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        eprintln!("allocaprobe: no x86-64 gcc, skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-allocaprobe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("allocaprobe.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("allocaprobe");
    let built = Command::new("gcc")
        .args(["-O0", "-fstack-clash-protection", "-fno-stack-protector", "-o"])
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
    let text = callrettype_functions(&stdout, &["vla"]);
    assert!(!text.is_empty(), "`vla` is missing:\n{stdout}");
    assert!(text.contains("alloca("), "`vla` has no alloca:\n{text}");
    assert!(
        !text.contains("0xfffffffffffff000") && !text.contains("for ("),
        "`vla` still prints the probe loop:\n{text}"
    );
}
