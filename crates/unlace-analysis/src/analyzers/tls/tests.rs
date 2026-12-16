use super::*;

fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// A shared object's TLS block is placed by the loader, so it gets no layout;
/// a PIE executable's sits below the thread pointer and does.
#[test]
fn shared_objects_are_left_alone() {
    let so = file("tlsnames_shared_x86_64.so");
    let so_file = object::File::parse(&*so).unwrap();
    assert!(!applies(&so_file, &so, false));
    let pie = file("tlsnames_gcc_O1_x86_64");
    let pie_file = object::File::parse(&*pie).unwrap();
    assert!(applies(&pie_file, &pie, false));
}

/// A stripped executable keeps its exported TLS symbols in `.dynsym` only.
#[test]
fn dynamic_tls_symbols_are_read() {
    let bytes = file("tlsnames_dynsym_x86_64");
    let f = object::File::parse(&*bytes).unwrap();
    let mut names: Vec<String> = tls_symbols(&f, None).into_iter().map(|s| s.2).collect();
    names.sort();
    assert_eq!(names, ["buf", "counter"]);
}
