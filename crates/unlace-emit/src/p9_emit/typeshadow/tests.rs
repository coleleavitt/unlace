use super::*;

#[test]
fn solved_from_bits_names_each_class() {
    assert_eq!(Solved::from_bits(0), Solved::None);
    assert_eq!(Solved::from_bits(SIGNED), Solved::Signed);
    assert_eq!(Solved::from_bits(UNSIGNED), Solved::Unsigned);
    assert_eq!(Solved::from_bits(SIGNED | UNSIGNED), Solved::Conflict);
}

#[test]
fn signed_compare_demands_signed_and_shift_only_its_operand() {
    assert_eq!(reader_demand(OpCode::CPUI_INT_SLESS, 0), Some(SIGNED));
    assert_eq!(reader_demand(OpCode::CPUI_INT_SRIGHT, 0), Some(SIGNED));
    assert_eq!(reader_demand(OpCode::CPUI_INT_SRIGHT, 1), None);
    assert_eq!(reader_demand(OpCode::CPUI_INT_LESS, 1), Some(UNSIGNED));
    assert_eq!(reader_demand(OpCode::CPUI_INT_ADD, 0), None);
}

#[test]
fn classify_matches_the_vote_and_names_each_gap() {
    assert_eq!(classify(Solved::None, Evidence::None), ShadowKind::Agree);
    assert_eq!(
        classify(Solved::Signed, Evidence::Signed),
        ShadowKind::Agree
    );
    assert_eq!(
        classify(Solved::Conflict, Evidence::Veto),
        ShadowKind::Agree
    );
    assert_eq!(
        classify(Solved::Signed, Evidence::Veto),
        ShadowKind::VoteVetoed
    );
    assert_eq!(
        classify(Solved::None, Evidence::Unsigned),
        ShadowKind::SolverMissed
    );
    assert_eq!(
        classify(Solved::Unsigned, Evidence::None),
        ShadowKind::VoteMissed
    );
    assert_eq!(
        classify(Solved::Signed, Evidence::Unsigned),
        ShadowKind::Flip
    );
    assert_eq!(
        classify(Solved::Conflict, Evidence::Signed),
        ShadowKind::Flip
    );
}

#[test]
fn pointer_bit_absorbs_integer_facts() {
    assert_eq!(Solved::from_bits(POINTER), Solved::Pointer);
    assert_eq!(
        Solved::from_bits(POINTER | SIGNED | UNSIGNED),
        Solved::Pointer
    );
    assert_eq!(Solved::from_bits(SIGNED | UNSIGNED), Solved::Conflict);
}

#[test]
fn memory_access_and_ptr_base_demand_pointer() {
    assert_eq!(reader_demand(OpCode::CPUI_LOAD, 1), Some(POINTER));
    assert_eq!(reader_demand(OpCode::CPUI_STORE, 1), Some(POINTER));
    assert_eq!(reader_demand(OpCode::CPUI_LOAD, 0), None);
    assert_eq!(reader_demand(OpCode::CPUI_PTRADD, 0), Some(POINTER));
    assert_eq!(reader_demand(OpCode::CPUI_PTRADD, 1), None);
}

#[test]
fn pointer_class_is_checked_against_the_vote() {
    assert_eq!(classify(Solved::Pointer, Evidence::None), ShadowKind::Agree);
    assert_eq!(
        classify(Solved::Pointer, Evidence::Veto),
        ShadowKind::VoteVetoed
    );
    assert_eq!(
        classify(Solved::Pointer, Evidence::Unsigned),
        ShadowKind::Flip
    );
}

#[test]
fn summary_line_counts_each_kind() {
    let row = |solved, vote| ShadowRow {
        high: HighVariableId(1),
        solved,
        vote,
    };
    let report = ShadowReport {
        rows: vec![
            row(Solved::Signed, Evidence::Signed),
            row(Solved::Unsigned, Evidence::Signed),
        ],
    };
    assert_eq!(
        summary_line("f", &report),
        "typeshadow: f rows=2 agree=1 vote_vetoed=0 solver_missed=0 vote_missed=0 flip=1"
    );
}
