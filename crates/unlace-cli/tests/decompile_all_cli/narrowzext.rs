//! A narrow value an x86 function zero-extends, which a narrow C type would
//! misread, is returned at the register's width.

use super::*;

const SOURCE: &str = r#"int quot_nonzero(int x) { return x / -10 != 0; }
int pick(unsigned a, unsigned b) { return a <= b ? 13 : 140; }
"#;

fn build(level: &str, tag: &str) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("unlace-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("narrow.c");
    std::fs::write(&src, SOURCE).unwrap();
    let obj = dir.join("narrow.o");
    let built = Command::new("gcc")
        .args([level, "-c", "-o"])
        .arg(&obj)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    Some((dir, obj))
}

/// `cltd; idivl` leaves a remainder in `rdx`, so the recovered return was the
/// pair `rdx:rax`, and the RETURN pull trimmed it to the low byte of `rax`
/// (`movzbl %al,%eax` after `setne`): `bool quot_nonzero(int a0)`, which sets
/// `al` alone where the callers read `eax`.
#[test]
fn a_zero_extended_truth_beside_a_division_remainder_keeps_the_register() {
    let Some((dir, obj)) = build("-O0", "narrowpair") else {
        return;
    };
    let (stdout, stderr, ok) = run_unlace(&[
        "decompile-all",
        obj.to_str().unwrap(),
        "--sleighpath",
        &specs(),
    ]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let f = callrettype_functions(&stdout, &["quot_nonzero"]);
    assert!(!f.contains("bool quot_nonzero("), "{f}");
    assert!(f.contains("unsigned long quot_nonzero("), "{f}");
    assert!(!f.contains("undefined16"), "{f}");
}

/// `sbb %eax,%eax; and $0x7f,%eax; add $0xd,%eax` is 13 or 140: read through a
/// signed one-byte type, 140 is -116, which the printed callers would compare
/// and widen differently from the binary's.
#[test]
fn a_zero_extended_byte_with_its_sign_bit_set_keeps_the_register() {
    let Some((dir, obj)) = build("-O1", "narrowsign") else {
        return;
    };
    let (stdout, stderr, ok) = run_unlace(&[
        "decompile-all",
        obj.to_str().unwrap(),
        "--sleighpath",
        &specs(),
    ]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let f = callrettype_functions(&stdout, &["pick"]);
    assert!(!f.contains("char pick("), "{f}");
    assert!(
        f.contains("unsigned long pick(") || f.contains("unsigned int pick("),
        "{f}"
    );
}
