//! Declared callee cleanup keeps subsequent stack loads at their original addresses,
//! and a `__cdecl` callee declared without naming its convention is not credited
//! with popping its own arguments.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use crate::common;
use std::process::{Command, Output};

fn checked(command: &mut Command) -> Output {
    let output = command.output().expect("start fixture command");
    assert!(
        output.status.success(),
        "{command:?}: {:?}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn declared_callee_pop_preserves_stack_addresses() {
    if !Command::new("clang")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
    {
        eprintln!("Clang unavailable; skipping cross-target fixture");
        return;
    }
    let root = common::scratch_file("declared-callee-pop", "dir");
    std::fs::create_dir_all(&root).unwrap();
    for (name, contents) in [
        (
            "sample.s",
            include_str!("fixtures/declared_callee_pop/sample.s"),
        ),
        (
            "support.c",
            include_str!("fixtures/declared_callee_pop/support.c"),
        ),
    ] {
        std::fs::write(root.join(name), contents).unwrap();
    }
    let image = root.join("sample.so");
    checked(
        Command::new("clang")
            .current_dir(&root)
            .args([
                "--target=i386-linux-gnu",
                "-shared",
                "-nostdlib",
                "-fPIC",
                "-Wl,-Bsymbolic-functions",
                "-DREFERENCE",
                "sample.s",
                "support.c",
                "-o",
            ])
            .arg(&image),
    );
    let specs = common::repo_root().join("specs");
    for (variant, observe) in [
        (
            "named",
            "prototype observe void __cdecl observe(float a,float b)",
        ),
        ("unnamed", "prototype observe void observe(float a,float b)"),
    ] {
        let (_, error, status) = common::run_unlace(&[
            "decompile-all",
            image.to_str().unwrap(),
            "--functions",
            "sample",
            "--sleighpath",
            specs.to_str().unwrap(),
            "--target",
            "x86:LE:32:default:windows",
            "--option",
            "stackviews",
            "on",
            "--assert",
            "typedef struct pair {float real;float imaginary;} pair;",
            "--assert",
            "prototype sample float __cdecl sample(float a,float b)",
            "--assert",
            observe,
            "--assert",
            "prototype fill void __stdcall fill(pair *output)",
            "--assert-strict",
        ]);
        assert_eq!(status, 0, "{variant}: {error}");
    }
    std::fs::remove_dir_all(root).unwrap();
}
