//! Gate for `unlace decompile <database>`: the knowledge `unlace idb` imports binds to
//! the function it names, on the `cat-annotated.i64` fixture's `main` (0x401a40). Every
//! function-scoped directive the import writes is qualified with the function's entry
//! address, and the Hex-Rays variable edits and IDA frame members are keyed by storage.

use crate::common::{repo_root, run_unlace, scratch_file};

/// The fixture, copied so nothing the run writes lands beside the original.
fn database() -> String {
    let copy = scratch_file("cat-annotated", "i64");
    std::fs::copy(
        repo_root().join("crates/unlace-cli/tests/fixtures/idb/cat-annotated.i64"),
        &copy,
    )
    .expect("copy the fixture");
    copy.to_string_lossy().into_owned()
}

/// `main`'s code and each directive's `(status, detail)`, from a `--json` decompile
/// with the extra `asserts`.
fn decompile_main(asserts: &[&str]) -> (String, Vec<(String, String, String)>) {
    let db = database();
    let mut args = vec!["decompile", &db, "0x401a40", "--json", "--no-cache"];
    for a in asserts {
        args.extend(["--assert", a]);
    }
    let (stdout, stderr, code) = run_unlace(&args);
    assert_eq!(code, 0, "{stderr}");
    let doc: serde_json::Value = serde_json::from_str(&stdout).expect("JSON");
    let code = doc["functions"][0]["code"]
        .as_str()
        .expect("main decompiles")
        .to_string();
    let outcomes = doc["assertions"]
        .as_array()
        .expect("assertions")
        .iter()
        .map(|a| {
            let text = |k: &str| a[k].as_str().unwrap_or_default().to_string();
            (text("directive"), text("status"), text("detail"))
        })
        .collect();
    (code, outcomes)
}

fn outcome<'a>(outcomes: &'a [(String, String, String)], directive: &str) -> (&'a str, &'a str) {
    let (_, status, detail) = outcomes
        .iter()
        .find(|(d, _, _)| d == directive)
        .unwrap_or_else(|| panic!("no outcome for {directive:?}"));
    (status, detail)
}

/// A directive qualified with the entry address of the decompiled function binds to
/// it, and the Hex-Rays variable lands on the local the defining instruction writes
/// (Hex-Rays records `hx_first` one byte into `xor r14d, r14d`).
#[test]
fn address_qualified_directives_bind_to_the_decompiled_function() {
    let (code, outcomes) = decompile_main(&["name 0x401a40::0x401a4d@%RBX argv_copy"]);
    assert_eq!(
        outcome(&outcomes, "format 0x401a40::0x401ad4 hex"),
        ("applied", "")
    );
    assert_eq!(
        outcome(&outcomes, "name 0x401a40::0x401a44@%R14 hx_first"),
        ("applied", "")
    );
    assert!(code.contains("bool hx_first;"), "{code}");
    // unlace's variable is a byte, so the type is refused and the name holds.
    let (status, detail) = outcome(&outcomes, "type 0x401a40::0x401a44@%R14 long long hx_first");
    assert_eq!(status, "rejected");
    assert!(detail.contains("Storage is 1 bytes"), "{detail}");
    // The copy `mov rbx, rsi` is propagated away; the variable that took its value
    // remembers the register it was removed from.
    assert_eq!(
        outcome(&outcomes, "name 0x401a40::0x401a4d@%RBX argv_copy"),
        ("applied", "")
    );
    assert!(code.contains(" argv_copy;"), "{code}");
}

/// A key one byte into the defining instruction, as Hex-Rays records it, still finds
/// the local; and of two names for one variable the later is kept and the earlier is
/// reported, not counted as applied.
#[test]
fn a_mid_instruction_key_finds_its_instruction() {
    let (code, outcomes) = decompile_main(&[
        "name 0x401a40::0x401a4e@%RBX argv_first",
        "name 0x401a40::0x401a4e@%RBX argv_copy",
    ]);
    assert_eq!(
        outcome(&outcomes, "name 0x401a40::0x401a4e@%RBX argv_copy"),
        ("applied", "")
    );
    assert!(code.contains(" argv_copy;"), "{code}");
    let (status, detail) = outcome(&outcomes, "name 0x401a40::0x401a4e@%RBX argv_first");
    assert_eq!(status, "rejected");
    assert!(
        detail.contains("a later directive names the same variable argv_copy"),
        "{detail}"
    );
}

/// A frame member whose slot the decompile promoted into registers names the
/// variable holding its value; one no variable holds is reported, not dropped.
#[test]
fn stack_frame_members_bind_or_warn() {
    let (code, outcomes) = decompile_main(&[]);
    assert_eq!(
        outcome(&outcomes, "stack 0x401a40::-0x120 int argc"),
        ("applied", "")
    );
    assert!(code.contains("int argc;"), "{code}");
    let (status, detail) = outcome(&outcomes, "stack 0x401a40::-0x110 void *var_110");
    assert_eq!(status, "rejected");
    assert!(
        detail.contains("no variable of this function lives at stack -0x110"),
        "{detail}"
    );
    let (status, detail) = outcome(&outcomes, "stack 0x401a40::-0x138 size_t nbytes");
    assert_eq!(status, "rejected");
    assert!(detail.contains("holds 2 variables"), "{detail}");
}

/// A storage key below the entry stack pointer is spelled with a negative offset, a
/// `split` applies on this (in-process) path, and a type definition that holds another
/// by value applies even when it comes first.
#[test]
fn stack_keys_splits_and_type_order() {
    let (code, outcomes) = decompile_main(&[
        "name 0x401a40::0x401e44@[stack,-0x164,4] mode_x",
        "split 0x401a40::0x401e44 [stack,-0x164,4]",
        "typedef struct outer_t { struct inner_t i; int x; };",
        "typedef struct inner_t { int a; };",
    ]);
    for d in [
        "name 0x401a40::0x401e44@[stack,-0x164,4] mode_x",
        "split 0x401a40::0x401e44 [stack,-0x164,4]",
        "typedef struct outer_t { struct inner_t i; int x; };",
        "typedef struct inner_t { int a; };",
    ] {
        assert_eq!(outcome(&outcomes, d), ("applied", ""), "{d}");
    }
    assert!(code.contains("int mode_x;"), "{code}");
}

/// A retype to a type that is declared but not defined says so, rather than that
/// the symbol runs past the end of the stack.
#[test]
fn a_retype_to_an_undefined_type_says_so() {
    let (_, outcomes) = decompile_main(&[
        "typedef struct opaque_t;",
        "type 0x401a40::0x401e44@[stack,-0x164,4] struct opaque_t m",
    ]);
    let (status, detail) = outcome(
        &outcomes,
        "type 0x401a40::0x401e44@[stack,-0x164,4] struct opaque_t m",
    );
    assert_eq!(status, "rejected");
    assert!(detail.contains("opaque_t has no size here"), "{detail}");
}

/// A frame member whose variable a `name` directive renames is reported as replaced,
/// whatever order the two come in: the member's Symbol named the variable before the
/// decompile, so the rename is the later statement.
#[test]
fn a_renamed_frame_member_is_reported() {
    let (code, outcomes) = decompile_main(&["name 0x401a40::0x401e44@[stack,-0x164,4] mode_x"]);
    assert!(code.contains("int mode_x;"), "{code}");
    let (status, detail) = outcome(&outcomes, "stack 0x401a40::-0x164 int mode");
    assert_eq!(status, "rejected");
    assert!(
        detail.contains("a later directive names the same variable mode_x"),
        "{detail}"
    );
    assert_eq!(
        outcome(&outcomes, "name 0x401a40::0x401e44@[stack,-0x164,4] mode_x"),
        ("applied", "")
    );
}

/// A frame member whose name another variable already carries does not count as
/// linked: it is rejected for its own slot.
#[test]
fn a_member_named_like_another_variable_is_not_linked() {
    let (_, outcomes) = decompile_main(&["stack 0x401a40::-0x110 int mode"]);
    let (status, detail) = outcome(&outcomes, "stack 0x401a40::-0x110 int mode");
    assert_eq!(status, "rejected");
    assert!(
        detail.contains("`mode` already names another variable of this function"),
        "{detail}"
    );
    assert_eq!(
        outcome(&outcomes, "stack 0x401a40::-0x164 int mode"),
        ("applied", "")
    );
}

/// A constant the instruction copies into a register that simplification then
/// propagates (`mov ecx, 2` read by the call) takes the format at the use.
#[test]
fn a_format_follows_a_propagated_constant() {
    let (code, outcomes) = decompile_main(&["format 0x401a40::0x401d77 bin"]);
    assert_eq!(
        outcome(&outcomes, "format 0x401a40::0x401d77 bin"),
        ("applied", "")
    );
    assert!(code.contains("posix_fadvise(0b00000010,"), "{code}");
}

/// A key whose write simplification removed, with no variable taking the value,
/// says so.
#[test]
fn a_key_whose_write_left_no_variable_says_why() {
    let (_, outcomes) = decompile_main(&["name 0x401a40::0x401a60@%RDI prog_name"]);
    let (status, detail) = outcome(&outcomes, "name 0x401a40::0x401a60@%RDI prog_name");
    assert_eq!(status, "rejected");
    assert!(
        detail.contains("nothing the instruction writes survives simplification"),
        "{detail}"
    );
}
