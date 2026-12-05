//! `readableexpr`, with `constright` and `signeddec`: the spellings `auto` ships for a reader.

use super::*;

const SOURCE: &str = r#"unsigned mix(unsigned x) { return (x + 1) & 0xff0; }
unsigned bit(unsigned v) { return (v >> 3) & 1; }
long minus(long x) { return x - 16; }
unsigned shl(unsigned v) { return v << 16; }
int combine(int a, int b) { return (a & 0xf0) | (b << 8) | 1; }
int range(int a) { return (a & 3) == 2 && a > 100; }
long size(long n) { return n * 24 + 640; }
"#;

fn decompile(dir: &std::path::Path, extra: &[&str]) -> String {
    let src = dir.join("rx.c");
    std::fs::write(&src, SOURCE).unwrap();
    let obj = dir.join("rx.o");
    let built = Command::new("gcc")
        .args(["-O2", "-c", "-o"])
        .arg(&obj)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let mut args = vec!["decompile-all", obj.to_str().unwrap()];
    args.extend_from_slice(extra);
    let sp = specs();
    args.extend_from_slice(&["--sleighpath", &sp]);
    let (stdout, stderr, ok) = run_unlace(&args);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    stdout
}

fn have_gcc() -> bool {
    cfg!(target_arch = "x86_64")
        && process::optional_output(Command::new("gcc").arg("--version")).is_some()
}

/// A mixed operator pair prints grouped, `x + -16` prints `x - 16`, a size and a shift count
/// print in decimal, and a mask keeps its base. The same file with the three options off prints
/// Ghidra's minimal-parenthesis, natural-base spelling.
#[test]
fn auto_prints_grouped_operators_subtraction_and_decimal_sizes() {
    if !have_gcc() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-readexpr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let on = decompile(&dir, &[]);
    for want in [
        "(a0 + 1U) & 0xff0",
        "(a0 >> 3) & 1",
        "a0 - 16",
        "a0 << 16",
        "(a0 & 0xf0) | (a1 << 8) | 1",
        "a0 * 24 + 640",
    ] {
        assert!(on.contains(want), "missing `{want}`:\n{on}");
    }
    let off = decompile(
        &dir,
        &[
            "--option",
            "readableexpr",
            "off",
            "--option",
            "constright",
            "off",
            "--option",
            "signeddec",
            "off",
        ],
    );
    for want in [
        "a0 + 1U & 0xff0",
        "a0 >> 3 & 1",
        "a0 + -16",
        "a0 << 0x10",
        "a0 & 0xf0 | a1 << 8 | 1",
        "a0 * 24 + 0x280",
    ] {
        assert!(off.contains(want), "missing `{want}`:\n{off}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The grouped, decimal spelling is the same value: each printed function agrees with the
/// source function it came from on a spread of inputs.
#[test]
fn the_readable_spelling_computes_the_same_values() {
    if !have_gcc() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-readexpr-rt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let printed = decompile(&dir, &[]);
    let names = ["mix", "bit", "minus", "shl", "combine", "range", "size"];
    let mut renames: Vec<String> = Vec::new();
    for name in names {
        renames.push(format!("-D{name}={name}_d"));
    }
    std::fs::write(dir.join("dec.c"), &printed).unwrap();
    let main = format!(
        "#include <stdio.h>\n{SOURCE}\n\
         unsigned mix_d(unsigned); unsigned bit_d(unsigned); long minus_d(long); unsigned shl_d(unsigned);\n\
         int combine_d(int, int); long range_d(int); long size_d(long);\n\
         int main(void) {{\n  int bad = 0;\n  long vals[] = {{0, 1, 2, 3, 7, 8, 15, 16, 99, 100, 101, 255, 256, 4095, 65535, 65536, -1, -2, -17, 1000000, -1000000}};\n\
         for (unsigned i = 0; i < sizeof vals / sizeof *vals; i++) {{\n    long v = vals[i];\n\
         bad |= mix(v) != mix_d(v); bad |= bit(v) != bit_d(v); bad |= minus(v) != minus_d(v);\n\
         bad |= shl(v) != shl_d(v); bad |= range(v) != (int)range_d(v); bad |= size(v) != size_d(v);\n\
         for (unsigned j = 0; j < sizeof vals / sizeof *vals; j++) bad |= combine(v, vals[j]) != combine_d(v, vals[j]);\n  }}\n\
         printf(\"%d\\n\", bad);\n  return 0;\n}}\n"
    );
    std::fs::write(dir.join("main.c"), main).unwrap();
    let exe = dir.join("rt");
    let obj = dir.join("dec.o");
    let cc = Command::new("gcc")
        .args(["-std=gnu11", "-w", "-O0", "-c", "-o"])
        .arg(&obj)
        .arg(dir.join("dec.c"))
        .args(&renames)
        .output()
        .expect("spawn gcc");
    assert!(
        cc.status.success(),
        "the printed C did not compile:\n{}\n{printed}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let link = Command::new("gcc")
        .args(["-std=gnu11", "-w", "-O0", "-o"])
        .arg(&exe)
        .arg(dir.join("main.c"))
        .arg(&obj)
        .output()
        .expect("spawn gcc");
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = process::required_output(&mut Command::new(&exe));
    let got = String::from_utf8_lossy(&run.stdout).trim().to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(got, "0", "a printed function disagrees with its source:\n{printed}");
}
