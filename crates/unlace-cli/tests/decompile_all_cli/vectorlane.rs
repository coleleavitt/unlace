//! A vector kept as bytes is read lane by lane through the pcode helper macros,
//! and the project source asks GCC for wrapping signed arithmetic.

use super::*;

const FOO: &str = r#"__attribute__((noinline)) void f(int *restrict c, const int *restrict a) {
  for (int i = 0; i < 1024; i++) c[i] = a[i] / 3;
}
__attribute__((noinline)) int g(unsigned x) { return ((int)(x + 1U) + 1) < (int)x; }
"#;

const MAIN: &str = r#"#include <stdio.h>
void f(int *c, const int *a);
int g(unsigned x);
int main(void) {
  static int a[1024], c[1024];
  unsigned s = 12345;
  for (int i = 0; i < 1024; i++) { s = s * 1103515245u + 12345u; a[i] = (int)s; }
  a[0] = -2147483647 - 1; a[1] = -7; a[2] = 7; a[3] = -1;
  f(c, a);
  long long sum = 0;
  for (int i = 0; i < 1024; i++) sum = sum * 31 + c[i];
  printf("%lld %d %d\n", sum, g(2147483647u), g(5u));
  return 0;
}
"#;

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().expect("spawn");
    assert!(
        out.status.success(),
        "{:?}: {}",
        cmd,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// gcc -O3 vectorizes `c[i] = a[i] / 3` into 32-bit lane multiplies the
/// decompiler holds in `char[16]` values. The `SUBnm` macros read such an
/// array as its address, so every lane was the low bits of a stack pointer; and
/// `(int)(x + 1U) + 1 < (int)x` printed as `a0 + 2 < a0`, which GCC folds to 0
/// even at -O0. The rebuilt functions return what the originals do.
#[test]
fn lanes_of_a_byte_array_vector_and_wrapping_compares_recompile_to_the_same_output() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-vlane-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("foo.c"), FOO).unwrap();
    std::fs::write(dir.join("main.c"), MAIN).unwrap();
    let gcc = |args: &[&str]| {
        run(Command::new("gcc").current_dir(&dir).args(args));
    };
    gcc(&["-O3", "-c", "foo.c", "-o", "foo.o"]);
    gcc(&["-O0", "-c", "main.c", "-o", "main.o"]);
    gcc(&["foo.o", "main.o", "-o", "orig"]);
    let want = run(&mut Command::new(dir.join("orig")));
    let (_, stderr, ok) = run_unlace(&[
        "decompile-project",
        dir.join("foo.o").to_str().unwrap(),
        "-o",
        dir.join("proj").to_str().unwrap(),
        "--functions",
        "f,g",
        "--sleighpath",
        &specs(),
    ]);
    assert!(ok, "unlace decompile-project failed: {stderr}");
    let header = std::fs::read_to_string(dir.join("proj/foo.o.h")).unwrap();
    let body = std::fs::read_to_string(dir.join("proj/foo.o.c")).unwrap();
    assert!(
        body.contains("#pragma GCC optimize (\"wrapv\")"),
        "no wrapv in the project source"
    );
    assert!(
        !header.contains("#pragma GCC optimize"),
        "the pragma is in the header, where it follows other definitions"
    );
    assert!(
        header.contains("unlace_bytes16"),
        "no byte-array read in the prelude"
    );
    gcc(&[
        "-O0",
        "-w",
        "-I",
        "proj",
        "-c",
        "proj/foo.o.c",
        "-o",
        "rebuilt.o",
    ]);
    gcc(&["rebuilt.o", "main.o", "-o", "rebuilt"]);
    let got = run(&mut Command::new(dir.join("rebuilt")));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(got, want);
}
