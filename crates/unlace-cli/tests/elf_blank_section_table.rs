//! #1825: an ELF whose section header table was blanked in place (every header
//! `SHT_NULL`) is discovered from its executable `PT_LOAD` segment, the same as
//! one with no section table at all.

use crate::common;
use std::process::Command;

/// The fixture with every section header zeroed: `e_shoff`, `e_shnum` and
/// `e_shstrndx` still describe a table, but nothing in it has a type.
fn blanked() -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/elfroute/riscv64_stripped.elf",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut bytes = std::fs::read(path).expect("the vendored RISC-V fixture");
    let shoff = u64::from_le_bytes(bytes[0x28..0x30].try_into().unwrap()) as usize;
    let shentsize = u16::from_le_bytes(bytes[0x3a..0x3c].try_into().unwrap()) as usize;
    let shnum = u16::from_le_bytes(bytes[0x3c..0x3e].try_into().unwrap()) as usize;
    assert!(shnum > 1, "fixture has a section table to blank");
    bytes[shoff..shoff + shnum * shentsize].fill(0);
    bytes
}

fn functions(image: &[u8], stem: &str) -> (String, String, i32) {
    let path = common::scratch_file(stem, "elf");
    std::fs::write(&path, image).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_unlace"))
        .args(["functions", path.to_str().unwrap()])
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap(),
    )
}

#[test]
fn a_blanked_section_table_is_discovered_from_the_load_segment() {
    let intact = std::fs::read(format!(
        "{}/tests/fixtures/elfroute/riscv64_stripped.elf",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let (expected, _, code) = functions(&intact, "riscv-intact");
    assert_eq!(code, 0);
    assert_eq!(expected, "0x11176\tsub_11176\n");

    let (stdout, stderr, code) = functions(&blanked(), "riscv-blanked");
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout, expected, "{stderr}");
    assert!(
        stderr.contains("[unlace] ") && stderr.contains("all 3 section headers are SHT_NULL"),
        "the repair is reported: {stderr}"
    );
}
