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
//! reflexivity or ordering is refuted). It does not model float arithmetic, memory,
//! or SSA well-formedness.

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

/// Number of assignments an exhaustive check over `widths` visits, `None` when
/// it does not fit in a `u64` (no budget covers it).
fn planned_cases(arity: usize, widths: RangeInclusive<u32>) -> Option<u64> {
    let exponent = u32::try_from(arity).ok()?;
    let mut total: u64 = 0;
    for width in widths {
        let per = 1u64.checked_shl(width)?.checked_pow(exponent)?;
        total = total.checked_add(per)?;
    }
    Some(total)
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
    let needed = match planned_cases(rule.arity, widths.clone()) {
        Some(needed) if needed <= budget => needed,
        needed => {
            return Outcome::Inconclusive {
                needed: needed.unwrap_or(u64::MAX),
                budget,
            };
        }
    };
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

    #[test]
    fn an_assignment_count_past_u64_is_inconclusive_at_any_budget() {
        let r = rule(
            "add_comm",
            2,
            bin(BinOp::Add, v(0), v(1)),
            bin(BinOp::Add, v(1), v(0)),
        );
        assert!(matches!(
            verify_rule(&r, 63..=63, u64::MAX),
            Outcome::Inconclusive { .. }
        ));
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
