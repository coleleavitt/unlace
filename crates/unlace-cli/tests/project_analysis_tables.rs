//! `project analyze` stores the analysis in the tables `idb export-sqlite` writes, and the
//! rows are what `unlace functions`, `xrefs` and `strings` print for the same binary.
use crate::common;

use std::path::{Path, PathBuf};
use std::process::Command;

fn unlace() -> Command {
    let mut cmd = Command::new(
        unlace_base::env::var_os("UNLACE_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_unlace").into()),
    );
    cmd.env("UNLACE_SPECS", common::repo_root().join("specs"));
    cmd
}

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn analyzed(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "unlace-analysis-tables-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("fauxware");
    std::fs::copy(common::fixture("fauxware"), &binary).unwrap();
    let out = unlace()
        .args(["project", "analyze"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    (binary, dir.join("fauxware.unlace"))
}

/// One query's rows as tab-separated lines, without the header.
fn query(project: &Path, sql: &str, analysis: bool) -> Vec<String> {
    let mut cmd = unlace();
    cmd.args(["project", "query"]).arg(project).arg(sql);
    if analysis {
        cmd.arg("--analysis");
    }
    run(&mut cmd).lines().skip(1).map(String::from).collect()
}

fn sorted(mut lines: Vec<String>) -> Vec<String> {
    lines.sort();
    lines
}

#[test]
fn analyze_stores_what_functions_xrefs_and_strings_print() {
    let (binary, project) = analyzed("same");

    let listed: Vec<String> = run(unlace().arg("functions").arg(&binary))
        .lines()
        .map(|l| l.split('\t').take(2).collect::<Vec<_>>().join("\t"))
        .collect();
    let stored = query(
        &project,
        "SELECT printf('0x%x', start), name FROM functions ORDER BY start",
        true,
    );
    assert!(listed.len() > 10, "{listed:?}");
    assert_eq!(listed, stored);

    for target in ["authenticate", "puts", "main"] {
        let printed: Vec<String> = run(unlace().arg("xrefs").arg(&binary).args(["--to", target]))
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| l.split('\t').take(2).collect::<Vec<_>>().join("\t"))
            .collect();
        let stored = query(
            &project,
            &format!(
                "SELECT printf('0x%x', x.frm), x.kind FROM xrefs x
                 JOIN functions f ON f.start = x.\"to\" WHERE f.name = '{target}'"
            ),
            true,
        );
        assert!(!printed.is_empty(), "{target}");
        assert_eq!(sorted(printed), sorted(stored), "--to {target}");
    }

    let printed: Vec<String> = run(unlace().arg("xrefs").arg(&binary).args(["--from", "main"]))
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let cells: Vec<&str> = l.split('\t').collect();
            format!("{}\t{}\t{}", cells[0], cells[1], cells[3])
        })
        .collect();
    let stored = query(
        &project,
        "SELECT printf('0x%x', x.\"to\"), x.kind, printf('@0x%x', x.frm)
         FROM xrefs x JOIN functions f ON x.frm >= f.start AND x.frm < f.end
         WHERE f.name = 'main'
           AND NOT (x.kind = 'jump' AND x.\"to\" >= f.start AND x.\"to\" < f.end)",
        true,
    );
    assert_eq!(sorted(printed), sorted(stored), "--from main");

    let printed: Vec<String> = run(unlace().arg("strings").arg(&binary))
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let cells: Vec<&str> = l.split('\t').collect();
            format!("{}\t{}\t{}", cells[0], cells[3], cells[cells.len() - 1])
        })
        .collect();
    let stored = query(
        &project,
        "SELECT printf('0x%x', ea), section, text FROM strings WHERE encoding = 'ascii' ORDER BY ea",
        false,
    );
    assert!(
        printed.iter().any(|l| l.ends_with("SOSNEAKY")),
        "{printed:?}"
    );
    assert_eq!(printed, stored);
}

#[test]
fn analysis_tables_carry_the_idb_rs_columns() {
    let (_, project) = analyzed("columns");
    let columns = |table: &str| -> Vec<String> {
        query(
            &project,
            &format!("SELECT name FROM pragma_table_info('{table}') ORDER BY cid"),
            false,
        )
    };
    let idb_rs: &[(&str, &[&str])] = &[
        ("meta", &["key", "value"]),
        (
            "segments",
            &[
                "start", "end", "name", "class", "perm", "bitness", "type", "align", "comb",
                "selector", "flags", "orgbase", "color",
            ],
        ),
        (
            "analysis_functions",
            &[
                "start",
                "end",
                "name",
                "dummy_name",
                "flags",
                "flags_text",
                "frame",
                "frsize",
                "frregs",
                "argsize",
                "fpd",
                "tailqty",
                "pntqty",
                "regvarqty",
                "llabelqty",
                "color",
                "prototype",
            ],
        ),
        ("function_chunks", &["start", "end", "owner", "flags"]),
        ("names", &["ea", "name", "aflags", "is_public", "is_weak"]),
        ("analysis_comments", &["ea", "kind", "line", "text"]),
        ("imports", &["module", "ea", "name", "ordinal"]),
        ("exports", &["ea", "name", "forwarded", "prototype"]),
        ("heads", &["ea", "size", "flags", "kind", "data_type"]),
        ("strings", &["ea", "len", "width", "layout", "text"]),
        (
            "xrefs",
            &["frm", "to", "type", "type_name", "is_code", "user"],
        ),
        ("pseudocode", &["ea", "name", "text"]),
    ];
    for (table, want) in idb_rs {
        let have = columns(table);
        assert_eq!(&have[..want.len()], *want, "{table}");
    }
    let imports = query(
        &project,
        "SELECT name, printf('0x%x', ea) FROM imports WHERE name = 'puts'",
        false,
    );
    assert_eq!(imports, ["puts\t0x400510"]);
    let segment = query(
        &project,
        "SELECT class, perm FROM segments WHERE name = '.text'",
        false,
    );
    assert_eq!(segment, ["CODE\tr-x"]);
    let code = query(
        &project,
        "SELECT count(*) FROM pseudocode WHERE name = 'main' AND text LIKE '%authenticate%'",
        false,
    );
    assert_eq!(code, ["1"]);
}

/// A warm rerun keeps the stored analysis; `--refresh` writes it again.
#[test]
fn a_warm_analyze_keeps_the_stored_analysis() {
    let (binary, project) = analyzed("warm");
    let stamp = || {
        query(
            &project,
            "SELECT value FROM meta WHERE key = 'analyzed_at'",
            false,
        )
    };
    let before = stamp();
    let again = unlace()
        .args(["project", "analyze"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(again.status.success(), "{again:?}");
    assert!(
        !String::from_utf8_lossy(&again.stderr).contains("stored the analysis"),
        "{again:?}"
    );
    assert_eq!(before, stamp());
    let refreshed = unlace()
        .args(["project", "analyze"])
        .arg(&binary)
        .arg("--refresh")
        .output()
        .unwrap();
    assert!(refreshed.status.success(), "{refreshed:?}");
    assert!(
        String::from_utf8_lossy(&refreshed.stderr).contains("stored the analysis"),
        "{refreshed:?}"
    );
}

#[test]
fn no_tables_stores_only_the_functions() {
    let dir = std::env::temp_dir().join(format!(
        "unlace-analysis-tables-{}-notables",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("fauxware");
    std::fs::copy(common::fixture("fauxware"), &binary).unwrap();
    let out = unlace()
        .args(["project", "analyze"])
        .arg(&binary)
        .arg("--no-tables")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let project = dir.join("fauxware.unlace");
    let counts = query(
        &project,
        "SELECT (SELECT count(*) FROM meta), (SELECT count(*) FROM xrefs),
                (SELECT count(*) FROM pseudocode) > 0",
        false,
    );
    assert_eq!(counts, ["0\t0\t1"]);
}
