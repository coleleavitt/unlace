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

use unlace_base::error::UnlaceResult;

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::block::{BlockGraph, BlockType, block_flags};
use crate::context::BlockId;
use crate::funcdata::Funcdata;
use crate::options::on_or_off;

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

/// What one candidate `if` arm said about a jump.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmVerdict {
    /// The arm holds the target and no loop or switch lies between them.
    Site { guard_is_single_block: bool },
    /// The arm holds the target, but a loop or a switch lies between them.
    RefusedLoopOrSwitch,
}

/// One jump and every `if` arm verdict it earned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpRecord {
    pub jump: BlockId,
    pub target: BlockId,
    /// One entry per `if` ancestor of the target whose arm holds the target and
    /// does not hold the jump, innermost first.
    pub arms: Vec<(BlockId, i32, ArmVerdict)>,
}

/// The census of one function's structured tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuardedArmCensus {
    /// Jumps in the tree (plain gotos and one-statement `if` gotos).
    pub jumps: usize,
    /// Jumps with at least one arm verdict (a site or a refusal).
    pub jumps_with_arm: usize,
    /// Jumps with at least one site that passes the refusals.
    pub jumps_with_site: usize,
    /// Arm verdicts over all jumps, refused or not.
    pub arm_verdicts: usize,
    /// Arm verdicts refused because a loop or a switch lies between target and arm.
    pub refused_loop_or_switch: usize,
    /// Every jump in tree order, with its arm verdicts (for the trace).
    pub records: Vec<JumpRecord>,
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
            let rec = classify(graph, id, target);
            let sites = rec
                .arms
                .iter()
                .filter(|(_, _, v)| matches!(v, ArmVerdict::Site { .. }))
                .count();
            let refused = rec.arms.len() - sites;
            out.arm_verdicts += rec.arms.len();
            out.refused_loop_or_switch += refused;
            if !rec.arms.is_empty() {
                out.jumps_with_arm += 1;
            }
            if sites > 0 {
                out.jumps_with_site += 1;
            }
            out.records.push(rec);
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

/// Record a verdict for every `if` arm that holds `target` and does not hold `jump`.
fn classify(graph: &BlockGraph, jump: BlockId, target: BlockId) -> JumpRecord {
    let mut arms = Vec::new();
    let mut child = target;
    while let Some(anc) = graph.block(child).get_parent() {
        let node = graph.block(anc);
        let is_arm = node.get_type() == BlockType::If
            && node.get_list().len() >= 2
            && node.get_block(0) != child;
        if is_arm && !within(graph, child, jump) {
            let arm = if node.get_block(1) == child { 1 } else { 2 };
            let verdict = if loop_or_switch_between(graph, target, child) {
                ArmVerdict::RefusedLoopOrSwitch
            } else {
                let cond = node.get_block(0);
                ArmVerdict::Site {
                    guard_is_single_block: graph.block(cond).get_type() == BlockType::Copy,
                }
            };
            arms.push((anc, arm, verdict));
        }
        child = anc;
    }
    JumpRecord { jump, target, arms }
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

/// Diagnostic action: `option guardgotosites on` prints the census of
/// [`census`] to stderr for the function being structured. It never changes the
/// tree, so the output is byte-identical with the option on or off.
pub struct ActionGuardGotoSites {
    base: ActionBase,
}

impl ActionGuardGotoSites {
    /// Construct in group `g`.
    pub fn boxed(g: impl Into<String>) -> Box<dyn Action> {
        Box::new(ActionGuardGotoSites {
            base: ActionBase::new(0, "guardgotosites", g),
        })
    }
}

impl Action for ActionGuardGotoSites {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Action>> {
        if !grouplist.contains(self.get_group()) {
            return None;
        }
        Some(Box::new(ActionGuardGotoSites {
            base: self.base.clone(),
        }))
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        if !data.get_arch().unlace_options.get::<GuardGotoSites>().0 {
            return 0;
        }
        if data.sblocks_get_size() == 0 {
            return 0; // not structured
        }
        let c = census(data);
        eprintln!(
            "guardgotosites: jumps={} jumps_with_arm={} jumps_with_site={} arm_verdicts={} refused_loop_or_switch={}",
            c.jumps, c.jumps_with_arm, c.jumps_with_site, c.arm_verdicts, c.refused_loop_or_switch
        );
        if std::env::var_os("UNLACE_GUARDGOTO_TRACE").is_some() {
            for r in &c.records {
                if r.arms.is_empty() {
                    eprintln!(
                        "guardgotosites trace: jump {:?} -> {:?}: no if arm holds the target",
                        r.jump, r.target
                    );
                }
                for (anc, arm, v) in &r.arms {
                    eprintln!(
                        "guardgotosites trace: jump {:?} -> {:?}: if {:?} arm {arm}: {v:?}",
                        r.jump, r.target, anc
                    );
                }
            }
        }
        0
    }
}

/// The `guardgotosites on|off` option (default off).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuardGotoSites(pub bool);

impl crate::optionset::UnlaceOption for GuardGotoSites {
    const NAME: &'static str = "guardgotosites";
    crate::unlace_option_id!();

    fn unset() -> Self {
        GuardGotoSites(false)
    }

    fn shipped() -> Self {
        GuardGotoSites(false)
    }

    fn parse(value: &str) -> UnlaceResult<(Self, String)> {
        let (v, msg) = OptionGuardGotoSites.apply(value)?;
        Ok((GuardGotoSites(v), msg))
    }
}

/// The `guardgotosites on|off` parser.
pub struct OptionGuardGotoSites;

impl OptionGuardGotoSites {
    /// The option name.
    pub const NAME: &'static str = "guardgotosites";

    /// Parse `on`/`off`, returning the bool value and a confirmation message.
    pub fn apply(&self, p1: &str) -> UnlaceResult<(bool, String)> {
        let val = on_or_off(p1)?;
        let prop = if val { "on" } else { "off" };
        Ok((
            val,
            format!("Guarded-arm goto census (diagnostic, no output change) turned {prop}"),
        ))
    }
}
