use super::*;

#[test]
fn only_default_shapes_have_an_index() {
    assert_eq!(default_name_index("v9", true), Some(9));
    assert_eq!(default_name_index("v12", true), Some(12));
    for name in ["v", "v0", "v09", "vx", "idx", "a1", "v1_1", "iVar3"] {
        assert_eq!(default_name_index(name, true), None, "{name}");
    }
    assert_eq!(default_name_index("iVar3", false), Some(3));
    assert_eq!(default_name_index("Var3", false), Some(3));
    assert_eq!(default_name_index("v3", false), Some(3));
    assert_eq!(default_name_index("vVar3", false), Some(3));
    for name in ["myVar3", "iVar", "iVar03", "vx"] {
        assert_eq!(default_name_index(name, false), None, "{name}");
    }
}

#[test]
fn a_local_keeps_its_number_and_any_other_takes_one_past_the_last() {
    let prior = PriorNames {
        vacated: [(3, "c".to_string())].into_iter().collect(),
        given: ["v7".to_string()].into_iter().collect(),
        end: 12,
        ..PriorNames::default()
    };
    let mut state = NameState::new(prior.name_seed());
    let render = |i: int4| format!("v{i}");
    assert!(state.active());
    state.prefer(vec![5]);
    assert_eq!(state.pick(&render, &|_| true), 5);
    state.prefer(vec![7]);
    assert_eq!(
        state.pick(&render, &|_| true),
        12,
        "a number a rename took as its name"
    );
    state.prefer(vec![5]);
    assert_eq!(
        state.pick(&render, &|_| true),
        13,
        "a number another local took"
    );
    state.prefer(vec![3]);
    assert_eq!(
        state.pick(&render, &|name| name != "v14"),
        15,
        "a renamed local's number"
    );
    assert_eq!(
        state.pick(&render, &|_| true),
        16,
        "a local the first decompile did not have"
    );
    assert_eq!(state.end(), 17);
}

#[test]
fn without_a_record_nothing_is_active() {
    assert!(!NameState::new(PriorNames::default().name_seed()).active());
}

#[test]
fn equal_evidence_gives_the_number_to_the_earlier_place_whatever_the_local_id() {
    // Same evidence and number for both locals: the one with the smaller place takes it,
    // so swapping the two SSA ids (renumbering) leaves the names where they were.
    for (early_id, late_id) in [(9, 1), (1, 9)] {
        let options = vec![
            ((2, 0), 3, Some(10_u8), HighVariableId(early_id)),
            ((2, 0), 3, Some(20_u8), HighVariableId(late_id)),
        ];
        let assigned = assign_by_evidence(options);
        assert_eq!(assigned.get(&HighVariableId(early_id)), Some(&3));
        assert_eq!(assigned.get(&HighVariableId(late_id)), None);
    }
}

#[test]
fn stronger_evidence_wins_before_place_and_a_taken_number_moves_on() {
    let options = vec![
        ((1, 0), 3, Some(1_u8), HighVariableId(0)),
        ((5, 0), 3, Some(99_u8), HighVariableId(1)),
        ((2, 0), 4, Some(7_u8), HighVariableId(2)),
    ];
    let assigned = assign_by_evidence(options);
    assert_eq!(assigned.get(&HighVariableId(1)), Some(&3));
    assert_eq!(assigned.get(&HighVariableId(2)), Some(&4));
    assert_eq!(assigned.get(&HighVariableId(0)), None);
}
#[test]
fn an_instance_matches_only_its_storage_and_defining_instruction() {
    let key = (7u64, 0x5275u64);
    assert!(key_matches(true, &7, &0x5275, &key));
    assert!(!key_matches(true, &8, &0x5275, &key), "another storage");
    assert!(
        !key_matches(true, &7, &0x5293, &key),
        "another defining instruction"
    );
    assert!(
        !key_matches(false, &7, &0x5275, &key),
        "an unwritten varnode is no instance"
    );
}

#[test]
fn only_the_keys_no_instance_satisfies_are_unmatched() {
    let keys = [(1u64, 2u64), (3, 4), (5, 6)];
    let held = |key: &(u64, u64)| key.0 != 3;
    let unmatched = unmatched_keys(&keys, held);
    assert_eq!(unmatched, vec![&(3, 4)]);
    assert!(unmatched_keys(&keys, |_: &(u64, u64)| true).is_empty());
}
