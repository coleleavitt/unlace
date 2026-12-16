use super::*;

#[test]
fn a_long_input_name_still_makes_a_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let long = format!("/x/{}.bin", "n".repeat(250));
    let path = write_in(dir.path(), "unlace-firmware", &long, "elf", b"x").unwrap();
    assert!(path.file_name().unwrap().len() <= 255);
    assert_eq!(std::fs::read(&path).unwrap(), b"x");
}

#[test]
fn each_file_is_new_private_and_never_follows_a_planted_name() {
    let dir = tempfile::tempdir().unwrap();
    let victim = dir.path().join("victim");
    std::fs::write(&victim, b"keep").unwrap();
    let a = write_in(dir.path(), "unlace-idb", "/x/db.i64", "assert", b"one").unwrap();
    let b = write_in(dir.path(), "unlace-idb", "/x/db.i64", "assert", b"two").unwrap();
    assert_ne!(a, b);
    assert_eq!(std::fs::read(&a).unwrap(), b"one");
    assert!(
        a.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("unlace-idb-db.i64-")
    );
    assert!(a.extension().is_some_and(|e| e == "assert"));
    // The old fixed name (`<prefix>-<pid>-<stem>.<ext>`) is no longer what gets written.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let old = dir
            .path()
            .join(format!("unlace-idb-{}-db.i64.assert", std::process::id()));
        std::os::unix::fs::symlink(&victim, &old).unwrap();
        let c = write_in(dir.path(), "unlace-idb", "/x/db.i64", "assert", b"three").unwrap();
        assert_ne!(c, old);
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        let mode = std::fs::metadata(&c).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
}
