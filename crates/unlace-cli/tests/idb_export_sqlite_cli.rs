//! Gate for `unlace idb export-sqlite`, driven through the built binary on the `cat.i64`
//! fixture: the output opens as SQLite with idb-rs's tables, and the row counts are the ones
//! idb-rs's `idb-tools export-sqlite` (3ccdf96) writes for the same database.

use crate::common::{repo_root, run_unlace, scratch_file};

fn database() -> String {
    repo_root()
        .join("crates/unlace-cli/tests/fixtures/idb/cat.i64")
        .to_string_lossy()
        .into_owned()
}

fn count(conn: &rusqlite::Connection, query: &str) -> i64 {
    conn.query_row(query, [], |r| r.get(0)).expect(query)
}

#[test]
fn export_sqlite_writes_idb_rs_tables_with_its_row_counts() {
    let out = scratch_file("cat-export", "sqlite");
    let out_str = out.to_string_lossy().into_owned();
    let (stdout, stderr, code) = run_unlace(&["idb", "export-sqlite", &database(), &out_str]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("functions\t209\n"), "{stdout}");

    let conn = rusqlite::Connection::open(&out).expect("the export opens");
    for (table, rows) in [
        ("meta", 18),
        ("segments", 23),
        ("segment_strings", 20),
        ("functions", 209),
        ("function_chunks", 0),
        ("function_regvars", 0),
        ("names", 321),
        ("comments", 838),
        ("imports", 71),
        ("exports", 8),
        ("heads", 7607),
        ("strings", 156),
        ("xrefs", 2490),
        ("netnodes", 12112),
        ("pseudocode", 0),
        ("export_errors", 0),
        ("tils", 1),
        ("til_types", 21),
    ] {
        assert_eq!(
            count(&conn, &format!("SELECT count(*) FROM {table}")),
            rows,
            "{table}"
        );
    }
    assert_eq!(
        conn.query_row(
            "SELECT name FROM functions ORDER BY start LIMIT 1",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        ".init_proc"
    );
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM xrefs x JOIN functions f ON x.\"to\" = f.start \
             WHERE f.name = 'main' AND x.type_name = 'offset' AND x.is_code = 0"
        ),
        1,
        "start passes main to __libc_start_main by address"
    );
    assert!(count(&conn, "SELECT count(*) FROM imports WHERE name = 'getenv'") == 1);
    assert!(count(&conn, "SELECT count(*) FROM types") == 21);
}

#[test]
fn export_sqlite_keeps_an_existing_file_without_force() {
    let out = scratch_file("cat-export-existing", "sqlite");
    std::fs::write(&out, b"keep").unwrap();
    let out_str = out.to_string_lossy().into_owned();
    let (_, stderr, code) = run_unlace(&["idb", "export-sqlite", &database(), &out_str]);
    assert_ne!(code, 0);
    assert!(stderr.contains("--force"), "{stderr}");
    assert_eq!(std::fs::read(&out).unwrap(), b"keep");

    let (stdout, stderr, code) = run_unlace(&[
        "idb",
        "export-sqlite",
        &database(),
        &out_str,
        "--force",
        "--json",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let doc: serde_json::Value = serde_json::from_str(&stdout).expect("JSON");
    assert_eq!(doc["tables"]["xrefs"], 2490);
    assert_eq!(doc["errors"], serde_json::json!([]));
}
