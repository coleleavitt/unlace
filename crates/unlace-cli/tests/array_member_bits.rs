//! Floating values copied into a declared byte-array member decompile under strict contracts.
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
fn pe32_float_byte_member_decompiles() {
    check_target("i686-w64-windows-gnu", 4, 4);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe64_float_byte_member_decompiles() {
    check_target("x86_64-w64-windows-gnu", 4, 4);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe32_double_byte_member_decompiles() {
    check_target("i686-w64-windows-gnu", 8, 8);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe64_double_byte_member_decompiles() {
    check_target("x86_64-w64-windows-gnu", 8, 8);
}

#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe32_float_partial_byte_member_decompiles() {
    check_target("i686-w64-windows-gnu", 4, 12);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe64_float_partial_byte_member_decompiles() {
    check_target("x86_64-w64-windows-gnu", 4, 12);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe32_double_partial_byte_member_decompiles() {
    check_target("i686-w64-windows-gnu", 8, 16);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe64_double_partial_byte_member_decompiles() {
    check_target("x86_64-w64-windows-gnu", 8, 16);
}

#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe32_double_register_halves_decompiles() {
    check_target_cpu("i686-w64-windows-gnu", "i686", 8, 8);
}
#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe32_double_partial_register_halves_decompiles() {
    check_target_cpu("i686-w64-windows-gnu", "i686", 8, 16);
}

/// i686 pins `-march=pentium4`, the default of current clang, so older clang also copies a
/// double through SSE; the `register_halves` cases pin `-march=i686`, which copies it as
/// two general-register words.
fn check_target(target: &str, width: usize, capacity: usize) {
    let cpu = if target.starts_with("i686") {
        "pentium4"
    } else {
        "x86-64"
    };
    check_target_cpu(target, cpu, width, capacity);
}

fn check_target_cpu(target: &str, cpu: &str, width: usize, capacity: usize) {
    if process::optional_output(Command::new("clang").arg("--version")).is_none() {
        return;
    }
    let root = common::scratch_file("array-member-bits", "dir");
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("sample.c");
    let binary = root.join("sample.dll");
    std::fs::write(&source, include_str!("fixtures/array_member_bits/sample.c")).unwrap();
    process::required_output(
        Command::new("clang")
            .arg(format!("--target={target}"))
            .arg(format!("-DPAYLOAD_BYTES={width}"))
            .arg(format!("-DPAYLOAD_CAPACITY={capacity}"))
            .arg(format!("-march={cpu}"))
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
    let wrap = address(b"wrap_float");
    let scalar = if width == 4 { "float" } else { "double" };
    let contracts = [
        format!("function 0x{read:x}=read_packet"),
        format!("function 0x{wrap:x}=wrap_float"),
        format!(
            "typedef struct Packet {{unsigned int tag;unsigned char payload[{capacity}];}} Packet;"
        ),
        format!("prototype 0x{read:x} {scalar} __cdecl read_packet(Packet *packet)"),
        format!("prototype 0x{wrap:x} {scalar} __cdecl wrap_float({scalar} value)"),
        "type wrap_float::v1 Packet".to_owned(),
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
}
