use super::{candidates, find_altlink};

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// The supplementary file is found next to the debug file that names it,
/// and only when its build-id is the one `.gnu_debugaltlink` records.
#[test]
fn the_altlink_file_is_found_beside_the_debug_file_and_checked() {
    let main = fixture("dwzaltlink_main");
    let bytes = std::fs::read(&main).unwrap();
    let file = object::File::parse(&*bytes).unwrap();
    let (path, sup) = find_altlink(&file, Some(&main)).expect("supplementary file");
    assert_eq!(path, fixture("dwzaltlink_sup.debug"));
    assert_eq!(sup, std::fs::read(fixture("dwzaltlink_sup.debug")).unwrap());
    assert!(find_altlink(&file, None).is_none_or(|(p, _)| p != path));
    let sup_file = object::File::parse(&*sup).unwrap();
    assert!(
        find_altlink(&sup_file, Some(&main)).is_none(),
        "no section, no file"
    );
}

#[cfg(unix)]
#[test]
fn a_debuglink_name_keeps_its_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let name = b"\xffapp.debug";
    let mut link = name.to_vec();
    link.resize(name.len().next_multiple_of(4) + 4, 0);
    link.extend(0x1234_5678u32.to_le_bytes());
    let mut obj = object::write::Object::new(
        object::BinaryFormat::Elf,
        object::Architecture::X86_64,
        object::Endianness::Little,
    );
    let sec = obj.add_section(
        Vec::new(),
        b".gnu_debuglink".to_vec(),
        object::SectionKind::Other,
    );
    obj.append_section_data(sec, &link, 4);
    let bytes = obj.write().unwrap();
    let file = object::File::parse(&*bytes).unwrap();
    let image = std::path::Path::new("/opt/app/bin/app");
    let first = candidates(&file, image)
        .into_iter()
        .next()
        .expect("a debuglink candidate")
        .0;
    assert_eq!(first.parent(), image.parent());
    assert_eq!(first.file_name().unwrap().as_bytes(), name);
}
