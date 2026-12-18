//! Finding a `[[pattern]]` in a function and rewriting what it found.
//!
//! The pattern is tried at every op of its last op's opcode. The search binds
//! the ops one at a time: an op whose output a bound capture is, is the op
//! that writes that Varnode; any other is looked for among the ops of the
//! run of blocks around the op tried. Inputs match as in a `[[rule]]`, and
//! `OFFSET(base, N)` walks a pointer back through copies, casts and constant
//! steps to a Varnode that is `N` bytes below it.
//!
//! A match is rewritten only when doing so keeps what the function does
//! apart from what the replacement says:
//!
//! - between the first and the last op found, no other op stores, calls or
//!   joins memory (an INDIRECT), and none loads after the first STORE found;
//! - every STORE found is removed; any other op found is removed when nothing
//!   but the other removed ops reads it, and kept otherwise, which a LOAD may
//!   be only before the first STORE found;
//! - the INDIRECTs heritage hung on a removed STORE move to the first call of
//!   the replacement, which must exist, in the same block.
//!
//! The calls of the replacement are placed after the last op found, in
//! order; an `x = ...` statement turns the op that wrote `x` into the new
//! computation, whose captures must be written before it.

use std::collections::{BTreeMap, BTreeSet};

use unlace_base::types::{int4, uint4, uintb};
use unlace_num::opcodes::OpCode::{self, *};

use super::dag::{Call, Check, Cmp, DagProgram, Line, Node, Stmt, Term, Value};
use super::sizes::{Shape, float_operands};
use crate::context::{BlockId, OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::op::PcodeOp;

/// A run of blocks with more ops than this is not searched.
const MAX_RUN_OPS: usize = 512;

/// How far `OFFSET` follows a pointer to its base.
const OFFSET_DEPTH: usize = 8;

/// How many goals one try of a pattern may take before it gives up.
const MAX_STEPS: u32 = 20_000;

/// The ops a search may bind: the run of blocks and each op's place in it.
struct Run {
    ops: Vec<OpId>,
    at: BTreeMap<OpId, usize>,
    block_of: Vec<usize>,
}

/// A partial match.
#[derive(Clone)]
struct State {
    slots: Vec<Option<VarnodeId>>,
    roots: Vec<Option<OpId>>,
    inner: Vec<OpId>,
}

enum Goal<'p> {
    Node(&'p Node, VarnodeId),
    Line(usize, OpId),
}

/// What a match turns into, worked out before anything changes.
struct Plan {
    remove: Vec<OpId>,
    last: OpId,
    indirects: Vec<Vec<OpId>>,
}

fn op(data: &Funcdata, id: OpId) -> Option<&PcodeOp> {
    data.obank().get(id)
}

fn size_of(data: &Funcdata, vn: VarnodeId) -> Option<i32> {
    data.vbank().get(vn).map(|v| v.get_size())
}

fn constant(data: &Funcdata, vn: VarnodeId) -> Option<(i32, u64)> {
    data.vbank()
        .get(vn)
        .filter(|v| v.is_constant())
        .map(|v| (v.get_size(), v.get_offset()))
}

fn signed(size: i32, value: u64) -> i64 {
    let bits = 8 * size.clamp(1, 8) as u32;
    if bits >= 64 {
        value as i64
    } else {
        ((value << (64 - bits)) as i64) >> (64 - bits)
    }
}

fn touches_memory(code: OpCode) -> bool {
    matches!(
        code,
        CPUI_STORE | CPUI_CALL | CPUI_CALLIND | CPUI_CALLOTHER | CPUI_NEW | CPUI_INDIRECT
    )
}

/// Whether `block` ends the function without returning: no successor, and a
/// last op that is not a RETURN.
fn dead_end(data: &Funcdata, block: BlockId) -> bool {
    let graph = data.bblocks_ref();
    if graph.block(block).size_out() != 0 {
        return false;
    }
    let ops = data.bb_ops(block);
    ops.last()
        .and_then(|&last| op(data, last))
        .is_none_or(|last| last.code() != CPUI_RETURN)
}

/// The block before `block` in a run: its only predecessor, when every other
/// successor of that one is a dead end.
fn run_before(data: &Funcdata, block: BlockId) -> Option<BlockId> {
    let graph = data.bblocks_ref();
    let here = graph.block(block);
    if here.size_in() != 1 {
        return None;
    }
    let before = here.get_in(0);
    let out = graph.block(before);
    let others_end = (0..out.size_out())
        .map(|i| out.get_out(i))
        .all(|next| next == block || dead_end(data, next));
    (before != block && others_end).then_some(before)
}

/// The block after `block` in a run.
fn run_after(data: &Funcdata, block: BlockId) -> Option<BlockId> {
    let graph = data.bblocks_ref();
    let here = graph.block(block);
    let mut live = (0..here.size_out())
        .map(|i| here.get_out(i))
        .filter(|&next| !dead_end(data, next));
    let next = live.next()?;
    if live.next().is_some() || next == block {
        return None;
    }
    (run_before(data, next) == Some(block)).then_some(next)
}

impl Run {
    fn around(data: &Funcdata, block: BlockId, blocks: usize) -> Option<Run> {
        let mut run = vec![block];
        while run.len() < blocks {
            match run_before(data, run[0]) {
                Some(before) if !run.contains(&before) => run.insert(0, before),
                _ => break,
            }
        }
        let mut after = blocks.saturating_sub(1);
        while after > 0 {
            match run.last().and_then(|&last| run_after(data, last)) {
                Some(next) if !run.contains(&next) => run.push(next),
                _ => break,
            }
            after -= 1;
        }
        let mut ops = Vec::new();
        let mut block_of = Vec::new();
        for (index, &b) in run.iter().enumerate() {
            for o in data.bb_ops(b) {
                ops.push(o);
                block_of.push(index);
            }
            if ops.len() > MAX_RUN_OPS {
                return None;
            }
        }
        let at = ops.iter().enumerate().map(|(i, &o)| (o, i)).collect();
        Some(Run { ops, at, block_of })
    }
}

/// A `[[pattern]]` ready to run: its program and the ids of its helpers.
pub(super) struct DagMatcher<'a> {
    pub(super) program: &'a DagProgram,
    pub(super) helpers: &'a [(String, uint4)],
    pub(super) steps: std::cell::Cell<u32>,
}

impl DagMatcher<'_> {
    /// Try the pattern at `at` and rewrite what it finds. 1 when it fired.
    pub(super) fn apply(&self, at: OpId, data: &mut Funcdata) -> int4 {
        let Some((state, plan)) = self.find(at, data) else {
            return 0;
        };
        self.rewrite(&state, &plan, data);
        1
    }

    fn find(&self, at: OpId, data: &Funcdata) -> Option<(State, Plan)> {
        let program = self.program;
        let anchor = program.lines.len() - 1;
        let block = op(data, at)?.get_parent()?;
        let run = Run::around(data, block, program.blocks)?;
        let state = State {
            slots: vec![None; program.slots.len()],
            roots: vec![None; program.lines.len()],
            inner: Vec::new(),
        };
        let pending: Vec<usize> = (0..anchor).collect();
        self.steps.set(0);
        let mut found = None;
        self.solve(
            vec![Goal::Line(anchor, at)],
            pending,
            state,
            &run,
            data,
            &mut found,
        );
        found
    }

    /// Depth-first search over `goals`, then over the lines still `pending`.
    /// Fills `found` with the first full match whose plan holds.
    fn solve<'p>(
        &'p self,
        mut goals: Vec<Goal<'p>>,
        pending: Vec<usize>,
        mut st: State,
        run: &Run,
        data: &Funcdata,
        found: &mut Option<(State, Plan)>,
    ) {
        if found.is_some() || self.steps.get() >= MAX_STEPS {
            return;
        }
        self.steps.set(self.steps.get() + 1);
        let Some(goal) = goals.pop() else {
            self.next_line(pending, st, run, data, found);
            return;
        };
        match goal {
            Goal::Line(index, at) => {
                let line = &self.program.lines[index];
                if st.roots.iter().any(|&r| r == Some(at)) || !run.at.contains_key(&at) {
                    return;
                }
                let Some(o) = op(data, at) else { return };
                if o.code() != line.code {
                    return;
                }
                let skip = usize::from(matches!(line.code, CPUI_LOAD | CPUI_STORE));
                if o.num_input() as usize != line.inputs.len() + skip {
                    return;
                }
                if let Some(out) = o.get_out() {
                    if line.size.is_some_and(|s| size_of(data, out) != Some(s)) {
                        return;
                    }
                    if let Some(slot) = line.out {
                        match st.slots[slot] {
                            Some(held) if held != out => return,
                            _ => st.slots[slot] = Some(out),
                        }
                    }
                } else if line.out.is_some() {
                    return;
                }
                st.roots[index] = Some(at);
                let Some(operands) = (0..line.inputs.len())
                    .map(|i| o.get_in((i + skip) as int4))
                    .collect::<Option<Vec<_>>>()
                else {
                    return;
                };
                self.inputs(
                    &line.inputs,
                    &operands,
                    o.is_commutative(),
                    goals,
                    pending,
                    st,
                    run,
                    data,
                    found,
                );
            }
            Goal::Node(node, vn) => self.node(node, vn, goals, pending, st, run, data, found),
        }
    }

    /// Push the goals of an op's inputs, in both orders for a commutative op
    /// of two.
    #[allow(clippy::too_many_arguments)]
    fn inputs<'p>(
        &'p self,
        nodes: &'p [Node],
        operands: &[VarnodeId],
        commutative: bool,
        goals: Vec<Goal<'p>>,
        pending: Vec<usize>,
        st: State,
        run: &Run,
        data: &Funcdata,
        found: &mut Option<(State, Plan)>,
    ) {
        let orders: &[[usize; 2]] = if nodes.len() == 2 && commutative {
            &[[0, 1], [1, 0]]
        } else {
            &[[0, 1]]
        };
        for order in orders {
            let mut next: Vec<Goal<'p>> = goals.iter().map(Goal::clone_ref).collect();
            for (i, node) in nodes.iter().enumerate().rev() {
                let slot = if nodes.len() == 2 { order[i] } else { i };
                next.push(Goal::Node(node, operands[slot]));
            }
            self.solve(next, pending.clone(), st.clone(), run, data, found);
            if found.is_some() {
                return;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn node<'p>(
        &'p self,
        node: &'p Node,
        vn: VarnodeId,
        goals: Vec<Goal<'p>>,
        pending: Vec<usize>,
        mut st: State,
        run: &Run,
        data: &Funcdata,
        found: &mut Option<(State, Plan)>,
    ) {
        let Some(varnode) = data.vbank().get(vn) else {
            return;
        };
        let size = varnode.get_size();
        let fits = |want: &Option<i32>| want.is_none_or(|s| s == size);
        match node {
            Node::Capture { slot, size: want } => {
                if !fits(want) {
                    return;
                }
                match st.slots[*slot] {
                    None => st.slots[*slot] = Some(vn),
                    Some(held) => {
                        let same = held == vn
                            || constant(data, held).is_some_and(|c| constant(data, vn) == Some(c));
                        if !same {
                            return;
                        }
                    }
                }
                self.solve(goals, pending, st, run, data, found);
            }
            Node::Const { value, size: want } => {
                if fits(want)
                    && varnode.is_constant()
                    && value.bits(size) == Some(varnode.get_offset())
                {
                    self.solve(goals, pending, st, run, data, found);
                }
            }
            Node::Masked {
                value,
                mask,
                size: want,
            } => {
                if fits(want) && varnode.is_constant() && varnode.get_offset() & mask == *value {
                    self.solve(goals, pending, st, run, data, found);
                }
            }
            Node::Op {
                code,
                inputs,
                size: want,
            } => {
                if !fits(want) || !varnode.is_written() {
                    return;
                }
                let Some(def) = varnode.get_def() else { return };
                let Some(o) = op(data, def) else { return };
                let skip = usize::from(*code == CPUI_LOAD);
                if o.code() != *code || o.num_input() as usize != inputs.len() + skip {
                    return;
                }
                if matches!(code, CPUI_LOAD) && !run.at.contains_key(&def) {
                    return;
                }
                let Some(operands) = (0..inputs.len())
                    .map(|i| o.get_in((i + skip) as int4))
                    .collect::<Option<Vec<_>>>()
                else {
                    return;
                };
                if !st.inner.contains(&def) {
                    st.inner.push(def);
                }
                let commutative = o.is_commutative();
                self.inputs(
                    inputs,
                    &operands,
                    commutative,
                    goals,
                    pending,
                    st,
                    run,
                    data,
                    found,
                );
            }
            Node::Offset { base, bytes } => {
                if let Node::Capture { slot, .. } = base.as_ref()
                    && let Some(held) = st.slots[*slot]
                {
                    let (root, at) = pointer_root(data, vn);
                    let (held_root, held_at) = pointer_root(data, held);
                    if root == held_root && at.wrapping_sub(held_at) == *bytes {
                        self.solve(goals, pending, st, run, data, found);
                    }
                    return;
                }
                let mut cur = vn;
                let mut acc = 0i64;
                for _ in 0..=OFFSET_DEPTH {
                    if acc == *bytes {
                        let mut next: Vec<Goal<'p>> = goals.iter().map(Goal::clone_ref).collect();
                        next.push(Goal::Node(base, cur));
                        self.solve(next, pending.clone(), st.clone(), run, data, found);
                        if found.is_some() {
                            return;
                        }
                    }
                    let Some((from, step)) = pointer_step(data, cur) else {
                        return;
                    };
                    cur = from;
                    acc = acc.wrapping_add(step);
                }
            }
        }
    }

    /// Bind the next pending line: one whose output is bound first, at the op
    /// that writes it; otherwise the last, at each op of its opcode in the run.
    fn next_line(
        &self,
        mut pending: Vec<usize>,
        st: State,
        run: &Run,
        data: &Funcdata,
        found: &mut Option<(State, Plan)>,
    ) {
        let bound = pending.iter().position(|&i| {
            self.program.lines[i]
                .out
                .is_some_and(|slot| st.slots[slot].is_some())
        });
        let Some(pick) = bound.or_else(|| pending.len().checked_sub(1)) else {
            if let Some(plan) = self.plan(&st, run, data) {
                *found = Some((st, plan));
            }
            return;
        };
        let index = pending.remove(pick);
        let line: &Line = &self.program.lines[index];
        if bound.is_some() {
            let vn = line.out.and_then(|slot| st.slots[slot]);
            let Some(def) = vn
                .and_then(|vn| data.vbank().get(vn))
                .filter(|v| v.is_written())
                .and_then(|v| v.get_def())
            else {
                return;
            };
            self.solve(vec![Goal::Line(index, def)], pending, st, run, data, found);
            return;
        }
        for &candidate in &run.ops {
            if op(data, candidate).is_none_or(|o| o.code() != line.code || o.is_dead()) {
                continue;
            }
            self.solve(
                vec![Goal::Line(index, candidate)],
                pending.clone(),
                st.clone(),
                run,
                data,
                found,
            );
            if found.is_some() {
                return;
            }
        }
    }

    fn checks_hold(&self, st: &State, data: &Funcdata) -> bool {
        let value = |slot: usize| st.slots[slot].and_then(|vn| constant(data, vn));
        let term = |t: &Term| match t.slot {
            None => Some(t.add),
            Some(slot) => value(slot).map(|(size, v)| signed(size, v).wrapping_add(t.add)),
        };
        self.program.checks.iter().all(|check| match check {
            Check::Const(slot) => value(*slot).is_some(),
            Check::NonConst(slot) => st.slots[*slot].is_some() && value(*slot).is_none(),
            Check::Distinct(a, b) => match (st.slots[*a], st.slots[*b]) {
                (Some(x), Some(y)) => {
                    x != y
                        && (constant(data, x).is_none() || constant(data, x) != constant(data, y))
                }
                _ => false,
            },
            Check::Compare { lhs, cmp, rhs } => match (term(lhs), term(rhs)) {
                (Some(l), Some(r)) => match cmp {
                    Cmp::Eq => l == r,
                    Cmp::Ne => l != r,
                    Cmp::Lt => l < r,
                    Cmp::Le => l <= r,
                    Cmp::Gt => l > r,
                    Cmp::Ge => l >= r,
                },
                _ => false,
            },
        })
    }

    /// The writer of capture `slot`, when an op of the match is.
    fn writer(&self, st: &State, slot: usize) -> Option<OpId> {
        self.program
            .lines
            .iter()
            .position(|line| line.out == Some(slot))
            .and_then(|index| st.roots[index])
    }

    /// Whether the match may be rewritten, and how.
    fn plan(&self, st: &State, run: &Run, data: &Funcdata) -> Option<Plan> {
        if !self.checks_hold(st, data) {
            return None;
        }
        let mut matched: Vec<OpId> = st.roots.iter().flatten().copied().collect();
        for &o in &st.inner {
            if !matched.contains(&o) {
                matched.push(o);
            }
        }
        let place = |o: &OpId| run.at.get(o).copied();
        let placed: Vec<usize> = matched.iter().filter_map(place).collect();
        let (first, last) = (*placed.iter().min()?, *placed.iter().max()?);
        if run.block_of[last] - run.block_of[first] >= self.program.blocks {
            return None;
        }
        let is_store = |o: OpId| op(data, o).is_some_and(|p| p.code() == CPUI_STORE);
        let stores: Vec<OpId> = matched.iter().copied().filter(|&o| is_store(o)).collect();
        let first_store = stores.iter().filter_map(place).min();

        let mut indirects: Vec<OpId> = Vec::new();
        for &store in &stores {
            indirects.extend(indirects_on(data, &run.ops, store));
        }
        for i in first..=last {
            let o = run.ops[i];
            if matched.contains(&o) || indirects.contains(&o) {
                continue;
            }
            let code = op(data, o)?.code();
            if touches_memory(code) || (code == CPUI_LOAD && first_store.is_some_and(|s| i > s)) {
                return None;
            }
        }

        let rewritten: BTreeSet<OpId> = self
            .program
            .replace
            .iter()
            .filter_map(|stmt| match stmt {
                Stmt::Set { slot, .. } | Stmt::SetCall { slot, .. } => self.writer(st, *slot),
                Stmt::Call(_) => None,
            })
            .collect();
        let mut used: BTreeSet<usize> = BTreeSet::new();
        for stmt in &self.program.replace {
            match stmt {
                Stmt::Call(call) | Stmt::SetCall { call, .. } => {
                    call.args.iter().for_each(|v| slots_of(v, &mut used))
                }
                Stmt::Set { value, .. } => slots_of(value, &mut used),
            }
        }
        let mut kept: BTreeSet<OpId> = used
            .iter()
            .filter_map(|&slot| st.slots[slot])
            .filter_map(|vn| data.vbank().get(vn).filter(|v| v.is_written())?.get_def())
            .filter(|def| matched.contains(def) && !rewritten.contains(def))
            .collect();
        loop {
            let before = kept.len();
            for &o in &matched {
                if is_store(o) || rewritten.contains(&o) || kept.contains(&o) {
                    continue;
                }
                let gone = |reader: OpId| {
                    (matched.contains(&reader) && !kept.contains(&reader))
                        || rewritten.contains(&reader)
                };
                let out = op(data, o)?.get_out();
                let read_on = out
                    .and_then(|vn| data.vbank().get(vn))
                    .is_some_and(|v| v.descend_iter().any(|reader| !gone(reader)));
                if read_on {
                    kept.insert(o);
                }
            }
            if kept.len() == before {
                break;
            }
        }
        for &o in &kept {
            let code = op(data, o)?.code();
            if code == CPUI_LOAD && first_store.is_some_and(|s| place(&o).is_none_or(|p| p > s)) {
                return None;
            }
        }
        for &o in &rewritten {
            if !self.reads_before(o, st, run, data) {
                return None;
            }
        }

        let has_call = self
            .program
            .replace
            .iter()
            .any(|stmt| matches!(stmt, Stmt::Call(_)));
        let mut chains = Vec::new();
        if !indirects.is_empty() {
            let one_block = stores
                .iter()
                .filter_map(place)
                .map(|p| run.block_of[p])
                .collect::<BTreeSet<_>>()
                .len()
                == 1;
            if !has_call || !one_block {
                return None;
            }
            chains = indirect_chains(data, &run.ops, &stores, place)?;
        }
        let remove = matched
            .iter()
            .copied()
            .filter(|o| !kept.contains(o) && !rewritten.contains(o))
            .collect();
        let sized = self.program.replace.iter().all(|stmt| match stmt {
            Stmt::Call(call) | Stmt::SetCall { call, .. } => call
                .args
                .iter()
                .all(|arg| sized(arg, None, st, data, true).is_some()),
            Stmt::Set { slot, value } => {
                let want = st.slots[*slot].and_then(|vn| size_of(data, vn));
                sized(value, want, st, data, false).is_some()
            }
        });
        sized.then_some(Plan {
            remove,
            last: run.ops[last],
            indirects: chains,
        })
    }

    /// Whether every capture an `x = ...` statement for the op `at` reads is
    /// written before `at`.
    fn reads_before(&self, at: OpId, st: &State, run: &Run, data: &Funcdata) -> bool {
        let Some(here) = run.at.get(&at).copied() else {
            return false;
        };
        let mut used = BTreeSet::new();
        for stmt in &self.program.replace {
            match stmt {
                Stmt::Set { slot, value } if self.writer(st, *slot) == Some(at) => {
                    slots_of(value, &mut used)
                }
                Stmt::SetCall { slot, call } if self.writer(st, *slot) == Some(at) => {
                    call.args.iter().for_each(|v| slots_of(v, &mut used))
                }
                _ => {}
            }
        }
        used.iter().all(|&slot| {
            let def = st.slots[slot]
                .and_then(|vn| data.vbank().get(vn))
                .filter(|v| v.is_written())
                .and_then(|v| v.get_def());
            def.and_then(|d| run.at.get(&d)).is_none_or(|&p| p < here)
        })
    }

    fn helper(&self, name: &str) -> uint4 {
        self.helpers
            .iter()
            .find(|(helper, _)| helper == name)
            .map(|&(_, id)| id)
            .expect("every helper has an id once the rule is registered")
    }

    fn rewrite(&self, st: &State, plan: &Plan, data: &mut Funcdata) {
        let mut after = plan.last;
        let mut first_call = None;
        for stmt in &self.program.replace {
            match stmt {
                Stmt::Call(call) => {
                    let new = self.call_op(call, after, st, data);
                    data.op_insert_after(new, after);
                    first_call.get_or_insert(new);
                    after = new;
                }
                Stmt::SetCall { slot, call } => {
                    let Some(at) = self.writer(st, *slot) else {
                        continue;
                    };
                    let id = self.helper(&call.helper);
                    let mut inputs = vec![data.new_constant(4, id as uintb)];
                    for arg in &call.args {
                        let shaped = sized(arg, None, st, data, true).expect("sized by plan");
                        inputs.push(build(&shaped, at, st, data));
                    }
                    data.op_set_opcode_code(at, CPUI_CALLOTHER);
                    data.op_set_all_input(at, &inputs)
                        .expect("the op takes the helper's arguments");
                }
                Stmt::Set { slot, value } => {
                    let Some(at) = self.writer(st, *slot) else {
                        continue;
                    };
                    let want = st.slots[*slot].and_then(|vn| size_of(data, vn));
                    let shaped = sized(value, want, st, data, false).expect("sized by plan");
                    let (code, inputs) = match (&shaped.value, &shaped.inputs[..]) {
                        (Value::Op { code, .. }, inputs) => (
                            *code,
                            inputs.iter().map(|i| build(i, at, st, data)).collect(),
                        ),
                        _ => (CPUI_COPY, vec![build(&shaped, at, st, data)]),
                    };
                    data.op_set_opcode_code(at, code);
                    data.op_set_all_input(at, &inputs)
                        .expect("the op takes its new inputs");
                }
            }
        }
        if let Some(call) = first_call {
            for chain in &plan.indirects {
                fold_chain(data, chain, call);
            }
        }
        let mut left = plan.remove.clone();
        while !left.is_empty() {
            let before = left.len();
            left.retain(|&o| {
                let unread = op(data, o).is_none_or(|p| {
                    p.get_out()
                        .and_then(|vn| data.vbank().get(vn))
                        .is_none_or(|v| v.descend_iter().next().is_none())
                });
                if unread && op(data, o).is_some() {
                    data.op_destroy(o);
                }
                !unread
            });
            if left.len() == before {
                break;
            }
        }
    }

    /// A new CALLOTHER of `call`'s helper, not yet inserted; its new argument
    /// ops go in front of `at`.
    fn call_op(&self, call: &Call, at: OpId, st: &State, data: &mut Funcdata) -> OpId {
        let id = self.helper(&call.helper);
        let mut inputs = vec![data.new_constant(4, id as uintb)];
        for arg in &call.args {
            let shaped = sized(arg, None, st, data, true).expect("sized by plan");
            inputs.push(build(&shaped, at, st, data));
        }
        let address = op(data, at).expect("the last op found").get_addr().clone();
        let new = data.new_op(inputs.len() as int4, address);
        data.op_set_opcode_code(new, CPUI_CALLOTHER);
        for (slot, input) in inputs.into_iter().enumerate() {
            data.op_set_input(new, input, slot as int4)
                .expect("a new op takes its inputs");
        }
        new
    }
}

impl Goal<'_> {
    fn clone_ref(&self) -> Self {
        match self {
            Goal::Node(node, vn) => Goal::Node(node, *vn),
            Goal::Line(index, at) => Goal::Line(*index, *at),
        }
    }
}

/// One pointer step below `vn`: the Varnode it is computed from and the
/// bytes added.
fn pointer_step(data: &Funcdata, vn: VarnodeId) -> Option<(VarnodeId, i64)> {
    let varnode = data.vbank().get(vn)?;
    if !varnode.is_written() {
        return None;
    }
    let def = op(data, varnode.get_def()?)?;
    let a = def.get_in(0)?;
    let k = |slot: int4| {
        def.get_in(slot)
            .and_then(|v| constant(data, v))
            .map(|(s, v)| signed(s, v))
    };
    match def.code() {
        CPUI_COPY | CPUI_CAST => Some((a, 0)),
        CPUI_INT_ADD | CPUI_PTRSUB => Some((a, k(1)?)),
        CPUI_PTRADD => Some((a, k(1)?.wrapping_mul(k(2)?))),
        _ => None,
    }
}

/// `vn` as the Varnode its pointer steps start from and the bytes they add.
fn pointer_root(data: &Funcdata, mut vn: VarnodeId) -> (VarnodeId, i64) {
    let mut at = 0i64;
    for _ in 0..OFFSET_DEPTH {
        let Some((from, step)) = pointer_step(data, vn) else {
            break;
        };
        vn = from;
        at = at.wrapping_add(step);
    }
    (vn, at)
}

fn slots_of(value: &Value, used: &mut BTreeSet<usize>) {
    match value {
        Value::Capture { slot, .. } => {
            used.insert(*slot);
        }
        Value::Const { .. } => {}
        Value::Op { inputs, .. } => inputs.iter().for_each(|i| slots_of(i, used)),
    }
}

/// A replacement value with its size worked out for one match.
struct Shaped<'v> {
    value: &'v Value,
    size: i32,
    inputs: Vec<Shaped<'v>>,
}

/// The size `value` has on its own: a capture's, a written size, or what
/// its inputs give it.
fn natural(value: &Value, st: &State, data: &Funcdata) -> Option<i32> {
    match value {
        Value::Capture { slot, size } => size.or_else(|| size_of(data, st.slots[*slot]?)),
        Value::Const { size, .. } => *size,
        Value::Op {
            shape,
            inputs,
            size,
            ..
        } => size.or_else(|| match shape {
            Shape::Unary | Shape::Shift => natural(&inputs[0], st, data),
            Shape::Binary => {
                natural(&inputs[0], st, data).or_else(|| natural(&inputs[1], st, data))
            }
            Shape::Compare | Shape::BoolUnary | Shape::BoolBinary | Shape::Flag => Some(1),
            Shape::Piece => Some(natural(&inputs[0], st, data)? + natural(&inputs[1], st, data)?),
            Shape::Extend | Shape::Convert | Shape::Subpiece => None,
        }),
    }
}

/// Give `value` and its inputs their sizes, `want` bytes for the value when
/// the context says. A constant nothing sizes is as wide as a pointer when
/// `loose` (a call argument). `None` when the sizes do not fit.
fn sized<'v>(
    value: &'v Value,
    want: Option<i32>,
    st: &State,
    data: &Funcdata,
    loose: bool,
) -> Option<Shaped<'v>> {
    let pointer = || {
        data.get_arch()
            .types()
            .map_or(8, |t| t.get_size_of_pointer())
    };
    let size = match (natural(value, st, data), want) {
        (Some(have), Some(want)) if have != want => return None,
        (Some(have), _) => have,
        (None, Some(want)) => want,
        (None, None) if loose && matches!(value, Value::Const { .. }) => pointer(),
        (None, None) => return None,
    };
    if size <= 0 {
        return None;
    }
    let inputs = match value {
        Value::Capture { slot, .. } => {
            let held = data.vbank().get(st.slots[*slot]?)?;
            if !held.is_heritage_known() && !held.is_constant() {
                return None;
            }
            Vec::new()
        }
        Value::Const { value, .. } => {
            value.bits(size)?;
            Vec::new()
        }
        Value::Op {
            code,
            shape,
            inputs,
            ..
        } => {
            let n = |i: usize| natural(&inputs[i], st, data);
            let wants: Vec<Option<i32>> = match shape {
                Shape::Unary | Shape::Binary => vec![Some(size); inputs.len()],
                Shape::Shift => vec![Some(size), n(1).or(Some(4))],
                Shape::Compare => {
                    let side = n(0).or_else(|| n(1));
                    vec![side, side]
                }
                Shape::BoolUnary | Shape::BoolBinary => vec![Some(1); inputs.len()],
                Shape::Extend | Shape::Flag | Shape::Convert => vec![n(0)],
                Shape::Piece => vec![n(0), n(1)],
                Shape::Subpiece => vec![n(0), Some(4)],
            };
            let shaped = inputs
                .iter()
                .zip(wants)
                .map(|(input, want)| sized(input, want, st, data, false))
                .collect::<Option<Vec<_>>>()?;
            let fits = match shape {
                Shape::Compare | Shape::Flag | Shape::BoolUnary | Shape::BoolBinary => size == 1,
                Shape::Extend => shaped[0].size < size,
                Shape::Piece => shaped[0].size + shaped[1].size == size,
                Shape::Subpiece => {
                    let Value::Const { value: skip, .. } = shaped[1].value else {
                        return None;
                    };
                    size < shaped[0].size && skip.magnitude <= (shaped[0].size - size) as u64
                }
                _ => true,
            };
            let format = |s: i32| data.get_arch().get_float_format(s).is_some();
            let (float_in, float_out) = float_operands(*code);
            if !fits
                || (float_out && !format(size))
                || (float_in && !shaped.iter().all(|i| format(i.size)))
            {
                return None;
            }
            shaped
        }
    };
    Some(Shaped {
        value,
        size,
        inputs,
    })
}

/// The Varnode for a sized value, with new ops in front of `at`.
fn build(shaped: &Shaped<'_>, at: OpId, st: &State, data: &mut Funcdata) -> VarnodeId {
    match shaped.value {
        Value::Capture { slot, .. } => {
            let held = st.slots[*slot].expect("a bound capture");
            match constant(data, held) {
                Some((_, value)) => {
                    let copy = data.new_constant(shaped.size, value);
                    data.copy_symbol(copy, held);
                    copy
                }
                None => held,
            }
        }
        Value::Const { value, .. } => {
            let bits = value.bits(shaped.size).expect("checked by sized");
            data.new_constant(shaped.size, bits)
        }
        Value::Op { code, .. } => {
            let inputs: Vec<VarnodeId> = shaped
                .inputs
                .iter()
                .map(|input| build(input, at, st, data))
                .collect();
            let address = op(data, at).expect("the op rewritten").get_addr().clone();
            let new = data.new_op(inputs.len() as int4, address);
            data.op_set_opcode_code(new, *code);
            let out = data
                .new_unique_out(shaped.size, new)
                .expect("a new op takes an output");
            for (slot, input) in inputs.into_iter().enumerate() {
                data.op_set_input(new, input, slot as int4)
                    .expect("a new op takes its inputs");
            }
            data.op_insert_before(new, at);
            out
        }
    }
}

/// The INDIRECTs heritage hung on `store`.
fn indirects_on(data: &Funcdata, ops: &[OpId], store: OpId) -> Vec<OpId> {
    ops.iter()
        .copied()
        .filter(|&o| {
            op(data, o).is_some_and(|p| {
                p.code() == CPUI_INDIRECT
                    && p.get_in(1)
                        .and_then(|v| data.vbank().get(v))
                        .is_some_and(|v| {
                            v.get_space().get_type() == unlace_base::space::spacetype::IPTR_IOP
                                && crate::funcdata_varnode::op_iop_decode(v.get_offset()) == store
                        })
            })
        })
        .collect()
}

/// The INDIRECTs on `stores`, one chain per location in program order, each
/// link reading the one before and read by nothing else. `None` when a chain
/// is broken.
fn indirect_chains(
    data: &Funcdata,
    ops: &[OpId],
    stores: &[OpId],
    place: impl Fn(&OpId) -> Option<usize>,
) -> Option<Vec<Vec<OpId>>> {
    let mut ordered = stores.to_vec();
    ordered.sort_by_key(|s| place(s));
    let mut chains: BTreeMap<(i32, u64, i32), Vec<OpId>> = BTreeMap::new();
    for store in ordered {
        for ind in indirects_on(data, ops, store) {
            let out = data.vbank().get(op(data, ind)?.get_out()?)?;
            let key = (
                out.get_space().get_index(),
                out.get_offset(),
                out.get_size(),
            );
            chains.entry(key).or_default().push(ind);
        }
    }
    for chain in chains.values() {
        for pair in chain.windows(2) {
            let prev = op(data, pair[0])?.get_out()?;
            if op(data, pair[1])?.get_in(0) != Some(prev)
                || data.vbank().get(prev)?.descend_iter().count() != 1
            {
                return None;
            }
        }
    }
    Some(chains.into_values().collect())
}

/// Fold one chain to a single INDIRECT on `call`, reading the chain's first
/// input.
fn fold_chain(data: &mut Funcdata, chain: &[OpId], call: OpId) {
    let (Some(&first), Some(&ind)) = (chain.first(), chain.last()) else {
        return;
    };
    if first != ind {
        let Some(head) = op(data, first).and_then(|p| p.get_in(0)) else {
            return;
        };
        if data.op_set_input(ind, head, 0).is_err() {
            return;
        }
        for &dead in chain[..chain.len() - 1].iter().rev() {
            data.op_destroy(dead);
        }
    }
    let iop = data.new_varnode_iop(call);
    if data.op_set_input(ind, iop, 1).is_ok() {
        data.op_uninsert(ind);
        data.op_insert_before(ind, call);
    }
}
