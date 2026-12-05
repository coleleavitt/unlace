//! A function that zero-extends a byte or a short into rax, whose caller passes rax on whole to a
//! call. The callee reads all eight bytes: through the variadic part of `printf("%lu")`, and through
//! the declared `long` parameter of `sink`. It used to print as `char zx8(char a0)`, which a compiler
//! sign-extends, so `printf("%lu", zx8(253))` printed 18446744073709551613 where the binary prints 253.
//! `voidret` counts the bits that reach a call argument unchanged as a read of the register
//! (`passed_to_call`), and the function hands back the zero-extended register.
//!
//! The fixture is `zx_variadic_x86_64` (clang -O0; its source is beside it). The callee-first order is
//! the default of a whole-binary `decompile-all`; a run narrowed by `--functions` skips it unless
//! `--option protoorder cycles` names it (docs/cli.md).
use crate::common;
use common::process;
use std::process::Command;

const FIXTURE: &str = "zx_variadic_x86_64";
const PRINTED: &[&str] = &["zx8", "zx16", "zxc", "sink", "control"];

/// The printed function `name`, from its header comment to the next.
fn function<'a>(text: &'a str, name: &str) -> &'a str {
    let start = text
        .find(&format!("// Function: {name} @"))
        .unwrap_or_else(|| panic!("no {name}:\n{text}"));
    let rest = &text[start + 1..];
    &text[start..start + 1 + rest.find("// Function:").unwrap_or(rest.len())]
}

fn decompiled() -> String {
    let path = common::fixture(FIXTURE);
    let (text, err, rc) = common::run_unlace(&["decompile-all", path.as_str()]);
    assert_eq!(rc, 0, "{err}");
    text
}

/// The signature line of the printed function `name`.
fn signature(text: &str, name: &str) -> String {
    function(text, name).lines().nth(1).unwrap_or("").to_string()
}

#[test]
fn a_zero_extended_byte_a_call_takes_whole_is_returned_as_the_register() {
    let text = decompiled();
    assert_eq!(signature(&text, "zx8"), "unsigned long zx8(unsigned char a0)");
    assert_eq!(signature(&text, "zxc"), "unsigned long zxc(unsigned char a0)");
}

#[test]
fn a_zero_extended_short_a_variadic_call_takes_whole_is_returned_as_the_register() {
    let text = decompiled();
    assert_eq!(signature(&text, "zx16"), "unsigned long zx16(unsigned short a0)");
}

#[test]
fn the_callee_that_only_receives_the_value_keeps_its_signature() {
    let text = decompiled();
    assert_eq!(signature(&text, "sink"), "long sink(long a0)");
    assert_eq!(signature(&text, "control"), "long control(void)");
}

#[test]
fn the_printed_functions_compile_and_return_what_the_binary_does() {
    let compilers: Vec<_> = ["gcc", "clang"]
        .into_iter()
        .filter(|cc| process::optional_output(Command::new(cc).arg("--version")).is_some())
        .collect();
    assert!(!compilers.is_empty(), "the round trip requires a C compiler");
    let text = decompiled();
    let printed: String = PRINTED.iter().map(|n| function(&text, n)).collect();
    let program = format!(
        "#include <stdio.h>\n{printed}\nint main(void) {{ printf(\"%lu %lu %ld\\n\", zx8(253), zx16(65533), control()); return 0; }}\n"
    );
    for cc in &compilers {
        for level in ["-O0", "-O2"] {
            let src = common::scratch_file(&format!("zxvariadic-{cc}{level}"), "c");
            let exe = src.with_extension("exe");
            std::fs::write(&src, &program).unwrap();
            let out = Command::new(cc)
                .args([
                    "-std=gnu11",
                    "-w",
                    "-fwrapv",
                    "-no-pie",
                    level,
                    "-o",
                    exe.to_str().unwrap(),
                    src.to_str().unwrap(),
                ])
                .args(common::CC_GCC15_DEMOTE)
                .output()
                .expect("spawn the C compiler");
            assert!(
                out.status.success(),
                "{cc} {level} rejected the printed C:\n{}\n{program}",
                String::from_utf8_lossy(&out.stderr)
            );
            let run = Command::new(&exe).output().expect("run the round trip");
            assert_eq!(
                String::from_utf8_lossy(&run.stdout),
                "253 65533 252\n",
                "{cc} {level} printed C computes a different value:\n{program}"
            );
        }
    }
}
