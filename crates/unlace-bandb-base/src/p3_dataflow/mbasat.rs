//! (unlace `mba`) A wide-input decision procedure for MBA candidates (#1779, the follow-up to #1137).
//!
//! [`super::mba::prove_equal`] settles a candidate only while the carry states of its bit-serial circuit
//! stay under 1024 and no two non-constant terms are multiplied, and [`super::mba::enum_equal`] walks every
//! input only up to 16 input bits. This module decides the rest: it bit-blasts both expressions at a width
//! of 1 to 64 bits into one circuit, joins their output bits in an XOR miter, and asks a small CDCL solver
//! whether any input makes a bit differ.
//!
//! * The circuit is built of two-input AND and XOR gates that are hash-consed and folded on constants, so
//!   two sides that share structure share gates, and a miter whose bits all fold to false is equal with no
//!   search at all. Adders are ripple carry, a product is shift-and-add.
//! * The solver is conflict-driven: two watched literals, first-UIP learning, VSIDS with phase saving and
//!   Luby restarts. It stops after `max_conflicts` conflicts, which is what makes the answer
//!   [`Sat::Unknown`] instead of a hang on a hard instance (the commutativity of a wide multiplier is
//!   the classic one).
//! * `Equal` is a proof that no input differs at that width. `Refuted` carries an input, and it is only
//!   returned after both expressions have been evaluated on it and found to differ, so a refutation never
//!   rests on the encoding alone.
//!
//! The module is not called by any pass yet: wiring it behind a default-off option is the second step of
//! #1779, so default output is unchanged. It is decided without an external solver, as the note at the top
//! of `mba.rs` requires.

// Nothing outside the tests calls this yet.
#![allow(dead_code)]

use std::collections::{BinaryHeap, HashMap};

use super::mba::Expr;

/// A literal: twice a variable, plus one when negated. Variable 0 is the constant false.
type Lit = u32;

const FALSE: Lit = 0;
const TRUE: Lit = 1;
/// Clauses the encoder may emit before the instance is given up on as too large.
const MAX_CLAUSES: usize = 600_000;

fn neg(lit: Lit) -> Lit {
    lit ^ 1
}

fn var(lit: Lit) -> usize {
    (lit >> 1) as usize
}

/// What [`prove_equal_sat`] found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Sat {
    /// The two expressions agree on every input at that width.
    Equal,
    /// One value per leaf on which they differ (checked by evaluating both).
    Refuted(Vec<u64>),
    /// The conflict budget or the size limit ran out first.
    Unknown,
}

/// A [`Sat`] answer with what it cost.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    pub(crate) verdict: Sat,
    pub(crate) conflicts: u64,
    pub(crate) vars: usize,
    pub(crate) clauses: usize,
}

/// Hash-consed AND/XOR gates with their Tseitin clauses.
struct Builder {
    nvars: u32,
    clauses: Vec<Vec<Lit>>,
    ands: HashMap<(Lit, Lit), Lit>,
    xors: HashMap<(Lit, Lit), Lit>,
}

impl Builder {
    fn new() -> Self {
        Builder {
            nvars: 1,
            clauses: vec![vec![TRUE]],
            ands: HashMap::new(),
            xors: HashMap::new(),
        }
    }

    fn fresh(&mut self) -> Lit {
        let lit = self.nvars << 1;
        self.nvars += 1;
        lit
    }

    fn and(&mut self, a: Lit, b: Lit) -> Lit {
        if a == FALSE || b == FALSE || a == neg(b) {
            return FALSE;
        }
        if a == TRUE || a == b {
            return b;
        }
        if b == TRUE {
            return a;
        }
        let key = (a.min(b), a.max(b));
        if let Some(&gate) = self.ands.get(&key) {
            return gate;
        }
        let g = self.fresh();
        self.clauses.push(vec![neg(g), a]);
        self.clauses.push(vec![neg(g), b]);
        self.clauses.push(vec![g, neg(a), neg(b)]);
        self.ands.insert(key, g);
        g
    }

    fn or(&mut self, a: Lit, b: Lit) -> Lit {
        neg(self.and(neg(a), neg(b)))
    }

    fn xor(&mut self, a: Lit, b: Lit) -> Lit {
        if a == FALSE {
            return b;
        }
        if b == FALSE {
            return a;
        }
        if a == TRUE {
            return neg(b);
        }
        if b == TRUE {
            return neg(a);
        }
        if a == b {
            return FALSE;
        }
        if a == neg(b) {
            return TRUE;
        }
        // The gate is over the positive literals; the negations ride on its output.
        let flip = (a ^ b) & 1;
        let (pa, pb) = (a & !1, b & !1);
        let key = (pa.min(pb), pa.max(pb));
        let gate = match self.xors.get(&key) {
            Some(&gate) => gate,
            None => {
                let g = self.fresh();
                self.clauses.push(vec![neg(g), pa, pb]);
                self.clauses.push(vec![neg(g), neg(pa), neg(pb)]);
                self.clauses.push(vec![g, neg(pa), pb]);
                self.clauses.push(vec![g, pa, neg(pb)]);
                self.xors.insert(key, g);
                g
            }
        };
        gate ^ flip
    }

    fn majority(&mut self, a: Lit, b: Lit, c: Lit) -> Lit {
        let both = self.and(a, b);
        let differ = self.xor(a, b);
        let carried = self.and(c, differ);
        self.or(both, carried)
    }

    fn constant(value: u64, bits: u32) -> Vec<Lit> {
        (0..bits)
            .map(|i| if (value >> i) & 1 == 1 { TRUE } else { FALSE })
            .collect()
    }

    /// `a + b + carry_in`, ripple carry, truncated to the width.
    fn add(&mut self, a: &[Lit], b: &[Lit], carry_in: Lit) -> Vec<Lit> {
        let mut carry = carry_in;
        let mut out = Vec::with_capacity(a.len());
        for (&x, &y) in a.iter().zip(b) {
            let half = self.xor(x, y);
            out.push(self.xor(half, carry));
            carry = self.majority(x, y, carry);
        }
        out
    }

    fn not(word: &[Lit]) -> Vec<Lit> {
        word.iter().map(|&l| neg(l)).collect()
    }

    fn sub(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        self.add(a, &Self::not(b), TRUE)
    }

    fn negate(&mut self, a: &[Lit]) -> Vec<Lit> {
        let zero = Self::constant(0, a.len() as u32);
        self.sub(&zero, a)
    }

    /// Shift-and-add product truncated to the width.
    fn mul(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        let bits = a.len();
        let mut acc = Self::constant(0, bits as u32);
        for (i, &gate) in b.iter().enumerate() {
            if gate == FALSE {
                continue;
            }
            let mut partial = vec![FALSE; bits];
            for j in i..bits {
                partial[j] = self.and(a[j - i], gate);
            }
            acc = self.add(&acc, &partial, FALSE);
        }
        acc
    }

    fn bitwise(
        &mut self,
        a: &[Lit],
        b: &[Lit],
        gate: fn(&mut Builder, Lit, Lit) -> Lit,
    ) -> Vec<Lit> {
        a.iter().zip(b).map(|(&x, &y)| gate(self, x, y)).collect()
    }

    fn encode(&mut self, e: &Expr, leaves: &[Vec<Lit>], bits: u32) -> Vec<Lit> {
        match e {
            Expr::Leaf(i) => leaves[*i].clone(),
            Expr::Const(c) => Self::constant(*c, bits),
            Expr::Add(a, b) => {
                let (x, y) = (self.encode(a, leaves, bits), self.encode(b, leaves, bits));
                self.add(&x, &y, FALSE)
            }
            Expr::Sub(a, b) => {
                let (x, y) = (self.encode(a, leaves, bits), self.encode(b, leaves, bits));
                self.sub(&x, &y)
            }
            Expr::Neg(a) => {
                let x = self.encode(a, leaves, bits);
                self.negate(&x)
            }
            Expr::Mul(a, c) => {
                let x = self.encode(a, leaves, bits);
                self.mul(&x, &Self::constant(*c, bits))
            }
            Expr::Prod(a, b) => {
                let (x, y) = (self.encode(a, leaves, bits), self.encode(b, leaves, bits));
                self.mul(&x, &y)
            }
            Expr::And(a, b) => {
                let (x, y) = (self.encode(a, leaves, bits), self.encode(b, leaves, bits));
                self.bitwise(&x, &y, Builder::and)
            }
            Expr::Or(a, b) => {
                let (x, y) = (self.encode(a, leaves, bits), self.encode(b, leaves, bits));
                self.bitwise(&x, &y, Builder::or)
            }
            Expr::Xor(a, b) => {
                let (x, y) = (self.encode(a, leaves, bits), self.encode(b, leaves, bits));
                self.bitwise(&x, &y, Builder::xor)
            }
            Expr::Not(a) => Self::not(&self.encode(a, leaves, bits)),
        }
    }
}

const NONE: usize = usize::MAX;

#[derive(Debug, PartialEq, Eq)]
enum Solved {
    Sat,
    Unsat,
    Unknown,
}

/// A conflict-driven clause-learning solver over a fixed clause set.
struct Solver {
    /// Per variable: 1 true, -1 false, 0 open.
    assign: Vec<i8>,
    level: Vec<u32>,
    reason: Vec<usize>,
    trail: Vec<Lit>,
    limits: Vec<usize>,
    head: usize,
    clauses: Vec<Vec<Lit>>,
    watches: Vec<Vec<usize>>,
    activity: Vec<f64>,
    bump: f64,
    heap: BinaryHeap<(u64, usize)>,
    phase: Vec<bool>,
    seen: Vec<bool>,
    units: Vec<Lit>,
    conflicts: u64,
    empty: bool,
}

impl Solver {
    fn new(nvars: usize, input: Vec<Vec<Lit>>) -> Self {
        let mut solver = Solver {
            assign: vec![0; nvars],
            level: vec![0; nvars],
            reason: vec![NONE; nvars],
            trail: Vec::new(),
            limits: Vec::new(),
            head: 0,
            clauses: Vec::new(),
            watches: vec![Vec::new(); nvars * 2],
            activity: vec![0.0; nvars],
            bump: 1.0,
            heap: (0..nvars).map(|v| (0u64, v)).collect(),
            phase: vec![false; nvars],
            seen: vec![false; nvars],
            units: Vec::new(),
            conflicts: 0,
            empty: false,
        };
        for mut clause in input {
            clause.sort_unstable();
            clause.dedup();
            if clause.windows(2).any(|w| w[0] ^ 1 == w[1]) {
                continue;
            }
            match clause.len() {
                0 => solver.empty = true,
                1 => solver.units.push(clause[0]),
                _ => {
                    let index = solver.clauses.len();
                    solver.watches[clause[0] as usize].push(index);
                    solver.watches[clause[1] as usize].push(index);
                    solver.clauses.push(clause);
                }
            }
        }
        solver
    }

    fn value(&self, lit: Lit) -> i8 {
        let v = self.assign[var(lit)];
        if lit & 1 == 1 { -v } else { v }
    }

    fn level_now(&self) -> u32 {
        self.limits.len() as u32
    }

    fn enqueue(&mut self, lit: Lit, reason: usize) {
        let v = var(lit);
        self.assign[v] = if lit & 1 == 0 { 1 } else { -1 };
        self.level[v] = self.level_now();
        self.reason[v] = reason;
        self.trail.push(lit);
    }

    /// Unit propagation; the index of a falsified clause, if any.
    fn propagate(&mut self) -> Option<usize> {
        while self.head < self.trail.len() {
            let falsified = neg(self.trail[self.head]);
            self.head += 1;
            let mut watchers = std::mem::take(&mut self.watches[falsified as usize]);
            let mut keep = 0;
            let mut next = 0;
            let mut conflict = None;
            while next < watchers.len() {
                let index = watchers[next];
                next += 1;
                if self.clauses[index][0] == falsified {
                    self.clauses[index].swap(0, 1);
                }
                let first = self.clauses[index][0];
                if self.value(first) == 1 {
                    watchers[keep] = index;
                    keep += 1;
                    continue;
                }
                let replacement = (2..self.clauses[index].len())
                    .find(|&k| self.value(self.clauses[index][k]) != -1);
                if let Some(k) = replacement {
                    self.clauses[index].swap(1, k);
                    let watched = self.clauses[index][1];
                    self.watches[watched as usize].push(index);
                    continue;
                }
                watchers[keep] = index;
                keep += 1;
                if self.value(first) == -1 {
                    conflict = Some(index);
                    while next < watchers.len() {
                        watchers[keep] = watchers[next];
                        keep += 1;
                        next += 1;
                    }
                    self.head = self.trail.len();
                } else {
                    self.enqueue(first, index);
                }
                if conflict.is_some() {
                    break;
                }
            }
            watchers.truncate(keep);
            self.watches[falsified as usize] = watchers;
            if conflict.is_some() {
                return conflict;
            }
        }
        None
    }

    fn bump_var(&mut self, v: usize) {
        self.activity[v] += self.bump;
        if self.activity[v] > 1e100 {
            for a in &mut self.activity {
                *a *= 1e-100;
            }
            self.bump *= 1e-100;
        }
        if self.assign[v] == 0 {
            self.heap.push((self.activity[v].to_bits(), v));
        }
    }

    /// The first-UIP clause for a falsified clause, with its asserting literal first, and the
    /// level to return to.
    fn analyze(&mut self, mut conflict: usize) -> (Vec<Lit>, u32) {
        let current = self.level_now();
        let mut learnt: Vec<Lit> = vec![0];
        let mut pending = 0;
        let mut index = self.trail.len();
        let mut implied: Option<Lit> = None;
        loop {
            let lits = self.clauses[conflict].clone();
            let skip = usize::from(implied.is_some());
            for &q in lits.iter().skip(skip) {
                let v = var(q);
                if !self.seen[v] && self.level[v] > 0 {
                    self.bump_var(v);
                    self.seen[v] = true;
                    if self.level[v] >= current {
                        pending += 1;
                    } else {
                        learnt.push(q);
                    }
                }
            }
            loop {
                index -= 1;
                if self.seen[var(self.trail[index])] {
                    break;
                }
            }
            let lit = self.trail[index];
            implied = Some(lit);
            self.seen[var(lit)] = false;
            pending -= 1;
            if pending == 0 {
                break;
            }
            conflict = self.reason[var(lit)];
        }
        learnt[0] = neg(implied.expect("a conflict has an implied literal"));
        for &q in &learnt[1..] {
            self.seen[var(q)] = false;
        }
        let mut back = 0;
        if learnt.len() > 1 {
            let mut best = 1;
            for k in 2..learnt.len() {
                if self.level[var(learnt[k])] > self.level[var(learnt[best])] {
                    best = k;
                }
            }
            learnt.swap(1, best);
            back = self.level[var(learnt[1])];
        }
        (learnt, back)
    }

    fn cancel_until(&mut self, level: u32) {
        if self.level_now() <= level {
            return;
        }
        let start = self.limits[level as usize];
        for t in (start..self.trail.len()).rev() {
            let lit = self.trail[t];
            let v = var(lit);
            self.phase[v] = lit & 1 == 0;
            self.assign[v] = 0;
            self.reason[v] = NONE;
            self.heap.push((self.activity[v].to_bits(), v));
        }
        self.trail.truncate(start);
        self.limits.truncate(level as usize);
        self.head = start;
    }

    fn pick_branch(&mut self) -> Option<Lit> {
        while let Some((_, v)) = self.heap.pop() {
            if self.assign[v] == 0 {
                return Some(((v as u32) << 1) | u32::from(!self.phase[v]));
            }
        }
        None
    }

    /// MiniSat's Luby sequence, base 2.
    fn luby(mut x: u64) -> u64 {
        let (mut size, mut seq) = (1u64, 0u32);
        while size < x + 1 {
            seq += 1;
            size = 2 * size + 1;
        }
        while size - 1 != x {
            size = (size - 1) >> 1;
            seq -= 1;
            x %= size;
        }
        1 << seq
    }

    fn solve(&mut self, max_conflicts: u64) -> Solved {
        if self.empty {
            return Solved::Unsat;
        }
        for k in 0..self.units.len() {
            let unit = self.units[k];
            match self.value(unit) {
                1 => {}
                -1 => return Solved::Unsat,
                _ => self.enqueue(unit, NONE),
            }
        }
        if self.propagate().is_some() {
            return Solved::Unsat;
        }
        let mut restarts = 0u64;
        let mut until_restart = 100 * Self::luby(restarts);
        loop {
            if let Some(conflict) = self.propagate() {
                self.conflicts += 1;
                if self.level_now() == 0 {
                    return Solved::Unsat;
                }
                let (learnt, back) = self.analyze(conflict);
                self.cancel_until(back);
                if learnt.len() == 1 {
                    self.enqueue(learnt[0], NONE);
                } else {
                    let index = self.clauses.len();
                    self.watches[learnt[0] as usize].push(index);
                    self.watches[learnt[1] as usize].push(index);
                    let asserting = learnt[0];
                    self.clauses.push(learnt);
                    self.enqueue(asserting, index);
                }
                self.bump /= 0.95;
                if self.conflicts >= max_conflicts {
                    return Solved::Unknown;
                }
                until_restart = until_restart.saturating_sub(1);
                if until_restart == 0 {
                    self.cancel_until(0);
                    restarts += 1;
                    until_restart = 100 * Self::luby(restarts);
                }
            } else {
                match self.pick_branch() {
                    None => return Solved::Sat,
                    Some(lit) => {
                        self.limits.push(self.trail.len());
                        self.enqueue(lit, NONE);
                    }
                }
            }
        }
    }
}

/// Are `a` and `b` equal for every value of their `n` leaves at `bits` bits (1 to 64)? At most
/// `max_conflicts` conflicts are spent before the answer is [`Sat::Unknown`].
pub(crate) fn prove_equal_sat(
    a: &Expr,
    b: &Expr,
    n: usize,
    bits: u32,
    max_conflicts: u64,
) -> Decision {
    decide(a, b, n, bits, max_conflicts)
}

fn decide(a: &Expr, b: &Expr, n: usize, bits: u32, max_conflicts: u64) -> Decision {
    assert!((1..=64).contains(&bits), "width {bits} is outside 1 to 64");
    let mask = if bits == 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    let mut builder = Builder::new();
    let leaves: Vec<Vec<Lit>> = (0..n)
        .map(|_| (0..bits).map(|_| builder.fresh()).collect())
        .collect();
    let (ra, rb) = (
        builder.encode(a, &leaves, bits),
        builder.encode(b, &leaves, bits),
    );
    let mut differs = Vec::new();
    for (&x, &y) in ra.iter().zip(&rb) {
        let d = builder.xor(x, y);
        if d != FALSE {
            differs.push(d);
        }
    }
    let size = |builder: &Builder| (builder.nvars as usize, builder.clauses.len());
    if differs.is_empty() {
        let (vars, clauses) = size(&builder);
        return Decision {
            verdict: Sat::Equal,
            conflicts: 0,
            vars,
            clauses,
        };
    }
    builder.clauses.push(differs);
    let (vars, clauses) = size(&builder);
    if clauses > MAX_CLAUSES {
        return Decision {
            verdict: Sat::Unknown,
            conflicts: 0,
            vars,
            clauses,
        };
    }
    let mut solver = Solver::new(vars, std::mem::take(&mut builder.clauses));
    let verdict = match solver.solve(max_conflicts) {
        Solved::Unsat => Sat::Equal,
        Solved::Unknown => Sat::Unknown,
        Solved::Sat => {
            let model: Vec<u64> = leaves
                .iter()
                .map(|word| {
                    word.iter().enumerate().fold(0u64, |acc, (i, &lit)| {
                        let set = solver.assign[var(lit)] == 1;
                        acc | (u64::from(set) << i)
                    })
                })
                .collect();
            if a.eval(&model, mask) != b.eval(&model, mask) {
                Sat::Refuted(model)
            } else {
                Sat::Unknown
            }
        }
    };
    Decision {
        verdict,
        conflicts: solver.conflicts,
        vars,
        clauses,
    }
}

#[cfg(test)]
mod tests;
