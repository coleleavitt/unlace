use super::*;

#[test]
fn wide_constants_do_not_sign_extend() {
    assert_eq!(sign_extend(0xfff0, 2), Some(-16));
    assert_eq!(sign_extend(0xffff_fff0, 8), Some(0xffff_fff0));
    assert_eq!(sign_extend(1, 16), None);
    assert_eq!(sign_extend(1, 0), None);
}

#[test]
fn masks_at_the_i64_extremes() {
    for m in [i64::MIN, i64::MIN + 1, i64::MAX, i64::MAX - 0xf] {
        assert!(!align_mask(m));
        assert!(!remainder_mask(m));
    }
    assert!(page_mask(i64::MIN));
    assert!(align_mask(-16) && page_mask(-4096) && remainder_mask(0xff0));
}

#[test]
fn only_a_realignment_within_the_stack_alignment_is_dropped() {
    assert!(realigns_nothing(-16, 15, 16));
    assert!(realigns_nothing(-8, 7, 16));
    assert!(
        !realigns_nothing(-32, 31, 16),
        "an over-aligned buffer moves"
    );
    assert!(!realigns_nothing(-64, 63, 16));
    assert!(
        !realigns_nothing(-16, 16, 16),
        "an addend of the full alignment moves"
    );
    assert!(!realigns_nothing(-16, 0x3f, 16));
    assert!(!realigns_nothing(-12, 3, 16));
    assert!(
        !realigns_nothing(-16, 15, 4),
        "a 32-bit stack is only 4-aligned"
    );
    assert!(realigns_nothing(-4, 3, 4));
}
