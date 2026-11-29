//! Dominator-ordered component walk and goto count for the region structurer (issue #1261).
//!
//! The region structurer visits its live components in list order. `domemit` (default-OFF)
//! visits them in dominator postorder instead, so inner regions are offered to the schema
//! matchers before the regions that dominate them. `run_region_structurer_best` keeps whichever
//! of the two results contains fewer `goto` blocks. This module holds the pure parts: the
//! ordering over a successor-list graph and the goto count over a finished block graph.

use crate::block::{BlockGraph, BlockType};
use crate::context::BlockId;
use crate::unlace_domtree::UnlaceDomTree;

/// The order in which components are visited: the reverse postorder of the dominator tree
/// rooted at `entry` (inner regions first), then any unreachable node in index order.
///
/// Returns every index in `0..succs.len()` exactly once. An `entry` outside the graph falls
/// back to index order.
pub fn dominator_order(succs: Vec<Vec<usize>>, entry: usize) -> Vec<usize> {
    let n = succs.len();
    let Some(tree) = UnlaceDomTree::build(succs, entry) else {
        return (0..n).collect();
    };
    let mut order: Vec<usize> = tree.rpo().to_vec();
    order.reverse();
    let mut seen = vec![false; n];
    for &i in &order {
        seen[i] = true;
    }
    order.extend((0..n).filter(|&i| !seen[i]));
    order
}

/// Number of `goto` blocks (`BlockType::Goto` and `BlockType::MultiGoto`) in the subtree
/// rooted at `root`. Used to choose between two structuring results of the same function.
pub fn count_structured_gotos(graph: &BlockGraph, root: BlockId) -> usize {
    let blk = graph.block(root);
    // A BlockIf that carries a goto target is an unstructured branch too.
    let own = usize::from(match blk.get_type() {
        BlockType::Goto | BlockType::MultiGoto => true,
        BlockType::If => blk.get_if_goto_target().is_some(),
        _ => false,
    });
    let mut total = own;
    for i in 0..blk.get_size() {
        total += count_structured_gotos(graph, blk.get_block(i));
    }
    total
}

#[cfg(test)]
mod tests;
