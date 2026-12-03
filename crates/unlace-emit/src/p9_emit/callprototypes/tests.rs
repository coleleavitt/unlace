use super::*;

fn names(code: &str) -> Vec<&'static str> {
    printed_library_calls(code)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

#[test]
fn a_zero_fill_and_a_builtin_are_declared() {
    let code = "{\n  memset(&v12,0,0x10);\n  if (abs(a0) < v1) return labs (a1);\n}";
    assert_eq!(names(code), vec!["abs", "labs", "memset"]);
    assert!(
        printed_library_calls(code)
            .iter()
            .all(|(_, text)| is_printed_library_declaration(text))
    );
}

#[test]
fn a_name_inside_a_longer_identifier_or_a_literal_is_not_a_call() {
    let code = "{\n  x = fabs(y) + my_abs(z) + v.abs;\n  puts(\"abs(1)\");\n  c = 'a'; /* memset(p) */\n  // strlen(s)\n  w = abs;\n}";
    assert!(names(code).is_empty());
}

#[test]
fn the_binarys_own_declaration_is_not_a_printed_library_one() {
    assert!(is_printed_library_declaration("int abs(int);"));
    assert!(!is_printed_library_declaration("int abs(int a0);"));
}
