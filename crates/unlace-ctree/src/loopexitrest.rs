//! (unlace `loopexitmerge`) Census of the guarded-rest form of the loop-exit merge (#1760).
//!
//! `loopexitmerge` only matches one `if` whose two arms hold all the loop's breaks and its goto.
//! The shape that occurs in real code is two separate ifs in an infinite loop:
//!
//! ```text
//! while (1) { P; if (c) break; Q; if (d) goto T; R; }
//! rest;
//! ```
//!
//! Turning the goto into a break and putting `if (!c) goto T;` after the loop is exact when every
//! break is such a top-level `if (c) break;` before the goto's `if`, and nothing between a break's
//! test and the goto's test (`Q`) writes what that test reads: then each `c` is still false at the
//! loop exit on the goto path, and true on its own break path. This module only counts the loops
//! that have that shape and passes that write check, and says why the others do not. It reads the
//! tree and the ops behind it and changes nothing. It runs only with `UNLACE_LOOPEXIT_TRACE` set.

use std::collections::{BTreeMap, BTreeSet};

use crate::block::{BlockKind, BlockType, block_flags};
use crate::context::{BlockId, HighVariableId, OpId, VarnodeId};
use crate::ctree::{CTree, ExprId, ExprKind, StmtId, StmtKind};
use crate::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;

/// Why a loop is or is not a candidate.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// The shape holds and no break test reads what `Q` writes.
    Safe,
    /// The loop has no break.
    NoBreaks,
    /// The loop does not have exactly one plain goto.
    Gotos(usize),
    /// The one goto is not the whole body of a top-level `if` without else.
    GotoNotTopLevelIf,
    /// A break is not a top-level `if (c) break;` before the goto's `if`.
    BreakShape(&'static str),
    /// A statement between a break test and the goto test is not modelled.
    UnknownStatement,
    /// A statement between a break test and the goto test writes what the test reads.
    WritesTestInput,
}

/// The loops of one tree by verdict.
pub fn census(tree: &CTree, fd: &Funcdata) -> BTreeMap<Verdict, usize> {
    let mut counts = BTreeMap::new();
    let Some(root) = tree.root() else {
        return counts;
    };
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if let StmtKind::Loop { body } = tree.stmt(id).kind {
            let verdict = classify(tree, fd, body);
            if std::env::var_os("UNLACE_LOOPEXIT_TRACE").is_some() {
                eprintln!(
                    "loopexit-rest: fn={} loop={id:?} verdict={verdict:?}",
                    fd.get_name()
                );
            }
            *counts.entry(verdict).or_insert(0) += 1;
        }
        stack.extend(tree.children(id));
    }
    counts
}

fn classify(tree: &CTree, fd: &Funcdata, body: StmtId) -> Verdict {
    if breaks_in(tree, body) == 0 {
        return Verdict::NoBreaks;
    }
    let plain: Vec<StmtId> = gotos_in(tree, body)
        .into_iter()
        .filter(|id| {
            matches!(
                tree.stmt(*id).kind,
                StmtKind::Goto { gototype, .. } if gototype == block_flags::f_goto_goto
            )
        })
        .collect();
    let &[goto] = plain.as_slice() else {
        return Verdict::Gotos(plain.len());
    };
    let StmtKind::Seq(items) = &tree.stmt(body).kind else {
        return Verdict::GotoNotTopLevelIf;
    };
    let Some(g) = items.iter().position(|&item| is_goto_if(tree, item, goto)) else {
        return Verdict::GotoNotTopLevelIf;
    };
    let mut tests = Vec::new();
    for (index, &item) in items.iter().enumerate() {
        match break_test(tree, item) {
            Some(cond) if index < g => tests.push((index, cond)),
            Some(_) => return Verdict::BreakShape("break-after-goto"),
            None if breaks_in(tree, item) > 0 => {
                return Verdict::BreakShape(if index < g {
                    "break-not-a-bare-if"
                } else {
                    "break-after-goto"
                });
            }
            None => {}
        }
    }
    if tests.is_empty() {
        return Verdict::BreakShape("no-break-test");
    }
    for (index, cond) in tests {
        let Some(read) = Reads::of_expr(tree, fd, cond) else {
            return Verdict::UnknownStatement;
        };
        let mut writes = Writes::default();
        for &between in &items[index + 1..=g] {
            if !writes.collect(tree, fd, between) {
                return Verdict::UnknownStatement;
            }
        }
        if writes.conflicts(&read) {
            return Verdict::WritesTestInput;
        }
    }
    Verdict::Safe
}

/// A `goto` stmt `goto` that is the whole then arm of the `if` `id`, which has no else arm.
fn is_goto_if(tree: &CTree, id: StmtId, goto: StmtId) -> bool {
    matches!(tree.stmt(id).kind, StmtKind::If { then, els: None, .. } if sole(tree, then) == goto)
}

/// `if (c) break;`: the condition of an if without else whose then arm is one break.
fn break_test(tree: &CTree, id: StmtId) -> Option<ExprId> {
    let StmtKind::If {
        cond,
        then,
        els: None,
        ..
    } = tree.stmt(id).kind
    else {
        return None;
    };
    matches!(
        tree.stmt(sole(tree, then)).kind,
        StmtKind::Goto { gototype, .. } if gototype == block_flags::f_break_goto
    )
    .then_some(cond)
}

/// The statement itself, or the only statement of a one-item sequence.
fn sole(tree: &CTree, id: StmtId) -> StmtId {
    match &tree.stmt(id).kind {
        StmtKind::Seq(list) if list.len() == 1 => sole(tree, list[0]),
        _ => id,
    }
}

fn flow_children(tree: &CTree, id: StmtId) -> Vec<StmtId> {
    match &tree.stmt(id).kind {
        StmtKind::Seq(list) => list.clone(),
        StmtKind::If { then, els, .. } => std::iter::once(*then).chain(*els).collect(),
        StmtKind::Label { body } => vec![*body],
        _ => Vec::new(),
    }
}

fn breaks_in(tree: &CTree, id: StmtId) -> usize {
    match tree.stmt(id).kind {
        StmtKind::Goto { gototype, .. } => usize::from(gototype == block_flags::f_break_goto),
        _ => flow_children(tree, id)
            .into_iter()
            .map(|child| breaks_in(tree, child))
            .sum(),
    }
}

fn gotos_in(tree: &CTree, id: StmtId) -> Vec<StmtId> {
    match tree.stmt(id).kind {
        StmtKind::Goto { .. } => vec![id],
        _ => flow_children(tree, id)
            .into_iter()
            .flat_map(|child| gotos_in(tree, child))
            .collect(),
    }
}

/// What a condition reads: the variables it names (through the expressions folded into it) and
/// whether it loads memory or names a variable memory can change.
#[derive(Default)]
pub struct Reads {
    highs: BTreeSet<HighVariableId>,
    memory: bool,
}

impl Reads {
    /// The reads of the condition expression `id`; `None` for an expression kind not modelled.
    pub fn of_expr(tree: &CTree, fd: &Funcdata, id: ExprId) -> Option<Reads> {
        let mut reads = Reads::default();
        let mut seen = BTreeSet::new();
        let mut todo = vec![id];
        while let Some(expr) = todo.pop() {
            match tree.expr(expr).kind {
                ExprKind::Branch(cb) => {
                    for branch in cond_branches(fd, cb)? {
                        let in1 = fd.obank().get(branch)?.get_in(1)?;
                        reads.cone(fd, in1, &mut seen);
                    }
                }
                ExprKind::Not(inner) => todo.push(inner),
                ExprKind::And(a, b) | ExprKind::Or(a, b) => todo.extend([a, b]),
                ExprKind::Const { .. } => {}
                _ => return None,
            }
        }
        Some(reads)
    }

    fn cone(&mut self, fd: &Funcdata, start: VarnodeId, seen: &mut BTreeSet<VarnodeId>) {
        let mut todo = vec![start];
        while let Some(vn) = todo.pop() {
            if !seen.insert(vn) {
                continue;
            }
            let Some(v) = fd.vbank().get(vn) else {
                continue;
            };
            if v.is_constant() {
                continue;
            }
            if v.is_implied() {
                let Some(def) = v.get_def().and_then(|d| fd.obank().get(d)) else {
                    continue;
                };
                if def.code() == OpCode::CPUI_LOAD {
                    self.memory = true;
                }
                todo.extend((0..def.num_input()).filter_map(|k| def.get_in(k)));
            } else {
                if let Some(high) = v.get_high() {
                    self.highs.insert(high);
                }
                if v.is_addr_tied() || v.is_persist() {
                    self.memory = true;
                }
            }
        }
    }
}

/// What a run of statements writes.
#[derive(Default)]
pub struct Writes {
    highs: BTreeSet<HighVariableId>,
    memory: bool,
}

impl Writes {
    /// Whether the writes touch anything `read` reads.
    pub fn conflicts(&self, read: &Reads) -> bool {
        (self.memory && read.memory) || self.highs.iter().any(|h| read.highs.contains(h))
    }

    /// Adds what the statement `id` writes; false for a statement kind not modelled.
    pub fn collect(&mut self, tree: &CTree, fd: &Funcdata, id: StmtId) -> bool {
        match &tree.stmt(id).kind {
            StmtKind::Goto { .. } | StmtKind::Return { .. } => true,
            StmtKind::Seq(list) => list.iter().all(|&child| self.collect(tree, fd, child)),
            StmtKind::Label { body } | StmtKind::Loop { body } | StmtKind::DoWhile { body, .. } => {
                self.collect(tree, fd, *body)
            }
            StmtKind::Ops { leaf } => match leaf_ops(fd, *leaf) {
                Some(ops) => {
                    for op in ops {
                        self.op(fd, op);
                    }
                    true
                }
                None => false,
            },
            StmtKind::Stmts { ops, .. } => {
                ops.iter().for_each(|&op| self.op(fd, op));
                true
            }
            StmtKind::If { pre, then, els, .. } => {
                pre.is_none_or(|p| self.collect(tree, fd, p))
                    && self.collect(tree, fd, *then)
                    && els.is_none_or(|e| self.collect(tree, fd, e))
            }
            StmtKind::While { pre, body, .. } => {
                pre.is_none_or(|p| self.collect(tree, fd, p)) && self.collect(tree, fd, *body)
            }
            StmtKind::For {
                init, step, body, ..
            } => {
                self.op(fd, *init);
                self.op(fd, *step);
                self.collect(tree, fd, *body)
            }
            StmtKind::Switch { parts } => parts.iter().all(|&p| self.collect(tree, fd, p)),
            _ => false,
        }
    }

    fn op(&mut self, fd: &Funcdata, op: OpId) {
        let Some(o) = fd.obank().get(op) else {
            return;
        };
        if o.is_call() || matches!(o.code(), OpCode::CPUI_STORE | OpCode::CPUI_CALLOTHER) {
            self.memory = true;
        }
        if let Some(v) = o.get_out().and_then(|out| fd.vbank().get(out))
            && !v.is_implied()
            && let Some(high) = v.get_high()
        {
            self.highs.insert(high);
        }
    }
}

/// The `CBRANCH` ops a condition block ends in: one for a leaf, one per leaf for a
/// `BlockCondition` chain. `None` for a block of any other kind.
fn cond_branches(fd: &Funcdata, cb: BlockId) -> Option<Vec<OpId>> {
    let block = fd.sblocks_ref().block(cb);
    match block.get_type() {
        BlockType::Condition => {
            let mut out = Vec::new();
            for &child in block.get_list() {
                out.extend(cond_branches(fd, child)?);
            }
            Some(out)
        }
        BlockType::Copy | BlockType::Basic => {
            let ops = leaf_ops(fd, cb)?;
            let tail = *ops.last()?;
            (fd.obank().get(tail)?.code() == OpCode::CPUI_CBRANCH).then(|| vec![tail])
        }
        _ => None,
    }
}

fn leaf_ops(fd: &Funcdata, leaf: BlockId) -> Option<Vec<OpId>> {
    let mut cur = match fd.sblocks_ref().block(leaf).kind() {
        BlockKind::Copy { copy: Some(under) } => fd.bb_op_head(*under),
        BlockKind::Basic(basic) => basic.op_head,
        _ => return None,
    };
    let mut ops = Vec::new();
    while let Some(op) = cur {
        ops.push(op);
        cur = fd.bb_op_next(op);
    }
    Some(ops)
}
