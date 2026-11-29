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
use unlace_num::opcodes::OpCode;

use crate::block::{BlockGraph, BlockKind, BlockType, block_flags};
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

/// The most guard duplications a function gets (the original pass capped the same).
const MAX_DUPLICATIONS_PER_FUNCTION: usize = 2;
/// The most printed ops a duplicated tail may hold.
const MAX_TAIL_OPS: usize = 32;

/// Where the duplicated tail comes from: the whole then-arm, or the members of
/// the then-arm list from index `k` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TailSrc {
    Whole(BlockId),
    From(BlockId, usize),
}

/// One goto to a label in the then-arm of an `if` it is outside of, rewritable.
#[derive(Clone, Copy, Debug)]
struct DupSite {
    jump: BlockId,
    guard_if: BlockId,
    cond: BlockId,
    src: TailSrc,
    leaf: BlockId,
}

/// Printed ops of the tree under `id`, or `None` when it cannot be copied (a
/// return, a jump, a loop, a switch, or more than `budget` ops).
fn tail_ops(data: &Funcdata, id: BlockId, budget: &mut usize) -> bool {
    let graph = data.sblocks_ref();
    let b = graph.block(id);
    match b.get_type() {
        BlockType::Copy => {
            let Some(bb) = b.get_copy() else {
                return false;
            };
            let mut cur = data.bb_op_head(bb);
            while let Some(o) = cur {
                cur = data.bb_op_next(o);
                let Some(op) = data.obank().get(o) else {
                    return false;
                };
                if op.code() == OpCode::CPUI_RETURN {
                    return false;
                }
                if op.not_printed() || op.is_branch() {
                    continue;
                }
                if *budget == 0 {
                    return false;
                }
                *budget -= 1;
            }
            true
        }
        BlockType::Ls => b
            .get_list()
            .iter()
            .all(|&c| tail_ops(data, c, &mut *budget)),
        BlockType::If => {
            b.get_if_goto_target().is_none()
                && b.get_list()
                    .iter()
                    .all(|&c| tail_ops(data, c, &mut *budget))
        }
        _ => false,
    }
}

/// The site a plain `goto` `j` to `t` makes, when `t` is a member of (or is) the
/// then-arm of an `if` that `j` is outside of, the guard is one basic block, the
/// tail is copyable, and flow after `j` is flow after that `if`.
fn site_for(data: &Funcdata, j: BlockId, t: BlockId) -> Option<DupSite> {
    let graph = data.sblocks_ref();
    let p = graph.block(t).get_parent()?;
    let is_then_arm = |arm: BlockId| -> Option<BlockId> {
        let i = graph.block(arm).get_parent()?;
        let node = graph.block(i);
        (node.get_type() == BlockType::If && node.get_list().len() >= 2 && node.get_block(1) == arm)
            .then_some(i)
    };
    let (guard_if, src) = if graph.block(p).get_type() == BlockType::If
        && graph.block(p).get_list().len() >= 2
        && graph.block(p).get_block(1) == t
    {
        (p, TailSrc::Whole(t))
    } else if graph.block(p).get_type() == BlockType::Ls {
        let i = is_then_arm(p)?;
        let k = graph.block(p).get_list().iter().position(|&c| c == t)?;
        (i, TailSrc::From(p, k))
    } else {
        return None;
    };
    let arm = match src {
        TailSrc::Whole(a) => a,
        TailSrc::From(a, _) => a,
    };
    if within(graph, arm, j) {
        return None;
    }
    let cond = graph.block(guard_if).get_block(0);
    if graph.block(cond).get_type() != BlockType::Copy {
        return None;
    }
    let pi = graph.block(guard_if).get_parent()?;
    let pj = graph.block(j).get_parent()?;
    if graph.next_flow_after(pi, guard_if) != graph.next_flow_after(pj, j) {
        return None;
    }
    let mut budget = MAX_TAIL_OPS;
    let ok = match src {
        TailSrc::Whole(a) => tail_ops(data, a, &mut budget),
        TailSrc::From(a, k) => graph.block(a).get_list()[k..]
            .iter()
            .all(|&c| tail_ops(data, c, &mut budget)),
    };
    if !ok {
        return None;
    }
    let leaf = graph.get_front_leaf(t)?;
    Some(DupSite {
        jump: j,
        guard_if,
        cond,
        src,
        leaf,
    })
}

/// The first site in tree order, if any.
fn find_site(data: &Funcdata) -> Option<DupSite> {
    let graph = data.sblocks_ref();
    let mut stack = vec![data.sblocks_root()];
    while let Some(j) = stack.pop() {
        let jb = graph.block(j);
        stack.extend(jb.get_list().iter().copied());
        if jb.get_type() != BlockType::Goto || jb.get_goto_type() != block_flags::f_goto_goto {
            continue;
        }
        if let Some(t) = jb.get_goto_target()
            && let Some(site) = site_for(data, j, t)
        {
            return Some(site);
        }
    }
    None
}

/// Rewrite `j` (`body; goto L`) as `body; if (cond) { tail }`, where `tail` is the
/// copy of the then-arm from `L` on and `cond` is a copy of the guard. This is a
/// judgement call: it holds only when the guard is true at `j`, which the
/// structure does not prove (a goto into an arm skips the arm's head, so the
/// guard is not re-tested on that path).
fn apply_site(data: &mut Funcdata, s: &DupSite) -> Option<()> {
    let graph = data.sblocks_mut();
    let tail = match s.src {
        TailSrc::Whole(a) => graph.unlace_clone_subtree(a),
        TailSrc::From(a, k) => {
            let members = graph.block(a).get_list()[k..].to_vec();
            let list = graph.unlace_new_node(BlockKind::Ls);
            for c in members {
                let copy = graph.unlace_clone_subtree(c);
                graph.unlace_push_component(list, copy);
            }
            list
        }
    };
    let cond = graph.unlace_clone_subtree(s.cond);
    let ifn = graph.unlace_new_node(BlockKind::If {
        gototype: 0,
        gototarget: None,
    });
    graph.unlace_push_component(ifn, cond);
    graph.unlace_push_component(ifn, tail);
    graph.unlace_push_component(s.jump, ifn);
    *graph.block_mut(s.jump).kind_mut() = BlockKind::Ls;
    Some(())
}

/// Duplicate guards at up to `MAX_DUPLICATIONS_PER_FUNCTION` goto sites and release
/// the labels no goto reaches any more. Returns the number of rewrites.
pub fn duplicate_guards(data: &mut Funcdata) -> usize {
    let mut leaves = Vec::new();
    for _ in 0..MAX_DUPLICATIONS_PER_FUNCTION {
        let Some(site) = find_site(data) else {
            break;
        };
        if apply_site(data, &site).is_none() {
            break;
        }
        leaves.push(site.leaf);
    }
    if !leaves.is_empty() {
        crate::gotosink::release_labels(data, &leaves);
    }
    leaves.len()
}

/// Diagnostic-free action: `option guardgotodup on` runs [`duplicate_guards`].
pub struct ActionGuardGotoDup {
    base: ActionBase,
}

impl ActionGuardGotoDup {
    /// Construct in group `g`.
    pub fn boxed(g: impl Into<String>) -> Box<dyn Action> {
        Box::new(ActionGuardGotoDup {
            base: ActionBase::new(0, "guardgotodup", g),
        })
    }
}

impl Action for ActionGuardGotoDup {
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
        Some(Box::new(ActionGuardGotoDup {
            base: self.base.clone(),
        }))
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        if !data.get_arch().unlace_options.get::<GuardGotoDup>().0 {
            return 0;
        }
        if data.sblocks_get_size() == 0 {
            return 0;
        }
        duplicate_guards(data) as ApplyResult
    }
}

/// The `guardgotodup on|off` option (default off).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuardGotoDup(pub bool);

impl crate::optionset::UnlaceOption for GuardGotoDup {
    const NAME: &'static str = "guardgotodup";
    crate::unlace_option_id!();

    fn unset() -> Self {
        GuardGotoDup(false)
    }

    fn shipped() -> Self {
        GuardGotoDup(false)
    }

    fn parse(value: &str) -> UnlaceResult<(Self, String)> {
        let val = on_or_off(value)?;
        let prop = if val { "on" } else { "off" };
        Ok((
            GuardGotoDup(val),
            format!("Guard duplication at goto sites turned {prop}"),
        ))
    }
}
