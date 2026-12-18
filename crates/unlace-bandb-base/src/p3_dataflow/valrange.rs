//! P3 value ranges (unlace `valrange`): the set of values an SSA varnode can
//! hold at a block, computed on demand.
//!
//! [`ValueRanges`] answers `range_at(vn, block)` as a `CircleRange` (an
//! interval mod `2^n` with a stride). It is built in O(1) from a borrowed
//! `Funcdata`, so a rule can make one, ask, and drop it; it memoises what it
//! computes for as long as it lives. A range is the intersection of
//!
//! * the **definition range**: the op that defines `vn` pushed forward over
//!   the ranges of its inputs at the defining block (`CircleRange::push_forward_*`
//!   for copies, extensions, add, subtract, multiply, shifts and truncation;
//!   bounds for and, or, xor, unsigned divide and remainder; a comparison
//!   decided by its operands' ranges), intersected with the non-zero mask;
//!   a `MULTIEQUAL` is the union of its inputs, each taken on the edge it
//!   arrives over;
//! * the **branch facts**: every conditional branch whose out-edge controls
//!   the block (the target dominates it and is entered only over that edge,
//!   `restricted_by_conditional`) bounds the varnodes its condition tests.
//!   They are found by walking up the dominator tree from the block, so no
//!   table has to be kept in step with the CFG (see [`edge_facts`]).
//!
//! A `MULTIEQUAL` with an input over a back edge (a loop-carried value) is
//! solved by a bounded fixpoint when option `rangeloop` is on: seed with the
//! inputs from outside the loop, iterate, then widen the unstable side to the
//! end of the domain and keep the result only if it is a post-fixpoint. With
//! the option off such a value has no range. Nothing computed while a loop
//! value is being solved is memoised, because it rests on an assumption.
//!
//! Every answer over-approximates: a step budget, a recursion limit and a
//! cap on the dominator walk make a query give up early, and giving up means
//! "any value".

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use unlace_base::address::calc_mask;
use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode;

use crate::context::{BlockId, OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::rangeutil::CircleRange;

/// The most `COPY`/extension/add-constant steps a branch fact is pulled back through.
pub const CHAIN_DEPTH: usize = 3;
/// The most stride a pushed-forward range keeps.
const MAX_STEP: int4 = 32;
/// Definition evaluations one [`ValueRanges`] may spend.
const BUDGET: u32 = 4096;
/// Nesting limit of one query.
const MAX_DEPTH: u32 = 48;
/// Dominator-tree steps a branch-fact walk takes before it stops looking.
const MAX_DOM_STEPS: usize = 128;
/// Fixpoint rounds for a loop-carried value before it is widened.
const LOOP_ROUNDS: usize = 3;

/// One varnode bounded on one out-edge of a conditional branch.
pub type EdgeFact = (VarnodeId, CircleRange);

fn is_compare(opc: OpCode) -> bool {
    matches!(
        opc,
        OpCode::CPUI_INT_EQUAL
            | OpCode::CPUI_INT_NOTEQUAL
            | OpCode::CPUI_INT_LESS
            | OpCode::CPUI_INT_LESSEQUAL
            | OpCode::CPUI_INT_SLESS
            | OpCode::CPUI_INT_SLESSEQUAL
    )
}

fn constant(data: &Funcdata, vn: VarnodeId) -> Option<uintb> {
    let v = data.vbank().get(vn)?;
    v.is_constant().then(|| v.get_offset())
}

fn size_of(data: &Funcdata, vn: VarnodeId) -> int4 {
    data.vbank().get(vn).map_or(0, |v| v.get_size())
}

fn supported(size: int4) -> bool {
    (1..=8).contains(&size)
}

fn full(size: int4) -> CircleRange {
    let mut r = CircleRange::new_empty();
    r.set_full(size);
    r
}

/// The smallest range holding both.
fn join(a: &CircleRange, b: &CircleRange) -> CircleRange {
    let mut r = a.clone();
    if r.circle_union(b) != 0 {
        r.minimal_container(b, MAX_STEP);
    }
    r
}

/// `a` narrowed by `b`; `a` itself when the intersection is two pieces.
fn meet(a: &CircleRange, b: &CircleRange) -> CircleRange {
    let mut r = a.clone();
    if r.intersect(b) == 0 { r } else { a.clone() }
}

/// The least and greatest member of `r` as unsigned integers.
pub fn ubounds(r: &CircleRange) -> Option<(uintb, uintb)> {
    if r.is_empty() {
        return None;
    }
    let mask = r.get_mask();
    if r.get_min() == r.get_end() {
        return Some((0, mask));
    }
    let (lo, hi) = (r.get_min(), r.get_max());
    Some(if lo <= hi { (lo, hi) } else { (0, mask) })
}

/// The least and greatest member of `r` as signed integers of its width.
pub fn sbounds(r: &CircleRange) -> Option<(i64, i64)> {
    if r.is_empty() {
        return None;
    }
    let mask = r.get_mask();
    let sign = mask ^ (mask >> 1);
    let sext = |v: uintb| -> i64 {
        if v & sign != 0 {
            (v | !mask) as i64
        } else {
            v as i64
        }
    };
    let (smin, smax) = (sext(sign), sext(sign - 1));
    if r.get_min() == r.get_end() {
        return Some((smin, smax));
    }
    let (lo, hi) = (r.get_min(), r.get_max());
    Some(if (lo ^ sign) <= (hi ^ sign) {
        (sext(lo), sext(hi))
    } else {
        (smin, smax)
    })
}

/// `[lo, hi]` in a domain of `size` bytes, or full when it covers it.
fn interval(lo: uintb, hi: uintb, size: int4) -> CircleRange {
    let mask = calc_mask(size);
    if lo == 0 && hi >= mask {
        return full(size);
    }
    CircleRange::new(lo & mask, hi.wrapping_add(1) & mask, size, 1)
}

/// Every bit below the highest set bit of `v`, and that bit.
fn smear(mut v: uintb) -> uintb {
    v |= v >> 1;
    v |= v >> 2;
    v |= v >> 4;
    v |= v >> 8;
    v |= v >> 16;
    v |= v >> 32;
    v
}

/// The bits any member of `r` may have set.
pub fn possible_bits(r: &CircleRange) -> uintb {
    ubounds(r).map_or(0, |(_, hi)| smear(hi))
}

/// Is comparison `opc` of `a` and `b` decided by their ranges?
pub fn decide(opc: OpCode, a: &CircleRange, b: &CircleRange) -> Option<bool> {
    match opc {
        OpCode::CPUI_INT_EQUAL | OpCode::CPUI_INT_NOTEQUAL => {
            let eq = opc == OpCode::CPUI_INT_EQUAL;
            if a.is_single() && b.is_single() && a.get_min() == b.get_min() {
                return Some(eq);
            }
            let mut r = a.clone();
            (r.intersect(b) == 0 && r.is_empty()).then_some(!eq)
        }
        OpCode::CPUI_INT_LESS | OpCode::CPUI_INT_LESSEQUAL => {
            let ((alo, ahi), (blo, bhi)) = (ubounds(a)?, ubounds(b)?);
            if opc == OpCode::CPUI_INT_LESS {
                if ahi < blo {
                    Some(true)
                } else {
                    (alo >= bhi).then_some(false)
                }
            } else if ahi <= blo {
                Some(true)
            } else {
                (alo > bhi).then_some(false)
            }
        }
        OpCode::CPUI_INT_SLESS | OpCode::CPUI_INT_SLESSEQUAL => {
            let ((alo, ahi), (blo, bhi)) = (sbounds(a)?, sbounds(b)?);
            if opc == OpCode::CPUI_INT_SLESS {
                if ahi < blo {
                    Some(true)
                } else {
                    (alo >= bhi).then_some(false)
                }
            } else if ahi <= blo {
                Some(true)
            } else {
                (alo > bhi).then_some(false)
            }
        }
        _ => None,
    }
}

/// The range of the input in `slot` of comparison `op` for which the
/// comparison is `value`, when the other input is the constant `k`.
fn pull_back_compare(
    data: &Funcdata,
    op: OpId,
    slot: int4,
    k: uintb,
    value: bool,
) -> Option<CircleRange> {
    let o = data.obank().get(op)?;
    let vn = o.get_in(slot)?;
    let size = size_of(data, vn);
    if !supported(size) {
        return None;
    }
    let mut range = CircleRange::new_bool(value);
    range
        .pull_back_binary(o.code(), k, slot, size, 1)
        .then_some(range)
        .filter(|r| !r.is_full())
}

/// The input a `COPY`, extension or add-constant op defining `vn` reads, and the
/// range that input holds when `vn` holds `range`.
pub fn pull_back_def(
    data: &Funcdata,
    vn: VarnodeId,
    range: &CircleRange,
) -> Option<(VarnodeId, CircleRange)> {
    let def = data.vbank().get(vn)?.get_def()?;
    let o = data.obank().get(def)?;
    let input = o.get_in(0)?;
    if constant(data, input).is_some() {
        return None;
    }
    let in_size = size_of(data, input);
    let out_size = size_of(data, vn);
    let mut r = range.clone();
    let ok = match o.code() {
        OpCode::CPUI_COPY | OpCode::CPUI_INT_ZEXT | OpCode::CPUI_INT_SEXT => {
            r.pull_back_unary(o.code(), in_size, out_size)
        }
        OpCode::CPUI_INT_ADD | OpCode::CPUI_INT_SUB if o.num_input() == 2 => {
            let k = constant(data, o.get_in(1)?)?;
            r.pull_back_binary(o.code(), k, 0, in_size, out_size)
        }
        _ => false,
    };
    (ok && !r.is_empty() && !r.is_full()).then_some((input, r))
}

/// `facts` plus each fact pulled back through the chain that defined its varnode.
fn with_chains(data: &Funcdata, facts: Vec<EdgeFact>) -> Vec<EdgeFact> {
    let mut out = Vec::new();
    for (mut vn, mut range) in facts {
        for _ in 0..=CHAIN_DEPTH {
            if range.is_full() || range.is_empty() {
                break;
            }
            out.push((vn, range.clone()));
            match pull_back_def(data, vn, &range) {
                Some((input, r)) => (vn, range) = (input, r),
                None => break,
            }
        }
    }
    out
}

/// The comparison a branch condition tests (through `BOOL_NEGATE`s) and
/// whether the condition is that comparison negated.
fn condition_root(data: &Funcdata, mut cond: VarnodeId) -> (VarnodeId, bool) {
    let mut negated = false;
    while let Some(def) = data.vbank().get(cond).and_then(|v| v.get_def()) {
        let Some(d) = data.obank().get(def) else {
            break;
        };
        if d.code() != OpCode::CPUI_BOOL_NEGATE {
            break;
        }
        let Some(input) = d.get_in(0) else {
            break;
        };
        negated = !negated;
        cond = input;
    }
    (cond, negated)
}

/// The out-edge of `src`'s `CBRANCH` that `slot` names, its condition and the
/// value the condition has on it; None unless `src` ends in a two-way branch.
fn branch_edge(data: &Funcdata, src: BlockId, slot: int4) -> Option<(VarnodeId, bool)> {
    let tail = data.bb_op_tail(src)?;
    let op = data.obank().get(tail)?;
    let graph = data.bblocks_ref();
    let blk = graph.block(src);
    if op.code() != OpCode::CPUI_CBRANCH || blk.size_out() != 2 || slot > 1 {
        return None;
    }
    if blk.get_out(0) == blk.get_out(1) {
        return None;
    }
    let cond = op.get_in(1)?;
    Some((cond, (slot == 1) != op.is_boolean_flip()))
}

/// The ranges a branch on a comparison against a constant establishes on its
/// out-edge `slot`, each pulled back through up to [`CHAIN_DEPTH`] defining
/// ops (the facts option `rangefold` folds with).
pub fn const_edge_facts(data: &Funcdata, src: BlockId, slot: int4) -> Vec<EdgeFact> {
    let Some((cond, value)) = branch_edge(data, src, slot) else {
        return Vec::new();
    };
    let (root, negated) = condition_root(data, cond);
    let value = value != negated;
    let Some(cmp) = data.vbank().get(root).and_then(|v| v.get_def()) else {
        return Vec::new();
    };
    let Some(o) = data.obank().get(cmp) else {
        return Vec::new();
    };
    if !is_compare(o.code()) || o.num_input() != 2 {
        return Vec::new();
    }
    let (Some(a), Some(b)) = (o.get_in(0), o.get_in(1)) else {
        return Vec::new();
    };
    let (slot, k) = match (constant(data, a), constant(data, b)) {
        (None, Some(k)) => (0, k),
        (Some(k), None) => (1, k),
        _ => return Vec::new(),
    };
    let vn = if slot == 0 { a } else { b };
    match pull_back_compare(data, cmp, slot, k, value) {
        Some(r) => with_chains(data, vec![(vn, r)]),
        None => Vec::new(),
    }
}

/// Does the out-edge of `src` into `target` control `target` (every path into
/// `target` crosses it, and it is not a loop's back edge)?
fn controls(data: &Funcdata, src: BlockId, target: BlockId) -> bool {
    let graph = data.bblocks_ref();
    graph.restricted_by_conditional(target, src) && !graph.dominates(target, Some(src))
}

/// The out-edge slot of `src` that enters `target`, when exactly one does.
fn out_slot(data: &Funcdata, src: BlockId, target: BlockId) -> Option<int4> {
    let blk = data.bblocks_ref().block(src);
    let slots: Vec<int4> = (0..blk.size_out())
        .filter(|&i| blk.get_out(i) == target)
        .collect();
    (slots.len() == 1).then(|| slots[0])
}

/// Has `ActionSwitchNorm` labelled every jump table? Until it has, a table's
/// labels are recovered by re-reading the code that bounds its index, so a
/// rewrite that decides that code away must wait.
pub fn switches_labelled(data: &Funcdata) -> bool {
    (0..data.num_jump_tables()).all(|i| data.get_jump_table(i).is_labelled())
}

/// The on-demand range engine; see the module documentation.
pub struct ValueRanges<'a> {
    data: &'a Funcdata,
    loops: bool,
    defs: HashMap<VarnodeId, CircleRange>,
    edges: HashMap<(BlockId, int4), Rc<Vec<EdgeFact>>>,
    pending: HashMap<VarnodeId, CircleRange>,
    visiting: HashSet<VarnodeId>,
    active_edges: HashSet<(BlockId, int4)>,
    budget: u32,
    depth: u32,
}

impl<'a> ValueRanges<'a> {
    /// An engine over `data`; loop-carried values are solved when option
    /// `rangeloop` is on.
    pub fn new(data: &'a Funcdata) -> ValueRanges<'a> {
        let loops = data.get_arch().unlace_options.get::<RangeLoop>().0;
        ValueRanges::with_loops(data, loops)
    }

    /// An engine that solves loop-carried values iff `loops`.
    pub fn with_loops(data: &'a Funcdata, loops: bool) -> ValueRanges<'a> {
        ValueRanges {
            data,
            loops,
            defs: HashMap::new(),
            edges: HashMap::new(),
            pending: HashMap::new(),
            visiting: HashSet::new(),
            active_edges: HashSet::new(),
            budget: BUDGET,
            depth: 0,
        }
    }

    /// The values `vn` may hold anywhere in block `bl`; None when it may hold
    /// any value of its width (or is wider than 8 bytes).
    pub fn range_at(&mut self, vn: VarnodeId, bl: BlockId) -> Option<CircleRange> {
        let r = self.range_in(vn, bl);
        (!r.is_full()).then_some(r)
    }

    /// The values `vn` may hold where `op` reads or writes it.
    pub fn range_at_op(&mut self, vn: VarnodeId, op: OpId) -> Option<CircleRange> {
        let bl = self.data.obank().get(op)?.get_parent()?;
        self.range_at(vn, bl)
    }

    /// The values `vn` may hold on the edge from `src` to `dst`.
    pub fn range_on_edge(&mut self, vn: VarnodeId, src: BlockId, dst: BlockId) -> CircleRange {
        let mut r = self.range_in(vn, src);
        if let Some(slot) = out_slot(self.data, src, dst) {
            for (v, f) in self.edge_facts(src, slot).iter() {
                if *v == vn {
                    r = meet(&r, f);
                }
            }
        }
        r
    }

    /// The outcome of comparison `op`, when the ranges of its inputs fix it.
    pub fn decide_compare(&mut self, op: OpId) -> Option<bool> {
        let o = self.data.obank().get(op)?;
        if !is_compare(o.code()) || o.num_input() != 2 {
            return None;
        }
        let bl = o.get_parent()?;
        let (opc, a, b) = (o.code(), o.get_in(0)?, o.get_in(1)?);
        let ra = self.range_in(a, bl);
        let rb = self.range_in(b, bl);
        decide(opc, &ra, &rb)
    }

    /// Every fact the branches controlling `bl` establish, nearest first.
    pub fn facts_at(&mut self, bl: BlockId) -> Vec<EdgeFact> {
        let mut out = Vec::new();
        let mut cur = bl;
        for _ in 0..MAX_DOM_STEPS {
            let Some(src) = self.data.bblocks_ref().block(cur).get_immed_dom() else {
                break;
            };
            if let Some(slot) = out_slot(self.data, src, cur)
                && controls(self.data, src, cur)
            {
                out.extend(self.edge_facts(src, slot).iter().cloned());
            }
            cur = src;
        }
        out
    }

    fn range_in(&mut self, vn: VarnodeId, bl: BlockId) -> CircleRange {
        let size = size_of(self.data, vn);
        if !supported(size) {
            return full(size.clamp(1, 8));
        }
        let mut r = self.def_range(vn);
        if r.is_single() || r.is_empty() {
            return r;
        }
        let mut cur = bl;
        for _ in 0..MAX_DOM_STEPS {
            let Some(src) = self.data.bblocks_ref().block(cur).get_immed_dom() else {
                break;
            };
            if let Some(slot) = out_slot(self.data, src, cur)
                && controls(self.data, src, cur)
            {
                for (v, f) in self.edge_facts(src, slot).iter() {
                    if *v == vn {
                        r = meet(&r, f);
                    }
                }
            }
            cur = src;
        }
        r
    }

    /// Every range the out-edge `slot` of `src`'s branch establishes.
    fn edge_facts(&mut self, src: BlockId, slot: int4) -> Rc<Vec<EdgeFact>> {
        if let Some(f) = self.edges.get(&(src, slot)) {
            return Rc::clone(f);
        }
        if self.depth >= MAX_DEPTH || !self.active_edges.insert((src, slot)) {
            return Rc::new(Vec::new());
        }
        self.depth += 1;
        let facts = match branch_edge(self.data, src, slot) {
            Some((cond, value)) => {
                let mut raw = Vec::new();
                self.condition_facts(cond, value, src, 2, &mut raw);
                with_chains(self.data, raw)
            }
            None => Vec::new(),
        };
        self.depth -= 1;
        self.active_edges.remove(&(src, slot));
        let facts = Rc::new(facts);
        if self.pending.is_empty() {
            self.edges.insert((src, slot), Rc::clone(&facts));
        }
        facts
    }

    /// The ranges `cond == value` implies at the end of block `src`.
    fn condition_facts(
        &mut self,
        cond: VarnodeId,
        value: bool,
        src: BlockId,
        nest: u32,
        out: &mut Vec<EdgeFact>,
    ) {
        let (root, negated) = condition_root(self.data, cond);
        let value = value != negated;
        if self.is_ssa(root) && size_of(self.data, root) == 1 {
            out.push((root, CircleRange::new_bool(value)));
        }
        let Some(def) = self.data.vbank().get(root).and_then(|v| v.get_def()) else {
            return;
        };
        let Some(o) = self.data.obank().get(def) else {
            return;
        };
        let opc = o.code();
        if nest > 0
            && ((opc == OpCode::CPUI_BOOL_AND && value) || (opc == OpCode::CPUI_BOOL_OR && !value))
        {
            let (a, b) = (o.get_in(0), o.get_in(1));
            for x in [a, b].into_iter().flatten() {
                self.condition_facts(x, value, src, nest - 1, out);
            }
            return;
        }
        if !is_compare(opc) || o.num_input() != 2 {
            return;
        }
        let (Some(a), Some(b)) = (o.get_in(0), o.get_in(1)) else {
            return;
        };
        for (slot, vn, other) in [(0, a, b), (1, b, a)] {
            if !self.is_ssa(vn) {
                continue;
            }
            if let Some(k) = constant(self.data, other) {
                if let Some(r) = pull_back_compare(self.data, def, slot, k, value) {
                    out.push((vn, r));
                }
                continue;
            }
            let ro = self.range_in(other, src);
            if let Some(r) = self.bound_by(def, opc, slot, &ro, value) {
                out.push((vn, r));
            }
        }
    }

    /// The range of the input in `slot` of comparison `cmp` when the
    /// comparison is `value` and the other input lies in `other`.
    fn bound_by(
        &self,
        cmp: OpId,
        opc: OpCode,
        slot: int4,
        other: &CircleRange,
        value: bool,
    ) -> Option<CircleRange> {
        if other.is_empty() {
            return None;
        }
        if other.is_single() {
            return pull_back_compare(self.data, cmp, slot, other.get_min(), value);
        }
        let k = match opc {
            OpCode::CPUI_INT_EQUAL | OpCode::CPUI_INT_NOTEQUAL => {
                return ((opc == OpCode::CPUI_INT_EQUAL) == value && !other.is_full())
                    .then(|| other.clone());
            }
            OpCode::CPUI_INT_LESS | OpCode::CPUI_INT_LESSEQUAL => {
                let (lo, hi) = ubounds(other)?;
                if value == (slot == 0) { hi } else { lo }
            }
            _ => {
                let (lo, hi) = sbounds(other)?;
                let mask = other.get_mask();
                (if value == (slot == 0) { hi } else { lo }) as uintb & mask
            }
        };
        pull_back_compare(self.data, cmp, slot, k, value)
    }

    fn is_ssa(&self, vn: VarnodeId) -> bool {
        self.data
            .vbank()
            .get(vn)
            .is_some_and(|v| !v.is_constant() && (v.is_written() || v.is_input()))
    }

    /// The range `vn` holds wherever it is defined, before branch facts.
    fn def_range(&mut self, vn: VarnodeId) -> CircleRange {
        let data = self.data;
        let Some(v) = data.vbank().get(vn) else {
            return full(1);
        };
        let size = v.get_size();
        if !supported(size) {
            return full(size.clamp(1, 8));
        }
        if v.is_constant() {
            return CircleRange::new_value(v.get_offset() & calc_mask(size), size);
        }
        let nz = {
            let mut r = CircleRange::new_empty();
            if r.set_nz_mask(v.get_nz_mask(), size) {
                r
            } else {
                full(size)
            }
        };
        if !v.is_written() {
            return if v.is_input() { nz } else { full(size) };
        }
        if let Some(r) = self.pending.get(&vn) {
            return r.clone();
        }
        if let Some(r) = self.defs.get(&vn) {
            return r.clone();
        }
        if self.budget == 0 || self.depth >= MAX_DEPTH {
            return nz;
        }
        self.budget -= 1;
        self.depth += 1;
        let Some(def) = v.get_def() else {
            self.depth -= 1;
            return nz;
        };
        let r = match self.op_range(def, size) {
            Some(r) => meet(&r, &nz),
            None => nz,
        };
        self.depth -= 1;
        if self.pending.is_empty() {
            self.defs.insert(vn, r.clone());
        }
        r
    }

    /// The range the output of `def` (of `size` bytes) holds.
    fn op_range(&mut self, def: OpId, size: int4) -> Option<CircleRange> {
        let data = self.data;
        let o = data.obank().get(def)?;
        let opc = o.code();
        let bl = o.get_parent()?;
        let n = o.num_input();
        let ins: Vec<VarnodeId> = (0..n).filter_map(|i| o.get_in(i)).collect();
        if ins.len() as int4 != n {
            return None;
        }
        if opc == OpCode::CPUI_MULTIEQUAL {
            return self.phi_range(def, bl, &ins, size);
        }
        if is_compare(opc) {
            let ra = self.range_in(ins[0], bl);
            let rb = self.range_in(ins[1], bl);
            return Some(match decide(opc, &ra, &rb) {
                Some(b) => CircleRange::new_bool(b),
                None => interval(0, 1, 1),
            });
        }
        match opc {
            OpCode::CPUI_COPY
            | OpCode::CPUI_CAST
            | OpCode::CPUI_INT_ZEXT
            | OpCode::CPUI_INT_SEXT
            | OpCode::CPUI_INT_2COMP
            | OpCode::CPUI_INT_NEGATE => {
                let in_size = size_of(data, ins[0]);
                if !supported(in_size) {
                    return None;
                }
                let r0 = self.range_in(ins[0], bl);
                let mut r = CircleRange::new_empty();
                r.push_forward_unary(opc, &r0, in_size, size).then_some(r)
            }
            OpCode::CPUI_BOOL_NEGATE => {
                let r0 = self.range_in(ins[0], bl);
                Some(if r0.is_single() {
                    CircleRange::new_bool(r0.get_min() == 0)
                } else {
                    interval(0, 1, 1)
                })
            }
            OpCode::CPUI_INT_ADD
            | OpCode::CPUI_INT_MULT
            | OpCode::CPUI_INT_LEFT
            | OpCode::CPUI_INT_RIGHT
            | OpCode::CPUI_INT_SRIGHT
            | OpCode::CPUI_SUBPIECE => {
                let in_size = size_of(data, ins[0]);
                if !supported(in_size) {
                    return None;
                }
                let r0 = self.range_in(ins[0], bl);
                let r1 = self.range_in(ins[1], bl);
                let mut r = CircleRange::new_empty();
                r.push_forward_binary(opc, &r0, &r1, in_size, size, MAX_STEP)
                    .then_some(r)
            }
            OpCode::CPUI_INT_SUB => {
                let r0 = self.range_in(ins[0], bl);
                let r1 = self.range_in(ins[1], bl);
                let mut neg = CircleRange::new_empty();
                if !neg.push_forward_unary(OpCode::CPUI_INT_2COMP, &r1, size, size) {
                    return None;
                }
                let mut r = CircleRange::new_empty();
                r.push_forward_binary(OpCode::CPUI_INT_ADD, &r0, &neg, size, size, MAX_STEP)
                    .then_some(r)
            }
            OpCode::CPUI_INT_AND => {
                let (_, h0) = ubounds(&self.range_in(ins[0], bl))?;
                let (_, h1) = ubounds(&self.range_in(ins[1], bl))?;
                Some(interval(0, h0.min(h1), size))
            }
            OpCode::CPUI_INT_OR | OpCode::CPUI_INT_XOR => {
                let (l0, h0) = ubounds(&self.range_in(ins[0], bl))?;
                let (l1, h1) = ubounds(&self.range_in(ins[1], bl))?;
                let lo = if opc == OpCode::CPUI_INT_OR {
                    l0.max(l1)
                } else {
                    0
                };
                Some(interval(lo, smear(h0 | h1), size))
            }
            OpCode::CPUI_INT_DIV => {
                let (l0, h0) = ubounds(&self.range_in(ins[0], bl))?;
                let (l1, h1) = ubounds(&self.range_in(ins[1], bl))?;
                (l1 > 0).then(|| interval(l0 / h1, h0 / l1, size))
            }
            OpCode::CPUI_INT_REM => {
                let (_, h0) = ubounds(&self.range_in(ins[0], bl))?;
                let (l1, h1) = ubounds(&self.range_in(ins[1], bl))?;
                (l1 > 0).then(|| interval(0, h0.min(h1 - 1), size))
            }
            OpCode::CPUI_POPCOUNT | OpCode::CPUI_LZCOUNT => {
                let in_size = size_of(data, ins[0]) as uintb;
                Some(interval(0, 8 * in_size, size))
            }
            _ => None,
        }
    }

    /// The union of a `MULTIEQUAL`'s inputs, each on the edge it arrives over;
    /// a loop-carried one solved by a bounded fixpoint (see the module docs).
    fn phi_range(
        &mut self,
        def: OpId,
        bl: BlockId,
        ins: &[VarnodeId],
        size: int4,
    ) -> Option<CircleRange> {
        let data = self.data;
        let out = data.obank().get(def)?.get_out()?;
        let preds: Vec<BlockId> = {
            let blk = data.bblocks_ref().block(bl);
            if blk.size_in() as usize != ins.len() {
                return None;
            }
            (0..blk.size_in()).map(|i| blk.get_in(i)).collect()
        };
        let graph = data.bblocks_ref();
        let carried: Vec<bool> = preds
            .iter()
            .map(|&p| graph.dominates(bl, Some(p)))
            .collect();
        if !self.visiting.insert(out) {
            return None;
        }
        let r = if !carried.iter().any(|&c| c) {
            self.union_inputs(ins, &preds, bl, None)
        } else if self.loops {
            self.solve_loop(out, ins, &preds, &carried, bl, size)
        } else {
            None
        };
        self.visiting.remove(&out);
        r
    }

    /// The union of `ins[i]` on the edge `preds[i] -> bl`, over the inputs
    /// `only` selects (all when None).
    fn union_inputs(
        &mut self,
        ins: &[VarnodeId],
        preds: &[BlockId],
        bl: BlockId,
        only: Option<&[bool]>,
    ) -> Option<CircleRange> {
        let mut acc: Option<CircleRange> = None;
        for (i, (&vn, &p)) in ins.iter().zip(preds).enumerate() {
            if only.is_some_and(|o| !o[i]) {
                continue;
            }
            let r = self.range_on_edge(vn, p, bl);
            if r.is_full() {
                return None;
            }
            acc = Some(match acc {
                None => r,
                Some(a) => join(&a, &r),
            });
            if acc.as_ref().is_some_and(|a| a.is_full()) {
                return None;
            }
        }
        acc
    }

    fn solve_loop(
        &mut self,
        out: VarnodeId,
        ins: &[VarnodeId],
        preds: &[BlockId],
        carried: &[bool],
        bl: BlockId,
        size: int4,
    ) -> Option<CircleRange> {
        let entry: Vec<bool> = carried.iter().map(|c| !c).collect();
        let seed = self.union_inputs(ins, preds, bl, Some(&entry))?;
        if seed.is_empty() {
            return None;
        }
        self.pending.insert(out, seed.clone());
        let mut result = None;
        for _ in 0..LOOP_ROUNDS {
            let Some(next) = self.union_inputs(ins, preds, bl, None) else {
                break;
            };
            let cur = self.pending[&out].clone();
            if cur.contains(&next) {
                result = Some(next);
                break;
            }
            self.pending.insert(out, join(&cur, &next));
        }
        if result.is_none() {
            let cur = self.pending[&out].clone();
            let (lo, end) = (seed.get_min(), seed.get_end());
            let widened = if cur.get_min() == lo && lo != 0 {
                CircleRange::new(lo, 0, size, 1)
            } else if cur.get_end() == end && end != 0 {
                CircleRange::new(0, end, size, 1)
            } else {
                full(size)
            };
            self.pending.insert(out, widened.clone());
            result = self
                .union_inputs(ins, preds, bl, None)
                .filter(|next| widened.contains(next));
        }
        self.pending.remove(&out);
        result
    }
}

crate::unlace_flag!(
    /// (unlace `rangeloop`) Solve the range of a loop-carried `MULTIEQUAL` by a
    /// bounded fixpoint in [`ValueRanges`]; off leaves such values unbounded.
    RangeLoop,
    "rangeloop",
    "loop-carried value ranges",
    unset: false,
    shipped: false
);

#[cfg(test)]
pub(crate) mod fixtures;
#[cfg(test)]
mod tests;
