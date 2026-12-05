//! Bounded translation validation for simplification rules.
//!
//! A rule is an equation `lhs == rhs` over fixed-width integer expressions. The
//! checker enumerates every assignment of the rule's variables at each width in
//! a range and compares both sides, the bounded way Alive2 checks rewrites. All
//! values in one check share one width, and shifts by an amount `>= width`
//! yield 0 (Sar yields the sign fill), following pcode. Constants are truncated
//! to that width, so a rule must not rely on a constant keeping its value at
//! small widths (e.g. `8` at width 1 is 0).
//!
//! This is a test-side oracle: no decompiler pass calls it, so default output is
//! unchanged. Float compares are IEEE-strict (NaN unordered, so a rule that assumes
//! reflexivity or ordering is refuted). Float add and multiply round the exact
//! result to nearest-even in the tiny format (see [`float_arith`]), so a rule that
//! assumes `x + 0 == x` (false for -0) or `x * 0 == 0` (false for NaN and inf)
//! is refuted too. It does not model memory or SSA well-formedness.

use std::ops::RangeInclusive;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Sar,
    Eq,
    Ne,
    Ult,
    Slt,
    /// IEEE-strict ordered equality: NaN is never equal to anything.
    FEq,
    /// IEEE-strict unordered inequality: NaN is not equal to anything, so `!=` holds.
    FNe,
    /// IEEE-strict ordered less-than: false when either side is NaN.
    FLt,
    /// IEEE-strict ordered less-or-equal: false when either side is NaN.
    FLe,
    /// IEEE add, rounded to nearest-even in the tiny format. Needs `3 <= width <= 12`.
    FAdd,
    /// IEEE multiply, rounded to nearest-even in the tiny format. Needs `3 <= width <= 12`.
    FMul,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Var(usize),
    Const(u64),
    Un(UnOp, Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
}

/// One simplification rule as an equation over `arity` variables.
pub struct Rule {
    pub name: &'static str,
    pub arity: usize,
    pub lhs: Expr,
    pub rhs: Expr,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Counterexample {
    pub width: u32,
    pub vars: Vec<u64>,
    pub lhs: u64,
    pub rhs: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every assignment at every width agreed; `cases` assignments were checked.
    Verified { cases: u64 },
    /// The first disagreeing assignment, in width-then-odometer order.
    Refuted(Counterexample),
    /// The exhaustive search needs `needed` assignments, more than `budget`.
    Inconclusive { needed: u64, budget: u64 },
}

/// All-ones mask for a width of 1 to 64 bits.
pub fn mask(width: u32) -> u64 {
    if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    }
}

/// Evaluates `expr` with `vars` bound to the rule variables at `width` bits.
pub fn eval(expr: &Expr, vars: &[u64], width: u32) -> u64 {
    let m = mask(width);
    match expr {
        Expr::Var(index) => vars[*index] & m,
        Expr::Const(value) => value & m,
        Expr::Un(op, inner) => {
            let x = eval(inner, vars, width);
            match op {
                UnOp::Neg => x.wrapping_neg() & m,
                UnOp::Not => !x & m,
            }
        }
        Expr::Bin(op, lhs, rhs) => {
            let x = eval(lhs, vars, width);
            let y = eval(rhs, vars, width);
            apply_bin(*op, x, y, width)
        }
    }
}

fn signed(x: u64, width: u32) -> i64 {
    let sign = 1u64 << (width - 1);
    if x & sign != 0 {
        (x | !mask(width)) as i64
    } else {
        x as i64
    }
}

/// Applies a binary operator to operands already masked to `width` bits.
/// Requires `width >= 1`.
pub fn apply_bin(op: BinOp, x: u64, y: u64, width: u32) -> u64 {
    let m = mask(width);
    let in_range = y < u64::from(width);
    match op {
        BinOp::Add => x.wrapping_add(y) & m,
        BinOp::Sub => x.wrapping_sub(y) & m,
        BinOp::Mul => x.wrapping_mul(y) & m,
        BinOp::And => x & y,
        BinOp::Or => (x | y) & m,
        BinOp::Xor => (x ^ y) & m,
        BinOp::Shl => {
            if in_range {
                (x << y) & m
            } else {
                0
            }
        }
        BinOp::Shr => {
            if in_range {
                x >> y
            } else {
                0
            }
        }
        BinOp::Sar => {
            let negative = x & (1u64 << (width - 1)) != 0;
            if in_range {
                let shifted = x >> y;
                if negative {
                    // The top y bits take the sign bit.
                    (shifted | (m & !(m >> y))) & m
                } else {
                    shifted
                }
            } else if negative {
                m
            } else {
                0
            }
        }
        BinOp::Eq => u64::from(x == y),
        BinOp::Ne => u64::from(x != y),
        BinOp::Ult => u64::from(x < y),
        BinOp::Slt => u64::from(signed(x, width) < signed(y, width)),
        BinOp::FEq | BinOp::FNe | BinOp::FLt | BinOp::FLe => float_cmp(op, x, y, width),
        BinOp::FAdd | BinOp::FMul => float_arith(op, x, y, width),
    }
}

/// Decodes a width-bit pattern as a tiny IEEE-style float: one sign bit, an
/// exponent field of `(width-1)/2` bits and the rest as mantissa. `None` is NaN.
/// Float ops need `width >= 3` so that both fields are non-empty.
fn decode_float(bits: u64, width: u32) -> Option<f64> {
    debug_assert!(width >= 3, "float ops need a width of at least 3");
    let exp_bits = (width - 1) / 2;
    let man_bits = width - 1 - exp_bits;
    let sign = (bits >> (width - 1)) & 1;
    let exp = (bits >> man_bits) & ((1u64 << exp_bits) - 1);
    let man = bits & ((1u64 << man_bits) - 1);
    let bias = (1i64 << (exp_bits - 1)) - 1;
    let scale = (1u64 << man_bits) as f64;
    let emax = (1u64 << exp_bits) - 1;
    let magnitude = if exp == emax {
        if man != 0 {
            return None;
        }
        f64::INFINITY
    } else if exp == 0 {
        (man as f64 / scale) * 2f64.powi((1 - bias) as i32)
    } else {
        (1.0 + man as f64 / scale) * 2f64.powi((exp as i64 - bias) as i32)
    };
    Some(if sign == 1 { -magnitude } else { magnitude })
}

/// IEEE-strict float comparison. Any NaN operand makes the ordered forms false;
/// only `FNe` holds (NaN is unordered, so `NaN != NaN`).
fn float_cmp(op: BinOp, x: u64, y: u64, width: u32) -> u64 {
    let (a, b) = match (decode_float(x, width), decode_float(y, width)) {
        (Some(a), Some(b)) => (a, b),
        _ => return u64::from(op == BinOp::FNe),
    };
    let holds = match op {
        BinOp::FEq => a == b,
        BinOp::FLt => a < b,
        BinOp::FLe => a <= b,
        _ => a != b,
    };
    u64::from(holds)
}

/// A decoded tiny float. A finite magnitude is an integer count of the smallest
/// subnormal step, so sums and products stay exact until they are rounded.
enum Fp {
    Nan,
    Inf(bool),
    /// Sign (true is negative) and magnitude in units of `2^unit_exp`.
    Fin(bool, u128),
}

/// Field layout of the tiny format at one width.
struct FloatFormat {
    width: u32,
    man_bits: u32,
    bias: i64,
    emax: u64,
}

impl FloatFormat {
    fn new(width: u32) -> Self {
        assert!(
            (3..=12).contains(&width),
            "float add and multiply need a width of 3 to 12, got {width}"
        );
        let exp_bits = (width - 1) / 2;
        FloatFormat {
            width,
            man_bits: width - 1 - exp_bits,
            bias: (1i64 << (exp_bits - 1)) - 1,
            emax: (1u64 << exp_bits) - 1,
        }
    }

    /// Exponent of the smallest subnormal step: every finite value is a multiple of it.
    fn unit_exp(&self) -> i64 {
        1 - self.bias - i64::from(self.man_bits)
    }

    fn decode(&self, bits: u64) -> Fp {
        let sign = (bits >> (self.width - 1)) & 1 == 1;
        let exp = (bits >> self.man_bits) & self.emax;
        let man = bits & ((1u64 << self.man_bits) - 1);
        if exp == self.emax {
            return if man != 0 { Fp::Nan } else { Fp::Inf(sign) };
        }
        if exp == 0 {
            return Fp::Fin(sign, u128::from(man));
        }
        let significand = (1u128 << self.man_bits) | u128::from(man);
        Fp::Fin(sign, significand << (exp - 1))
    }

    fn zero(&self, sign: bool) -> u64 {
        u64::from(sign) << (self.width - 1)
    }

    fn inf(&self, sign: bool) -> u64 {
        self.zero(sign) | (self.emax << self.man_bits)
    }

    /// The pattern an invalid operation (inf - inf, 0 * inf) produces: a positive NaN
    /// with only the top mantissa bit set.
    fn default_nan(&self) -> u64 {
        (self.emax << self.man_bits) | (1u64 << (self.man_bits - 1))
    }

    /// Rounds `sign * magnitude * 2^exp2` to the nearest representable value, ties to
    /// even, and re-encodes it. Overflow past the largest finite value gives infinity.
    fn round(&self, sign: bool, magnitude: u128, exp2: i64) -> u64 {
        if magnitude == 0 {
            return self.zero(sign);
        }
        let man_bits = i64::from(self.man_bits);
        let length = i64::from(128 - magnitude.leading_zeros());
        // The result is a multiple of 2^quantum: one subnormal step, or the step below
        // the leading bit once the value is normal.
        let quantum = self.unit_exp().max(length - 1 + exp2 - man_bits);
        let mut units = if exp2 >= quantum {
            magnitude << (exp2 - quantum)
        } else {
            let drop = u32::try_from(quantum - exp2).expect("round: shift is positive");
            assert!(drop < 128, "round: operand too wide for the 128-bit model");
            let kept = magnitude >> drop;
            let rest = magnitude & ((1u128 << drop) - 1);
            let half = 1u128 << (drop - 1);
            if rest > half || (rest == half && kept & 1 == 1) {
                kept + 1
            } else {
                kept
            }
        };
        if units == 0 {
            return self.zero(sign);
        }
        let top = i64::from(128 - units.leading_zeros()) - 1 + quantum;
        if top < 1 - self.bias {
            return self.zero(sign) | units as u64;
        }
        let biased = top + self.bias;
        if biased >= self.emax as i64 {
            return self.inf(sign);
        }
        // A carry out of the rounding leaves a power of two one bit too long.
        let excess = (128 - units.leading_zeros()) as i64 - 1 - man_bits;
        if excess > 0 {
            units >>= excess;
        }
        let man = units as u64 - (1u64 << self.man_bits);
        self.zero(sign) | ((biased as u64) << self.man_bits) | man
    }
}

/// IEEE add or multiply on tiny floats, round-to-nearest-even, with the result
/// re-encoded as a bit pattern. A NaN operand passes through unchanged (the first one
/// wins, no quieting), so `x * 1 == x` holds on every pattern. Invalid operations give
/// [`FloatFormat::default_nan`]. Zero signs follow IEEE: `(-0) + (-0)` is `-0`, any
/// other exact cancellation is `+0`, and a product takes the XOR of the signs.
/// Requires `3 <= width <= 12`, where every exact sum and product fits in 128 bits.
pub fn float_arith(op: BinOp, x: u64, y: u64, width: u32) -> u64 {
    let format = FloatFormat::new(width);
    let (a, b) = (format.decode(x), format.decode(y));
    match (&a, &b) {
        (Fp::Nan, _) => return x,
        (_, Fp::Nan) => return y,
        _ => {}
    }
    match (op, a, b) {
        (BinOp::FAdd, Fp::Inf(sa), Fp::Inf(sb)) => {
            if sa == sb {
                format.inf(sa)
            } else {
                format.default_nan()
            }
        }
        (BinOp::FAdd, Fp::Inf(sign), _) | (BinOp::FAdd, _, Fp::Inf(sign)) => format.inf(sign),
        (BinOp::FAdd, Fp::Fin(sa, ma), Fp::Fin(sb, mb)) => {
            let sum = |negative: bool, m: u128| if negative { -(m as i128) } else { m as i128 };
            let total = sum(sa, ma) + sum(sb, mb);
            if total == 0 {
                format.zero(sa && sb)
            } else {
                format.round(total < 0, total.unsigned_abs(), format.unit_exp())
            }
        }
        (BinOp::FMul, Fp::Inf(sa), Fp::Inf(sb)) => format.inf(sa != sb),
        (BinOp::FMul, Fp::Inf(sa), Fp::Fin(sb, m)) | (BinOp::FMul, Fp::Fin(sb, m), Fp::Inf(sa)) => {
            if m == 0 {
                format.default_nan()
            } else {
                format.inf(sa != sb)
            }
        }
        (BinOp::FMul, Fp::Fin(sa, ma), Fp::Fin(sb, mb)) => {
            format.round(sa != sb, ma * mb, 2 * format.unit_exp())
        }
        _ => panic!("float_arith: {op:?} is not a float arithmetic operator"),
    }
}

/// Number of assignments an exhaustive check over `widths` visits, saturating.
fn planned_cases(arity: usize, widths: RangeInclusive<u32>) -> u64 {
    let exponent = u32::try_from(arity).unwrap_or(u32::MAX);
    let mut total: u64 = 0;
    for width in widths {
        let per = 1u64
            .checked_shl(width)
            .and_then(|domain| domain.checked_pow(exponent))
            .unwrap_or(u64::MAX);
        total = total.saturating_add(per);
    }
    total
}

/// Steps the odometer over `vars`, each slot in `0..domain`. False after the last.
fn advance(vars: &mut [u64], domain: u64) -> bool {
    for slot in vars.iter_mut().rev() {
        *slot += 1;
        if *slot < domain {
            return true;
        }
        *slot = 0;
    }
    false
}

/// Checks `rule` on every assignment at every width in `widths`, unless the
/// total exceeds `budget` assignments, in which case nothing is checked.
pub fn verify_rule(rule: &Rule, widths: RangeInclusive<u32>, budget: u64) -> Outcome {
    assert!(*widths.start() >= 1, "a bit width of 0 has no values");
    let needed = planned_cases(rule.arity, widths.clone());
    if needed > budget {
        return Outcome::Inconclusive { needed, budget };
    }
    let mut cases = 0u64;
    for width in widths {
        let domain = match 1u64.checked_shl(width) {
            Some(domain) => domain,
            None => return Outcome::Inconclusive { needed, budget },
        };
        let mut vars = vec![0u64; rule.arity];
        loop {
            cases += 1;
            let lhs = eval(&rule.lhs, &vars, width);
            let rhs = eval(&rule.rhs, &vars, width);
            if lhs != rhs {
                return Outcome::Refuted(Counterexample {
                    width,
                    vars,
                    lhs,
                    rhs,
                });
            }
            if !advance(&mut vars, domain) {
                break;
            }
        }
    }
    Outcome::Verified { cases }
}

/// Runs `verify_rule` over a rule pool and returns each rule's outcome, in pool order.
pub fn fail_list(
    rules: &[Rule],
    widths: RangeInclusive<u32>,
    budget: u64,
) -> Vec<(&'static str, Outcome)> {
    rules
        .iter()
        .map(|rule| (rule.name, verify_rule(rule, widths.clone(), budget)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(index: usize) -> Expr {
        Expr::Var(index)
    }

    fn k(value: u64) -> Expr {
        Expr::Const(value)
    }

    fn bin(op: BinOp, lhs: Expr, rhs: Expr) -> Expr {
        Expr::Bin(op, Box::new(lhs), Box::new(rhs))
    }

    fn un(op: UnOp, inner: Expr) -> Expr {
        Expr::Un(op, Box::new(inner))
    }

    fn rule(name: &'static str, arity: usize, lhs: Expr, rhs: Expr) -> Rule {
        Rule {
            name,
            arity,
            lhs,
            rhs,
        }
    }

    fn sound_pool() -> Vec<Rule> {
        vec![
            rule("add_zero", 1, bin(BinOp::Add, v(0), k(0)), v(0)),
            rule(
                "mul_two_is_add_self",
                1,
                bin(BinOp::Mul, v(0), k(2)),
                bin(BinOp::Add, v(0), v(0)),
            ),
            rule("and_self", 1, bin(BinOp::And, v(0), v(0)), v(0)),
            rule("xor_self", 1, bin(BinOp::Xor, v(0), v(0)), k(0)),
            rule("sub_self", 1, bin(BinOp::Sub, v(0), v(0)), k(0)),
            rule(
                "shl_one_is_double",
                1,
                bin(BinOp::Shl, v(0), k(1)),
                bin(BinOp::Mul, v(0), k(2)),
            ),
            rule(
                "or_all_ones",
                1,
                bin(BinOp::Or, v(0), k(u64::MAX)),
                k(u64::MAX),
            ),
            rule(
                "neg_is_not_plus_one",
                1,
                un(UnOp::Neg, v(0)),
                bin(BinOp::Add, un(UnOp::Not, v(0)), k(1)),
            ),
            // Constants are truncated to the check width, so `k(8)` would become 0 at
            // width 1. All-ones is 2^w - 1 >= w for every w >= 1, so it is always out of range.
            rule(
                "shr_by_width_is_zero",
                1,
                bin(BinOp::Shr, v(0), un(UnOp::Not, k(0))),
                k(0),
            ),
            rule("ult_self_is_false", 1, bin(BinOp::Ult, v(0), v(0)), k(0)),
            rule(
                "eq_xor_ne_is_one",
                2,
                bin(
                    BinOp::Xor,
                    bin(BinOp::Eq, v(0), v(1)),
                    bin(BinOp::Ne, v(0), v(1)),
                ),
                k(1),
            ),
        ]
    }

    #[test]
    fn sound_rules_verify_at_every_width() {
        for rule in sound_pool() {
            match verify_rule(&rule, 1..=8, u64::MAX) {
                Outcome::Verified { .. } => {}
                other => panic!("{} should verify, got {other:?}", rule.name),
            }
        }
    }

    #[test]
    fn two_variable_case_count_is_exact() {
        // Widths 1..=4 with two variables: 4 + 16 + 64 + 256 assignments.
        let rule = rule(
            "commute_add",
            2,
            bin(BinOp::Add, v(0), v(1)),
            bin(BinOp::Add, v(1), v(0)),
        );
        assert_eq!(
            verify_rule(&rule, 1..=4, u64::MAX),
            Outcome::Verified { cases: 340 }
        );
    }

    #[test]
    fn wrong_rule_is_refuted_at_the_first_assignment() {
        // x * 2 == x + 1 fails at width 1 with x = 0 (0 vs 1), the first case visited.
        let bad = rule(
            "bad_mul_two",
            1,
            bin(BinOp::Mul, v(0), k(2)),
            bin(BinOp::Add, v(0), k(1)),
        );
        assert_eq!(
            verify_rule(&bad, 1..=8, u64::MAX),
            Outcome::Refuted(Counterexample {
                width: 1,
                vars: vec![0],
                lhs: 0,
                rhs: 1,
            })
        );
    }

    #[test]
    fn signed_and_arithmetic_shift_rules_are_refuted() {
        let sar_as_shr = rule(
            "sar_is_shr",
            1,
            bin(BinOp::Sar, v(0), k(1)),
            bin(BinOp::Shr, v(0), k(1)),
        );
        let slt_as_ult = rule(
            "slt_is_ult",
            2,
            bin(BinOp::Slt, v(0), v(1)),
            bin(BinOp::Ult, v(0), v(1)),
        );
        for bad in [sar_as_shr, slt_as_ult] {
            match verify_rule(&bad, 1..=4, u64::MAX) {
                Outcome::Refuted(cex) => {
                    let l = eval(&bad.lhs, &cex.vars, cex.width);
                    let r = eval(&bad.rhs, &cex.vars, cex.width);
                    assert_ne!(l, r, "{} witness must disagree", bad.name);
                    assert_eq!((l, r), (cex.lhs, cex.rhs));
                }
                other => panic!("{} should be refuted, got {other:?}", bad.name),
            }
        }
    }

    #[test]
    fn budget_limits_are_reported_not_checked() {
        // Three variables at widths 1..=8 need 2^3 + ... + 256^3 assignments.
        let rule = rule("three", 3, v(0), v(0));
        match verify_rule(&rule, 1..=8, 1000) {
            Outcome::Inconclusive { needed, budget } => {
                assert_eq!(budget, 1000);
                assert!(needed > 1000);
            }
            other => panic!("expected Inconclusive, got {other:?}"),
        }
    }

    #[test]
    fn fail_list_keeps_pool_order_and_names() {
        let pool = vec![rule("ok", 1, v(0), v(0)), rule("bad", 1, v(0), k(0))];
        let out = fail_list(&pool, 1..=2, u64::MAX);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, "ok");
        assert!(matches!(out[0].1, Outcome::Verified { cases: 6 }));
        assert_eq!(out[1].0, "bad");
        assert!(matches!(out[1].1, Outcome::Refuted(_)));
    }

    fn float_pool() -> Vec<Rule> {
        vec![
            // Ordered less-than is irreflexive for every pattern, NaN included.
            rule("flt_irreflexive", 1, bin(BinOp::FLt, v(0), v(0)), k(0)),
            // Wrong: NaN is not equal to itself.
            rule("feq_reflexive", 1, bin(BinOp::FEq, v(0), v(0)), k(1)),
            // Wrong: NaN != NaN holds under IEEE unordered inequality.
            rule("fne_self_is_false", 1, bin(BinOp::FNe, v(0), v(0)), k(0)),
            // Wrong: less-or-equal is false on NaN.
            rule("fle_reflexive", 1, bin(BinOp::FLe, v(0), v(0)), k(1)),
        ]
    }

    #[test]
    fn float_rules_use_ieee_strict_nan() {
        // Width 3: sign 1 bit, exponent 1 bit, mantissa 1 bit. Pattern 0b011 is NaN.
        let pool = float_pool();
        match verify_rule(&pool[0], 3..=8, u64::MAX) {
            Outcome::Verified { .. } => {}
            other => panic!("flt_irreflexive should verify, got {other:?}"),
        }
        for bad in &pool[1..] {
            match verify_rule(bad, 3..=8, u64::MAX) {
                // Odometer order visits 0, 1, 2 (finite and inf) before the first NaN, 3.
                Outcome::Refuted(cex) => {
                    assert_eq!(
                        (cex.width, cex.vars.as_slice()),
                        (3, &[3u64][..]),
                        "{}",
                        bad.name
                    );
                    assert_ne!(cex.lhs, cex.rhs, "{}", bad.name);
                }
                other => panic!("{} should be refuted, got {other:?}", bad.name),
            }
        }
    }

    #[test]
    fn float_decode_and_compare_at_width_three() {
        // 0b010 is +inf, 0b110 is -inf, 0b001 is 1.0, 0b100 is -0.0, 0b011 is NaN.
        assert_eq!(apply_bin(BinOp::FEq, 0b011, 0b011, 3), 0);
        assert_eq!(apply_bin(BinOp::FNe, 0b011, 0b011, 3), 1);
        assert_eq!(apply_bin(BinOp::FEq, 0b000, 0b100, 3), 1);
        assert_eq!(apply_bin(BinOp::FLt, 0b110, 0b010, 3), 1);
        assert_eq!(apply_bin(BinOp::FLt, 0b010, 0b110, 3), 0);
        assert_eq!(apply_bin(BinOp::FLt, 0b001, 0b010, 3), 1);
        assert_eq!(apply_bin(BinOp::FLe, 0b011, 0b001, 3), 0);
    }

    /// The bit pattern of 1.0 at `width`: biased exponent `bias` and mantissa 0.
    fn one(width: u32) -> u64 {
        let exp_bits = (width - 1) / 2;
        let man_bits = width - 1 - exp_bits;
        let bias = (1u64 << (exp_bits - 1)) - 1;
        // With a zero bias the exponent field 0 is also exponent 1, so 1.0 is the subnormal
        // whose mantissa is 2^(man_bits - 1).
        if bias == 0 {
            1 << (man_bits - 1)
        } else {
            bias << man_bits
        }
    }

    #[test]
    fn float_add_at_width_three_follows_ieee() {
        // 0b000 +0, 0b001 +1.0, 0b010 +inf, 0b011 NaN, 0b100 -0, 0b101 -1.0, 0b110 -inf.
        let add = |x, y| apply_bin(BinOp::FAdd, x, y, 3);
        assert_eq!(add(0b001, 0b000), 0b001);
        // 1 + 1 = 2 is past the largest finite value (1.0), so it rounds to +inf.
        assert_eq!(add(0b001, 0b001), 0b010);
        assert_eq!(add(0b101, 0b101), 0b110);
        // Exact cancellation is +0; only (-0) + (-0) keeps the minus sign.
        assert_eq!(add(0b001, 0b101), 0b000);
        assert_eq!(add(0b100, 0b000), 0b000);
        assert_eq!(add(0b000, 0b100), 0b000);
        assert_eq!(add(0b100, 0b100), 0b100);
        // inf absorbs a finite value; inf - inf is the default NaN.
        assert_eq!(add(0b010, 0b101), 0b010);
        assert_eq!(add(0b110, 0b001), 0b110);
        assert_eq!(add(0b010, 0b010), 0b010);
        assert_eq!(add(0b010, 0b110), 0b011);
        // A NaN operand passes through, the first one winning.
        assert_eq!(add(0b011, 0b001), 0b011);
        assert_eq!(add(0b001, 0b111), 0b111);
        assert_eq!(add(0b011, 0b111), 0b011);
    }

    #[test]
    fn float_mul_at_width_three_follows_ieee() {
        let mul = |x, y| apply_bin(BinOp::FMul, x, y, 3);
        assert_eq!(mul(0b001, 0b001), 0b001);
        assert_eq!(mul(0b001, 0b101), 0b101);
        assert_eq!(mul(0b101, 0b101), 0b001);
        // A product of zero keeps the XOR of the signs.
        assert_eq!(mul(0b000, 0b101), 0b100);
        assert_eq!(mul(0b100, 0b101), 0b000);
        // inf * finite is inf with the XOR sign; inf * 0 is the default NaN.
        assert_eq!(mul(0b010, 0b101), 0b110);
        assert_eq!(mul(0b110, 0b110), 0b010);
        assert_eq!(mul(0b010, 0b000), 0b011);
        assert_eq!(mul(0b100, 0b110), 0b011);
        assert_eq!(mul(0b111, 0b000), 0b111);
    }

    #[test]
    fn float_rounding_is_nearest_even_at_width_five() {
        // Width 5: 2 exponent bits, 2 mantissa bits, bias 1. Steps are 0.25 below 1,
        // 0.25 in [1, 2), 0.5 in [2, 4); 0b01010 is 3.0, 0b01001 is 2.5, 0b01011 is 3.5.
        let add = |x, y| apply_bin(BinOp::FAdd, x, y, 5);
        let mul = |x, y| apply_bin(BinOp::FMul, x, y, 5);
        // 3.0 + 0.25 = 3.25 ties between 3.0 (even mantissa) and 3.5: down.
        assert_eq!(add(0b01010, 0b00001), 0b01010);
        // 2.5 + 0.25 = 2.75 ties between 2.5 (odd) and 3.0 (even): up.
        assert_eq!(add(0b01001, 0b00001), 0b01010);
        // 3.5 + 0.25 = 3.75 ties between 3.5 (odd) and the carry to 4.0, which is inf.
        assert_eq!(add(0b01011, 0b00001), 0b01100);
        // 1.25 * 1.25 = 1.5625 is closer to 1.5 (0b00110) than to 1.75.
        assert_eq!(mul(0b00101, 0b00101), 0b00110);
        // 0.25 * 0.5 = 0.125 ties between 0 and 0.25: even, so +0.
        assert_eq!(mul(0b00001, 0b00010), 0b00000);
        // 0.75 * 0.5 = 0.375 ties between 0.25 (odd) and 0.5 (even).
        assert_eq!(mul(0b00011, 0b00010), 0b00010);
        // A subnormal sum can carry into the smallest normal: 0.75 + 0.25 = 1.0.
        assert_eq!(add(0b00011, 0b00001), one(5));
        // 3.5 * 3.5 overflows to inf.
        assert_eq!(mul(0b01011, 0b01011), 0b01100);
    }

    #[test]
    fn float_arith_matches_f64_where_f64_is_exact() {
        // At width 7 (3 exponent bits, 3 mantissa bits, largest finite 15, spacing 1 at
        // the top) a sum or product of two finite patterns is exact in f64. The result
        // must be the finite pattern nearest that exact value, or inf from 15.5 up.
        let width = 7;
        let finite: Vec<f64> = (0..(1u64 << width))
            .filter_map(|p| decode_float(p, width))
            .filter(|v| v.is_finite())
            .collect();
        for x in 0..(1u64 << width) {
            for y in 0..(1u64 << width) {
                let (Some(a), Some(b)) = (decode_float(x, width), decode_float(y, width)) else {
                    continue;
                };
                if a.is_infinite() || b.is_infinite() {
                    continue;
                }
                for (op, exact) in [(BinOp::FAdd, a + b), (BinOp::FMul, a * b)] {
                    let got = decode_float(apply_bin(op, x, y, width), width)
                        .expect("finite operands give no NaN");
                    if exact.abs() >= 15.5 {
                        assert!(got.is_infinite(), "{op:?} {x:#b} {y:#b} overflows");
                        assert_eq!(got.is_sign_negative(), exact < 0.0);
                        continue;
                    }
                    let nearest = finite
                        .iter()
                        .map(|v| (v - exact).abs())
                        .fold(f64::INFINITY, f64::min);
                    assert_eq!((got - exact).abs(), nearest, "{op:?} {x:#b} {y:#b}");
                }
            }
        }
    }

    #[test]
    fn float_add_zero_is_refuted_at_negative_zero() {
        // x + 0 == x fails first at -0: (-0) + (+0) is +0, not -0.
        let rule = rule("fadd_zero", 1, bin(BinOp::FAdd, v(0), k(0)), v(0));
        for width in 3..=6 {
            match verify_rule(&rule, width..=width, u64::MAX) {
                Outcome::Refuted(cex) => {
                    assert_eq!(cex.width, width);
                    assert_eq!(cex.vars, vec![1u64 << (width - 1)]);
                    assert_eq!((cex.lhs, cex.rhs), (0, 1u64 << (width - 1)));
                }
                other => panic!("x + 0 == x should be refuted at width {width}, got {other:?}"),
            }
        }
    }

    #[test]
    fn float_mul_one_verifies_with_nan_checked() {
        for width in 3..=6 {
            let rule = rule("fmul_one", 1, bin(BinOp::FMul, v(0), k(one(width))), v(0));
            match verify_rule(&rule, width..=width, u64::MAX) {
                Outcome::Verified { cases } => assert_eq!(cases, 1u64 << width),
                other => panic!("x * 1 == x should verify at width {width}, got {other:?}"),
            }
        }
        // The NaN patterns are in that sweep and come back unchanged.
        assert_eq!(apply_bin(BinOp::FMul, 0b011, 0b001, 3), 0b011);
        assert_eq!(apply_bin(BinOp::FMul, 0b111, 0b001, 3), 0b111);
    }

    #[test]
    fn float_mul_zero_is_refuted_at_infinity() {
        // x * 0 == 0 holds for 0 and 1.0 and fails first at +inf (0b010): inf * 0 is NaN.
        let rule = rule("fmul_zero", 1, bin(BinOp::FMul, v(0), k(0)), k(0));
        assert_eq!(
            verify_rule(&rule, 3..=3, u64::MAX),
            Outcome::Refuted(Counterexample {
                width: 3,
                vars: vec![0b010],
                lhs: 0b011,
                rhs: 0,
            })
        );
    }

    #[test]
    fn float_arith_rules_that_hold_verify() {
        // Adding a negative zero is the identity on every pattern: (+0) + (-0) is +0
        // and (-0) + (-0) is -0.
        let neg_zero = |width: u32| 1u64 << (width - 1);
        for width in 3..=6 {
            let rule = rule(
                "fadd_neg_zero",
                1,
                bin(BinOp::FAdd, v(0), k(neg_zero(width))),
                v(0),
            );
            assert!(
                matches!(
                    verify_rule(&rule, width..=width, u64::MAX),
                    Outcome::Verified { .. }
                ),
                "x + (-0) == x at width {width}"
            );
        }
    }

    #[test]
    fn float_x_plus_negated_x_is_refuted_at_infinity() {
        // x + (-x) == +0 holds for 0 and 1.0 and fails first at +inf: inf - inf is NaN.
        let rule = rule(
            "fadd_negation_is_zero",
            1,
            bin(BinOp::FAdd, v(0), bin(BinOp::Xor, v(0), k(0b100))),
            k(0),
        );
        assert_eq!(
            verify_rule(&rule, 3..=3, u64::MAX),
            Outcome::Refuted(Counterexample {
                width: 3,
                vars: vec![0b010],
                lhs: 0b011,
                rhs: 0,
            })
        );
    }

    #[test]
    fn shift_and_compare_semantics_at_width_two() {
        // 0b10 is -2 at width 2.
        assert_eq!(apply_bin(BinOp::Sar, 0b10, 1, 2), 0b11);
        assert_eq!(apply_bin(BinOp::Sar, 0b10, 5, 2), 0b11);
        assert_eq!(apply_bin(BinOp::Sar, 0b01, 5, 2), 0);
        assert_eq!(apply_bin(BinOp::Shr, 0b10, 1, 2), 0b01);
        assert_eq!(apply_bin(BinOp::Shl, 1, 2, 2), 0);
        assert_eq!(apply_bin(BinOp::Shl, 1, 1, 2), 0b10);
        assert_eq!(apply_bin(BinOp::Mul, 3, 3, 2), 1);
        assert_eq!(apply_bin(BinOp::Slt, 0b11, 0b01, 2), 1);
        assert_eq!(apply_bin(BinOp::Ult, 0b11, 0b01, 2), 0);
        assert_eq!(eval(&un(UnOp::Not, k(0)), &[], 3), 0b111);
    }
}
