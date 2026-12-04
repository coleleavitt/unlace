//! In a position-independent x86-64 image an address a RIP-relative
//! instruction computes is an address wherever the function uses it.

use super::*;

const SOURCE: &str = r#"#include <stdlib.h>
char g_list[] = "1";
__attribute__((noinline)) void g(char **next) { if (*next != g_list) abort(); **next = 0; }
int main(void) { char *p = g_list; g(&p); return g_list[0]; }
"#;

/// gcc torture 20021015-1: `lea g_list(%rip),%rax; cmp %rax,(%rdi)` compares
/// the address. In a stripped image it printed `*a0 != 0x4010`, which the
/// recompiled function compares with the number, not with where the data
/// sits.
#[test]
fn an_address_a_rip_relative_lea_computes_names_its_global() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-ripaddr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("g.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("g");
    let built = Command::new("gcc")
        .args(["-O2", "-fPIE", "-pie", "-s", "-o"])
        .arg(&exe)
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
        exe.to_str().unwrap(),
        "--sleighpath",
        &specs(),
    ]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let compare = regex::Regex::new(r"\*a0 != \(\w[\w ]*\)&dat_[0-9a-f]+\)").unwrap();
    assert!(compare.is_match(&stdout), "{stdout}");
    assert!(
        !regex::Regex::new(r"\*a0 != 0x").unwrap().is_match(&stdout),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
