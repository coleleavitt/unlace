//! `unlace sql`: one read-only statement over a binary's synced analysis, a project file or
//! an IDA database's export, with the views and functions it registers.
use crate::common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A scratch directory holding a copy of `fixture` (the project lands beside it) and the
/// user cache the IDA exports go to.
fn scratch(name: &str, fixture: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("unlace-sql-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("cache")).unwrap();
    let binary = dir.join(Path::new(fixture).file_name().unwrap());
    std::fs::copy(fixture, &binary).unwrap();
    (dir, binary)
}

fn sql(dir: &Path, args: &[&str]) -> Output {
    Command::new(
        unlace_base::env::var_os("UNLACE_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_unlace").into()),
    )
    .arg("sql")
    .args(args)
    .current_dir(dir)
    .env("UNLACE_SPECS", common::repo_root().join("specs"))
    .env("XDG_CACHE_HOME", dir.join("cache"))
    .output()
    .unwrap()
}

fn ok(out: &Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_binary_is_synced_then_queried_in_the_idb_rs_names() {
    let (dir, _) = scratch("sync", &common::fixture("fauxware"));
    let first = sql(
        &dir,
        &[
            "fauxware",
            "SELECT name FROM functions WHERE name IN ('main', 'authenticate') ORDER BY name",
        ],
    );
    assert_eq!(ok(&first), "authenticate\nmain\n");
    assert!(stderr(&first).contains("stored the analysis"), "{first:?}");
    assert!(dir.join("fauxware.unlace").is_file());

    let warm = sql(&dir, &["fauxware", "SELECT count(*) FROM functions"]);
    assert!(!stderr(&warm).contains("stored the analysis"), "{warm:?}");
    assert_eq!(ok(&warm), "21\n");

    let callers = sql(
        &dir,
        &[
            "-p",
            "fauxware",
            "SELECT DISTINCT caller FROM calls WHERE callee = 'strcmp'",
        ],
    );
    assert_eq!(ok(&callers), "authenticate\n");
    let strings = sql(
        &dir,
        &[
            "fauxware.unlace",
            "SELECT func FROM string_refs WHERE text LIKE 'Welcome%'",
        ],
    );
    assert_eq!(ok(&strings), "accepted\n");
    let path = sql(
        &dir,
        &[
            "fauxware",
            "WITH RECURSIVE path(func, route) AS (
                 SELECT 'main', 'main'
                 UNION
                 SELECT c.callee, p.route || ' -> ' || c.callee
                 FROM path p JOIN calls c ON c.caller = p.func
                 WHERE instr(' -> ' || p.route || ' -> ', ' -> ' || c.callee || ' -> ') = 0)
             SELECT route FROM path WHERE func = 'strcmp'",
        ],
    );
    assert_eq!(ok(&path), "main -> authenticate -> strcmp\n");
}

#[test]
fn decompile_pulls_code_for_the_selected_rows_and_caches_it() {
    let (dir, _) = scratch("decompile", &common::fixture("fauxware"));
    let query = "SELECT decompile(caller_ea) FROM calls WHERE callee = 'strcmp' GROUP BY caller_ea";
    let code = ok(&sql(&dir, &["fauxware", query]));
    assert!(
        code.contains("authenticate(") && code.contains("strcmp"),
        "{code}"
    );
    let rows = ok(&sql(
        &dir,
        &["fauxware", "SELECT count(*) FROM decompile_cache"],
    ));
    assert_eq!(rows, "1\n");
    assert_eq!(ok(&sql(&dir, &["fauxware", query])), code);
    let json = ok(&sql(
        &dir,
        &[
            "fauxware",
            "--json",
            "SELECT hexaddr(start) AS at, decompile(name) IS NOT NULL AS ok FROM functions WHERE name = 'main'",
        ],
    ));
    assert_eq!(
        json,
        "{\"columns\":[\"at\",\"ok\"],\"rows\":[{\"at\":\"0x40071d\",\"ok\":1}],\"truncated\":false}\n"
    );
}

#[test]
fn a_statement_that_could_write_is_refused() {
    let (dir, _) = scratch("readonly", &common::fixture("fauxware"));
    for statement in [
        "DELETE FROM xrefs",
        "UPDATE functions SET name = 'x'",
        "CREATE TABLE t (a)",
        "ATTACH 'other.db' AS other",
    ] {
        let out = sql(&dir, &["fauxware", statement]);
        assert_eq!(out.status.code(), Some(1), "{statement}: {out:?}");
        assert!(!dir.join("other.db").exists());
    }
    let out = sql(&dir, &["fauxware", "DELETE FROM xrefs"]);
    assert!(stderr(&out).contains("read-only"), "{out:?}");
    assert_ne!(
        ok(&sql(&dir, &["fauxware", "SELECT count(*) FROM xrefs"])),
        "0\n"
    );
}

#[test]
fn the_limit_and_the_timeout_stop_a_statement() {
    let (dir, _) = scratch("limit", &common::fixture("fauxware"));
    let out = sql(&dir, &["fauxware", "-l", "3", "SELECT name FROM functions"]);
    assert_eq!(ok(&out).lines().count(), 3);
    assert!(stderr(&out).contains("--limit 3"), "{out:?}");
    let all = sql(
        &dir,
        &["fauxware", "--limit", "0", "SELECT name FROM functions"],
    );
    assert_eq!(ok(&all).lines().count(), 21);

    let started = std::time::Instant::now();
    let out = sql(
        &dir,
        &[
            "fauxware",
            "--timeout",
            "1",
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(stderr(&out).contains("--timeout 1 s"), "{out:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(60));
}

#[test]
fn no_sync_on_a_fresh_binary_says_how_to_build_the_tables() {
    let (dir, _) = scratch("nosync", &common::fixture("fauxware"));
    let out = sql(&dir, &["fauxware", "--no-sync", "SELECT 1"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let message = stderr(&out);
    assert!(
        message.contains("without --no-sync") && message.contains("project analyze"),
        "{message}"
    );
    assert!(!dir.join("fauxware.unlace").exists());
    ok(&sql(&dir, &["fauxware", "SELECT 1"]));
    assert_eq!(
        ok(&sql(
            &dir,
            &["fauxware", "--no-sync", "SELECT count(*) FROM functions"]
        )),
        "21\n"
    );
}

#[test]
fn an_ida_database_runs_the_same_queries_over_its_export() {
    let fixture = common::repo_root().join("crates/unlace-cli/tests/fixtures/idb/cat.i64");
    let (dir, _) = scratch("idb", fixture.to_str().unwrap());
    let first = sql(&dir, &["cat.i64", "SELECT count(*) FROM functions"]);
    assert_eq!(ok(&first), "209\n");
    assert!(stderr(&first).contains("exported"), "{first:?}");
    let warm = sql(
        &dir,
        &[
            "cat.i64",
            "SELECT caller FROM calls WHERE callee = '.setlocale' GROUP BY caller ORDER BY caller",
        ],
    );
    assert!(!stderr(&warm).contains("exported"), "{warm:?}");
    assert_eq!(ok(&warm), "main\nsub_402770\n");
    let schema = ok(&sql(&dir, &["cat.i64", "--schema"]));
    assert!(
        schema.contains("calls(site, caller_ea, caller, callee_ea, callee)")
            && schema.contains("decompile(func)"),
        "{schema}"
    );
}
