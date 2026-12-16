use super::{any_target, dynamic_c_library, target, til_slots};

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn only_an_x86_64_elf_naming_its_c_library_is_a_target() {
    let glibc = fixture("libctypes_glibc_x86_64");
    let file = object::File::parse(&*glibc).unwrap();
    assert_eq!(target(&file, &glibc), Some(("linux x86_64", true)));
    let musl = fixture("typelib_musl_x86_64");
    let file = object::File::parse(&*musl).unwrap();
    assert_eq!(target(&file, &musl), Some(("linux x86_64", false)));
    let mips = fixture("libctypes_mips32_glibc_le32");
    let file = object::File::parse(&*mips).unwrap();
    assert_eq!(target(&file, &mips), None);
    assert_eq!(any_target(&file), "elf mips");
}

/// The same images with the section table stripped (`e_shoff`, `e_shnum` and
/// `e_shstrndx` zeroed) name their C library through the program headers.
#[test]
fn a_dynamic_image_without_sections_is_a_target_by_its_dynamic_segment() {
    for (name, glibc) in [
        ("libctypes_glibc_x86_64", true),
        ("typelib_musl_x86_64", false),
    ] {
        let mut bytes = fixture(name);
        bytes[0x28..0x30].fill(0);
        bytes[0x3c..0x40].fill(0);
        let file = object::File::parse(&*bytes).unwrap();
        assert_eq!(
            target(&file, &bytes),
            Some(("linux x86_64", glibc)),
            "{name}"
        );
    }
}

#[test]
fn a_static_linux_image_is_glibc_by_its_abi_tag_and_musl_without_one() {
    let netstruct = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/stages/fixtures/netstruct");
    for (name, glibc) in [("netstruct-gcc-O2", true), ("netstruct-musl-O2", false)] {
        let bytes = std::fs::read(netstruct.join(name)).unwrap();
        let file = object::File::parse(&*bytes).unwrap();
        assert_eq!(
            target(&file, &bytes),
            Some(("linux x86_64", glibc)),
            "{name}"
        );
    }
}

#[test]
fn til_slots_name_the_libraries_ida_would_load() {
    let slots = |name: &str| {
        let bytes = fixture(name);
        let file = object::File::parse(&*bytes).unwrap();
        til_slots(&file, &bytes)
    };
    assert_eq!(
        slots("entrymain_aarch64"),
        [
            vec!["arm/gnulnx_arm64.til".to_string()],
            vec!["gnuunx64.til".to_string()]
        ]
    );
    assert!(slots("libctypes_mips32_glibc_le32").is_empty());
    assert!(slots("importcall_pe_x86_64.exe").is_empty());
    let arm64 = slots("chkstkdarwin_macho_arm64");
    assert_eq!(arm64.len(), 1);
    assert!(
        arm64[0]
            .iter()
            .all(|n| n.starts_with("arm/macos") || n.starts_with("arm/iphoneos64"))
    );
    let x64 = slots("address_taken_stack_buffers_macho");
    assert_eq!(x64.len(), 1);
    assert!(x64[0].iter().any(|n| n == "macos14_sdk00_x64.til"));
}

#[test]
fn sdk_libraries_prefer_the_newest_not_newer_than_the_build() {
    assert_eq!(
        super::by_preference(&[17, 16, 15, 14, 13, 12], 15),
        [15, 14, 13, 12, 16, 17]
    );
    assert_eq!(
        super::by_preference(&[14, 13, 12, 11], 26),
        [14, 13, 12, 11]
    );
    assert_eq!(super::by_preference(&[14, 13, 12, 11], 0), [11, 12, 13, 14]);
}

#[test]
fn a_pe_is_named_for_the_built_in_windows_library() {
    for (name, expected, subsystem) in [
        ("importcall_pe_x86_64.exe", "windows x86_64", 3),
        ("aifbracket_pe_i386.exe", "windows x86", 2),
    ] {
        let pe = fixture(name);
        let file = object::File::parse(&*pe).unwrap();
        assert_eq!(target(&file, &pe), None, "{name}");
        assert_eq!(any_target(&file), expected, "{name}");
        assert_eq!(crate::uefi::pe_subsystem(&pe), Some(subsystem), "{name}");
    }
}

#[test]
fn glibcs_loader_names_glibc_when_no_library_does() {
    let glibc_loader: &[u8] = b"/lib64/ld-linux-x86-64.so.2";
    let musl_loader: &[u8] = b"/lib/ld-musl-x86_64.so.1";
    assert_eq!(
        dynamic_c_library(&[b"libfoo.so"], Some(glibc_loader)),
        Some(true)
    );
    assert_eq!(
        dynamic_c_library(&[b"libfoo.so"], Some(musl_loader)),
        Some(false)
    );
    assert_eq!(dynamic_c_library(&[b"libc.so.6"], None), Some(true));
    assert_eq!(dynamic_c_library(&[b"libfoo.so"], None), None);
}
