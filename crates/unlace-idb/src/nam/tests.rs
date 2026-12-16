use super::*;

#[test]
fn a_forged_count_allocates_only_what_the_body_can_hold() {
    let narrow = Width { wide: false };
    assert_eq!(capacity(1 << 26, 40, narrow), 10);
    assert_eq!(capacity(3, 40, narrow), 3);
    assert_eq!(capacity(1 << 26, 40, Width { wide: true }), 5);
}
