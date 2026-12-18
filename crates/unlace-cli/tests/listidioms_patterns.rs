//! `[[pattern]]` rule files and the `listidioms` pack: rewrites that span
//! several ops joined by their data flow.
use crate::common;
use std::collections::BTreeMap;

/// Each function's C, decompiled with `args` added.
fn functions(args: &[&str]) -> BTreeMap<String, String> {
    let path = common::fixture("listidioms_x86_64");
    let mut all = vec!["decomp_all", path.as_str(), "--json"];
    all.extend_from_slice(args);
    let (output, error, status) = common::run_unlace(&all);
    assert_eq!(status, 0, "{error}");
    let document: serde_json::Value = serde_json::from_str(&output).unwrap();
    document["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["name"].as_str().unwrap().to_string(),
                f["code"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

const HELPERS: [&str; 4] = [
    "INIT_LIST_HEAD(",
    "__list_del_entry(",
    "list_add(",
    "list_add_tail(",
];

#[test]
fn list_operations_print_as_the_calls_the_source_wrote() {
    let on = functions(&["--option", "listidioms", "on"]);
    let off = functions(&["--option", "listidioms", "off"]);
    for (function, call) in [
        ("init_head", "INIT_LIST_HEAD("),
        ("del_entry", "__list_del_entry("),
        ("add_tail", "list_add_tail("),
        ("add_head", "list_add("),
    ] {
        let code = &on[function];
        assert!(code.contains(call), "{function}:\n{code}");
        assert!(!code.contains(" = "), "{function} keeps a store:\n{code}");
        let plain = &off[function];
        assert!(
            HELPERS.iter().all(|helper| !plain.contains(helper)),
            "{function} with the option off:\n{plain}"
        );
    }
    // A call between the stores may read the list: nothing is replaced.
    let logged = &on["add_logged"];
    assert!(
        HELPERS.iter().all(|helper| !logged.contains(helper)),
        "{logged}"
    );
}

#[test]
fn a_pattern_file_rewrites_ops_joined_by_their_data_flow() {
    let root = tempfile::tempdir().unwrap();
    let rules = root.path().join("patterns.toml");
    std::fs::write(
        &rules,
        r#"
[[pattern]]
name = "pairswap"
group = "analysis"
ops = [
    "a = LOAD(OFFSET(p:8, 0))",
    "b = LOAD(OFFSET(p, 8))",
    "STORE(OFFSET(p, 0), b)",
    "STORE(OFFSET(p, 8), a)",
]
replace = ["call exchange_pair(p)"]

[[pattern]]
name = "orandsum"
group = "analysis"
ops = ["l = INT_OR(x, y)", "r = INT_AND(x, y)", "s = INT_ADD(l, r)"]
where = ["distinct(x, y)"]
replace = ["s = INT_ADD(x, y)"]
"#,
    )
    .unwrap();
    let rules = rules.to_str().unwrap();
    let plain = functions(&["--functions", "swap_pair,mix"]);
    let rewritten = functions(&["--functions", "swap_pair,mix", "--rules", rules]);
    assert!(
        !plain["swap_pair"].contains("exchange_pair("),
        "{}",
        plain["swap_pair"]
    );
    assert!(
        rewritten["swap_pair"].contains("exchange_pair("),
        "{}",
        rewritten["swap_pair"]
    );
    assert!(plain["mix"].contains('|'), "{}", plain["mix"]);
    assert!(!rewritten["mix"].contains('|'), "{}", rewritten["mix"]);
    assert!(!rewritten["mix"].contains('&'), "{}", rewritten["mix"]);
}

#[test]
fn a_refused_pattern_names_its_file_line_and_key() {
    let root = tempfile::tempdir().unwrap();
    let rules = root.path().join("bad.toml");
    std::fs::write(
        &rules,
        "[[pattern]]\nname = \"bad\"\ngroup = \"analysis\"\nops = [\"STORE(p, v)\"]\nreplace = [\"call f(q)\"]\n",
    )
    .unwrap();
    let path = common::fixture("listidioms_x86_64");
    let (_, error, status) = common::run_unlace(&[
        "decomp_all",
        path.as_str(),
        "--rules",
        rules.to_str().unwrap(),
    ]);
    assert_eq!(status, 2, "{error}");
    assert!(
        error.contains("bad.toml:5: rule \"bad\": replace: unbound capture `q`"),
        "{error}"
    );
}
