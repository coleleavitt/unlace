//! A stripped clang -O1 PIE's globals reach the project header once, at one
//! type: a `.rodata` float literal a loop starts from is only read (never the
//! loop's variable), libc's `stderr` read through its GOT slot is declared,
//! a 64-bit global read through a 32-bit truncation is the 64-bit object
//! under a cast, and a list head read only through a cast is declared at the
//! pointer it is stored as. The source is `fixtures/project_read_only_globals.c`.
use crate::common;
use common::process;
use std::process::Command;

const SOURCE: &str = include_str!("fixtures/project_read_only_globals.c");

/// The printed body of `name` in the project's C file.
fn body<'a>(code: &'a str, name: &str) -> &'a str {
    let start = code
        .find(&format!(" {name}("))
        .unwrap_or_else(|| panic!("{name} missing:\n{code}"));
    let rest = &code[start..];
    let end = rest.find("\n}\n").map_or(rest.len(), |e| e + 3);
    &rest[..end]
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn read_only_imported_and_truncated_globals_declare_and_compile() {
    if process::optional_output(Command::new("clang").arg("--version")).is_none()
        || process::optional_output(Command::new("strip").arg("--version")).is_none()
    {
        return;
    }
    let source = common::scratch_file("project-read-only-globals", "c");
    let unstripped = source.with_extension("full");
    let binary = source.with_extension("bin");
    std::fs::write(&source, SOURCE).unwrap();
    let built = Command::new("clang")
        .args(["-O1", "-fPIE", "-pie"])
        .arg(&source)
        .arg("-o")
        .arg(&unstripped)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let stripped = Command::new("strip")
        .arg("-s")
        .arg(&unstripped)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(stripped.status.success());

    // The stripped image names its functions `sub_<entry>`.
    let image = std::fs::read(&unstripped).unwrap();
    let file = object::File::parse(&*image).unwrap();
    let entry = |name: &str| {
        use object::{Object, ObjectSymbol};
        let address = file
            .symbols()
            .find(|s| s.name() == Ok(name))
            .unwrap_or_else(|| panic!("no symbol {name}"))
            .address();
        format!("sub_{address:x}")
    };
    let (running_max, report, fold) = (entry("running_max"), entry("report"), entry("fold"));
    let push = entry("push");

    let directory = source.with_extension("project");
    let (out, err, status) = common::run_unlace(&[
        "decompile-project",
        binary.to_str().unwrap(),
        "--functions",
        &format!("{running_max},{report},{fold},{push}"),
        "-o",
        directory.to_str().unwrap(),
    ]);
    assert_eq!(status, 0, "{out}\n{err}");
    let stem = binary.file_name().unwrap().to_str().unwrap();
    let header = std::fs::read_to_string(directory.join(format!("{stem}.h"))).unwrap();
    let code = std::fs::read_to_string(directory.join(format!("{stem}.c"))).unwrap();

    // The loop's running value is a local: nothing stores to program data.
    let max = body(&code, &running_max);
    assert!(
        !max.lines()
            .any(|l| l.trim_start().starts_with("dat_") && l.contains(" = ")),
        "a store to the constant pool:\n{max}"
    );
    // stderr, read through its GOT slot, is declared.
    assert!(body(&code, &report).contains("stderr"), "{code}");
    assert!(
        header
            .lines()
            .any(|l| !l.starts_with("/*") && l.trim_end().ends_with(" *stderr;")),
        "{header}"
    );
    // The narrow read of the 64-bit global truncates it.
    assert!(body(&code, &fold).contains("(unsigned int)dat_"), "{code}");
    // The list head, read only through a cast and stored as a pointer, is
    // declared at the pointer.
    let pushed = body(&code, &push);
    let head = pushed
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .find(|w| w.starts_with("dat_"))
        .unwrap_or_else(|| panic!("no global in push:\n{pushed}"));
    assert!(
        header
            .lines()
            .any(|l| l.starts_with("extern ") && l.contains(&format!("*{head};"))),
        "{header}"
    );
    assert!(!header.contains("is read at two types"), "{header}");

    for compiler in ["gcc", "clang"] {
        if process::optional_output(Command::new(compiler).arg("--version")).is_none() {
            continue;
        }
        let checked = Command::new(compiler)
            .args(["-std=gnu11", "-fsyntax-only", "-I"])
            .arg(&directory)
            .arg(directory.join(format!("{stem}.c")))
            .output()
            .unwrap();
        assert!(
            checked.status.success(),
            "{compiler}:\n{header}\n{code}\n{}",
            String::from_utf8_lossy(&checked.stderr)
        );
    }
    for path in [source, unstripped, binary] {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_dir_all(directory);
}
