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
fn pe32_exported_bytes_remain_data() {
    check_target("i686-w64-windows-gnu");
}

#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "links a Windows PE sample; run with --features windows-tests"
)]
fn pe64_exported_bytes_remain_data() {
    check_target("x86_64-w64-windows-gnu");
}

fn check_target(target: &str) {
    if process::optional_output(Command::new("clang").arg("--version")).is_none() {
        return;
    }
    let root = common::scratch_file("pe-data-export", "dir");
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("sample.c");
    let binary = root.join("sample.dll");
    std::fs::write(
        &source,
        r#"
__declspec(dllexport) unsigned char exported_bytes[16];
__declspec(dllexport) void write_byte(void) { exported_bytes[0] = 7; }
"#,
    )
    .unwrap();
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
    let data = address(b"exported_bytes");
    let code = address(b"write_byte");
    let (inventory, stderr, status) =
        common::run_unlace(&["functions", binary.to_str().unwrap(), "--json"]);
    assert_eq!(status, 0, "{stderr}");
    let inventory: serde_json::Value = serde_json::from_str(&inventory).unwrap();
    let functions = inventory["functions"].as_array().unwrap();
    assert!(
        !functions
            .iter()
            .any(|entry| entry["address"].as_u64() == Some(data)),
        "{inventory}"
    );
    let (xrefs, stderr, status) =
        common::run_unlace(&["xrefs", binary.to_str().unwrap(), "--to", "exported_bytes"]);
    assert_eq!(status, 0, "{stderr}");
    assert!(
        xrefs.contains(&format!("exported_bytes @ 0x{data:x}")),
        "{xrefs}"
    );
    let declaration = format!("data 0x{data:x} unsigned char exported_bytes[16]");
    let (_, stderr, status) = common::run_unlace(&[
        "decomp_all",
        binary.to_str().unwrap(),
        "--addr",
        &format!("0x{code:x}"),
        "--assert",
        &declaration,
        "--assert-strict",
    ]);
    assert_eq!(status, 0, "{stderr}");
}
