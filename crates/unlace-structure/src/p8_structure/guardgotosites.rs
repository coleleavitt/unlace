//! Read-only census of goto-to-guarded-arm sites (issue #1355).
//!
//! The original `condition_dup` pass (`origin/master`, `unlace-struct`) rewrote a
//! `goto L` that leaves an `if` arm, where `L` sits inside that arm, into a copy of
//! the arm's guard and the tail after `L`. Whether that is worth porting depends on
//! how many such sites the structured tree of a real corpus holds, and that needs a
//! run. This module only counts them: it reads the final structured tree and changes
//! nothing, so it can be called from a diagnostic without touching any output.
//!
//! A site is a jump (`goto L` or `if (c) goto L`) whose target `L` lies inside
//! one arm of an `if` that the jump is not inside. A site is refused when a loop or
//! a switch lies between `L` and that arm, because the copy would then need a
//! `break` or `continue` target that the tail does not have. The census also flags
//! whether the guard is a single basic block; a multi-block guard is the case the
//! original pass also declined to model.
//!
//! The copy is only sound when the variables in the guard are not reassigned between
//! the `if` and the jump. This census does not check that; it is a count of shapes,
//! not of safe rewrites.

use crate::block::{BlockGraph, BlockType, block_flags};
use crate::context::BlockId;
use crate::funcdata::Funcdata;

/// One jump whose target lies in an arm of an `if` that does not contain the jump.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuardedArmSite {
    /// The jump block (a plain `goto` or a one-statement `if (c) goto`).
    pub jump: BlockId,
    /// The `if` whose arm holds the target.
    pub guard_if: BlockId,
    /// The arm that holds the target: `1` for the then arm, `2` for the else arm.
    pub arm: i32,
    /// The target leaf of the jump.
    pub target: BlockId,
    /// Whether the `if`'s condition is one basic block.
    pub guard_is_single_block: bool,
}

/// The census of one function's structured tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuardedArmCensus {
    /// Jumps in the tree (plain gotos and one-statement `if` gotos).
    pub jumps: usize,
    /// Jumps with a target inside an arm of an `if` they are not inside.
    pub candidates: usize,
    /// Candidates refused because a loop or a switch lies between the target and its arm.
    pub refused_loop_or_switch: usize,
    /// Candidates that pass the refusals, one entry each.
    pub sites: Vec<GuardedArmSite>,
}

/// Count the guarded-arm sites in the structured tree of `data`. Read-only.
pub fn census(data: &Funcdata) -> GuardedArmCensus {
    let graph = data.sblocks_ref();
    let mut out = GuardedArmCensus::default();
    let mut stack = vec![data.sblocks_root()];
    while let Some(id) = stack.pop() {
        stack.extend(graph.block(id).get_list().iter().copied());
        if let Some(target) = jump_target(graph, id) {
            out.jumps += 1;
            classify(graph, id, target, &mut out);
        }
    }
    out
}

/// The target of a plain `goto` node or of a one-statement `if (c) goto` node.
fn jump_target(graph: &BlockGraph, id: BlockId) -> Option<BlockId> {
    let b = graph.block(id);
    match b.get_type() {
        BlockType::Goto if b.get_goto_type() == block_flags::f_goto_goto => b.get_goto_target(),
        BlockType::If if b.get_size() == 1 && b.get_if_goto_type() == block_flags::f_goto_goto => {
            b.get_if_goto_target()
        }
        _ => None,
    }
}

/// Is `inner` `root` or a descendant of it?
fn within(graph: &BlockGraph, root: BlockId, inner: BlockId) -> bool {
    let mut cur = Some(inner);
    while let Some(c) = cur {
        if c == root {
            return true;
        }
        cur = graph.block(c).get_parent();
    }
    false
}

/// Record every `if` arm that holds `target` and does not hold `jump`.
fn classify(graph: &BlockGraph, jump: BlockId, target: BlockId, out: &mut GuardedArmCensus) {
    let mut child = target;
    while let Some(anc) = graph.block(child).get_parent() {
        let node = graph.block(anc);
        let is_arm = node.get_type() == BlockType::If
            && node.get_list().len() >= 2
            && node.get_block(0) != child;
        if is_arm && !within(graph, child, jump) {
            out.candidates += 1;
            let arm = if node.get_block(1) == child { 1 } else { 2 };
            if loop_or_switch_between(graph, target, child) {
                out.refused_loop_or_switch += 1;
            } else {
                let cond = node.get_block(0);
                out.sites.push(GuardedArmSite {
                    jump,
                    guard_if: anc,
                    arm,
                    target,
                    guard_is_single_block: graph.block(cond).get_type() == BlockType::Copy,
                });
            }
        }
        child = anc;
    }
}

/// Does a loop or a switch lie on the path from `target` up to and including `arm`?
fn loop_or_switch_between(graph: &BlockGraph, target: BlockId, arm: BlockId) -> bool {
    let mut cur = target;
    loop {
        if matches!(
            graph.block(cur).get_type(),
            BlockType::WhileDo | BlockType::DoWhile | BlockType::InfLoop | BlockType::Switch
        ) {
            return true;
        }
        if cur == arm {
            return false;
        }
        match graph.block(cur).get_parent() {
            Some(p) => cur = p,
            None => return false,
        }
    }
}
