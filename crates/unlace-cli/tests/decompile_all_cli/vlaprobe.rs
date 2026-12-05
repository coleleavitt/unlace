//! x86-64 gcc -O0 and -O1 variable-length arrays under stack-clash protection.

use super::*;

/// The fixture's source, built by [`build`] at -O0 and -O1 (x86-64 gcc, which
/// protects every dynamic allocation against stack clashes by default on Ubuntu).
const SOURCE: &str = r#"#include <stdio.h>
#include <string.h>

__attribute__((noinline)) int fib_to(int n) {
    int memo[n + 1];
    memo[0] = 0;
    memo[1] = 1;
    for (int i = 2; i <= n; i++)
        memo[i] = memo[i - 1] + memo[i - 2];
    return memo[n];
}

__attribute__((noinline)) int dup_len(const char *s) {
    char copy[strlen(s) + 1];
    strcpy(copy, s);
    return (int)strlen(copy);
}

int main(int argc, char **argv) {
    printf("%d %d\n", fib_to(argc + 9), dup_len(argv[0]));
    return 0;
}
"#;

/// Build [`SOURCE`] at `opt` into a fresh directory; `None` when no x86-64 `gcc` runs here.
fn build(opt: &str) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("unlace-vlaprobe{opt}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("vlaprobe.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("vlaprobe");
    let built = Command::new("gcc")
        .arg(opt)
        .arg("-fstack-clash-protection")
        .arg("-o")
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "gcc rejected the fixture:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    Some((dir, exe))
}

/// gcc -O0 and -O1 compute the whole allocation before the probe loop and
/// subtract only its page remainder after it (`and edx,0xfff; sub rsp,rdx`),
/// -O0 rounding the size with `div`/`imul` and aligning the array with
/// `shr`/`shl`. The allocation printed as stack arithmetic around the probe
/// loop (`for (v = &frame; v != ...; v = &v[-0x1000])`) on an unallocated
/// `v[...]`, so the array lived below the stack pointer and the first call
/// clobbered it. Each is `alloca` of the size the source wrote.
#[test]
fn a_variable_length_array_under_stack_clash_protection_is_alloca_at_every_level() {
    let sp = specs();
    for opt in ["-O0", "-O1"] {
        let Some((dir, exe)) = build(opt) else {
            eprintln!("vlaprobe: no x86-64 gcc, skipped");
            return;
        };
        let (stdout, stderr, ok) =
            run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
        assert!(ok, "unlace decompile-all failed: {stderr}");
        let _ = std::fs::remove_dir_all(&dir);
        for name in ["fib_to", "dup_len"] {
            let text = callrettype_functions(&stdout, &[name]);
            assert!(!text.is_empty(), "{opt}: `{name}` is missing:\n{stdout}");
            assert_eq!(
                text.matches("alloca(").count(),
                1,
                "{opt}: `{name}` allocates once:\n{text}"
            );
            for probe in ["0xfffffffffffff000", "0x1000"] {
                assert!(
                    !text.contains(probe),
                    "{opt}: `{name}` still prints the probe loop (`{probe}`):\n{text}"
                );
            }
        }
        // The size is the one the source wrote, not the rounded total.
        let fib = callrettype_functions(&stdout, &["fib_to"]);
        assert!(
            fib.contains("alloca((long)(a0 + 1) * 4") || fib.contains("alloca((a0 + 1) * 4"),
            "{opt}: `fib_to` allocates the size the source wrote:\n{fib}"
        );
    }
}
