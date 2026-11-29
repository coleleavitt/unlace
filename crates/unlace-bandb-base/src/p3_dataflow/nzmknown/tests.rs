use crate::nzmknown::NzmKnown;

#[test]
fn option_is_off_by_default_and_parses_on_off() {
    use crate::optionset::UnlaceOption;
    assert!(!NzmKnown::unset().0);
    assert!(!NzmKnown::shipped().0);
    assert!(NzmKnown::parse("on").unwrap().0.0);
    assert!(!NzmKnown::parse("off").unwrap().0.0);
}
