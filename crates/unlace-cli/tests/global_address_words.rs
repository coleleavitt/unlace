//! (unlace `globalref`) Addresses of unnamed program data that reach no single
//! pointer type print as the global they name, not as the link-time number:
//! an address read at two pointed-to types, a pointer-width word stored to
//! memory or passed to a callee with no stated prototype, a table base under
//! an integer cast or behind a `void *` sum, and the end of a table a pointer
//! walks.
use crate::common;
use common::process;
use std::path::PathBuf;
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Build the fixture with `compiler` at `opt`, or `None` without that compiler.
fn build(compiler: &str, opt: &str) -> Option<PathBuf> {
    process::optional_output(Command::new(compiler).arg("--version"))?;
    let image = common::scratch_file(&format!("global-address-words-{compiler}"), "elf");
    process::required_output(
        Command::new(compiler)
            .args([opt, "-fpie", "-pie", "-Wl,-x"])
            .arg(fixture("global_address_words.c"))
            .arg("-o")
            .arg(&image),
    );
    Some(image)
}

fn decompile(image: &std::path::Path, function: &str) -> String {
    let (body, err, status) = common::run_unlace(&["decompile", image.to_str().unwrap(), function]);
    assert_eq!(status, 0, "{function}: {err}");
    body
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn clang_data_addresses_without_one_pointer_type_name_their_global() {
    let Some(image) = build("clang", "-O3") else {
        eprintln!("clang not available; skipping");
        return;
    };

    // Two pointed-to types: each reader casts the global's address.
    let colons = decompile(&image, "colons");
    assert!(colons.contains("(char *)&dat_"), "{colons}");
    assert!(colons.contains("(unsigned char *)&dat_"), "{colons}");
    assert!(!colons.contains(" *)0x"), "{colons}");

    // A data address stored as a word keeps the word's type.
    for function in ["keep", "lookup"] {
        let body = decompile(&image, function);
        assert!(body.contains("(unsigned long)&dat_"), "{function}:\n{body}");
        assert!(!body.contains("= 0x"), "{function}:\n{body}");
    }

    // A data address handed to a callee whose own parameter is an integer.
    let wrap = decompile(&image, "wrap");
    assert!(wrap.contains("(unsigned long)&dat_"), "{wrap}");
    assert!(!wrap.contains(",0x"), "{wrap}");

    // A table base the sum reads through the integer cast.
    let total = decompile(&image, "total");
    assert!(total.contains("(long)&dat_"), "{total}");
    assert!(!total.contains("(long)0x"), "{total}");
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn gcc_table_end_is_the_table_plus_its_length() {
    let Some(image) = build("gcc", "-O1") else {
        eprintln!("gcc not available; skipping");
        return;
    };
    let total = decompile(&image, "total");
    assert!(
        total.contains(" != &dat_") && total.contains(" + 0xd"),
        "{total}"
    );
    assert!(!total.contains(" *)0x"), "{total}");

    // The base of a sum handed to memchr's `void *`.
    let has_nul = decompile(&image, "has_nul");
    assert!(has_nul.contains("(long)&dat_"), "{has_nul}");
    assert!(!has_nul.contains(" + 0x"), "{has_nul}");
}
