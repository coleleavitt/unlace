//! A float the code reads out of the bits of a stack-passed integer word is read
//! through its address, never converted as a number.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
struct S { float f; unsigned short a; unsigned short b; unsigned short c; double d; float g; };
__attribute__((noinline)) int check(int i, struct S s) {
  return s.f == 1.5f && s.a == 7 && s.b == 9 && s.c == 11 && s.d == 2.5 && s.g == 3.5f && i == 5;
}
int main(int argc, char **argv) {
  struct S s = { 1.5f, 7, 9, 11, 2.5, 3.5f };
  printf("%d\n", check(5 + argc - 1, s));
  return 0;
}
"#;

/// A 24-byte record is passed in memory. `s.f` shares its eight-byte stack word with
/// `s.a`, so the word is one `unsigned long` parameter and the float is its low four
/// bytes: `(float)a14` would convert the integer, `*(float *)&a14` reads the float.
#[test]
fn a_float_in_the_low_bytes_of_a_stack_word_is_read_through_its_address() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("clang").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-stkfloat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("sf.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("sf");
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
    assert!(stdout.contains("1.5f"), "{stdout}");
    let converted = stdout.split("(float)").skip(1).any(|rest| {
        rest.strip_prefix('a')
            .is_some_and(|name| name.starts_with(|c: char| c.is_ascii_digit()))
    });
    assert!(
        !converted,
        "a stack word's low bytes are a float, not an integer to convert:\n{stdout}"
    );
    assert!(stdout.contains("(float *)&a"), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}
