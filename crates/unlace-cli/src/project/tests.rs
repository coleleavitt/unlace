use super::*;

#[test]
fn the_default_project_file_sits_beside_the_binary() {
    assert_eq!(
        default_project_path("dir/a.out"),
        PathBuf::from("dir/a.out.unlace")
    );
    assert_eq!(default_project_path("prog"), PathBuf::from("prog.unlace"));
}

#[test]
fn get_builds_a_keyed_lookup_and_quotes_text() {
    assert_eq!(
        get_sql("functions", "0x10").unwrap(),
        "SELECT * FROM functions WHERE address = 16"
    );
    assert_eq!(
        get_sql("locals", "it's::v1").unwrap(),
        "SELECT * FROM locals WHERE target = 'it''s::v1'"
    );
    assert_eq!(
        get_sql("assertions", "flow 0x10").unwrap(),
        "SELECT * FROM assertions WHERE kind = 'flow' AND target = '0x10'"
    );
    assert!(get_sql("sqlite_master", "x").is_err());
}

#[test]
fn rows_are_objects_in_column_order() {
    let columns = vec!["z".to_string(), "a".to_string()];
    let row = vec![json!(1), json!("x\"y")];
    assert_eq!(row_object(&columns, &row), r#"{"z":1,"a":"x\"y"}"#);
}

#[test]
fn the_schema_document_lists_every_table() {
    let s = schema_json();
    let names: Vec<&str> = s["tables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for table in unlace_project::schema::TABLES {
        assert!(names.contains(table), "{table}");
    }
    assert!(s["tables"][0]["columns"][0]["description"].is_string());
}

#[test]
fn bookmarks_skip_the_engine_check_and_unknown_directives_fail_it() {
    assert_eq!(
        checked("bookmark 0x10 start").unwrap(),
        "bookmark 0x10 start"
    );
    assert!(checked("frobnicate 0x10").is_err());
    assert_eq!(checked("name v2 credbuf").unwrap(), "name v2 credbuf");
}

#[test]
fn a_stored_name_cannot_end_its_comment() {
    let row = unlace_project::DecompiledFunction {
        address: 0x10,
        byte_address: 0x10,
        name: "f\nint injected(void) {}".into(),
        aliases: vec![],
        size: 1,
        text: None,
        failure: Some("timed\nout".into()),
    };
    let c = render_stored_c(&[row]);
    assert_eq!(c.lines().count(), 2, "{c}");
    assert!(c.starts_with("// Function: f\\nint injected(void) {} @ 0x10  (error: timed\\nout)"));
}

/// `project export --c` and `decomp_all` print one layout: a stored row renders exactly
/// as the run that produced it printed it.
#[test]
fn stored_rows_render_as_the_batch_engine_prints() {
    let rows = [
        unlace_project::DecompiledFunction {
            address: 0x10,
            byte_address: 0x10,
            name: "ok".into(),
            aliases: vec![],
            size: 1,
            text: Some("int ok(void) { return 1; }".into()),
            failure: None,
        },
        unlace_project::DecompiledFunction {
            address: 0x20,
            byte_address: 0x20,
            name: "bad".into(),
            aliases: vec![],
            size: 1,
            text: None,
            failure: Some("budget".into()),
        },
        unlace_project::DecompiledFunction {
            address: 0x30,
            byte_address: 0x30,
            name: "empty".into(),
            aliases: vec![],
            size: 1,
            text: None,
            failure: None,
        },
    ];
    assert_eq!(
        render_stored_c(&rows),
        "// Function: ok @ 0x10\nint ok(void) { return 1; }\n\n\
         // Function: bad @ 0x20  (error: budget)\n\n\
         // Function: empty @ 0x30  (error: no output)\n\n"
    );
}

/// Overlay bytes can hold a zero, so two files whose contents only move across the
/// boundary between them must still hash apart.
#[test]
fn two_overlays_hash_apart_when_bytes_move_between_them() {
    use sha2::{Digest, Sha256};
    let dir = std::env::temp_dir().join(format!("unlace-hash-framed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.bin"), dir.join("b.bin"));
    let directives = dir.join("dirs.txt");
    std::fs::write(
        &directives,
        format!("bytes 0x10 @{}\nbytes 0x20 @{}\n", a.display(), b.display()),
    )
    .unwrap();
    let value = format!("@{}", directives.display());
    let digest = |first: &[u8], second: &[u8]| {
        std::fs::write(&a, first).unwrap();
        std::fs::write(&b, second).unwrap();
        let mut h = Sha256::new();
        hash_assert_files(&mut h, &value);
        h.finalize()
    };
    let split_late = digest(b"x\0y", b"z");
    let split_early = digest(b"x", b"y\0z");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_ne!(split_late, split_early);
}

/// Only a `bytes` directive reads a file: a comment naming one costs the key nothing.
#[test]
fn a_comment_naming_a_file_is_not_read() {
    use sha2::{Digest, Sha256};
    let dir = std::env::temp_dir().join(format!("unlace-hash-comment-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("firmware.bin");
    let directives = dir.join("dirs.txt");
    std::fs::write(&directives, format!("# source @{}\n", image.display())).unwrap();
    let value = format!("@{}", directives.display());
    let digest = |bytes: &[u8]| {
        std::fs::write(&image, bytes).unwrap();
        let mut h = Sha256::new();
        hash_assert_files(&mut h, &value);
        h.finalize()
    };
    let before = digest(b"one");
    let after = digest(b"two");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(before, after);
}

/// `--assert @FILE` reads the whole rest of the value as the path, spaces included, and
/// the cache key must hash that same file.
#[test]
fn an_assert_file_with_a_space_in_its_path_is_hashed() {
    use sha2::{Digest, Sha256};
    let dir = std::env::temp_dir().join(format!("unlace hash spaced {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("my directives.txt");
    let value = format!("@{}", file.display());
    let digest = || {
        let mut h = Sha256::new();
        hash_assert_files(&mut h, &value);
        h.finalize()
    };
    std::fs::write(&file, "name main::v1 a\n").unwrap();
    let before = digest();
    std::fs::write(&file, "name main::v1 b\n").unwrap();
    let after = digest();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_ne!(before, after);
}

#[test]
fn a_named_file_is_hashed_by_its_contents() {
    use sha2::{Digest, Sha256};
    let dir = std::env::temp_dir().join(format!("unlace-hashfiles-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("patch.bin");
    let directive = format!("bytes 0x1000 @{}", file.display());
    let digest = || {
        let mut h = Sha256::new();
        hash_named_files(&mut h, &directive);
        h.finalize()
    };
    std::fs::write(&file, [1u8, 2]).unwrap();
    let before = digest();
    std::fs::write(&file, [3u8, 4]).unwrap();
    assert_ne!(before, digest());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repeated_column_names_get_distinct_json_keys() {
    let columns: Vec<String> = ["id", "name", "name", "name_2"]
        .iter()
        .map(|c| c.to_string())
        .collect();
    assert_eq!(row_keys(&columns), ["id", "name", "name_2", "name_2_2"]);
}
