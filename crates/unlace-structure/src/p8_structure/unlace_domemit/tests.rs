//! Dominator-order facts on hand-computed graphs.

use super::*;

#[test]
fn diamond_is_visited_join_first() {
    // 0 -> 1 -> 3 and 0 -> 2 -> 3. The dominator tree is 0 with children 1, 2, 3, so the
    // reverse postorder of the DFS (0, 2, 1, 3) reversed is 3, 1, 2, 0.
    let succs = vec![vec![1, 2], vec![3], vec![3], vec![]];
    assert_eq!(dominator_order(succs, 0), vec![3, 1, 2, 0]);
}

#[test]
fn unreachable_components_follow_in_index_order() {
    let succs = vec![vec![1], vec![], vec![]];
    assert_eq!(dominator_order(succs, 0), vec![1, 0, 2]);
}

#[test]
fn bad_entry_falls_back_to_index_order() {
    let succs = vec![vec![1], vec![]];
    assert_eq!(dominator_order(succs, 5), vec![0, 1]);
}
