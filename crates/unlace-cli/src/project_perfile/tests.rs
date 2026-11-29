use super::{MANIFEST_VERSION, Manifest, ManifestEntry, PerFileExport, file_name};

#[test]
fn function_files_are_address_prefixed_and_stay_in_the_folder() {
    assert_eq!(file_name(0x401000, "main"), "00401000_main.c");
    assert_eq!(file_name(0x10, "../etc/x y"), "00000010_.._etc_x_y.c");
}

#[test]
fn manifest_is_toml_with_a_table_per_function_and_round_trips() {
    let addr = 0xffff_fff0_0700_4000_u64;
    let entry = ManifestEntry {
        addr,
        name: "f".to_string(),
        file: file_name(addr, "f"),
        status: "ok".to_string(),
    };
    let manifest = Manifest {
        version: MANIFEST_VERSION,
        function: vec![entry.clone()],
    };
    let text = toml::to_string(&manifest).expect("encode");
    assert!(text.contains("[[function]]"), "{text}");
    assert!(text.contains("addr = \"0xfffffff007004000\""), "{text}");
    let back: Manifest = toml::from_str(&text).expect("decode");
    assert_eq!(back.function, vec![entry]);
}

#[test]
fn a_rerun_decompiles_only_what_is_not_complete_on_disk() {
    let root = tempfile::tempdir().expect("tempdir");
    let addr = 0x401000_u64;
    let rel = file_name(addr, "f");
    let export = PerFileExport::open(root.path()).expect("open");
    let path = root.path().join("functions").join(&rel);

    assert!(!export.is_done(addr, "f"), "missing file");
    std::fs::write(&path, "").expect("write");
    assert!(!export.is_done(addr, "f"), "empty file");
    std::fs::write(&path, "/* FAILED: f */\n").expect("write");
    assert!(!export.is_done(addr, "f"), "failed stub");
    std::fs::write(&path, "int f(void)\n{\n  return 0;\n}\n").expect("write");
    assert!(export.is_done(addr, "f"), "complete function");

    let manifest = Manifest {
        version: MANIFEST_VERSION,
        function: vec![ManifestEntry {
            addr,
            name: "f".to_string(),
            file: rel,
            status: "failed".to_string(),
        }],
    };
    std::fs::write(
        root.path().join("manifest.toml"),
        toml::to_string(&manifest).expect("encode"),
    )
    .expect("write");
    let rerun = PerFileExport::open(root.path()).expect("reopen");
    assert!(!rerun.is_done(addr, "f"), "recorded as failed");
}
