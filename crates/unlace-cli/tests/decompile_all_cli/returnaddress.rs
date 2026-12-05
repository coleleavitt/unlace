//! A function's own return address and its caller's frame (`__builtin_return_address`,
//! `__builtin_frame_address`).

use super::*;

/// The fixture's source, built with `gcc -O0 -fno-omit-frame-pointer -fno-stack-protector`
/// and again at `-O1`.
const SOURCE: &str = r#"#include <stdio.h>

#define KEEP __attribute__((noinline, noipa))

KEEP void *own(void) { return __builtin_return_address(0); }
KEEP void *callers(void) { return __builtin_return_address(1); }
KEEP void *frame(void) { return __builtin_frame_address(1); }
KEEP void *after_call(void) {
    puts("");
    return __builtin_return_address(0);
}

int main(void) {
    printf("%d %d %d %d\n", own() != 0, callers() != 0, frame() != 0, after_call() != 0);
    return 0;
}
"#;

fn build(opt: &str, tag: &str) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("unlace-retaddr-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("returnaddress.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join(format!("returnaddress_{tag}"));
    let built = Command::new("gcc")
        .args([opt, "-fno-omit-frame-pointer", "-fno-stack-protector", "-o"])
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

fn function(listing: &str, name: &str) -> String {
    let text = callrettype_functions(listing, &[name]);
    assert!(!text.is_empty(), "`{name}` is missing:\n{listing}");
    text
}

/// A read of the return address slot (`mov rax,[rbp+8]`) and of the incoming
/// `rbp` (`mov rax,[rbp]` then `[rax+8]`) are inputs nothing writes. They printed
/// as uninitialized locals (`unsigned long v1; return v1;`) and as a read of the
/// register through `*(unsigned long *)(v1 + 8)`, and the recompiled function
/// returned garbage. They are `__builtin_return_address(0)` and
/// `__builtin_frame_address(1)`.
#[test]
fn the_return_address_and_the_callers_frame_are_builtins() {
    let sp = specs();
    for (opt, tag) in [("-O0", "o0"), ("-O1", "o1")] {
        let Some((dir, exe)) = build(opt, tag) else {
            eprintln!("returnaddress: no x86-64 gcc, skipped");
            return;
        };
        let (stdout, stderr, ok) =
            run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "unlace decompile-all failed: {stderr}");
        for (name, want) in [
            ("own", "__builtin_return_address(0)"),
            ("after_call", "__builtin_return_address(0)"),
            ("frame", "__builtin_frame_address(1)"),
        ] {
            let text = function(&stdout, name);
            assert!(
                text.contains(want),
                "{opt}: `{name}` does not read `{want}`:\n{text}"
            );
        }
        let text = function(&stdout, "callers");
        assert!(
            text.contains("__builtin_frame_address(1)"),
            "{opt}: `callers` does not read through the caller's frame:\n{text}"
        );
    }
}
