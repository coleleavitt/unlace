use super::*;

fn identity() -> BinaryIdentity {
    BinaryIdentity::of_bytes(b"\x7fELF fake binary", Some("/tmp/a.out".into()))
}

fn project() -> Project {
    Project::in_memory(&identity()).expect("in-memory project")
}

#[test]
fn a_new_project_is_at_the_current_schema_and_bound_to_its_binary() {
    let p = project();
    assert_eq!(p.schema_version().unwrap(), schema::CURRENT_VERSION);
    let b = p.binary().unwrap();
    assert_eq!(b.sha256.len(), 64);
    assert_eq!(b.size, Some(16));
    assert!(p.check_binary(&identity()).is_ok());
    let other = BinaryIdentity::of_bytes(b"something else", None);
    assert!(
        p.check_binary(&other)
            .unwrap_err()
            .to_string()
            .contains("mismatch")
    );
}

#[test]
fn directives_round_trip_in_application_order() {
    let mut p = project();
    for d in [
        "comment main::0x401004 entry point",
        "name main::v2 credbuf",
        "type main::v2 char[16]",
        "isolate main::v3",
        "prototype main int main(int argc,char **argv)",
        "function 0x401000-0x401080=main",
        "typedef struct point { int x; int y; };",
        "data 0x404000 int counter",
        "bytes 0x401010 9090",
        "callee 0x40101a handler",
        "callproto 0x40101a void handler(int)",
        "readonly 0x404028+8",
        "flow 0x401030 return",
        "bookmark 0x401000 the entry",
    ] {
        p.set(d).unwrap_or_else(|e| panic!("{d}: {e}"));
    }
    assert_eq!(
        p.directives().unwrap(),
        vec![
            "typedef struct point { int x; int y; };",
            "function 0x401000-0x401080=main",
            "data 0x404000 int counter",
            "prototype main int main(int argc,char **argv)",
            "bytes 0x401010 9090",
            "readonly 0x404028+8",
            "flow 0x401030 return",
            "callee 0x40101a handler",
            "callproto 0x40101a void handler(int)",
            "type main::v2 char[16]",
            "name main::v2 credbuf",
            "isolate main::v3",
            "comment main::0x401004 entry point",
        ]
    );
}

#[test]
fn a_later_set_replaces_the_value_and_keeps_the_other_columns() {
    let mut p = project();
    p.set("function 0x1000=first").unwrap();
    p.set("function 0x1000-0x1040").unwrap();
    p.set("function 0x1000=second").unwrap();
    p.set("name v1 count").unwrap();
    p.set("type v1 int").unwrap();
    p.set("name v1 total").unwrap();
    let d = p.directives().unwrap();
    assert!(
        d.iter().any(|i| i == "function 0x1000-0x1040=second"),
        "{d:?}"
    );
    assert!(d.iter().any(|i| i == "type v1 int"), "{d:?}");
    assert!(d.iter().any(|i| i == "name v1 total"), "{d:?}");
}

#[test]
fn unset_removes_one_column_and_empty_rows() {
    let mut p = project();
    p.set("name v1 count").unwrap();
    p.set("type v1 int").unwrap();
    assert_eq!(p.unset("name v1").unwrap(), 1);
    assert_eq!(p.directives().unwrap(), vec!["type v1 int"]);
    assert_eq!(p.unset("type v1").unwrap(), 1);
    assert!(p.directives().unwrap().is_empty());
    let (_, rows) = p.query("SELECT count(*) FROM locals").unwrap();
    assert_eq!(rows[0][0], serde_json::json!(0));
    p.set("format 0x10 oct 0x1ff").unwrap();
    assert_eq!(p.unset("format 0x10 oct 0x1ff").unwrap(), 1);
}

#[test]
fn kernel_addresses_survive_the_signed_column() {
    let mut p = project();
    p.set("function 0xfffffe0007007840=pmgr_wait_pending")
        .unwrap();
    assert_eq!(
        p.directives().unwrap(),
        vec!["function 0xfffffe0007007840=pmgr_wait_pending"]
    );
    let (_, rows) = p
        .query("SELECT printf('0x%x', address) FROM functions")
        .unwrap();
    assert_eq!(rows[0][0], serde_json::json!("0xfffffe0007007840"));
}

#[test]
fn query_is_read_only_and_reports_columns() {
    let mut p = project();
    p.set("bytes 0x10 cc").unwrap();
    let (columns, rows) = p.query("SELECT address, bytes FROM patches").unwrap();
    assert_eq!(columns, vec!["address", "bytes"]);
    assert_eq!(
        rows,
        vec![vec![serde_json::json!(16), serde_json::json!("cc")]]
    );
    assert!(
        p.query("DELETE FROM patches")
            .unwrap_err()
            .to_string()
            .contains("read-only")
    );
    assert!(p.query("PRAGMA user_version = 7").is_err());
    // writes still work after a refused query
    p.set("bytes 0x20 90").unwrap();
    assert_eq!(p.directives().unwrap().len(), 2);
}

#[test]
fn export_is_canonical_and_imports_back() {
    let mut p = project();
    p.set("function 0x2000=b").unwrap();
    p.set("function 0x1000=a").unwrap();
    p.set("bytes 0x1004 90 90").unwrap();
    p.set("bookmark 0x1000 start").unwrap();
    p.set("name a::v1 len").unwrap();
    let json = ProjectJson::export(&p).unwrap();
    let text = json.to_canonical_string().unwrap();
    assert!(text.ends_with('\n'));
    assert_eq!(json.functions[0].address, "0x1000");
    assert_eq!(json.patches[0].bytes, "9090");
    // the same state exports to the same bytes
    assert_eq!(
        ProjectJson::export(&p)
            .unwrap()
            .to_canonical_string()
            .unwrap(),
        text
    );

    let mut q = project();
    let parsed = ProjectJson::parse(&text).unwrap();
    assert_eq!(parsed.import_into(&mut q, false).unwrap(), 5);
    assert_eq!(q.directives().unwrap(), p.directives().unwrap());
    assert_eq!(ProjectJson::export(&q).unwrap(), json);

    // replace empties first
    let mut only = parsed.clone();
    only.functions.truncate(1);
    only.patches.clear();
    only.bookmarks.clear();
    only.locals.clear();
    only.import_into(&mut q, true).unwrap();
    assert_eq!(q.directives().unwrap(), vec!["function 0x1000=a"]);
}

#[test]
fn import_refuses_another_binary_and_a_foreign_format() {
    let p = project();
    let mut json = ProjectJson::export(&p).unwrap();
    json.binary.sha256 = "0".repeat(64);
    let mut q = project();
    assert!(json.import_into(&mut q, false).is_err());
    assert!(ProjectJson::parse("{\"format\": \"other\", \"schema_version\": 1, \"binary\": {\"sha256\": \"\", \"path\": null, \"size\": null}}").is_err());
}

#[test]
fn a_file_project_is_created_once_and_reopened() {
    let dir = std::env::temp_dir().join(format!("unlace-project-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.unlace");
    let _ = std::fs::remove_file(&path);
    {
        let mut p = Project::create(&path, &identity(), false).unwrap();
        p.set("function 0x10=f").unwrap();
    }
    assert!(Project::create(&path, &identity(), false).is_err());
    let p = Project::open(&path).unwrap();
    assert_eq!(p.directives().unwrap(), vec!["function 0x10=f"]);
    drop(p);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_schema_description_names_every_real_column() {
    let p = project();
    for (table, keys, _, columns) in schema::DESCRIPTION {
        let (_, rows) = p
            .query(&format!(
                "SELECT name FROM pragma_table_info('{table}') ORDER BY cid"
            ))
            .unwrap();
        let real: Vec<String> = rows
            .iter()
            .map(|r| r[0].as_str().unwrap().to_string())
            .collect();
        let described: Vec<String> = columns.iter().map(|c| c.0.to_string()).collect();
        assert_eq!(real, described, "{table}");
        assert!(
            keys.iter().all(|k| described.iter().any(|d| d == k)),
            "{table}"
        );
    }
    for table in schema::TABLES {
        assert!(
            schema::DESCRIPTION.iter().any(|d| d.0 == *table),
            "{table} undescribed"
        );
    }
}

#[test]
fn the_decompile_cache_round_trips_text_and_failures() {
    let mut p = project();
    assert_eq!(p.cache_get("k1").unwrap(), None);
    p.cache_put("k1", "sha", "1.0", "int main(){}", None, None)
        .unwrap();
    p.cache_put("k2", "sha", "1.0", "", Some("boom"), None)
        .unwrap();
    assert_eq!(
        p.cache_get("k1").unwrap(),
        Some(CachedResult {
            text: "int main(){}".to_string(),
            failure: None,
            deps: None
        })
    );
    assert_eq!(
        p.cache_get("k2").unwrap(),
        Some(CachedResult {
            text: String::new(),
            failure: Some("boom".to_string()),
            deps: None
        })
    );
}

fn decompiled(address: u64, text: Option<&str>, failure: Option<&str>) -> DecompiledFunction {
    DecompiledFunction {
        address,
        byte_address: address,
        name: format!("f{address:x}"),
        aliases: vec!["a".into(), "b".into()],
        size: 8,
        text: text.map(str::to_string),
        failure: failure.map(str::to_string),
    }
}

#[test]
fn the_decompiled_table_stores_one_row_per_function_and_options() {
    let mut p = project();
    let rows = vec![
        decompiled(0x2000, Some("int g(){}"), None),
        decompiled(0x1000, None, Some("boom")),
    ];
    p.functions_put("opts", "1.0", "c-language", &rows, RunScope::TopUp)
        .unwrap();
    let listed = p.functions_list("opts").unwrap();
    assert_eq!(listed, vec![rows[1].clone(), rows[0].clone()]);
    assert!(p.functions_list("other").unwrap().is_empty());
    p.functions_put("opts", "2.0", "c-language", &rows[..1], RunScope::TopUp)
        .unwrap();
    assert_eq!(p.functions_list("opts").unwrap(), vec![rows[0].clone()]);
}

#[test]
fn a_rerun_skips_only_this_builds_successful_rows() {
    let mut p = project();
    let rows = vec![
        decompiled(0x2000, Some("int g(){}"), None),
        decompiled(0x1000, None, Some("timed out")),
    ];
    p.functions_put("opts", "1.0", "c-language", &rows, RunScope::TopUp)
        .unwrap();
    assert_eq!(p.functions_done("opts", "1.0").unwrap(), vec![0x2000]);
    assert!(p.functions_done("opts", "2.0").unwrap().is_empty());
}

#[test]
fn latest_options_follows_store_order_not_key_order() {
    let mut p = project();
    assert_eq!(p.functions_latest_options().unwrap(), None);
    let row = decompiled(0x10, Some("x"), None);
    p.functions_put(
        "zzz",
        "1.0",
        "c-language",
        std::slice::from_ref(&row),
        RunScope::TopUp,
    )
    .unwrap();
    p.functions_put(
        "aaa",
        "1.0",
        "c-language",
        std::slice::from_ref(&row),
        RunScope::TopUp,
    )
    .unwrap();
    assert_eq!(
        p.functions_latest_options().unwrap().as_deref(),
        Some("aaa")
    );
    p.functions_put("zzz", "1.0", "c-language", &[], RunScope::TopUp)
        .unwrap();
    assert_eq!(
        p.functions_latest_options().unwrap().as_deref(),
        Some("zzz")
    );
}

#[test]
fn an_empty_whole_run_is_the_latest_and_empty() {
    let mut p = project();
    let row = decompiled(0x10, Some("x"), None);
    p.functions_put(
        "old",
        "1.0",
        "c-language",
        std::slice::from_ref(&row),
        RunScope::Whole(&[0x10]),
    )
    .unwrap();
    p.functions_put("new", "1.0", "c-language", &[], RunScope::Whole(&[]))
        .unwrap();
    let latest = p.functions_latest().unwrap().unwrap();
    assert_eq!(latest.options, "new");
    assert_eq!(latest.language, "c-language");
    assert!(latest.functions.is_empty());
}

#[test]
fn a_whole_run_drops_rows_it_did_not_select() {
    let mut p = project();
    let a = decompiled(0x10, Some("a"), None);
    let b = decompiled(0x20, Some("b"), None);
    p.functions_put(
        "k",
        "1.0",
        "c-language",
        &[a.clone(), b],
        RunScope::Whole(&[0x10, 0x20]),
    )
    .unwrap();
    // 0x10 was skipped as already stored; 0x20 is no longer a function.
    p.functions_put("k", "1.0", "c-language", &[], RunScope::Whole(&[0x10]))
        .unwrap();
    assert_eq!(p.functions_list("k").unwrap(), vec![a.clone()]);
    // A narrowed run tops up instead.
    let c = decompiled(0x30, Some("c"), None);
    p.functions_put(
        "k",
        "1.0",
        "c-language",
        std::slice::from_ref(&c),
        RunScope::TopUp,
    )
    .unwrap();
    assert_eq!(p.functions_list("k").unwrap(), vec![a, c]);
}

#[test]
fn addresses_above_i64_max_sort_last() {
    let mut p = project();
    let high = decompiled(0xffff_fe00_0700_7840, Some("k"), None);
    let low = decompiled(0x1000, Some("u"), None);
    p.functions_put(
        "k",
        "1.0",
        "c-language",
        &[high.clone(), low.clone()],
        RunScope::TopUp,
    )
    .unwrap();
    assert_eq!(p.functions_list("k").unwrap(), vec![low, high]);
    assert_eq!(
        p.functions_done("k", "1.0").unwrap(),
        vec![0x1000, 0xffff_fe00_0700_7840]
    );
}

#[test]
fn aliases_round_trip_newlines_and_empty_names() {
    let mut p = project();
    let mut row = decompiled(0x10, Some("x"), None);
    row.aliases = vec!["two\nlines".into(), String::new(), "plain".into()];
    p.functions_put(
        "k",
        "1.0",
        "c-language",
        std::slice::from_ref(&row),
        RunScope::TopUp,
    )
    .unwrap();
    assert_eq!(p.functions_list("k").unwrap(), vec![row]);
}

#[test]
fn a_new_tool_version_purges_stale_cache_rows() {
    let mut p = project();
    p.cache_put("old", "sha", "1.0", "a", None, None).unwrap();
    p.cache_put("new", "sha", "2.0", "b", None, None).unwrap();
    assert_eq!(p.cache_get("old").unwrap(), None);
    assert!(p.cache_get("new").unwrap().is_some());
}

#[test]
fn cache_clear_reports_the_rows_removed() {
    let mut p = project();
    p.cache_put("a", "sha", "1.0", "x", None, None).unwrap();
    p.cache_put("b", "sha", "1.0", "y", None, None).unwrap();
    assert_eq!(p.cache_clear().unwrap(), 2);
    assert_eq!(p.cache_get("a").unwrap(), None);
}

fn deps(inventory: &str, digest: &str) -> CacheDeps {
    CacheDeps {
        closure: "[16]".into(),
        inventory: inventory.into(),
        digest: digest.into(),
    }
}

#[test]
fn a_cache_row_keeps_its_dependency_record_and_shares_inventories() {
    let mut p = project();
    let first = deps("inv1", "d1");
    p.cache_put(
        "a",
        "sha",
        "1.0",
        "x",
        None,
        Some((&first, "[[16,16,4,[\"f\"]]]")),
    )
    .unwrap();
    p.cache_put(
        "b",
        "sha",
        "1.0",
        "y",
        None,
        Some((&deps("inv1", "d2"), "ignored")),
    )
    .unwrap();
    assert_eq!(p.cache_get("a").unwrap().unwrap().deps, Some(first));
    assert_eq!(
        p.cache_inventory("inv1").unwrap().as_deref(),
        Some("[[16,16,4,[\"f\"]]]"),
        "an inventory is written once and shared"
    );
    // Replacing both rows' inventory leaves the first one unreferenced, so it goes.
    for key in ["a", "b"] {
        p.cache_put(
            key,
            "sha",
            "1.0",
            "z",
            None,
            Some((&deps("inv2", "d3"), "[]")),
        )
        .unwrap();
    }
    assert_eq!(p.cache_inventory("inv1").unwrap(), None);
    assert_eq!(p.cache_inventory("inv2").unwrap().as_deref(), Some("[]"));
    p.cache_clear().unwrap();
    assert_eq!(p.cache_inventory("inv2").unwrap(), None);
}

#[test]
fn a_v3_file_migrates_and_drops_its_directive_keyed_cache_rows() {
    let dir = std::env::temp_dir().join(format!("unlace-project-v3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("v3.unlace");
    {
        let conn = Connection::open(&path).unwrap();
        for sql in &schema::MIGRATIONS[..3] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 3).unwrap();
        conn.pragma_update(None, "application_id", schema::APPLICATION_ID)
            .unwrap();
        conn.execute(
            "INSERT INTO decompile_cache (key, sha256, tool_version, text) VALUES ('k', 's', 'v', 't')",
            [],
        )
        .unwrap();
    }
    let p = Project::open(&path).unwrap();
    assert_eq!(p.schema_version().unwrap(), schema::CURRENT_VERSION);
    assert_eq!(p.cache_get("k").unwrap(), None);
    drop(p);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_query_cannot_leave_a_transaction_open() {
    let mut p = project();
    assert!(p.query("BEGIN").is_err());
    p.set("bytes 0x10 cc").unwrap();
    assert_eq!(p.directives().unwrap().len(), 1);
}

#[test]
fn create_claims_its_path_exclusively() {
    let dir = std::env::temp_dir().join(format!("unlace-project-create-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("p.unlace");
    Project::create(&path, &identity(), false).unwrap();
    let again = Project::create(&path, &identity(), false);
    assert!(again.err().unwrap().to_string().contains("exists"));
    Project::create(&path, &identity(), true).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

fn analysis() -> analysis::Analysis {
    use analysis::*;
    Analysis {
        meta: vec![("processor".into(), "x86:LE:64:default".into())],
        segments: vec![Segment {
            start: 0x1000,
            end: 0x2000,
            name: ".text".into(),
            class: "CODE".into(),
            perm: Some("r-x".into()),
            bitness: Some("S64Bits"),
            kind: "Code",
        }],
        functions: vec![
            Function {
                start: 0x1000,
                end: Some(0x1010),
                name: "main".into(),
                dummy_name: false,
            },
            Function {
                start: 0x1010,
                end: None,
                name: "sub_1010".into(),
                dummy_name: true,
            },
        ],
        names: vec![Name {
            ea: 0x1000,
            name: "main".into(),
            is_public: Some(true),
            is_weak: Some(false),
        }],
        imports: vec![Import {
            module: None,
            ea: Some(0x1020),
            name: "puts".into(),
        }],
        exports: vec![Export {
            ea: 0x1000,
            name: "main".into(),
        }],
        strings: vec![StringItem {
            ea: 0x3000,
            len: 6,
            width: 1,
            terminated: true,
            text: "hello".into(),
            encoding: "ascii",
            section: Some(".rodata".into()),
        }],
        xrefs: vec![
            Xref {
                from: 0x1004,
                to: 0x1010,
                kind: "call",
            },
            Xref {
                from: 0x1008,
                to: 0x3000,
                kind: "data",
            },
        ],
    }
}

#[test]
fn analysis_tables_take_the_idb_rs_columns_and_query_alike() {
    let mut p = project();
    p.set("function 0x1000=renamed").unwrap();
    p.analysis_put("opts", "1.0", &analysis()).unwrap();
    // the IDA export's own spelling of the queries
    let (columns, rows) = p
        .query_as(
            "SELECT printf('0x%x', start) AS start, name, dummy_name FROM functions ORDER BY start",
            true,
        )
        .unwrap();
    assert_eq!(columns, ["start", "name", "dummy_name"]);
    assert_eq!(
        serde_json::json!(rows),
        serde_json::json!([["0x1000", "main", 0], ["0x1010", "sub_1010", 1]])
    );
    let (_, rows) = p
        .query_as(
            "SELECT f.name, s.text FROM xrefs x JOIN strings s ON s.ea = x.\"to\"
             JOIN functions f ON x.frm >= f.start AND x.frm < f.end",
            true,
        )
        .unwrap();
    assert_eq!(
        serde_json::json!(rows),
        serde_json::json!([["main", "hello"]])
    );
    let (_, rows) = p
        .query("SELECT type, type_name, is_code, kind FROM xrefs ORDER BY frm")
        .unwrap();
    assert_eq!(
        serde_json::json!(rows),
        serde_json::json!([[17, "call_near", 1, "call"], [1, "offset", 0, "data"]])
    );
    // without --analysis `functions` is still the directive table, and with it main.functions is
    let (_, rows) = p.query("SELECT name FROM functions").unwrap();
    assert_eq!(rows, [vec![serde_json::Value::from("renamed")]]);
    let (_, rows) = p.query_as("SELECT name FROM main.functions", true).unwrap();
    assert_eq!(rows, [vec![serde_json::Value::from("renamed")]]);
    let err = p.query("SELECT start FROM functions").unwrap_err();
    assert!(err.to_string().contains("--analysis"), "{err}");
    // the temporary names do not outlive the query
    assert!(p.query("SELECT start FROM functions").is_err());
}

#[test]
fn an_analysis_store_replaces_the_last_one_and_records_its_run() {
    let mut p = project();
    assert!(!p.analysis_current("opts", "1.0").unwrap());
    p.analysis_put("opts", "1.0", &analysis()).unwrap();
    assert!(p.analysis_current("opts", "1.0").unwrap());
    assert!(!p.analysis_current("opts", "2.0").unwrap());
    assert!(!p.analysis_current("other", "1.0").unwrap());
    let mut smaller = analysis();
    smaller.xrefs.truncate(1);
    smaller.strings.clear();
    p.analysis_put("other", "1.0", &smaller).unwrap();
    let counts: std::collections::BTreeMap<_, _> =
        p.analysis_counts().unwrap().into_iter().collect();
    assert_eq!(counts["xrefs"], 1);
    assert_eq!(counts["strings"], 0);
    assert_eq!(counts["analysis_functions"], 2);
    assert_eq!(counts["heads"], 0);
    let (_, rows) = p
        .query("SELECT value FROM meta WHERE key = 'analysis_options'")
        .unwrap();
    assert_eq!(rows, [vec![serde_json::Value::from("other")]]);
}

#[test]
fn the_pseudocode_view_is_the_latest_runs_text() {
    let mut p = project();
    let row = |address: u64, text: Option<&str>| DecompiledFunction {
        address,
        byte_address: address,
        name: format!("f{address:x}"),
        aliases: Vec::new(),
        size: 4,
        text: text.map(String::from),
        failure: text.is_none().then(|| "boom".to_string()),
    };
    p.functions_put(
        "a",
        "1.0",
        "c-language",
        &[row(0x10, Some("old"))],
        RunScope::TopUp,
    )
    .unwrap();
    p.functions_put(
        "b",
        "1.0",
        "c-language",
        &[row(0x10, Some("new")), row(0x20, None)],
        RunScope::TopUp,
    )
    .unwrap();
    let (_, rows) = p.query("SELECT ea, name, text FROM pseudocode").unwrap();
    assert_eq!(
        serde_json::json!(rows),
        serde_json::json!([[16, "f10", "new"]])
    );
}

#[test]
fn every_table_and_view_is_described() {
    let p = project();
    let (_, rows) = p
        .query(
            "SELECT name FROM sqlite_master WHERE type IN ('table', 'view')
             AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .unwrap();
    for row in rows {
        let name = row[0].as_str().unwrap();
        assert!(
            schema::DESCRIPTION.iter().any(|d| d.0 == name),
            "{name} undescribed"
        );
    }
}

#[test]
fn a_v3_file_migrates_to_the_current_schema_and_keeps_its_rows() {
    let path = std::env::temp_dir().join(format!("unlace-v3-{}.unlace", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let conn = Connection::open(&path).unwrap();
        for (i, sql) in schema::MIGRATIONS[..3].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version) VALUES (?1)",
                params![i as i64 + 1],
            )
            .unwrap();
        }
        conn.pragma_update(None, "user_version", 3).unwrap();
        conn.pragma_update(None, "application_id", schema::APPLICATION_ID)
            .unwrap();
        conn.execute("INSERT INTO binary (id, sha256) VALUES (1, 'abc')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO functions (address, name) VALUES (4096, 'main')",
            [],
        )
        .unwrap();
    }
    let mut p = Project::open(&path).unwrap();
    assert_eq!(p.schema_version().unwrap(), schema::CURRENT_VERSION);
    let (_, rows) = p.query("SELECT name FROM functions").unwrap();
    assert_eq!(rows, [vec![serde_json::Value::from("main")]]);
    let (_, rows) = p
        .query("SELECT version FROM schema_migrations ORDER BY version")
        .unwrap();
    assert_eq!(rows.len(), schema::CURRENT_VERSION as usize);
    p.analysis_put("opts", "1.0", &analysis()).unwrap();
    let (_, rows) = p.query_as("SELECT count(*) FROM functions", true).unwrap();
    assert_eq!(rows, [vec![serde_json::Value::from(2)]]);
    drop(p);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}
