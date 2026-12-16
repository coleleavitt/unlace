#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use crate::common;
use common::process;
use std::process::Command;

#[test]
fn truncating_control_words_become_c_conversions() {
    if process::optional_output(Command::new("clang").arg("--version")).is_none() {
        return;
    }
    let directory = common::scratch_file("x87-truncating-conversions", "dir");
    std::fs::create_dir_all(&directory).unwrap();
    let source = directory.join("sample.s");
    let binary = directory.join("sample.so");
    std::fs::write(
        &source,
        include_str!("fixtures/x87_truncating_conversions.s"),
    )
    .unwrap();
    process::required_output(
        Command::new("clang")
            .args(["-shared", "-fPIC", "-nostdlib"])
            .arg(&source)
            .arg("-o")
            .arg(&binary),
    );

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut decompile = Command::new(env!("CARGO_BIN_EXE_unlace"));
    decompile
        .arg("decompile-all")
        .arg(&binary)
        .arg("--sleighpath")
        .arg(root.join("specs"))
        .arg("--assert-strict");
    for declaration in [
        "short sample_cast16(float10 *value)",
        "int sample_cast32(float10 *value)",
        "long long sample_cast64(float10 *value,unsigned short extra)",
        "int sample_floor32(float10 *value)",
        "int sample_restored32(float10 *value,void *area)",
        "int sample_xrestored32(float10 *value,void *area)",
    ] {
        let name = declaration
            .split('(')
            .next()
            .unwrap()
            .split_whitespace()
            .last()
            .unwrap();
        decompile
            .arg("--assert")
            .arg(format!("prototype {name} {declaration}"));
    }
    let output = process::required_output(&mut decompile);
    let code = String::from_utf8_lossy(&output.stdout).into_owned();
    let body = |name: &str| {
        let start = code.find(&format!("// Function: {name} ")).unwrap();
        let rest = &code[start + 1..];
        rest[..rest.find("// Function:").unwrap_or(rest.len())].to_string()
    };
    for (name, cast) in [
        ("sample_cast16", "(short)*value"),
        ("sample_cast32", "(int)*value"),
        ("sample_cast64", "*value"),
    ] {
        let text = body(name);
        assert!(
            text.contains(cast)
                && !text.contains("x87_float_to_int")
                && !text.contains("FLOAT_ROUND"),
            "{text}"
        );
    }
    for name in ["sample_floor32", "sample_restored32", "sample_xrestored32"] {
        assert!(body(name).contains("x87_float_to_int32("), "{code}");
    }
    std::fs::remove_dir_all(directory).unwrap();
}
