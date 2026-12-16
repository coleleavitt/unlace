//! `decomp_all --header FILE`: the recompile header the printed bodies compile against.

use super::*;

/// A narrowed run's bodies name a synthesized record, globals by address and each
/// other; `--header` declares all three, so the bodies compile with it and without
/// any other declaration. The semantic suite (`tools/semantic`) builds every function
/// under test this way, and lost these declarations when the project export was
/// removed: 27 of its x86_64-gcc rows stopped compiling.
#[test]
fn header_declares_what_the_narrowed_bodies_name() {
    let bin = repo_root().join("crates/unlace-analysis/tests/fixtures/globalref_x86_64");
    let header = common::scratch_file("recompileheader", "h");
    let sp = specs();
    let (bodies, stderr, ok) = run_unlace(&[
        "decomp_all",
        bin.to_str().unwrap(),
        "--sleighpath",
        &sp,
        "--functions",
        "put,w_struct,sum,w_range",
        "--option",
        "protoorder",
        "cycles",
        "--header",
        header.to_str().unwrap(),
    ]);
    assert!(ok, "decomp_all --header failed: {stderr}");
    let text = std::fs::read_to_string(&header).expect("--header wrote no file");
    for want in [
        "struct struct_0 {",
        "extern struct_0 dat_30004070;",
        "extern int dat_30002020;",
        "long put(struct_0 *a0);",
        "long sum(int *a0,int *a1);",
    ] {
        assert!(text.contains(want), "header lacks `{want}`:\n{text}");
    }
    assert!(
        bodies.contains("return put(&dat_30004070) + 1;") && !bodies.contains("struct struct_0 {"),
        "the bodies should name the header's record without defining it:\n{bodies}"
    );

    if process::optional_output(Command::new("cc").arg("--version")).is_none() {
        eprintln!("recompileheader: no `cc`, header contents checked only");
        return;
    }
    let src = common::scratch_file("recompileheader", "c");
    std::fs::write(
        &src,
        format!("#include \"{}\"\n{bodies}", header.to_str().unwrap()),
    )
    .unwrap();
    let cc = Command::new("cc")
        .args([
            "-std=c11",
            "-fsyntax-only",
            "-Werror=implicit-function-declaration",
        ])
        .arg(&src)
        .output()
        .expect("spawn cc");
    assert!(
        cc.status.success(),
        "the bodies do not compile against their header:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
}

/// The type block comes from the decompiling process, which a `--jobs` worker is not.
#[test]
fn header_is_refused_with_a_worker_pool() {
    let header = common::scratch_file("recompileheader-jobs", "h");
    let (_, stderr, ok) = run_unlace(&[
        "decomp_all",
        &fauxware(),
        "--jobs",
        "2",
        "--header",
        header.to_str().unwrap(),
    ]);
    assert!(
        !ok && stderr.contains("--header needs a serial run"),
        "{stderr}"
    );
    assert!(!header.exists());
}

/// A header path that is the input binary, by any name, is refused before anything is
/// written, so the binary survives.
#[test]
fn header_never_overwrites_the_input_binary() {
    let fixture = repo_root().join("crates/unlace-analysis/tests/fixtures/globalref_x86_64");
    let bin = common::scratch_file("recompileheader-input", "elf");
    std::fs::copy(&fixture, &bin).unwrap();
    let original = std::fs::read(&bin).unwrap();
    let link = common::scratch_file("recompileheader-link", "h");
    std::fs::hard_link(&bin, &link).unwrap();
    let sp = specs();
    for header in [&bin, &link] {
        let (_, stderr, ok) = run_unlace(&[
            "decomp_all",
            bin.to_str().unwrap(),
            "--sleighpath",
            &sp,
            "--functions",
            "put",
            "--header",
            header.to_str().unwrap(),
        ]);
        assert!(!ok && stderr.contains("is the input binary"), "{stderr}");
        assert_eq!(
            std::fs::read(&bin).unwrap(),
            original,
            "--header overwrote the input"
        );
    }
}
