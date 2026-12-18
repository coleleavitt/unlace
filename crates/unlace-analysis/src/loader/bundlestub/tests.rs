use std::path::Path;

use super::{candidates, swift_module};

#[test]
fn an_rpath_install_name_resolves_into_the_bundle() {
    let dir = std::env::temp_dir().join(format!("unlace-bundlestub-{}", std::process::id()));
    let app = dir.join("Demo.app");
    let fw = app.join("Frameworks/Net.framework");
    std::fs::create_dir_all(fw.join("Frameworks/Inner.framework")).unwrap();
    std::fs::write(app.join("Demo"), b"").unwrap();
    std::fs::write(fw.join("Net"), b"").unwrap();
    std::fs::write(fw.join("Frameworks/Inner.framework/Inner"), b"").unwrap();
    let rpaths = vec!["@executable_path/Frameworks".to_string()];
    assert_eq!(
        candidates(&app.join("Demo"), true, "@rpath/Net.framework/Net", &rpaths),
        vec![fw.join("Net")]
    );
    // A framework's own `@loader_path` rpath, and the bundle's frameworks
    // for an image that is not the executable.
    let nested = vec!["@loader_path/Frameworks".to_string()];
    assert_eq!(
        candidates(
            &fw.join("Net"),
            false,
            "@rpath/Inner.framework/Inner",
            &nested
        ),
        vec![fw.join("Frameworks/Inner.framework/Inner")]
    );
    assert_eq!(
        candidates(&fw.join("Net"), false, "@rpath/Net.framework/Net", &[]),
        vec![fw.join("Net")]
    );
    assert!(
        candidates(
            Path::new("/nonexistent/x"),
            true,
            "@rpath/Net.framework/Net",
            &rpaths
        )
        .is_empty()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_swift_symbol_names_its_module() {
    assert_eq!(swift_module("_$s3Net6ClientC4sendyyF"), Some("Net"));
    assert_eq!(
        swift_module("$s29CourseSectionServiceInterface04PathB4RepoPAAE"),
        Some("CourseSectionServiceInterface")
    );
    assert_eq!(swift_module("_objc_msgSend"), None);
}
