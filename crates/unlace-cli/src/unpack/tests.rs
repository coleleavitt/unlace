use super::*;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

#[test]
fn a_collision_suffix_skips_a_name_already_emitted() {
    let mut names = ModuleNames::default();
    assert_eq!(names.unique("foo_2", "efi"), "foo_2.efi");
    assert_eq!(names.unique("foo", "efi"), "foo.efi");
    assert_eq!(names.unique("foo", "efi"), "foo_3.efi");
    assert_eq!(names.unique("foo", "te"), "foo_4.te");
}

#[test]
fn protocols_needs_a_firmware_image_and_files_to_analyze() {
    assert!(parse_args(&strings(&["fw.fd", "--protocols", "--list"])).is_err());
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain.bin");
    std::fs::write(&plain, [0u8; 64]).unwrap();
    let code = run(&strings(&[plain.to_str().unwrap(), "--protocols"]));
    assert_eq!(code, 2);
}

#[test]
fn image_none_names_no_image() {
    assert_eq!(dyld::requested_image(" none "), "");
    assert_eq!(dyld::requested_image(""), "");
    assert_eq!(
        dyld::requested_image("/usr/lib/libz.dylib"),
        "/usr/lib/libz.dylib"
    );
}
