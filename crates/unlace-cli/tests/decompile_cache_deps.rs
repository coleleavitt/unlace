//! The decompile cache keeps a function's result across a project edit it cannot depend on,
//! and a reused result is the text a fresh decompile prints (`docs/project.md`, "The
//! decompile cache").
use crate::common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn unlace() -> Command {
    Command::new(
        unlace_base::env::var_os("UNLACE_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_unlace").into()),
    )
}

fn scratch(name: &str, fixture: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("unlace-cachedeps-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("bin");
    std::fs::copy(common::fixture(fixture), &binary).unwrap();
    let init = unlace()
        .args(["project", "init"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    (dir.join("bin.unlace"), binary)
}

fn set(project: &Path, directive: &str) {
    let out = unlace()
        .args(["project", "set"])
        .arg(project)
        .arg(directive)
        .output()
        .unwrap();
    assert!(out.status.success(), "{directive}: {out:?}");
}

fn functions(binary: &Path) -> Vec<(String, String)> {
    let out = unlace().arg("functions").arg(binary).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut cols = line.split('\t');
            Some((cols.next()?.to_string(), cols.next()?.to_string()))
        })
        .collect()
}

/// `decompile --project P --verify-cache` of `function` by address.
fn verify(project: &Path, binary: &Path, address: &str) -> Output {
    unlace()
        .arg("decompile")
        .arg(binary)
        .arg(address)
        .arg("--project")
        .arg(project)
        .arg("--verify-cache")
        .arg("--sleighpath")
        .arg(common::repo_root().join("specs"))
        .output()
        .unwrap()
}

#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Hit,
    Miss,
    Failed,
}

/// Verify one function: a reused result must equal a fresh decompile byte for byte.
fn check(project: &Path, binary: &Path, address: &str, step: &str) -> Seen {
    let out = verify(project, binary, address);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("differs from a fresh decompile"),
        "{step}: {address}: a reused result is not what a fresh decompile prints\n{stderr}"
    );
    if stderr.contains("cache hit, identical") {
        assert!(out.status.success(), "{step}: {address}: {out:?}");
        Seen::Hit
    } else if out.status.success() {
        assert!(stderr.contains("cache miss"), "{step}: {address}: {stderr}");
        Seen::Miss
    } else {
        Seen::Failed
    }
}

fn address_of(listing: &[(String, String)], name: &str) -> String {
    listing
        .iter()
        .find(|(_, n)| n == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .0
        .clone()
}

/// Renaming `rejected` reaches `main`, which calls it, and not `authenticate`, which does
/// not: only `main` is decompiled again.
#[test]
fn a_rename_redoes_its_callers_and_keeps_the_rest() {
    let (project, binary) = scratch("rename", "fauxware");
    let listing = functions(&binary);
    let main = address_of(&listing, "main");
    let authenticate = address_of(&listing, "authenticate");
    let rejected = address_of(&listing, "rejected");
    for f in [&main, &authenticate] {
        assert_eq!(check(&project, &binary, f, "cold"), Seen::Miss);
        assert_eq!(check(&project, &binary, f, "warm"), Seen::Hit);
    }
    set(&project, &format!("function {rejected}=deny_access"));
    assert_eq!(check(&project, &binary, &main, "rename"), Seen::Miss);
    assert_eq!(
        check(&project, &binary, &authenticate, "rename"),
        Seen::Hit,
        "authenticate never reaches rejected"
    );
    let out = verify(&project, &binary, &main);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("deny_access"),
        "{out:?}"
    );
}

/// A project that is only beside the binary applies no directives, so editing it keeps
/// every cached result.
#[test]
fn an_unapplied_project_edit_keeps_the_cache() {
    let (project, binary) = scratch("beside", "fauxware");
    let main = address_of(&functions(&binary), "main");
    let plain = || {
        unlace()
            .arg("decompile")
            .arg(&binary)
            .arg(&main)
            .arg("--sleighpath")
            .arg(common::repo_root().join("specs"))
            .output()
            .unwrap()
    };
    let cold = plain();
    assert!(cold.status.success(), "{cold:?}");
    set(&project, "prototype main int main(int argc,char **argv)");
    let out = unlace()
        .arg("decompile")
        .arg(&binary)
        .arg(&main)
        .arg("--verify-cache")
        .arg("--sleighpath")
        .arg(common::repo_root().join("specs"))
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("cache hit, identical"),
        "{out:?}"
    );
    assert_eq!(out.stdout, cold.stdout);
}

/// `--verify-cache` fails when the stored text is not what a fresh decompile prints.
#[test]
fn verify_cache_catches_a_wrong_row() {
    let (project, binary) = scratch("tamper", "fauxware");
    let main = address_of(&functions(&binary), "main");
    assert_eq!(check(&project, &binary, &main, "cold"), Seen::Miss);
    {
        let mut p = unlace_project::Project::open(&project).unwrap();
        let (_, rows) = p.query("SELECT key FROM decompile_cache").unwrap();
        let key = rows[0][0].as_str().unwrap().to_string();
        let row = p.cache_get(&key).unwrap().unwrap();
        let deps = row.deps.unwrap();
        let entries = p.cache_inventory(&deps.inventory).unwrap().unwrap();
        let sha = p.binary().unwrap().sha256;
        let (_, tool) = p.query("SELECT tool_version FROM decompile_cache").unwrap();
        let tool = tool[0][0].as_str().unwrap().to_string();
        p.cache_put(
            &key,
            &sha,
            &tool,
            &format!("{}// stale\n", row.text),
            None,
            Some((&deps, &entries)),
        )
        .unwrap();
    }
    let out = verify(&project, &binary, &main);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("differs from a fresh decompile"),
        "{out:?}"
    );
}

/// After every edit of a series, each function served from the cache prints exactly what
/// a fresh decompile prints, and the edits that cannot reach a function keep its row.
fn equivalence_over_edits(fixture: &str, pick: impl Fn(usize) -> bool) {
    let (project, binary) = scratch(fixture, fixture);
    let listing = functions(&binary);
    let chosen: Vec<&(String, String)> = listing
        .iter()
        .enumerate()
        .filter(|(i, (_, n))| pick(*i) || n == "main")
        .map(|(_, f)| f)
        .collect();
    for (address, _) in &chosen {
        check(&project, &binary, address, "cold");
    }
    let (anchor_address, anchor) = chosen
        .iter()
        .find(|(_, n)| n == "main")
        .copied()
        .unwrap_or(chosen[0]);
    let anchor_text =
        String::from_utf8_lossy(&verify(&project, &binary, anchor_address).stdout).into_owned();
    let local = anchor_text
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .find(|w| w.len() > 1 && w.starts_with('v') && w[1..].bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or("v1")
        .to_string();
    let last = &listing[listing.len() - 1];
    let middle = &listing[listing.len() / 2];
    let edits = [
        format!("name {anchor}::{local} renamed_local"),
        format!("function {}=renamed_far", last.0),
        format!("function {}=renamed_mid", middle.0),
        format!("comment {anchor}::{anchor_address} a note"),
        format!("prototype {} int renamed_mid(int a,char *b)", middle.0),
        format!("noreturn {}", last.0),
        "typedef struct cachedeps_probe { int a; };".to_string(),
    ];
    let mut hits = 0;
    for edit in &edits {
        set(&project, edit);
        for (address, _) in &chosen {
            if check(&project, &binary, address, edit) == Seen::Hit {
                hits += 1;
            }
        }
    }
    assert!(hits > 0, "no edit of the series kept any result");
}

#[test]
fn reused_results_equal_fresh_decompiles_on_fauxware() {
    equivalence_over_edits("fauxware", |_| true);
}

#[test]
fn reused_results_equal_fresh_decompiles_on_a_mid_size_pie() {
    equivalence_over_edits("regglobal_fmt_x86_64", |i| i % 16 == 0);
}
