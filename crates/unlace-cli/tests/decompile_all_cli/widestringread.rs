//! A read wider than the string Symbol it starts at is that Symbol's storage
//! read at its own width.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
#include <string.h>
__attribute__((noinline)) size_t len(int i) {
  const char a[][4] = { { '1', '2', '3', '4' }, { '5' }, { '1', '2', '3', '4' }, { '5', '6' },
                        { '1', '2', '3', '4' }, { '5', '6', '7' }, { '9' } };
  return strlen(a[i]) + strlen(&a[i][1]);
}
int main(void) { printf("%zu\n", len(0)); return 0; }
"#;

/// gcc -O2 copies the table to the stack with 8-byte loads from `.rodata`,
/// where the string probe named the 6-byte "12345" `s_2010`. The 8-byte read
/// printed `_s_2010` (C++ `pushMismatchSymbol`'s spelling), an identifier the
/// export's header never declares (gcc torture strlen-5, 9 functions).
/// `-march=x86-64` keeps that copy: at x86-64-v3 (Ubuntu's amd64v3 gcc
/// default) the table is folded into constant stores and no symbol is read.
#[test]
fn a_read_wider_than_its_string_symbol_reads_the_symbols_storage() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-widesym-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("w.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("w");
    let built = Command::new("gcc")
        .args(["-march=x86-64", "-O2", "-o"])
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
        "decomp_all",
        exe.to_str().unwrap(),
        "--sleighpath",
        &specs(),
    ]);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let len = callrettype_functions(&stdout, &["len"]);
    assert!(!len.contains(" = _s_"), "no undeclared `_s_` name:\n{len}");
    assert!(len.contains("*(unsigned long *)&s_"), "{len}");
    let _ = std::fs::remove_dir_all(&dir);
}
