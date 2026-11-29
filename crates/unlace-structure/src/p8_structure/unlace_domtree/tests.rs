//! Hand-computed dominator facts for small graphs: diamonds, loops, self loops, irreducible
//! two-entry cycles and unreachable nodes.

use super::*;

fn graph(n: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut succs = vec![Vec::new(); n];
    for &(from, to) in edges {
        succs[from].push(to);
    }
    succs
}

#[test]
fn diamond_idoms_and_merge() {
    let t = UnlaceDomTree::build(graph(4, &[(0, 1), (0, 2), (1, 3), (2, 3)]), 0).unwrap();
    assert_eq!(t.idom(0), None);
    assert_eq!(t.idom(1), Some(0));
    assert_eq!(t.idom(2), Some(0));
    assert_eq!(t.idom(3), Some(0));
    assert_eq!(t.merge_nodes(), vec![3]);
    assert!(t.back_edges().is_empty());
    assert!(t.dominates(0, 3));
    assert!(!t.dominates(1, 3));
}

#[test]
fn simple_loop_back_edge_and_body() {
    let t = UnlaceDomTree::build(graph(4, &[(0, 1), (1, 2), (2, 1), (1, 3)]), 0).unwrap();
    assert_eq!(t.back_edges(), vec![(2, 1)]);
    assert_eq!(t.loop_headers(), vec![1]);
    assert_eq!(t.natural_loop(1, 2), BTreeSet::from([1, 2]));
    assert_eq!(t.idom(3), Some(1));
    assert!(t.merge_nodes().is_empty());
}

#[test]
fn self_loop_is_a_loop_of_one() {
    let t = UnlaceDomTree::build(graph(3, &[(0, 1), (1, 1), (1, 2)]), 0).unwrap();
    assert_eq!(t.back_edges(), vec![(1, 1)]);
    assert_eq!(t.natural_loop(1, 1), BTreeSet::from([1]));
}

#[test]
fn unreachable_nodes_have_no_idom_and_no_merge() {
    let t = UnlaceDomTree::build(graph(3, &[(0, 1), (2, 1)]), 0).unwrap();
    assert_eq!(t.rpo(), &[0, 1]);
    assert!(!t.is_reachable(2));
    assert_eq!(t.idom(2), None);
    assert!(!t.dominates(0, 2));
    assert!(t.merge_nodes().is_empty());
}

#[test]
fn two_entry_cycle_is_not_a_loop() {
    // 1 and 2 are both entered from 0, and each reaches the other: no node dominates the other,
    // so neither edge is a back edge, and both nodes are merges.
    let t = UnlaceDomTree::build(graph(3, &[(0, 1), (0, 2), (1, 2), (2, 1)]), 0).unwrap();
    assert!(t.back_edges().is_empty());
    assert_eq!(t.idom(1), Some(0));
    assert_eq!(t.idom(2), Some(0));
    assert_eq!(t.merge_nodes(), vec![1, 2]);
}

#[test]
fn diamond_inside_a_loop() {
    // 0 -> 1 (header) -> {2,3} -> 4 (latch) -> 1; 1 -> 5 exits.
    let edges = [(0, 1), (1, 2), (1, 3), (2, 4), (3, 4), (4, 1), (4, 5)];
    let t = UnlaceDomTree::build(graph(6, &edges), 0).unwrap();
    assert_eq!(t.back_edges(), vec![(4, 1)]);
    assert_eq!(t.loop_headers(), vec![1]);
    assert_eq!(t.natural_loop(1, 4), BTreeSet::from([1, 2, 3, 4]));
    assert_eq!(t.idom(4), Some(1));
    assert_eq!(t.idom(5), Some(4));
    assert_eq!(t.merge_nodes(), vec![4]);
}

#[test]
fn out_of_range_targets_and_entry_are_handled() {
    assert!(UnlaceDomTree::build(vec![vec![]], 3).is_none());
    let t = UnlaceDomTree::build(vec![vec![5, 1, 1], vec![]], 0).unwrap();
    assert_eq!(t.rpo(), &[0, 1]);
    assert_eq!(t.idom(1), Some(0));
}

#[test]
fn natural_loop_is_empty_for_a_non_back_edge() {
    let t = UnlaceDomTree::build(graph(3, &[(0, 1), (1, 2)]), 0).unwrap();
    assert!(t.natural_loop(1, 2).is_empty());
}
