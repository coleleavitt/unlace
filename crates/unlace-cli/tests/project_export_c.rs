//! `project export --c` writes every function stored by `decompile-all --project`.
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
fn export_c_writes_what_decompile_all_stored() {
    let dir = scratch("full");
    let binary = dir.join("t.o");
    std::fs::copy(common::fixture("switch_self_loop_gcc_x86_64.o"), &binary).unwrap();
    let project = dir.join("t.o.unlace");
    let init = unlace()
        .args(["project", "init"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let run = unlace()
        .arg("decompile-all")
        .arg(&binary)
        .arg("--project")
        .arg(&project)
        .arg("--sleighpath")
        .arg(common::repo_root().join("specs"))
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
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
    assert!(text.contains("// Function: self_loop"), "{text}");
}
