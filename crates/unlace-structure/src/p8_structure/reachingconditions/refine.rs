//! Post-sweep refinement of reaching conditions (DREAM, NDSS 2015, section IV-B).
//!
//! The sweep in the parent module produces one condition per node, and a node reached over
//! several paths carries an OR of path terms that often share literals. Two refinements make
//! those conditions cheaper to print and expose switch shape:
//!
//! - [`factor_common_conjuncts`] pulls the conjuncts every term shares out of the disjunction,
//!   `OR_i (C AND R_i) = C AND OR_i R_i`, an exact boolean identity.
//! - [`switch_case_groups`] finds nodes whose condition is a single case test on one selector.
//!   Distinct case values on the same selector cannot hold on one path, so such a group is a
//!   mutually exclusive set that can be emitted as one `switch`.
//!
//! Nothing calls this module yet. It is pure and changes no output until the region structurer
//! wires it behind a default-off option.

use std::collections::BTreeMap;

use super::{Cond, RegionNode};

/// Collect the conjuncts of `cond`, flattening nested `And`. `True` contributes nothing.
fn collect_conjuncts(cond: &Cond, out: &mut Vec<Cond>) {
    match cond {
        Cond::True => {}
        Cond::And(left, right) => {
            collect_conjuncts(left, out);
            collect_conjuncts(right, out);
        }
        other => out.push(other.clone()),
    }
}

/// Factor the conjuncts shared by every term out of their disjunction.
///
/// For terms `t_i` with conjunct sets `S_i`, let `C` be the conjuncts present in every `S_i`
/// (deduplicated). The result is `C AND OR_i R_i`, where `R_i` is the conjunction of the
/// conjuncts of `t_i` outside `C`. A term with no residual makes `R_i` `True`, so the whole
/// disjunction folds to `True` and the result is just `C`. No terms give `False`.
pub fn factor_common_conjuncts(terms: &[Cond]) -> Cond {
    let lists: Vec<Vec<Cond>> = terms
        .iter()
        .map(|term| {
            let mut conjuncts = Vec::new();
            collect_conjuncts(term, &mut conjuncts);
            conjuncts
        })
        .collect();
    let Some((first, rest)) = lists.split_first() else {
        return Cond::False;
    };

    let mut common: Vec<Cond> = Vec::new();
    for conjunct in first {
        if !common.contains(conjunct) && rest.iter().all(|list| list.contains(conjunct)) {
            common.push(conjunct.clone());
        }
    }

    let residuals: Vec<Cond> = lists
        .iter()
        .map(|list| {
            list.iter()
                .filter(|conjunct| !common.contains(conjunct))
                .cloned()
                .fold(Cond::True, Cond::and)
        })
        .collect();

    let disjunction = residuals.into_iter().fold(Cond::False, Cond::or);
    common
        .into_iter()
        .fold(disjunction, |acc, conjunct| conjunct.and(acc))
}

/// Group the nodes whose condition is a single `CaseEq` on the same selector, returning each
/// group in selector order with its `(node, value)` members in node order.
///
/// Only groups with at least two members, all carrying distinct case values, are returned. Any
/// two members of such a group are mutually exclusive, so the group can be emitted as one
/// `switch` on the selector. Groups with a repeated value are skipped, because two nodes on
/// the same case cannot be expressed as one switch arm without merging them.
pub fn switch_case_groups(
    conditions: &BTreeMap<RegionNode, Cond>,
) -> Vec<(u32, Vec<(RegionNode, i64)>)> {
    let mut by_selector: BTreeMap<u32, Vec<(RegionNode, i64)>> = BTreeMap::new();
    for (node, cond) in conditions {
        if let Cond::CaseEq(selector, value) = cond {
            by_selector
                .entry(*selector)
                .or_default()
                .push((*node, *value));
        }
    }
    by_selector
        .into_iter()
        .filter(|(_, members)| members.len() >= 2)
        .filter(|(_, members)| {
            let mut values: Vec<i64> = members.iter().map(|(_, value)| *value).collect();
            values.sort_unstable();
            values.dedup();
            values.len() == members.len()
        })
        .collect()
}

#[cfg(test)]
mod tests;
