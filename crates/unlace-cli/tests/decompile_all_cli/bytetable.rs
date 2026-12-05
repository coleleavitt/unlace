//! A byte table whose first bytes read as a short string is no literal: the index
//! that walks it runs past the string the symbol covers.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
static const signed char tab[64] = {
    32, 0, 1, 12, 2, 6, 99, 13, 3, 99, 7, 99, 99, 99, 99, 14, 10, 4, 99, 99, 8, 99, 99, 25,
    99, 99, 99, 99, 99, 21, 27, 15, 31, 11, 5, 99, 99, 99, 99, 99, 9, 99, 99, 24, 99, 99, 20, 26,
    30, 99, 99, 99, 99, 23, 99, 19, 29, 99, 22, 18, 28, 17, 16, 99 };
__attribute__((noinline)) int ntz(unsigned x) { return tab[((x & -x) * 0x450fbafu) >> 26]; }
int main(int argc, char **argv) { printf("%d\n", ntz(10u + argc)); return 0; }
"#;

/// `tab[(x & -x) * 0x450fbaf >> 26]` indexes up to 63. The table starts `20 00`, which
/// the string pass plants as the one-character literal `" "`, so printing the base as
/// that literal read one byte where the table has sixty-four.
#[test]
fn a_table_indexed_by_a_shifted_product_is_no_one_character_literal() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("clang").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-bytetab-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("tab.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("tab");
    let built = Command::new("clang")
        .args(["-O1", "-s", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn clang");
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
    assert!(stdout.contains("0x450fbaf"), "{stdout}");
    assert!(
        !stdout.contains("\" \"["),
        "the index reaches byte 63, past the one-character literal:\n{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
