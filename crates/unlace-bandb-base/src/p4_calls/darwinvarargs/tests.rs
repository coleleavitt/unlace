use super::*;

#[test]
fn overlapping_storage_is_told_apart_from_its_neighbours() {
    assert!(overlaps((1, 0x4000, 8), (1, 0x4000, 4)));
    assert!(overlaps((1, 0x4000, 8), (1, 0x4004, 4)));
    assert!(!overlaps((1, 0x4000, 8), (1, 0x4008, 8)));
    assert!(!overlaps((1, 0x4000, 8), (2, 0x4000, 8)));
    assert!(!overlaps((1, u64::MAX - 1, 8), (1, 0, 8)));
}

#[test]
fn only_an_argument_register_hands_on_the_stack_arguments() {
    let sp: Loc = (2, 0x100, 8);
    let x1: Loc = (2, 0x8, 8);
    let x19: Loc = (2, 0x98, 8);
    let args: Vec<Loc> = (0..8).map(|i| (2, 8 * i, 8)).collect();
    let mut known = BTreeMap::new();
    known.insert(sp, Val::Sp(0));
    known.insert(x19, Val::Sp(0));
    assert!(
        !hands_on_arguments(&known, sp, &args),
        "a saved register is no evidence"
    );
    known.insert(x1, Val::Sp(16));
    assert!(hands_on_arguments(&known, sp, &args));
    known.insert(x1, Val::Sp(-16));
    assert!(
        !hands_on_arguments(&known, sp, &args),
        "below the entry sp is the frame"
    );
}
