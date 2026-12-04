//! In a position-independent x86-64 image a constant an instruction spells
//! outright is a number, even where it equals a function's address.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
__attribute__((noinline)) long page(void) { return 4096; }
__attribute__((noinline)) int count(long *p) { int n = 0; while (p[n] != 4096) n++; return n; }
int main(void) { long a[3] = { 1, 2, 4096 }; printf("%ld %d\n", page(), count(a)); return 0; }
"#;

/// gcc links `.init` at 0x1000, so `page`'s `mov $0x1000,%eax` and `count`'s
/// `cmpq $0x1000,(%rdi,%rax,8)` equal the entry of `_init`: they printed
/// `return _init;` and `a0[v1] != _init`, which a stripped image's export
/// spells `_DT_INIT` and links against nothing. Such code reaches its own
/// functions RIP-relative, so neither is an address.
#[test]
fn a_spelled_constant_equal_to_a_function_entry_stays_a_number() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-pieimm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("p.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    for opt in ["-O0", "-O2"] {
        let exe = dir.join(format!("p{opt}"));
        let built = Command::new("gcc")
            .args([opt, "-fPIE", "-pie", "-o"])
            .arg(&exe)
            .arg(&src)
            .output()
            .expect("spawn gcc");
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let (stdout, stderr, ok) =
            run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
        assert!(ok, "unlace decompile-all failed: {stderr}");
        let page = callrettype_functions(&stdout, &["page"]);
        assert!(page.contains("return 0x1000;"), "{opt}:\n{page}");
        let count = callrettype_functions(&stdout, &["count"]);
        assert!(count.contains("!= 0x1000"), "{opt}:\n{count}");
        assert!(!count.contains("_init"), "{opt}:\n{count}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
