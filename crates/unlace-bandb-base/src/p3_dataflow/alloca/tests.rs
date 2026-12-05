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
fn page_remainder_masks_are_one_less_than_a_page_multiple() {
    // `and eax,0xfff`: the remainder gcc -O0/-O1 subtracts after its probe loop.
    for m in [0xfff, 0x1fff, 0x7fff] {
        assert!(page_remainder_mask(m));
    }
    // Not a remainder: a rounding mask, a page part, a smaller mask, a gap in the bits.
    for m in [0xff0, -4096, 0xff, 0x0f, 0x1ffe, 0, 4096, i64::MAX, i64::MIN] {
        assert!(!page_remainder_mask(m), "{m:#x}");
    }
    // The mask a stack-clash `-O2` allocation folds the rounding into is not one.
    assert!(remainder_mask(0xff0) && !page_remainder_mask(0xff0));
}
