//! One declaration for every call of a callee no prototype locks.

use super::*;

/// Build `source` with gcc, strip it, and decompile the function that was named
/// `caller` before stripping. `None` when this host cannot build x86-64 C.
fn decompile_stripped(
    tag: &str,
    file: &str,
    source: &str,
    gcc_args: &[&str],
    caller: &str,
) -> Option<(String, String, std::path::PathBuf)> {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
        || process::optional_output(Command::new("nm").arg("--version")).is_none()
        || process::optional_output(Command::new("strip").arg("--version")).is_none()
    {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("unlace-siteproto-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join(file);
    std::fs::write(&src, source).unwrap();
    let exe = dir.join(tag);
    let built = Command::new("gcc")
        .args(gcc_args)
        .arg("-o")
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let symbols = process::required_output(Command::new("nm").arg(&exe));
    let symbols = String::from_utf8_lossy(&symbols.stdout).into_owned();
    let address = symbols
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (address, kind, name) = (fields.next()?, fields.next()?, fields.next()?);
            (kind == "T" && name == caller).then(|| address.to_string())
        })
        .next()
        .unwrap_or_else(|| panic!("no symbol {caller} in:\n{symbols}"));
    let stripped = Command::new("strip")
        .arg(&exe)
        .output()
        .expect("spawn strip");
    assert!(stripped.status.success());
    let out = dir.join("out");
    let sp = specs();
    let address = format!("0x{}", address.trim_start_matches('0'));
    let (_, stderr, ok) = run_unlace(&[
        "decompile-project",
        exe.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--addr",
        &address,
        "--sleighpath",
        &sp,
    ]);
    assert!(ok, "unlace decompile-project failed: {stderr}");
    let c = std::fs::read_to_string(out.join(format!("{tag}.c"))).unwrap();
    let h = std::fs::read_to_string(out.join(format!("{tag}.h"))).unwrap();
    Some((c, h, dir))
}

/// The printed function compiled against its header with the conversions GCC 14
/// made errors turned back into errors, whatever the host's default.
fn compiles_strictly(dir: &std::path::Path, tag: &str) -> Result<(), String> {
    let out = dir.join("out");
    let built = Command::new("gcc")
        .args([
            "-std=gnu17",
            "-w",
            "-Werror=int-conversion",
            "-Werror=incompatible-pointer-types",
            "-Werror=implicit-function-declaration",
            "-c",
            "-o",
        ])
        .arg(dir.join("check.o"))
        .arg(out.join(format!("{tag}.c")))
        .output()
        .expect("spawn gcc");
    if built.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&built.stderr).into_owned())
    }
}

const POINTER_AND_INTEGER_SITES: &str = r#"
__attribute__((noinline)) long peek(char *p, long *out) { *out = *p; return *out + 1; }
__attribute__((noinline)) long both(char *s, long *o) {
  long a = peek(s, o);
  return a + peek((char *)*(long *)s, o);
}
int main(int argc, char **argv) { long o; return (int)both(argv[0], &o) + argc; }
"#;

/// `peek` has no symbol once stripped and nothing locks its prototype, so it is
/// declared from the calls here. One passes a pointer, the other an integer it
/// loaded; the second used to be compiled against the first's `char *`, or the
/// first against the second's integer, and gcc rejected the call.
#[test]
fn a_pointer_and_an_integer_in_one_slot_share_a_pointer_parameter() {
    let Some((c, h, dir)) = decompile_stripped(
        "siteptr",
        "siteptr.c",
        POINTER_AND_INTEGER_SITES,
        &["-O0", "-fno-pie", "-no-pie"],
        "both",
    ) else {
        return;
    };
    let verdict = compiles_strictly(&dir, "siteptr");
    let _ = std::fs::remove_dir_all(&dir);
    verdict.unwrap_or_else(|err| panic!("the printed function does not compile:\n{err}\n{c}\n{h}"));
    assert!(c.contains("((unsigned long *)v1,a1)"), "{c}");
    assert!(h.contains("(unsigned long *,unsigned long);"), "{h}");
}

/// Two calls of a callee that read different numbers of its argument registers
/// cannot share one parameter list; the callee is declared with the list that
/// takes whatever each call passes, so both calls compile.
#[test]
fn calls_that_pass_different_numbers_of_arguments_declare_the_callee_alike() {
    let asm = r#"
    .text
    .globl main
    .globl caller
    .type caller, @function
callee:
    test %rdi, %rdi
    jne 1f
    ret
1:  xor %eax, %eax
    ret
caller:
    sub $8, %rsp
    mov $1, %esi
    mov $2, %edx
    mov $3, %ecx
    call callee
    mov $5, %edi
    call callee
    add $8, %rsp
    ret
main:
    sub $8, %rsp
    call caller
    add $8, %rsp
    xor %eax, %eax
    ret
"#;
    let Some((c, h, dir)) = decompile_stripped(
        "sitearity",
        "sitearity.s",
        asm,
        &["-no-pie", "-nostartfiles", "-Wl,-e,main"],
        "caller",
    ) else {
        return;
    };
    let verdict = compiles_strictly(&dir, "sitearity");
    let _ = std::fs::remove_dir_all(&dir);
    verdict.unwrap_or_else(|err| panic!("the printed function does not compile:\n{err}\n{c}\n{h}"));
    assert!(c.contains("(a0,1,2,3);") && c.contains("(5);"), "{c}");
    assert!(h.contains("(UNLACE_ANY_ARGS);"), "{h}");
}

const RECURSION: &str = r#"
#include <stdlib.h>
struct Node { struct Node *child; };
__attribute__((noinline)) void walk(struct Node *m, int c) {
  if (m == 0) return;
  walk(m->child, c);
  if (c) free(m);
}
int main(int argc, char **argv) { struct Node *n = malloc(sizeof *n); n->child = 0; walk(n, argc); return 0; }
"#;

/// The recursive call passes the pointer it loaded from the node, which the
/// printed signature spells `unsigned long *` and the load types as an integer.
/// The call casts it to the type the definition prints.
#[test]
fn a_recursive_call_casts_an_argument_of_the_other_class_to_its_own_parameter() {
    let Some((c, h, dir)) = decompile_stripped(
        "siterec",
        "siterec.c",
        RECURSION,
        &["-O0", "-fno-pie", "-no-pie"],
        "walk",
    ) else {
        return;
    };
    let verdict = compiles_strictly(&dir, "siterec");
    let _ = std::fs::remove_dir_all(&dir);
    verdict.unwrap_or_else(|err| panic!("the printed function does not compile:\n{err}\n{c}\n{h}"));
    assert!(c.contains("((unsigned long *)*a0,a1);"), "{c}");
}
