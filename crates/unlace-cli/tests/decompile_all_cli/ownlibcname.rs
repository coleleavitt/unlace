//! A program's own function under a libc name keeps the parameters its body reads.

use super::*;

/// The fixture's source (x86-64 gcc, dynamically linked, `-rdynamic`, so the
/// stripped image still exports `atoi`; the name is the point: a libc one).
const SOURCE: &str = r#"#include <stdio.h>

void atoi(char *s, int *number, int base) {
    int i = 0;
    *number = 0;
    while (s[i]) {
        *number = *number * base + (s[i] - '0');
        i++;
    }
}

int main(void) {
    int n;
    atoi("42", &n, 10);
    printf("%d\n", n);
    return 0;
}
"#;

/// A name that libc also uses is matched against the library's prototype table, which
/// gave this `atoi` libc's `int atoi(const char *)`: the body then read `number` and
/// `base` as locals that nothing set, and its caller passed one argument. An ELF
/// program that links libc dynamically has no copy of it to name, so the function it
/// defines keeps the parameters it reads, and a call of the library's own `atoi` through
/// the PLT would still get the library's prototype.
#[test]
fn a_function_a_dynamic_program_defines_under_a_libc_name_keeps_its_parameters() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        eprintln!("ownlibcname: no x86-64 gcc, skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-ownlibcname-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("ownlibcname.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("ownlibcname");
    let built = Command::new("gcc")
        .args(["-O0", "-fno-builtin", "-w", "-rdynamic", "-o"])
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "gcc rejected the fixture:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let stripped = Command::new("strip").arg("--strip-all").arg(&exe).status();
    if !stripped.is_ok_and(|s| s.success()) {
        eprintln!("ownlibcname: no strip, skipped");
        return;
    }
    let sp = specs();
    let (stdout, stderr, ok) =
        run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let text = callrettype_functions(&stdout, &["atoi"]);
    assert!(!text.is_empty(), "the exported `atoi` is missing:\n{stdout}");
    let signature = text.lines().nth(1).unwrap_or("");
    assert!(
        signature.contains("a2"),
        "`atoi` lost its third parameter:\n{text}"
    );
}
