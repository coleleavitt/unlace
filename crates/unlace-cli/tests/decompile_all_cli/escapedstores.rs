//! A store through a pointer the function reloaded from memory may write a local whose address escaped.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>

#define KEEP __attribute__((noinline, noipa))

typedef unsigned short __attribute__((may_alias)) alias_short;

alias_short *p;

KEEP void g(unsigned int *x) { p = (alias_short *)x; }

KEEP unsigned int escaped(void) {
    unsigned int x;
    g(&x);
    x = 10;
    *p = 1;
    return x;
}

KEEP unsigned int private_local(unsigned int *q) {
    unsigned int x = 10;
    *q = 1;
    return x;
}

int main(void) {
    unsigned int y = 0;
    printf("%u %u\n", escaped(), private_local(&y));
    return 0;
}
"#;

/// `escaped` stores 10 into a local whose address `g` kept in the global `p`, then
/// stores through `p`, then returns the local. The store through `p` is a write
/// the SSA did not see, so the return read the constant, `return 10`; it returns
/// what the local holds. `private_local`'s `x` never has its address taken: no
/// pointer reaches it, and it still returns the constant.
#[test]
fn a_store_through_a_reloaded_pointer_may_write_an_escaped_local() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        eprintln!("escapedstores: no x86-64 gcc, skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-escapedstores-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("escapedstores.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("escapedstores");
    let built = Command::new("gcc")
        .args(["-O1", "-fno-stack-protector", "-o"])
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
    let text = callrettype_functions(&stdout, &["escaped"]);
    assert!(!text.is_empty(), "`escaped` is missing:\n{stdout}");
    assert!(
        !text.contains("return 10;"),
        "`escaped` returns the constant it stored, not what the local holds:\n{text}"
    );
    let text = callrettype_functions(&stdout, &["private_local"]);
    assert!(!text.is_empty(), "`private_local` is missing:\n{stdout}");
    assert!(
        text.contains("return 10;"),
        "`private_local` lost its constant:\n{text}"
    );
}
