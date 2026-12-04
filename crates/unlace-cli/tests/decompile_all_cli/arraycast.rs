//! C has no conversion to an array type.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
__attribute__((noinline)) int sort(int L) {
  int end[2] = { 10, 10 }, i = 0, R;
  while (i < 2) {
    R = end[i];
    if (L < R) { end[i + 1] = 1; end[i] = 10; ++i; } else break;
  }
  return i;
}
int main(void) { printf("%d\n", sort(3)); return 0; }
"#;

/// clang -O0 initializes gcc torture pr42142's `int end[2] = { 10, 10 }` with
/// one 8-byte load from `.rodata`: the store printed `*(unsigned long *)&v1 =
/// (int[2])dat_2004;`, a cast no compiler accepts (strlen-5's `(char[8])`
/// copies too).
#[test]
fn no_cast_names_an_array_type() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("clang").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-arraycast-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("sort.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("a");
    let built = Command::new("clang")
        .args(["-O0", "-o"])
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
    let sort = callrettype_functions(&stdout, &["sort"]);
    assert!(
        !regex::Regex::new(r"\((?:unsigned )?(?:char|int)\[\d+\]\)")
            .unwrap()
            .is_match(&sort),
        "a cast to an array type:\n{sort}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
