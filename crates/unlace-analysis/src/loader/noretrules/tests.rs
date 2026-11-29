use super::*;

#[test]
fn parses_rules_and_skips_comments() {
    let rules =
        parse_rules("# header\n\nwrap_exit ^wrapper_exit_.* exit\nfail_fast ^fail_ abort\n")
            .expect("valid rule file");
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0].name, "wrap_exit");
    assert_eq!(rules[0].ptn, "^wrapper_exit_.*");
    assert_eq!(rules[0].rpl, "exit");
}

#[test]
fn rejects_duplicate_names_invalid_entries_and_catch_all_patterns() {
    let dup = parse_rules("a ^x_ exit\na ^y_ abort\n").unwrap_err();
    assert!(dup.contains("duplicated rule name"), "{dup}");
    let short = parse_rules("a ^x_\n").unwrap_err();
    assert!(short.contains("invalid entry"), "{short}");
    let long = parse_rules("a ^x_ exit extra\n").unwrap_err();
    assert!(long.contains("invalid entry"), "{long}");
    let all = parse_rules("a .* exit\n").unwrap_err();
    assert!(all.contains("matches every name"), "{all}");
    let empty = parse_rules("a x? exit\n").unwrap_err();
    assert!(empty.contains("matches every name"), "{empty}");
    let bad = parse_rules("a (x exit\n").unwrap_err();
    assert!(bad.contains("does not compile"), "{bad}");
}

#[test]
fn pattern_is_searched_without_an_anchor() {
    let rules = parse_rules("r wrap exit\n").unwrap();
    assert_eq!(
        rename_for_noreturn("x_wrap_y", &rules),
        Some("x_exit_y".to_string())
    );
    assert_eq!(
        rename_for_noreturn("wrap_wrap", &rules),
        Some("exit_wrap".to_string())
    );
}

#[test]
fn anchored_pattern_renames_the_whole_name() {
    let rules = parse_rules("r ^__.*_chk_fail$ __chk_fail\n").unwrap();
    assert_eq!(
        rename_for_noreturn("__memcpy_chk_fail", &rules),
        Some("__chk_fail".to_string())
    );
    assert_eq!(rename_for_noreturn("__memcpy_chk", &rules), None);
}

#[test]
fn replacement_expands_capture_groups() {
    let rules = parse_rules("r fail_([0-9]+) abort_$1\n").unwrap();
    assert_eq!(
        rename_for_noreturn("fail_42", &rules),
        Some("abort_42".to_string())
    );
}

#[test]
fn rename_uses_first_matching_rule() {
    let rules = parse_rules("specific ^die_fast_.*$ abort\ngeneric ^die_.*$ exit\n").unwrap();
    assert_eq!(
        rename_for_noreturn("die_fast_3", &rules),
        Some("abort".to_string())
    );
    assert_eq!(
        rename_for_noreturn("die_slow", &rules),
        Some("exit".to_string())
    );
    assert_eq!(rename_for_noreturn("run", &rules), None);
}
