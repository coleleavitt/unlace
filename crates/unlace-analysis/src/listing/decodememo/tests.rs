use super::*;

/// A huge executable range is not given a slot per halfword.
#[test]
fn a_range_past_the_slot_budget_is_not_remembered() {
    let small = DecodeMemo::new(&[(0x1000, 0x2000)]);
    let kept = small.keep(
        0x1000,
        &[0],
        2,
        FlowType::default(),
        Some(0x1002),
        &[],
        "nop",
        "",
    );
    assert!(kept.is_some());
    let huge = DecodeMemo::new(&[(0, 1 << 40)]);
    let kept = huge.keep(
        0x1000,
        &[0],
        2,
        FlowType::default(),
        Some(0x1002),
        &[],
        "nop",
        "",
    );
    assert!(kept.is_none());
    assert!(huge.slots.borrow()[0].is_empty());
}
