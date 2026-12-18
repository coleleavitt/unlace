//! A declared record whose first member is an array satisfies its strict contracts.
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
fn pe32_declared_record_with_leading_byte_array_is_accepted() {
    check_target("i686-w64-windows-gnu");
}

#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe64_declared_record_with_leading_byte_array_is_accepted() {
    check_target("x86_64-w64-windows-gnu");
}

fn check_target(target: &str) {
    if process::optional_output(Command::new("clang").arg("--version")).is_none() {
        return;
    }
    let root = common::scratch_file("array-record", "dir");
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("sample.c");
    let binary = root.join("sample.dll");
    std::fs::write(&source, include_str!("fixtures/array_record/sample.c")).unwrap();
    process::required_output(
        Command::new("clang")
            .arg(format!("--target={target}"))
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
    let read = address(b"read_packet");
    let wrap = address(b"wrap_word");
    let contracts = [
        format!("function 0x{read:x}=read_packet"),
        format!("function 0x{wrap:x}=wrap_word"),
        "typedef struct BytePacket {unsigned char payload[4];void *context;} BytePacket;"
            .to_owned(),
        format!("prototype 0x{read:x} float __cdecl read_packet(BytePacket *packet)"),
        format!("prototype 0x{wrap:x} float __cdecl wrap_word(unsigned int bits)"),
        "type wrap_word::v1 BytePacket".to_owned(),
    ];
    let mut command = Command::new(env!("CARGO_BIN_EXE_unlace"));
    command
        .arg("decomp_all")
        .arg(&binary)
        .args([
            "--addr",
            &format!("0x{read:x}"),
            "--addr",
            &format!("0x{wrap:x}"),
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
