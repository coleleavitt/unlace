//! S8 goto sinking and backward-goto loops (unlace `gotosink`).
//!
//! Two print-tree rewrites of a structured list, run after every other
//! structuring pass:
//!
//! * **Sinking.** `if (c) goto L; S1..Sk; L: T` with the `if` and `L` in one
//!   list becomes `if (!c) { S1..Sk } L: T`: the jump skips exactly the
//!   statements between, which is what an `if` around them does.  At most
//!   [`MAX_SUNK`] components move, and the condition must be one basic block,
//!   whose branch is negated (`Funcdata::block_basic_negate_lastop`).
//! * **Backward goto.** `L: S1..Sk; if (c) goto L;` in one list becomes
//!   `do { S1..Sk } while (c);`, and `L: S1..Sk; goto L;` becomes
//!   `while( true ) { S1..Sk }` (the jump at the end is then the loop's own
//!   back edge, which the print-time goto census leaves out).  In the infinite
//!   loop every other jump to `L` whose innermost loop is the new one becomes
//!   `continue;`.  A region with a `break;` or `continue;` not enclosed by its
//!   own loop or switch is left alone, because the new loop would capture it.
//!
//! An `if` on an exceptional edge (`itaniumeh`, `javatry`) is left where it is,
//! and a function holding one keeps its nested lists: the try printers match
//! that shape.
//!
//! Both rewrites only move list members under a new node; a label no carrier
//! reaches any more is released (`gotolabel::release_converted_labels`).

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::block::{BlockGraph, BlockKind, BlockType, block_flags};
use crate::context::BlockId;
use crate::funcdata::Funcdata;

/// The most components an `if` sinks over.
const MAX_SUNK: usize = 16;

fn if_goto(graph: &BlockGraph, id: BlockId) -> Option<BlockId> {
    let b = graph.block(id);
    (b.get_type() == BlockType::If
        && b.get_size() == 1
        && b.get_if_goto_type() == block_flags::f_goto_goto)
        .then(|| b.get_if_goto_target())
        .flatten()
}

fn plain_goto(graph: &BlockGraph, id: BlockId) -> Option<BlockId> {
    let b = graph.block(id);
    (b.get_type() == BlockType::Goto && b.get_goto_type() == block_flags::f_goto_goto)
        .then(|| b.get_goto_target())
        .flatten()
}

/// Is the `if` `id` an exceptional edge (`eh_unwinding()`, `java_try()`,
/// `java_throws()`)? The try printers read those as they are, so they never move.
#[doc(hidden)]
pub fn exceptional_if(data: &Funcdata, id: BlockId) -> bool {
    use crate::userop::{BUILTIN_EH_UNWINDING, BUILTIN_JAVA_THROWS, BUILTIN_JAVA_TRY};
    use unlace_num::opcodes::OpCode;
    let graph = data.sblocks_ref();
    let cond = graph.block(id).get_block(0);
    let Some(bb) = graph
        .get_exit_leaf(cond)
        .and_then(|l| graph.block(l).get_copy())
    else {
        return false;
    };
    let Some(op) = data.bb_op_tail(bb).and_then(|o| data.obank().get(o)) else {
        return false;
    };
    if op.code() != OpCode::CPUI_CBRANCH {
        return false;
    }
    let mut vn = op.get_in(1);
    for _ in 0..4 {
        let Some(def) = vn
            .and_then(|v| data.vbank().get(v))
            .and_then(|v| v.get_def())
            .and_then(|d| data.obank().get(d))
        else {
            return false;
        };
        match def.code() {
            OpCode::CPUI_BOOL_NEGATE | OpCode::CPUI_COPY => vn = def.get_in(0),
            OpCode::CPUI_CALLOTHER => {
                return def
                    .get_in(0)
                    .and_then(|v| data.vbank().get(v))
                    .is_some_and(|v| {
                        v.is_constant()
                            && [BUILTIN_EH_UNWINDING, BUILTIN_JAVA_TRY, BUILTIN_JAVA_THROWS]
                                .iter()
                                .any(|&b| v.get_offset() == b as u64)
                    });
            }
            _ => return false,
        }
    }
    false
}

/// Is there a `break;` or `continue;` under `nodes` that no loop or switch
/// inside them encloses?
fn free_jumps(graph: &BlockGraph, nodes: &[BlockId]) -> bool {
    let mut stack: Vec<(BlockId, bool, bool)> = nodes.iter().map(|&n| (n, false, false)).collect();
    while let Some((id, in_loop, in_switch)) = stack.pop() {
        let b = graph.block(id);
        let kind = match b.get_type() {
            BlockType::Goto => b.get_goto_type(),
            BlockType::If => b.get_if_goto_type(),
            _ => 0,
        };
        let has_target = b.get_goto_target().is_some() || b.get_if_goto_target().is_some();
        if has_target && kind == block_flags::f_break_goto && !in_loop && !in_switch {
            return true;
        }
        if has_target && kind == block_flags::f_continue_goto && !in_loop {
            return true;
        }
        let (l, s) = match b.get_type() {
            BlockType::WhileDo | BlockType::DoWhile | BlockType::InfLoop => (true, in_switch),
            BlockType::Switch => (in_loop, true),
            _ => (in_loop, in_switch),
        };
        for i in 0..b.get_size() {
            stack.push((b.get_block(i), l, s));
        }
    }
    false
}

fn lists(graph: &BlockGraph, root: BlockId) -> Vec<BlockId> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let b = graph.block(id);
        if matches!(b.get_type(), BlockType::Ls | BlockType::Graph) {
            out.push(id);
        }
        for i in 0..b.get_size() {
            stack.push(b.get_block(i));
        }
    }
    out
}

/// Every block under `roots`, the roots included.
fn subtree(graph: &BlockGraph, roots: &[BlockId]) -> std::collections::BTreeSet<BlockId> {
    let mut out = std::collections::BTreeSet::new();
    let mut stack: Vec<BlockId> = roots.to_vec();
    while let Some(id) = stack.pop() {
        if out.insert(id) {
            let b = graph.block(id);
            stack.extend((0..b.get_size()).map(|i| b.get_block(i)));
        }
    }
    out
}

/// Does a plain goto among `comps` name a block outside them that a loop enclosing `list`
/// holds? That jump is a `continue;` or `break;` of the enclosing loop, which
/// `crossjumptail` (run after this pass) still prints as one; once `comps` sit under a new
/// loop, the new loop captures it and the jump stays a goto. Such a wrap is declined.
fn jumps_to_enclosing_loop(graph: &BlockGraph, list: BlockId, comps: &[BlockId]) -> bool {
    let inside = subtree(graph, comps);
    let mut loops = Vec::new();
    let mut cur = graph.block(list).get_parent();
    while let Some(c) = cur {
        if matches!(
            graph.block(c).get_type(),
            BlockType::WhileDo | BlockType::DoWhile | BlockType::InfLoop
        ) {
            loops.push(subtree(graph, &[c]));
        }
        cur = graph.block(c).get_parent();
    }
    if loops.is_empty() {
        return false;
    }
    inside.iter().any(|&g| {
        let Some(t) = plain_goto(graph, g).or_else(|| if_goto(graph, g)) else {
            return false;
        };
        let Some(leaf) = graph.get_front_leaf(t) else {
            return false;
        };
        !inside.contains(&leaf) && loops.iter().any(|l| l.contains(&leaf))
    })
}

/// Retag every plain goto to `head` under `loop_id` whose innermost loop is
/// `loop_id` as `continue`.
fn continues_to(graph: &mut BlockGraph, loop_id: BlockId, head: BlockId) {
    let mut stack = vec![loop_id];
    let mut hits = Vec::new();
    let mut case_hits = Vec::new();
    while let Some(id) = stack.pop() {
        let b = graph.block(id);
        if id != loop_id
            && matches!(
                b.get_type(),
                BlockType::WhileDo | BlockType::DoWhile | BlockType::InfLoop
            )
        {
            continue;
        }
        let target = plain_goto(graph, id).or_else(|| if_goto(graph, id));
        if target.and_then(|t| graph.get_front_leaf(t)) == Some(head) {
            hits.push(id);
        }
        if b.get_type() == BlockType::Switch {
            for (i, case) in b.switch_caseblocks().iter().enumerate() {
                if case.gototype == block_flags::f_goto_goto
                    && graph.get_front_leaf(case.block) == Some(head)
                {
                    case_hits.push((id, i));
                }
            }
        }
        for i in 0..b.get_size() {
            stack.push(b.get_block(i));
        }
    }
    for id in hits {
        match graph.block_mut(id).kind_mut() {
            BlockKind::Goto { gototype, .. } | BlockKind::If { gototype, .. } => {
                *gototype = block_flags::f_continue_goto
            }
            _ => {}
        }
    }
    for (switch, i) in case_hits {
        if let Some(case) = graph
            .block_mut(switch)
            .switch_caseblocks_mut()
            .and_then(|cases| cases.get_mut(i))
        {
            case.gototype = block_flags::f_continue_goto;
        }
    }
}

/// One backward-goto loop in `list`, if any; returns the released label target.
fn loop_once(data: &mut Funcdata, list: BlockId) -> Option<BlockId> {
    let graph = data.sblocks_ref();
    let comps: Vec<BlockId> = graph.block(list).get_list().to_vec();
    for j in 0..comps.len() {
        let (target, conditional) = match (if_goto(graph, comps[j]), plain_goto(graph, comps[j])) {
            (Some(_), _) if exceptional_if(data, comps[j]) => continue,
            (Some(t), _) => (t, true),
            (None, Some(t)) => (t, false),
            _ => continue,
        };
        let head = graph.get_front_leaf(target)?;
        let Some(i) = comps[..j]
            .iter()
            .position(|&c| graph.get_front_leaf(c) == Some(head))
        else {
            continue;
        };
        if free_jumps(graph, &comps[i..j]) {
            continue;
        }
        if jumps_to_enclosing_loop(graph, list, &comps[i..=j]) {
            continue;
        }
        if conditional
            && graph.block(graph.block(comps[j]).get_block(0)).get_type() != BlockType::Copy
        {
            continue;
        }
        let graph = data.sblocks_mut();
        if conditional {
            let cond = graph.block(comps[j]).get_block(0);
            graph.unlace_set_component(list, j, cond);
            let body = graph.unlace_wrap_components(list, i, j, BlockKind::Ls);
            let _ = graph.unlace_wrap_components(list, i, i, BlockKind::DoWhile);
            let _ = body;
        } else {
            let body = graph.unlace_wrap_components(list, i, j, BlockKind::Ls);
            let inf = graph.unlace_wrap_components(list, i, i, BlockKind::InfLoop);
            let _ = body;
            continues_to(graph, inf, head);
        }
        return Some(target);
    }
    None
}

/// One sinking in `list`, if any; returns the released label target.
fn sink_once(data: &mut Funcdata, list: BlockId) -> Option<BlockId> {
    let graph = data.sblocks_ref();
    let comps: Vec<BlockId> = graph.block(list).get_list().to_vec();
    for i in 0..comps.len() {
        let Some(target) = if_goto(graph, comps[i]) else {
            continue;
        };
        if exceptional_if(data, comps[i]) {
            continue;
        }
        let head = graph.get_front_leaf(target)?;
        let Some(j) = comps
            .iter()
            .skip(i + 2)
            .position(|&c| graph.get_front_leaf(c) == Some(head))
            .map(|p| p + i + 2)
        else {
            continue;
        };
        if j - i - 1 > MAX_SUNK {
            continue;
        }
        let cond = graph.block(comps[i]).get_block(0);
        if graph.block(cond).get_type() != BlockType::Copy {
            continue;
        }
        let Some(bb) = graph.block(cond).get_copy() else {
            continue;
        };
        let graph = data.sblocks_mut();
        let _clause = if j - i - 1 == 1 {
            comps[i + 1]
        } else {
            graph.unlace_wrap_components(list, i + 1, j - 1, BlockKind::Ls)
        };
        graph.unlace_move_component(list, i + 1, comps[i]);
        if let BlockKind::If {
            gototarget,
            gototype,
        } = graph.block_mut(comps[i]).kind_mut()
        {
            *gototarget = None;
            *gototype = block_flags::f_goto_goto;
        }
        data.block_basic_negate_lastop(bb);
        return Some(target);
    }
    None
}

/// Does any `if` under `root` sit on an exceptional edge? The try printers
/// read the nesting structuring left around one, so its lists stay unflattened.
fn has_exceptional_if(data: &Funcdata, root: BlockId) -> bool {
    let graph = data.sblocks_ref();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let b = graph.block(id);
        if b.get_type() == BlockType::If && exceptional_if(data, id) {
            return true;
        }
        for i in 0..b.get_size() {
            stack.push(b.get_block(i));
        }
    }
    false
}

/// Apply both rewrites to a fixpoint; returns how many fired.
#[doc(hidden)]
pub fn gotosink_apply(data: &mut Funcdata) -> i32 {
    let root = data.sblocks_root();
    if !has_exceptional_if(data, root) {
        data.sblocks_mut().unlace_flatten_lists(root);
    }
    let mut count = 0;
    let mut released = Vec::new();
    // Every rewrite removes a goto, so the rounds end.
    loop {
        let mut changed = false;
        for list in lists(data.sblocks_ref(), root) {
            while let Some(t) = loop_once(data, list).or_else(|| sink_once(data, list)) {
                released.push(t);
                count += 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    if !released.is_empty() {
        crate::gotolabel::release_converted_labels(data, &released);
        // A new loop prints its head's label above itself, as ActionFinalStructure
        // arranges for the loops collapse built.
        data.sblocks_mut().mark_label_bump_up(root, false);
    }
    count
}

/// Clear the label of each leaf in `heads` that no plain goto (not a `break`
/// or `continue`) reaches any more.
#[doc(hidden)]
pub fn release_labels(data: &mut Funcdata, heads: &[BlockId]) {
    let graph = data.sblocks_ref();
    let mut still = std::collections::BTreeSet::new();
    let mut stack = vec![data.sblocks_root()];
    while let Some(id) = stack.pop() {
        let b = graph.block(id);
        stack.extend((0..b.get_size()).map(|i| b.get_block(i)));
        still.extend(
            if_goto(graph, id)
                .or_else(|| plain_goto(graph, id))
                .and_then(|t| graph.get_front_leaf(t)),
        );
        still.extend(
            b.switch_caseblocks()
                .iter()
                .filter(|c| c.gototype == block_flags::f_goto_goto)
                .filter_map(|c| graph.get_front_leaf(c.block)),
        );
        if let BlockKind::MultiGoto { gotoedges, .. } = b.kind() {
            still.extend(gotoedges.iter().filter_map(|&t| graph.get_front_leaf(t)));
        }
    }
    for &h in heads {
        if !still.contains(&h) {
            data.sblocks_mut()
                .block_mut(h)
                .clear_flag(block_flags::f_unstructured_targ);
        }
    }
}

/// Runs [`gotosink_apply`] when option `gotosink` is on.
pub struct ActionGotoSink {
    base: ActionBase,
}

impl ActionGotoSink {
    pub fn boxed(g: impl Into<String>) -> Box<dyn Action> {
        Box::new(ActionGotoSink {
            base: ActionBase::new(0, "gotosink", g),
        })
    }
}

impl Action for ActionGotoSink {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Action>> {
        grouplist.contains(self.get_group()).then(|| {
            Box::new(ActionGotoSink {
                base: self.base.clone(),
            }) as Box<dyn Action>
        })
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        unlace_middle::debug_assert_settled!(data, Casts);
        if !data
            .get_arch()
            .unlace_options
            .get::<crate::gotosink::GotoSink>()
            .0
            || data.sblocks_get_size() == 0
        {
            return 0;
        }
        self.base.count += gotosink_apply(data);
        0
    }
}

crate::unlace_flag!(
    /// (unlace) Sink `if (c) goto L` over the statements it skips and turn a backward goto into a loop. (option `gotosink`).
    GotoSink,
    "gotosink",
    "goto sinking and backward-goto loops",
    unset: false,
    shipped: true
);
