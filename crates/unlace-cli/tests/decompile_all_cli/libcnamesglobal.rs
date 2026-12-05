//! A local printed under a library name does not rename a global spelled like its number.

use super::*;

const SOURCE: &str = r#"#include <string.h>
int v1 = 5;
int v2;
void use(int);
__attribute__((noinline)) int f(char *s, int k) {
  size_t n = strlen(s);
  use(n);
  v2 = n + k;
  use(v1);
  return n + v1;
}
void use(int x) { v2 += x; }
int main(int argc, char **argv) { return f(argv[0], argc); }
"#;

/// `libcnames` prints the local that holds `strlen`'s result as `len`, and
/// the naming pass numbered it `v1` first. The rename walked every high
/// variable whose name was the number, so the program's global `v1` (a symbol
/// of an unstripped binary) printed as `len` too: `use(len)` for `use(v1)`.
#[test]
fn a_library_name_does_not_rename_a_global_spelled_like_the_number() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-libcglobal-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("lg.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("lg");
    let built = Command::new("gcc")
        .args(["-O1", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let nm = String::from_utf8(
        process::optional_output(Command::new("nm").arg(&exe))
            .expect("nm")
            .stdout,
    )
    .unwrap();
    let f = nm
        .lines()
        .find(|l| l.ends_with(" T f"))
        .and_then(|l| l.split_whitespace().next())
        .expect("f in nm")
        .trim_start_matches('0')
        .to_string();
    let sp = specs();
    let (stdout, stderr, ok) = run_unlace(&[
        "decompile",
        exe.to_str().unwrap(),
        "--addr",
        &format!("0x{f}"),
        "--sleighpath",
        &sp,
    ]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile failed: {stderr}");
    assert!(stdout.contains("use(v1);"), "{stdout}");
    assert!(stdout.contains("len = strlen(a0);"), "{stdout}");
    assert!(stdout.contains("(int)len + v1"), "{stdout}");
}
