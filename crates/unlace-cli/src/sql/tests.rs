use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::json;

use super::{Form, Rows, query, render};

fn db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE functions (start INTEGER PRIMARY KEY, end INTEGER, name TEXT, flags INTEGER);
         INSERT INTO functions (start, end, name) VALUES (4096, 4112, 'main'), (4112, 4200, 'helper');
         CREATE TABLE imports (module TEXT, ea INTEGER, name TEXT, ordinal INTEGER);
         CREATE TABLE names (ea INTEGER PRIMARY KEY, name TEXT);
         CREATE TABLE strings (ea INTEGER PRIMARY KEY, text TEXT);
         INSERT INTO strings VALUES (8192, 'hello');
         CREATE TABLE xrefs (frm INTEGER, \"to\" INTEGER, type INTEGER, type_name TEXT);
         INSERT INTO xrefs VALUES (4100, 4112, 17, 'call_near'), (4120, 8192, 3, 'read'),
                                  (12288, 8192, 1, 'offset');",
    )
    .unwrap();
    super::views::create(&conn).unwrap();
    conn
}

#[test]
fn a_statement_that_could_write_is_refused() {
    let conn = db();
    for sql in [
        "DELETE FROM functions",
        "INSERT INTO functions (start, end, name) VALUES (1, 2, 'x')",
        "CREATE TABLE t (a)",
        "DROP VIEW calls",
    ] {
        let e = query(&conn, sql, 0, None).unwrap_err();
        assert!(e.contains("read-only"), "{sql}: {e}");
    }
    assert_eq!(
        query(&conn, "SELECT count(*) FROM functions", 0, None)
            .unwrap()
            .rows,
        [[json!(2)]]
    );
}

#[test]
fn the_limit_stops_the_rows_and_says_so() {
    let conn = db();
    let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50) SELECT i FROM n";
    let rows = query(&conn, sql, 10, None).unwrap();
    assert_eq!(rows.rows.len(), 10);
    assert!(rows.truncated);
    let all = query(&conn, sql, 0, None).unwrap();
    assert_eq!(all.rows.len(), 50);
    assert!(!all.truncated);
    let exact = query(&conn, sql, 50, None).unwrap();
    assert!(!exact.truncated);
}

#[test]
fn the_timeout_interrupts_a_runaway_statement() {
    let conn = db();
    let started = Instant::now();
    let e = query(
        &conn,
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n",
        0,
        Some(Duration::from_secs(1)),
    )
    .unwrap_err();
    assert!(e.contains("--timeout 1 s"), "{e}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn the_views_join_calls_and_string_references_to_their_functions() {
    let conn = db();
    let calls = query(
        &conn,
        "SELECT site, caller, callee_ea, callee FROM calls",
        0,
        None,
    )
    .unwrap();
    assert_eq!(
        calls.rows,
        [[json!(4100), json!("main"), json!(4112), json!("helper")]]
    );
    let refs = query(
        &conn,
        "SELECT text, site, func FROM string_refs ORDER BY site",
        0,
        None,
    )
    .unwrap();
    assert_eq!(
        refs.rows,
        [
            [json!("hello"), json!(4120), json!("helper")],
            [json!("hello"), json!(12288), json!(null)]
        ]
    );
}

#[test]
fn a_thunk_without_an_end_an_inner_jump_or_a_named_end_still_resolves() {
    let conn = db();
    // `.open` has no end, so it reaches to `.close`, and reads its slot at +4; `.close` jumps
    // inside itself before it reads; `.tail` ends at an address only `names` covers.
    conn.execute_batch(
        "INSERT INTO functions VALUES (1344, NULL, '.open', 1216),
                                      (1360, 1376, '.close', 1216),
                                      (1392, 1400, '.tail', 1216);
         INSERT INTO imports VALUES ('libc', 20496, 'open', NULL), ('libc', 20512, 'close', NULL);
         INSERT INTO names VALUES (24576, 'tail_target');
         INSERT INTO xrefs VALUES (1348, 20496, 3, 'read'),
                                  (1360, 1368, 19, 'jump_near'), (1368, 20512, 3, 'read'),
                                  (1392, 24576, 19, 'jump_near'),
                                  (5000, 1344, 17, 'call_near'), (5002, 1360, 17, 'call_near'),
                                  (5004, 1392, 17, 'call_near');",
    )
    .unwrap();
    let calls = query(
        &conn,
        "SELECT site, callee, thunk FROM calls WHERE site >= 5000 ORDER BY site",
        0,
        None,
    )
    .unwrap();
    assert_eq!(
        calls.rows,
        [
            [json!(5000), json!("open"), json!(".open")],
            [json!(5002), json!("close"), json!(".close")],
            [json!(5004), json!("tail_target"), json!(".tail")],
        ]
    );
}

#[test]
fn a_call_to_a_thunk_names_the_function_or_import_it_ends_in() {
    let conn = db();
    // IDA's shape for an ELF import: `.setlocale` (FUNC_THUNK) reads its GOT slot, the slot
    // holds an offset to the extern `setlocale`; `j_.setlocale` jumps to `.setlocale`. A PE
    // thunk reads its IAT slot, which is the import itself.
    conn.execute_batch(
        "INSERT INTO functions VALUES (1280, 1296, '.setlocale', 1216),
                                      (1296, 1301, 'j_.setlocale', 1216),
                                      (1312, 1318, '.ExitProcess', 1216),
                                      (1328, 1334, '.dangling', 1216),
                                      (16384, 16392, 'setlocale', 1024);
         INSERT INTO imports VALUES ('KERNEL32', 20480, 'ExitProcess', NULL);
         INSERT INTO xrefs VALUES (1280, 12800, 3, 'read'), (12800, 16384, 1, 'offset'),
                                  (1296, 1280, 19, 'jump_near'),
                                  (1312, 20480, 3, 'read'),
                                  (4102, 1280, 17, 'call_near'), (4104, 1296, 17, 'call_near'),
                                  (4106, 1312, 17, 'call_near'), (4108, 1328, 17, 'call_near');",
    )
    .unwrap();
    let calls = query(
        &conn,
        "SELECT site, callee_ea, callee, thunk FROM calls ORDER BY site",
        0,
        None,
    )
    .unwrap();
    assert_eq!(
        calls.rows,
        [
            [json!(4100), json!(4112), json!("helper"), json!(null)],
            [
                json!(4102),
                json!(1280),
                json!("setlocale"),
                json!(".setlocale")
            ],
            [
                json!(4104),
                json!(1296),
                json!("setlocale"),
                json!("j_.setlocale")
            ],
            [
                json!(4106),
                json!(1312),
                json!("ExitProcess"),
                json!(".ExitProcess")
            ],
            [json!(4108), json!(1328), json!(".dangling"), json!(null)],
        ]
    );
}

#[test]
fn a_statement_without_columns_prints_nothing() {
    let conn = db();
    let rows = query(&conn, "BEGIN", 0, None).unwrap();
    assert!(rows.columns.is_empty());
    assert_eq!(render(Form::Text, &rows), "");
    assert_eq!(render(Form::Lines, &rows), "");
}

#[test]
fn text_output_aligns_columns_and_prints_one_column_as_is() {
    let rows = Rows {
        columns: vec!["name".into(), "start".into()],
        rows: vec![
            vec![json!("main"), json!(4096)],
            vec![json!("authenticate"), json!(null)],
        ],
        truncated: false,
    };
    assert_eq!(
        render(Form::Text, &rows),
        "name          start\nmain          4096\nauthenticate\n"
    );
    let code = Rows {
        columns: vec!["decompile(name)".into()],
        rows: vec![vec![json!("int main(void)\n{\n}\n")]],
        truncated: false,
    };
    assert_eq!(render(Form::Text, &code), "int main(void)\n{\n}\n");
    let mixed = Rows {
        columns: vec!["name".into(), "code".into()],
        rows: vec![vec![json!("main"), json!("int main(void)\n{\n}\n")]],
        truncated: false,
    };
    assert_eq!(
        render(Form::Text, &mixed),
        "name: main\ncode:\nint main(void)\n{\n}\n"
    );
}

#[test]
fn json_output_keys_rows_by_column_and_reports_truncation() {
    let rows = Rows {
        columns: vec!["a".into(), "a".into()],
        rows: vec![vec![json!(1), json!("x")]],
        truncated: true,
    };
    assert_eq!(
        render(Form::Json, &rows),
        "{\"columns\":[\"a\",\"a_2\"],\"rows\":[{\"a\":1,\"a_2\":\"x\"}],\"truncated\":true}\n"
    );
    assert_eq!(render(Form::Lines, &rows), "{\"a\":1,\"a_2\":\"x\"}\n");
}

#[test]
fn the_helper_functions_convert_addresses_and_names() {
    let conn = db();
    let env = std::sync::Arc::new(super::functions::Env {
        db: std::path::PathBuf::from(":memory:"),
        functions_table: "functions",
        binary: None,
        project: None,
    });
    super::functions::register(&conn, &env).unwrap();
    let rows = query(
        &conn,
        "SELECT hexaddr(4096), hexaddr('4096'), addr('0x1000'), addr('4096'), \
         demangle('_ZN3foo3barEv'), demangle('main')",
        0,
        None,
    )
    .unwrap();
    assert_eq!(
        rows.rows,
        [[
            json!("0x1000"),
            json!("0x1000"),
            json!(4096),
            json!(4096),
            json!("foo::bar()"),
            json!("main")
        ]]
    );
}
