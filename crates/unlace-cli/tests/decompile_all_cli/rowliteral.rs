//! A literal is printed for a table's base only while its computed index can
//! stay inside the literal.

use super::*;

const SOURCE: &str = r#"#include <string.h>
static const char a[2][3] = { "1", "12" };
volatile int v1 = 1;
__attribute__((noinline)) unsigned long row(void) { return strlen(a[v1]); }
int main(void) { return row() == 2 ? 0 : 1; }
"#;

/// clang `-O2` indexes `a` by `v1 * 3`: every row but the first lies past the
/// two-byte `"1"` the first row spells, so `&"1"[v1 * 3]` reads past it.
#[test]
fn a_table_indexed_by_rows_wider_than_its_first_string_is_no_literal() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("clang").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-rowlit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("rows.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("rows");
    let built = Command::new("clang")
        .args(["-O2", "-s", "-o"])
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
    assert!(stdout.contains("strlen("), "{stdout}");
    assert!(
        !stdout.contains("&\"1\"["),
        "a row index walks the table, not the literal:\n{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
