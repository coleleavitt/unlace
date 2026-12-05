//! The project header declares what the exported C names: globals the body prints once at one
//! type, pieces of a wider global, a callee that returns sixteen bytes, storage below the first
//! page, and a sixteen-byte temporary that is multiplied. The C and its header must compile.

use super::*;
use common::process;
use std::process::Command;

const SOURCE: &str = r#"#include <stdlib.h>
#include <string.h>

char buf[16];
unsigned long d;
float e;
int b;
int f, g;
long v;
typedef struct { long a, b; } pair;

__attribute__((noinline, noipa)) pair two(long x) { pair p = { x, x + 1 }; return p; }

__attribute__((noinline, noipa)) long both(long x) { pair p = two(x); return p.a + p.b; }

__attribute__((noinline, noipa)) void pieces(void) {
    if (memcpy(buf, "abc", 4) != buf) abort();
    if (strcmp(buf, "abc")) abort();
    memcpy(buf, "abcdefgh", strlen("abcdefgh") + 1);
}

__attribute__((noinline, noipa)) void floats(int *a) {
    for (g = 0; g < 32; g++)
        if (f) {
            e = d;
            memcpy(&b, &e, sizeof(float));
            b = *a;
        }
}

__attribute__((noinline, noipa)) int nullstore(int foo, int bar, int com) {
    if (foo) return 0;
    while (1) {
        switch (bar) {
        case 1:
            if (com != 0) return 1;
            *(char *)0 = 0;
        }
    }
}

__attribute__((noinline, noipa)) long mulov(long *x, int y) {
    long s = 1;
    for (int i = 0; i < y; i++)
        if (__builtin_mul_overflow(s, x[i], &s)) v++;
    return s;
}

int main(int argc, char **argv) {
    long xs[3] = { 2, 3, argc };
    int a = argc;
    pieces();
    floats(&a);
    if (argc > 5) nullstore(0, 1, 1);
    return (int)(both(argc) + mulov(xs, 3) + (long)argv);
}
"#;

/// The printed body of `name` in the project's C file.
fn body<'a>(code: &'a str, name: &str) -> &'a str {
    let start = code
        .find(&format!(" {name}("))
        .unwrap_or_else(|| panic!("{name} missing:\n{code}"));
    let rest = &code[start..];
    let end = rest.find("\n}\n").map_or(rest.len(), |e| e + 3);
    &rest[..end]
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn pieces_of_one_global_and_wide_values_declare_and_compile() {
    if process::optional_output(Command::new("gcc").arg("--version")).is_none()
        || process::optional_output(Command::new("strip").arg("--version")).is_none()
    {
        return;
    }
    let source = common::scratch_file("project-global-views", "c");
    let unstripped = source.with_extension("full");
    let binary = source.with_extension("bin");
    std::fs::write(&source, SOURCE).unwrap();
    let built = Command::new("gcc")
        .args(["-O1", "-fPIE", "-pie"])
        .arg(&source)
        .arg("-o")
        .arg(&unstripped)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let stripped = Command::new("strip")
        .arg("-s")
        .arg(&unstripped)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(stripped.status.success());

    let image = std::fs::read(&unstripped).unwrap();
    let file = object::File::parse(&*image).unwrap();
    let entry = |name: &str| {
        use object::{Object, ObjectSymbol};
        let address = file
            .symbols()
            .find(|s| s.name() == Ok(name))
            .unwrap_or_else(|| panic!("no symbol {name}"))
            .address();
        format!("sub_{address:x}")
    };
    // `two` is not exported: `both` calls it, and the header must declare it.
    let (both, pieces, floats) = (entry("both"), entry("pieces"), entry("floats"));
    let (nullstore, mulov, two) = (entry("nullstore"), entry("mulov"), entry("two"));

    let directory = source.with_extension("project");
    let (out, err, status) = common::run_unlace(&[
        "decompile-project",
        binary.to_str().unwrap(),
        "--functions",
        &format!("{both},{pieces},{floats},{nullstore},{mulov}"),
        "-o",
        directory.to_str().unwrap(),
    ]);
    assert_eq!(status, 0, "{out}\n{err}");
    let stem = binary.file_name().unwrap().to_str().unwrap();
    let header = std::fs::read_to_string(directory.join(format!("{stem}.h"))).unwrap();
    let code = std::fs::read_to_string(directory.join(format!("{stem}.c"))).unwrap();

    // Every global the C prints is declared: none is left to a comment.
    assert!(!header.contains("is read at two types"), "{header}");
    assert!(!header.contains("is overlapped by"), "{header}");
    // `e` and `b` are stored as floats, and `b` is also stored an integer the C prints as the
    // float it is: the varnodes the C does not print do not make a second type.
    let floats_declared = header
        .lines()
        .filter(|l| l.starts_with("extern float dat_"))
        .count();
    assert_eq!(floats_declared, 2, "{header}");
    // The four bytes `memcpy` leaves in `buf` beside the whole store of eight are a view of
    // the owner that is declared as used.
    let view = header
        .lines()
        .find(|l| l.starts_with("#define dat_"))
        .unwrap_or_else(|| panic!("{header}"));
    assert!(
        view.contains("(*(unsigned int *)((unsigned char *)&dat_") && view.ends_with(" + 0x4))"),
        "{view}"
    );
    assert!(
        header
            .lines()
            .any(|l| l.starts_with("extern unsigned long dat_")),
        "{header}"
    );
    // The callee that returns sixteen bytes is declared where the call is.
    assert!(
        header
            .lines()
            .any(|l| l == format!("extern undefined16 {two}(UNLACE_ANY_ARGS);")),
        "{header}"
    );
    // Storage below the first page is the memory at that address.
    let stored = body(&code, &nullstore);
    assert!(stored.contains("*(char *)0x0 = 0;"), "{stored}");
    assert!(!stored.contains("dat_0"), "{stored}");
    // A sixteen-byte value that is multiplied is an integer.
    let multiplied = body(&code, &mulov);
    assert!(!multiplied.contains("char v1 [16]"), "{multiplied}");
    assert!(multiplied.contains("unsigned __int128"), "{multiplied}");

    for compiler in ["gcc", "clang"] {
        if process::optional_output(Command::new(compiler).arg("--version")).is_none() {
            continue;
        }
        let checked = Command::new(compiler)
            .args(["-std=gnu11", "-fsyntax-only", "-I"])
            .arg(&directory)
            .arg(directory.join(format!("{stem}.c")))
            .output()
            .unwrap();
        assert!(
            checked.status.success(),
            "{compiler}:\n{header}\n{code}\n{}",
            String::from_utf8_lossy(&checked.stderr)
        );
    }
    for path in [source, unstripped, binary] {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_dir_all(directory);
}
