use std::collections::BTreeMap;

use super::super::Cond;
use super::{factor_common_conjuncts, switch_case_groups};

#[test]
fn factor_pulls_shared_conjunct_out_of_disjunction() {
    // (P0 AND P1) OR (P0 AND P2) == P0 AND (P1 OR P2).
    let t1 = Cond::Pred(0).and(Cond::Pred(1));
    let t2 = Cond::Pred(0).and(Cond::Pred(2));
    let factored = factor_common_conjuncts(&[t1, t2]);
    assert_eq!(factored, Cond::Pred(0).and(Cond::Pred(1).or(Cond::Pred(2))));
}

#[test]
fn factor_folds_to_common_part_when_one_term_has_no_residual() {
    // P0 OR (P0 AND P1) == P0, since the first term has no residual and the disjunction is True.
    let t1 = Cond::Pred(0);
    let t2 = Cond::Pred(0).and(Cond::Pred(1));
    assert_eq!(factor_common_conjuncts(&[t1, t2]), Cond::Pred(0));
}

#[test]
fn factor_with_no_common_conjunct_is_plain_disjunction() {
    let t1 = Cond::Pred(0);
    let t2 = Cond::NotPred(0);
    assert_eq!(
        factor_common_conjuncts(&[t1.clone(), t2.clone()]),
        t1.or(t2)
    );
}

#[test]
fn factor_of_no_terms_is_false() {
    assert_eq!(factor_common_conjuncts(&[]), Cond::False);
}

#[test]
fn switch_groups_collect_case_tests_on_one_selector() {
    let mut conditions = BTreeMap::new();
    conditions.insert(1, Cond::CaseEq(7, 0));
    conditions.insert(2, Cond::CaseEq(7, 1));
    conditions.insert(3, Cond::CaseEq(7, 5));
    conditions.insert(4, Cond::Pred(0));
    let groups = switch_case_groups(&conditions);
    assert_eq!(groups, vec![(7, vec![(1, 0), (2, 1), (3, 5)])]);
}

#[test]
fn switch_groups_skip_single_member_and_repeated_values() {
    let mut conditions = BTreeMap::new();
    conditions.insert(1, Cond::CaseEq(3, 2));
    conditions.insert(2, Cond::CaseEq(4, 0));
    conditions.insert(5, Cond::CaseEq(4, 0));
    assert!(switch_case_groups(&conditions).is_empty());
}
