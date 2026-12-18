//! Array-typed memory reads in a declared frame member satisfy strict contracts.
#![cfg(target_os = "linux")]
use crate::common;
use common::process;
use object::Object;
use std::process::Command;

#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe32_float_array_source_is_accepted() {
    check_target("i686-w64-windows-gnu", 4);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe64_float_array_source_is_accepted() {
    check_target("x86_64-w64-windows-gnu", 4);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe32_double_array_source_is_accepted() {
    check_target("i686-w64-windows-gnu", 8);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe64_double_array_source_is_accepted() {
    check_target("x86_64-w64-windows-gnu", 8);
}

fn check_target(target: &str, width: usize) {
    if process::optional_output(Command::new("clang").arg("--version")).is_none() {
        return;
    }
    let root = common::scratch_file("array-source-bits", "dir");
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("sample.c");
    let binary = root.join("sample.dll");
    std::fs::write(&source, include_str!("fixtures/array_source_bits/sample.c")).unwrap();
    process::required_output(
        Command::new("clang")
            .arg(format!("--target={target}"))
            .arg(format!("-DPAYLOAD_BYTES={width}"))
            .args(["-shared", "-nostdlib", "-O0", "-Wl,--entry,0"])
            .arg(&source)
            .arg("-o")
            .arg(&binary),
    );
    let bytes = std::fs::read(&binary).unwrap();
    let image = object::File::parse(bytes.as_slice()).unwrap();
    let exports = image.exports().unwrap();
    let address = |name: &[u8]| {
        exports
            .iter()
            .find(|entry| entry.name() == name)
            .unwrap()
            .address()
    };
    let read = address(b"read_word");
    let mix = address(b"mix_words");
    let scalar = if width == 4 { "float" } else { "double" };
    let contracts = [
        format!("function 0x{read:x}=read_word"),
        format!("function 0x{mix:x}=mix_words"),
        format!(
            "typedef struct Packet {{unsigned int tag;unsigned char payload[{width}];void *context;}} Packet;"
        ),
        format!("prototype 0x{read:x} unsigned int __cdecl read_word(Packet *packet)"),
        format!("prototype 0x{mix:x} unsigned int __cdecl mix_words({scalar} *values)"),
        "type mix_words::v2 Packet".to_owned(),
    ];
    let mut command = Command::new(env!("CARGO_BIN_EXE_unlace"));
    command
        .arg("decomp_all")
        .arg(&binary)
        .args([
            "--addr",
            &format!("0x{read:x}"),
            "--addr",
            &format!("0x{mix:x}"),
            "--assert-strict",
            "--option",
            "stackviews",
            "on",
            "--sleighpath",
        ])
        .arg(common::repo_root().join("specs"));
    for contract in &contracts {
        command.args(["--assert", contract]);
    }
    process::required_output(&mut command);
    std::fs::remove_dir_all(root).unwrap();
}
