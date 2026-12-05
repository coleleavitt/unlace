//! A table whose first word reads as text is not printed as that string.

use super::*;

const SOURCE: &str = r#"#include <stdlib.h>
static const unsigned long primes[] = {53, 97, 193, 389, 769, 1543, 3079, 6151, 12289, 24593};
struct ht { int size; void **tbl; };
__attribute__((noinline)) struct ht *ht_create(int size) {
  int i = 0;
  struct ht *h = malloc(sizeof *h);
  while (primes[i] < (unsigned long)size) i++;
  h->size = (int)primes[i];
  h->tbl = calloc(h->size, sizeof(void *));
  return h;
}
int main(int argc, char **argv) { (void)argv; return ht_create(argc + 100) == 0; }
"#;

/// gcc torture's Shootout hash `ht_create` read `ht_prime_list` a word at a time
/// from a constant that printed as `"5"` (53 is `35 00 ..`), and the recompiled
/// two-byte literal was read eight bytes at a time.
#[test]
fn a_word_table_that_reads_as_text_stays_an_address() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-litreach-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("litreach.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("litreach");
    for opt in ["-O1", "-O2"] {
        let built = Command::new("gcc")
            .args([opt, "-fPIE", "-pie", "-o"])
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
        assert!(!stdout.contains("\"5\""), "{opt}:\n{stdout}");
        assert!(stdout.contains("ht_create"), "{opt}:\n{stdout}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
