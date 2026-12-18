use super::*;

#[test]
fn consecutive_selectors_print_as_ranges() {
    assert_eq!(args_text(&[]), "-");
    assert_eq!(args_text(&[0, 1, 2, 5, 7, 8]), "0-2,5,7-8");
}

#[test]
fn stub_sections_are_recognized() {
    assert!(is_stub_section(".plt.sec"));
    assert!(is_stub_section("__auth_stubs"));
    assert!(is_stub_section("__symbol_stub1"));
    assert!(!is_stub_section(".text"));
}
