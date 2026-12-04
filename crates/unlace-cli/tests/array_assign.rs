//! gcc -O3 vector code writes 16 bytes at once into storage the printed C
//! declares as an array (a store through a `char (*)[16]` parameter, a global
//! `char dat_<addr>[16]`). C cannot assign an array, so the decompile-project
//! export must print each as a copy of its bytes and compile.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use crate::common;
use common::process;
use std::process::Command;

/// The program the test builds and exports:
///   `load_xlt_mat` stores a 16-byte constant through its matrix pointer, which
///                  unlace types `char (*)[16]` (`*a3 = ZEXT416(...)` on main);
///   `clear_bands`  zeroes 16-byte runs of two globals and stores one built from
///                  an argument (`dat_4154 = 0` on main), each a global the
///                  header declares as `char dat_<addr>[16]`.
/// It prints `3 1`. Built with:
///   gcc -O3 -o arrayassign_gcc_O3_x86_64 arrayassign_x86_64.c
///   objcopy --strip-symbol=g --strip-symbol=h arrayassign_gcc_O3_x86_64
/// (the globals lose their names, as in a stripped binary, so they print as
/// `dat_<addr>`).
const SOURCE: &str = r#"#include <stdio.h>
#define NI __attribute__((noinline, noipa))

NI void load_xlt_mat(float M[16], float x, float y, float z) {
  M[0] = 1; M[4] = 0; M[8] = 0;  M[12] = x;
  M[1] = 0; M[5] = 1; M[9] = 0;  M[13] = y;
  M[2] = 0; M[6] = 0; M[10] = 1; M[14] = z;
  M[3] = 0; M[7] = 0; M[11] = 0; M[15] = 1;
}

int g[64];
int h[64];
NI void clear_bands(int k) {
  g[5] = 0;  g[6] = 0;  g[7] = 0;  g[8] = 0;
  h[9] = k;  h[10] = 0; h[11] = 0; h[12] = 0;
  g[13] = 0; g[14] = 0; g[15] = 0; g[16] = 0;
}

int main(void) {
  float m[16];
  load_xlt_mat(m, 1, 2, 3);
  clear_bands(1);
  printf("%d %d\n", (int)m[14], h[9] + g[5]);
  return 0;
}
"#;

#[test]
fn sixteen_byte_writes_into_arrays_export_compilable_c() {
    if process::optional_output(Command::new("gcc").arg("--version")).is_none()
        || process::optional_output(Command::new("objcopy").arg("--version")).is_none()
    {
        return;
    }
    let source = common::scratch_file("arrayassign_x86_64", "c");
    std::fs::write(&source, SOURCE).unwrap();
    let binary = source.with_extension("elf");
    let built = Command::new("gcc")
        .arg("-O3")
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let stripped = Command::new("objcopy")
        .args(["--strip-symbol=g", "--strip-symbol=h"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        stripped.status.success(),
        "{}",
        String::from_utf8_lossy(&stripped.stderr)
    );
    let directory = binary.with_extension("project");
    let (out, err, status) = common::run_unlace(&[
        "decompile-project",
        binary.to_str().unwrap(),
        "--functions",
        "load_xlt_mat,clear_bands",
        "-o",
        directory.to_str().unwrap(),
    ]);
    assert_eq!(status, 0, "{out}\n{err}");
    let stem = binary.file_name().unwrap().to_str().unwrap();
    let code_path = directory.join(format!("{stem}.c"));
    let code = std::fs::read_to_string(&code_path).unwrap();
    assert!(code.contains("memcpy("), "{code}");
    let checked = Command::new("gcc")
        .args(["-std=gnu11", "-fsyntax-only", "-fno-strict-aliasing"])
        .args(common::CC_GCC15_DEMOTE)
        .arg(&code_path)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&checked.stderr);
    assert!(
        !errors.contains("assignment to expression with array type"),
        "{errors}\n{code}"
    );
    assert!(checked.status.success(), "{errors}\n{code}");
}
