use super::*;

/// `main` calls `helper`; `other` and `lonely` are elsewhere. Engine addresses are the
/// printed ones plus 0x100000, as on a PIE image.
fn record() -> Record {
    let entry = |printed: u64, size: u64, names: &[&str]| {
        Entry(
            printed + 0x10_0000,
            printed,
            size,
            names.iter().map(|n| n.to_string()).collect(),
        )
    };
    Record {
        closure: vec![(0x10_1000, 0x1000), (0x10_1100, 0x1100)],
        inventory: vec![
            entry(0x1000, 0x40, &["main"]),
            entry(0x1100, 0x20, &["helper"]),
            entry(0x1200, 0x30, &["other", "_other@GLIBC"]),
            entry(0x1300, 0x10, &["sub_1300"]),
        ],
    }
}

const MAIN: &str = "int main(void)\n{\n  int v1;\n  v1 = helper(2);\n  return v1;\n}\n";

fn affects(directive: &str) -> bool {
    affects_after(&[], directive)
}

/// Whether adding `directive` after `before` changes `main`'s digest.
fn affects_after(before: &[&str], directive: &str) -> bool {
    let r = record();
    let base: Vec<String> = before.iter().map(|d| d.to_string()).collect();
    let mut with = base.clone();
    with.push(directive.to_string());
    r.digest(&base, MAIN, false) != r.digest(&with, MAIN, false)
}

#[test]
fn a_local_directive_reaches_only_the_function_it_names() {
    assert!(affects("name main::v1 count"));
    assert!(affects("comment main::0x1004 entry"));
    assert!(
        affects("type helper::v2 char *"),
        "a callee is in the closure"
    );
    assert!(!affects("name other::v1 count"));
    assert!(!affects("comment other::0x1204 note"));
    assert!(!affects("isolate sub_1300::v3"));
}

#[test]
fn an_unqualified_local_directive_binds_to_whatever_is_decompiled() {
    assert!(affects("name v1 count"));
    assert!(affects("flow 0x1210 return"));
}

#[test]
fn global_kinds_reach_every_function() {
    for d in [
        "typedef struct p { int x; };",
        "data 0x4000 int counter",
        "bytes 0x1200 90",
        "readonly 0x4000+8",
        "volatile 0x5000+4",
        "register CS 0x10",
    ] {
        assert!(affects(d), "{d}");
    }
}

#[test]
fn a_function_rename_reaches_its_callers_and_name_collisions() {
    assert!(affects("function 0x1100=parse"), "the callee main prints");
    assert!(
        !affects("function 0x1200=parse"),
        "a function main never reaches"
    );
    assert!(
        affects("function 0x1200=v1"),
        "a function named like a printed local makes the printer suffix it"
    );
    assert!(
        affects("function 0x1200=helper"),
        "a second `helper` competes with the one main calls"
    );
    let r = record();
    assert_ne!(
        r.digest(&["function 0x1200=v1".to_string()], MAIN, false),
        r.digest(&["function 0x1200=w".to_string()], MAIN, false),
        "renaming it away frees the local's name again"
    );
}

#[test]
fn an_entry_declared_in_or_at_the_end_of_a_reached_body_counts() {
    assert!(affects("function 0x1010"), "splits main");
    assert!(affects("function 0x1120"), "at helper's end");
    assert!(
        affects("function 0x10f0-0x1110=x"),
        "an extent over helper's entry"
    );
    assert!(!affects("function 0x1250"));
}

#[test]
fn a_prototype_or_noreturn_reaches_the_functions_that_reach_it() {
    assert!(affects("prototype helper int helper(int n)"));
    assert!(affects("noreturn 0x1100"));
    assert!(affects("prototype 0x1100 int helper(int n)"));
    assert!(!affects("prototype other int other(int n)"));
    assert!(
        !affects("prototype _other int other(int n)"),
        "alias spelling"
    );
    assert!(!affects("noreturn 0x1200"));
    assert!(
        affects("prototype other int v1(int n)"),
        "the declaration's name collides with a printed local"
    );
}

#[test]
fn a_name_given_by_a_directive_resolves_qualifiers() {
    assert!(
        affects_after(&["function 0x1100=parse"], "name parse::v2 n"),
        "`parse` is helper now"
    );
    assert!(!affects_after(&["function 0x1200=far"], "name far::v2 n"));
}

#[test]
fn a_spelling_nothing_knows_is_assumed_to_reach_everything() {
    assert!(affects("name mystery::v1 n"));
    assert!(affects("prototype mystery int mystery(void)"));
    assert!(affects("frobnicate 0x10"), "an unknown kind");
}

#[test]
fn strict_counts_every_directive() {
    let r = record();
    let base: Vec<String> = Vec::new();
    let with = vec!["name other::v1 count".to_string()];
    assert_eq!(r.digest(&base, MAIN, false), r.digest(&with, MAIN, false));
    assert_ne!(r.digest(&base, MAIN, true), r.digest(&with, MAIN, true));
}

#[test]
fn order_among_relevant_directives_matters() {
    let r = record();
    let a = vec![
        "type main::v1 char".to_string(),
        "name main::v1 c".to_string(),
    ];
    let b = vec![a[1].clone(), a[0].clone()];
    assert_ne!(r.digest(&a, MAIN, false), r.digest(&b, MAIN, false));
}

#[test]
fn the_record_round_trips_through_its_columns() {
    let r = record();
    assert_eq!(
        Record::parse(&r.closure_json(), &r.inventory_json()),
        Some(r)
    );
    assert_eq!(Record::parse("not json", "[]"), None);
}

#[test]
fn stems_drop_printer_suffixes_and_linker_decorations() {
    assert_eq!(stem("score_1"), "score");
    assert_eq!(stem("score_1_2"), "score");
    assert_eq!(stem("_score@GLIBC_2.2.5"), "score");
    assert_eq!(stem("param_1"), "param");
    assert_eq!(stem("_"), "_");
}
