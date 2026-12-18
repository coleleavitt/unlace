//! `project analyze` stores every function in the project file and `project export --c`
//! writes them back out; the old `decompile-all` entry is gone.
use crate::common;

use std::process::Command;

fn unlace() -> Command {
    Command::new(
        unlace_base::env::var_os("UNLACE_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_unlace").into()),
    )
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("unlace-export-c-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn export_c_fails_on_an_empty_project() {
    let dir = scratch("empty");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let init = unlace()
        .args(["project", "init"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let out = unlace()
        .args(["project", "export"])
        .arg(dir.join("t.o.unlace"))
        .arg("--c")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no decompiled functions stored"),
        "{out:?}"
    );
}

#[test]
fn export_c_writes_what_analyze_stored() {
    let dir = scratch("full");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let project = dir.join("t.o.unlace");
    let run = unlace()
        .args(["project", "analyze"])
        .arg(&binary)
        .arg("--sleighpath")
        .arg(common::repo_root().join("specs"))
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    assert!(
        project.exists(),
        "analyze creates the project beside the binary"
    );
    let c = dir.join("out.c");
    let export = unlace()
        .args(["project", "export"])
        .arg(&project)
        .arg("--c")
        .arg("-o")
        .arg(&c)
        .output()
        .unwrap();
    assert!(export.status.success(), "{export:?}");
    let text = std::fs::read_to_string(&c).unwrap();
    assert!(text.contains("// Function: self_loop @ 0x"), "{text}");
    assert!(!text.contains("(error:"), "{text}");
    assert!(
        text.contains("self_loop("),
        "the C body is exported: {text}"
    );
}

/// A rerun must not decompile what the file already holds, and must not lose it either.
#[test]
fn analyze_skips_functions_already_stored() {
    let dir = scratch("incremental");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let project = dir.join("t.o.unlace");
    let analyze = || {
        unlace()
            .args(["project", "analyze"])
            .arg(&binary)
            .arg("--sleighpath")
            .arg(common::repo_root().join("specs"))
            .output()
            .unwrap()
    };
    let first = analyze();
    assert!(first.status.success(), "{first:?}");
    let stored = |dir: &std::path::Path| -> String {
        let out = unlace()
            .args(["project", "export"])
            .arg(dir.join("t.o.unlace"))
            .arg("--c")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let before = stored(&dir);

    let second = analyze();
    assert!(second.status.success(), "{second:?}");
    let note = String::from_utf8_lossy(&second.stderr);
    assert!(
        note.contains("already stored"),
        "a warm rerun must skip what is stored: {note}"
    );
    assert_eq!(before, stored(&dir), "a skipped rerun must keep the rows");

    let refreshed = unlace()
        .args(["project", "analyze"])
        .arg(&binary)
        .arg("--refresh")
        .arg("--sleighpath")
        .arg(common::repo_root().join("specs"))
        .output()
        .unwrap();
    assert!(refreshed.status.success(), "{refreshed:?}");
    assert!(
        !String::from_utf8_lossy(&refreshed.stderr).contains("already stored"),
        "--refresh decompiles every selected function"
    );
    assert_eq!(before, stored(&dir), "--refresh reproduces the same text");
    assert!(project.exists());
}

#[test]
fn export_c_selects_one_stored_function() {
    let dir = scratch("select");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let project = dir.join("t.o.unlace");
    let run = unlace()
        .args(["project", "analyze"])
        .arg(&binary)
        .arg("--sleighpath")
        .arg(common::repo_root().join("specs"))
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let one = unlace()
        .args(["project", "export"])
        .arg(&project)
        .args(["--c", "--function", "self_loop"])
        .output()
        .unwrap();
    assert!(one.status.success(), "{one:?}");
    let text = String::from_utf8_lossy(&one.stdout);
    assert!(text.contains("// Function: self_loop @ 0x"), "{text}");
    assert!(!text.contains("(error:"), "{text}");
    assert_eq!(text.matches("// Function:").count(), 1, "{text}");

    let missing = unlace()
        .args(["project", "export"])
        .arg(&project)
        .args(["--c", "--function", "no_such_function"])
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("matches \"no_such_function\""),
        "{missing:?}"
    );
}

#[test]
fn decompile_all_is_no_longer_a_command() {
    let out = unlace().arg("decompile-all").output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("project analyze"), "{stderr}");
}

/// A warm `--json` run still prints the whole document, not just what was missing.
#[test]
fn analyze_json_prints_every_function_on_a_warm_project() {
    let dir = scratch("json");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let analyze = |json: bool| {
        let mut cmd = unlace();
        cmd.args(["project", "analyze"]).arg(&binary);
        if json {
            cmd.arg("--json");
        }
        cmd.arg("--sleighpath")
            .arg(common::repo_root().join("specs"))
            .output()
            .unwrap()
    };
    let first = analyze(false);
    assert!(first.status.success(), "{first:?}");
    let warm = analyze(true);
    assert!(warm.status.success(), "{warm:?}");
    let doc: serde_json::Value = serde_json::from_slice(&warm.stdout).expect("a JSON document");
    let printed = doc["functions"].as_array().map_or(0, Vec::len);
    let rows = unlace()
        .args(["project", "query"])
        .arg(dir.join("t.o.unlace"))
        .arg("select count(*) as n from decompiled")
        .arg("--json")
        .output()
        .unwrap();
    let rows: serde_json::Value = serde_json::from_slice(&rows.stdout).unwrap();
    let stored = rows["rows"][0]["n"].as_u64().unwrap() as usize;
    assert!(printed > 0);
    assert_eq!(printed, stored, "--json covers every stored function");
}

/// `--no-cache` neither reads nor writes the project's decompile cache.
#[test]
fn decompile_no_cache_leaves_the_cache_empty() {
    let dir = scratch("nocache");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let init = unlace()
        .args(["project", "init"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let cached = |no_cache: bool| {
        let mut cmd = unlace();
        cmd.arg("decompile").arg(&binary).arg("self_loop");
        if no_cache {
            cmd.arg("--no-cache");
        }
        let out = cmd
            .arg("--sleighpath")
            .arg(common::repo_root().join("specs"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let rows = unlace()
            .args(["project", "query"])
            .arg(dir.join("t.o.unlace"))
            .arg("select count(*) as n from decompile_cache")
            .arg("--json")
            .output()
            .unwrap();
        let rows: serde_json::Value = serde_json::from_slice(&rows.stdout).unwrap();
        rows["rows"][0]["n"].as_u64().unwrap()
    };
    assert_eq!(cached(true), 0, "--no-cache must not write");
    assert_eq!(cached(false), 1, "a plain run stores its output");
}

#[test]
fn export_function_requires_c() {
    let dir = scratch("needc");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let init = unlace()
        .args(["project", "init"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let out = unlace()
        .args(["project", "export"])
        .arg(dir.join("t.o.unlace"))
        .args(["--function", "self_loop"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("add --c"),
        "{out:?}"
    );
}

#[test]
fn analyze_help_prints_usage() {
    let out = unlace()
        .args(["project", "analyze", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("project analyze"),
        "{out:?}"
    );
}

/// The default project beside the binary holds the cache but applies no directives, so
/// editing it keeps the cached result.
#[test]
fn decompile_cache_survives_an_edit_of_the_default_project() {
    let dir = scratch("cachekey");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let project = dir.join("t.o.unlace");
    assert!(
        unlace()
            .args(["project", "init"])
            .arg(&binary)
            .output()
            .unwrap()
            .status
            .success()
    );
    let decompile = || {
        let out = unlace()
            .arg("decompile")
            .arg(&binary)
            .arg("self_loop")
            .arg("--sleighpath")
            .arg(common::repo_root().join("specs"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let rows = || {
        let out = unlace()
            .args(["project", "query"])
            .arg(&project)
            .arg("select count(*) as n from decompile_cache")
            .arg("--json")
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v["rows"][0]["n"].as_u64().unwrap()
    };
    decompile();
    decompile();
    assert_eq!(rows(), 1, "a repeat hits the same key");
    let set = unlace()
        .args(["project", "set"])
        .arg(&project)
        .arg("prototype self_loop int self_loop(int n)")
        .output()
        .unwrap();
    assert!(set.status.success(), "{set:?}");
    decompile();
    assert_eq!(rows(), 1, "the edit is not applied, so the row stands");
}

/// `export --c` refuses a run whose text is not C.
#[test]
fn export_c_refuses_a_non_c_run() {
    let dir = scratch("rust");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let run = unlace()
        .args(["project", "analyze"])
        .arg(&binary)
        .args(["--language", "rust"])
        .arg("--sleighpath")
        .arg(common::repo_root().join("specs"))
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let out = unlace()
        .args(["project", "export"])
        .arg(dir.join("t.o.unlace"))
        .arg("--c")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not C"),
        "{out:?}"
    );
}

/// A project file beside the binary routes `decompile` through the in-process cache path;
/// that route must not seed function discovery before the by-name lookup (the seed
/// truncates `__do_global_ctors_aux` on PPC64).
#[test]
fn a_project_file_does_not_change_a_by_name_decompile() {
    let dir = scratch("ppc64");
    let binary = dir.join("p");
    std::fs::copy(common::fixture("plt_ppc64le"), &binary).unwrap();
    let decompile = || {
        let out = unlace()
            .arg("decompile")
            .arg(&binary)
            .args(["__do_global_ctors_aux", "--mode", "reliable"])
            .arg("--sleighpath")
            .arg(common::repo_root().join("specs"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let without = decompile();
    assert!(
        unlace()
            .args(["project", "init"])
            .arg(&binary)
            .output()
            .unwrap()
            .status
            .success()
    );
    let with = decompile();
    assert!(with.contains("while ("), "{with}");
    assert_eq!(without, with);
}
