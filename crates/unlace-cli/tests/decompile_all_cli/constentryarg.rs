//! A constant a callee declares an integer stays a number, though it equals a
//! function entry.

use super::*;

const SOURCE: &str = r#"#include <stdio.h>
#include <stdlib.h>
__attribute__((noinline)) void *page(size_t n) {
  void *p;
  if (posix_memalign(&p, 4096, n))
    return NULL;
  return p;
}
int main(void) {
  void *p = page(64);
  printf("%d\n", ((unsigned long)p & 4095) == 0);
  free(p);
  return 0;
}
"#;

/// gcc -O2 puts `.init` at 0x1000 in a PIE, so the page alignment 0x1000 that
/// `posix_memalign` declares a `size_t` resolved to the function entry and
/// printed `(unsigned long)_init` (`_DT_INIT` when stripped, which does not
/// link; `_init` links and passes its address).
#[test]
fn an_integer_argument_equal_to_a_function_entry_stays_a_number() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-entryarg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("page.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("page");
    let built = Command::new("gcc")
        .args(["-O2", "-fPIE", "-pie", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let sp = specs();
    let (stdout, stderr, ok) =
        run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let f = callrettype_functions(&stdout, &["page"]);
    assert!(
        f.contains("posix_memalign(") && f.contains(",0x1000,"),
        "the alignment printed as a function:\n{f}"
    );
}
