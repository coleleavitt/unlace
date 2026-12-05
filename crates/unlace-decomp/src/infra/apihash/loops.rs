//! Hash-loop recognizer for API-hashing shellcode (ported from the archived
//! research decompiler's `recognize_api_hash_loops`).
//!
//! A loop header whose block combines a hashing transform with the loop is a
//! hint that the function resolves imports by hash. The original ran on SSA
//! with a dominator tree from `unlace-ir`; main has no such type at this
//! layer, so this module takes a reduced CFG ([`HashCfg`]) that the caller
//! builds from whatever IR it holds. Dominators are computed here with the
//! classic iterative set algorithm, so the recognizer needs nothing but the
//! block graph and each block's operation kinds.
//!
//! Conservative by design: only the loop header block's own operations are
//! inspected, and a back edge counts only when the header dominates its source.

use std::collections::{BTreeMap, BTreeSet};

use super::HashAlgo;

/// Identifies a block in a [`HashCfg`]. Ids must be unique within one graph.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HashBlockId(pub u32);

/// The operations the recognizer distinguishes. Everything else is [`HashOp::Other`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HashOp {
    /// Logical or arithmetic shift right.
    ShiftRight,
    /// Shift left.
    ShiftLeft,
    /// Bitwise or.
    Or,
    /// Integer multiplication. `constant` is the value of a constant operand, if any.
    Mul { constant: Option<u64> },
    /// Bitwise exclusive or. `constant` is the value of a constant operand, if any.
    Xor { constant: Option<u64> },
    /// Bitwise and. `constant` is the value of a constant operand, if any.
    And { constant: Option<u64> },
    /// Any operation the recognizer does not look at.
    Other,
}

/// One basic block of a [`HashCfg`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashBlock {
    /// This block's id.
    pub id: HashBlockId,
    /// Blocks control can flow to from this block.
    pub successors: Vec<HashBlockId>,
    /// The block's operations, in order.
    pub ops: Vec<HashOp>,
}

/// A function's control-flow graph, reduced to what the recognizer needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashCfg {
    /// The entry block. Blocks not reachable from it are ignored.
    pub entry: HashBlockId,
    /// All blocks of the function.
    pub blocks: Vec<HashBlock>,
}

/// A recognised API-hashing loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiHashFinding {
    /// The loop header block (the target of a back edge).
    pub loop_header: HashBlockId,
    /// The hash algorithm the loop body suggests.
    pub algo_hint: HashAlgo,
}

/// Find loop headers whose own block contains a hashing transform.
///
/// A block is a loop header when some reachable predecessor reaches it along a
/// back edge, i.e. the block dominates that predecessor. A multiply by 33 suggests
/// DJB2; otherwise a rotate idiom (shift right, shift left and or in one block)
/// suggests ROR13; otherwise a shift right beside an xor or and with the reflected CRC-32
/// polynomial ([`CRC32_POLYNOMIAL`]) suggests CRC32. Findings come back in ascending header order.
pub fn recognize_api_hash_loops(cfg: &HashCfg) -> Vec<ApiHashFinding> {
    let dominators = dominator_sets(cfg);

    let mut predecessors: BTreeMap<HashBlockId, BTreeSet<HashBlockId>> = BTreeMap::new();
    for block in &cfg.blocks {
        if !dominators.contains_key(&block.id) {
            continue;
        }
        for &succ in &block.successors {
            predecessors.entry(succ).or_default().insert(block.id);
        }
    }

    let mut findings = Vec::new();
    for block in &cfg.blocks {
        if !dominators.contains_key(&block.id) {
            continue;
        }
        let is_header = predecessors.get(&block.id).is_some_and(|preds| {
            preds.iter().any(|pred| {
                dominators
                    .get(pred)
                    .is_some_and(|dom| dom.contains(&block.id))
            })
        });
        if !is_header {
            continue;
        }
        if let Some(algo_hint) = algo_hint(block) {
            findings.push(ApiHashFinding {
                loop_header: block.id,
                algo_hint,
            });
        }
    }
    findings
}

/// The algorithm a single block's operations suggest, if any. A multiply by 33
/// wins over a rotate idiom, matching the original recognizer.
fn algo_hint(block: &HashBlock) -> Option<HashAlgo> {
    let has_mul33 = block
        .ops
        .iter()
        .any(|op| matches!(op, HashOp::Mul { constant: Some(33) }));
    if has_mul33 {
        return Some(HashAlgo::Djb2);
    }
    let has_right = block.ops.contains(&HashOp::ShiftRight);
    let has_left = block.ops.contains(&HashOp::ShiftLeft);
    let has_or = block.ops.contains(&HashOp::Or);
    if has_right && has_left && has_or {
        return Some(HashAlgo::Ror13);
    }
    let has_polynomial = block.ops.iter().any(|op| {
        matches!(
            op,
            HashOp::Xor {
                constant: Some(CRC32_POLYNOMIAL)
            } | HashOp::And {
                constant: Some(CRC32_POLYNOMIAL)
            }
        )
    });
    (has_right && has_polynomial).then_some(HashAlgo::Crc32)
}

/// The reflected CRC-32 polynomial a bitwise CRC loop xors in (or masks with) at each set bit.
pub const CRC32_POLYNOMIAL: u64 = 0xEDB8_8320;

/// Dominator set of every block reachable from the entry, keyed by block.
/// A block's set contains the block itself and every block on all paths from
/// the entry to it. Unreachable blocks are absent from the result.
fn dominator_sets(cfg: &HashCfg) -> BTreeMap<HashBlockId, BTreeSet<HashBlockId>> {
    let successors: BTreeMap<HashBlockId, &[HashBlockId]> = cfg
        .blocks
        .iter()
        .map(|block| (block.id, block.successors.as_slice()))
        .collect();

    let mut reachable: BTreeSet<HashBlockId> = BTreeSet::new();
    let mut stack = vec![cfg.entry];
    while let Some(node) = stack.pop() {
        let Some(next) = successors.get(&node) else {
            continue;
        };
        if !reachable.insert(node) {
            continue;
        }
        stack.extend(next.iter().copied());
    }

    let mut predecessors: BTreeMap<HashBlockId, Vec<HashBlockId>> = BTreeMap::new();
    for &node in &reachable {
        if let Some(next) = successors.get(&node) {
            for &succ in next.iter() {
                if reachable.contains(&succ) {
                    predecessors.entry(succ).or_default().push(node);
                }
            }
        }
    }

    let mut dom: BTreeMap<HashBlockId, BTreeSet<HashBlockId>> = BTreeMap::new();
    for &node in &reachable {
        let initial = if node == cfg.entry {
            BTreeSet::from([node])
        } else {
            reachable.clone()
        };
        dom.insert(node, initial);
    }

    let mut changed = true;
    while changed {
        changed = false;
        for &node in &reachable {
            if node == cfg.entry {
                continue;
            }
            let mut meet: Option<BTreeSet<HashBlockId>> = None;
            if let Some(preds) = predecessors.get(&node) {
                for pred in preds {
                    let pred_dom = &dom[pred];
                    meet = Some(match meet {
                        None => pred_dom.clone(),
                        Some(acc) => acc.intersection(pred_dom).copied().collect(),
                    });
                }
            }
            let mut updated = meet.unwrap_or_default();
            updated.insert(node);
            if updated != dom[&node] {
                dom.insert(node, updated);
                changed = true;
            }
        }
    }
    dom
}

#[cfg(test)]
mod tests;
