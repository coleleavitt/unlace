use super::super::mba::{Expr, enum_equal, prove_equal};
use super::*;

fn b(e: Expr) -> Box<Expr> {
    Box::new(e)
}
fn x() -> Box<Expr> {
    b(Expr::Leaf(0))
}
fn y() -> Box<Expr> {
    b(Expr::Leaf(1))
}
fn add(l: Box<Expr>, r: Box<Expr>) -> Expr {
    Expr::Add(l, r)
}

const BUDGET: u64 = 200_000;

fn decide_at(a: &Expr, c: &Expr, n: usize, bits: u32) -> Sat {
    prove_equal_sat(a, c, n, bits, BUDGET).verdict
}

/// A tiny deterministic generator for the randomised tests.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

// --- the solver on its own, against brute force -------------------------------------------------

fn brute_force_sat(nvars: usize, clauses: &[Vec<Lit>]) -> bool {
    (0..1u32 << nvars).any(|point| {
        clauses.iter().all(|clause| {
            clause
                .iter()
                .any(|&lit| ((point >> var(lit)) & 1 == 1) != (lit & 1 == 1))
        })
    })
}

fn solve_all(nvars: usize, clauses: &[Vec<Lit>]) -> Solved {
    Solver::new(nvars, clauses.to_vec()).solve(u64::MAX)
}

#[test]
fn the_solver_agrees_with_brute_force_on_random_three_sat() {
    let mut rng = Rng(7);
    let (mut sat, mut unsat) = (0, 0);
    for _ in 0..400 {
        let nvars = 12;
        let nclauses = 40 + rng.below(18) as usize;
        let clauses: Vec<Vec<Lit>> = (0..nclauses)
            .map(|_| {
                (0..3)
                    .map(|_| ((rng.below(nvars as u64) as u32) << 1) | rng.below(2) as u32)
                    .collect()
            })
            .collect();
        let expected = brute_force_sat(nvars, &clauses);
        let got = solve_all(nvars, &clauses);
        assert_eq!(got == Solved::Sat, expected, "{clauses:?}");
        assert_ne!(got, Solved::Unknown);
        if expected {
            sat += 1;
        } else {
            unsat += 1;
        }
    }
    // The ratio sits at the phase transition, so both outcomes are well represented.
    assert!(sat > 40 && unsat > 40, "sat {sat}, unsat {unsat}");
}

#[test]
fn a_model_satisfies_every_clause() {
    let mut rng = Rng(99);
    for _ in 0..100 {
        let nvars = 14;
        let clauses: Vec<Vec<Lit>> = (0..45)
            .map(|_| {
                (0..3)
                    .map(|_| ((rng.below(nvars as u64) as u32) << 1) | rng.below(2) as u32)
                    .collect()
            })
            .collect();
        let mut solver = Solver::new(nvars, clauses.clone());
        if solver.solve(u64::MAX) == Solved::Sat {
            for clause in &clauses {
                assert!(
                    clause.iter().any(|&l| solver.value(l) == 1),
                    "{clause:?} is not satisfied"
                );
            }
        }
    }
}

#[test]
fn three_pigeons_do_not_fit_in_two_holes() {
    // Variable 2*p + h: pigeon p sits in hole h.
    let lit = |p: u32, h: u32| (2 * p + h) << 1;
    let mut clauses: Vec<Vec<Lit>> = (0..3).map(|p| vec![lit(p, 0), lit(p, 1)]).collect();
    for h in 0..2 {
        for p in 0..3 {
            for q in p + 1..3 {
                clauses.push(vec![neg(lit(p, h)), neg(lit(q, h))]);
            }
        }
    }
    assert_eq!(solve_all(6, &clauses), Solved::Unsat);
}

#[test]
fn an_empty_clause_and_contradicting_units_are_unsatisfiable() {
    assert_eq!(solve_all(2, &[vec![]]), Solved::Unsat);
    assert_eq!(solve_all(2, &[vec![2], vec![3]]), Solved::Unsat);
    assert_eq!(solve_all(3, &[vec![2, 3], vec![4]]), Solved::Sat);
}

#[test]
fn the_conflict_budget_ends_the_search() {
    // A 16-variable pigeonhole: far more than one conflict to refute.
    let holes = 4u32;
    let pigeons = 5u32;
    let lit = |p: u32, h: u32| (p * holes + h) << 1;
    let mut clauses: Vec<Vec<Lit>> = (0..pigeons)
        .map(|p| (0..holes).map(|h| lit(p, h)).collect())
        .collect();
    for h in 0..holes {
        for p in 0..pigeons {
            for q in p + 1..pigeons {
                clauses.push(vec![neg(lit(p, h)), neg(lit(q, h))]);
            }
        }
    }
    let nvars = (pigeons * holes) as usize;
    assert_eq!(
        Solver::new(nvars, clauses.clone()).solve(1),
        Solved::Unknown
    );
    assert_eq!(Solver::new(nvars, clauses).solve(u64::MAX), Solved::Unsat);
}

#[test]
fn the_luby_sequence_starts_one_one_two() {
    let got: Vec<u64> = (0..15).map(Solver::luby).collect();
    assert_eq!(got, [1, 1, 2, 1, 1, 2, 4, 1, 1, 2, 1, 1, 2, 4, 8]);
}

// --- the decision procedure ---------------------------------------------------------------------

#[test]
fn known_identities_are_equal_at_32_and_64_bits() {
    let xor_plus_twice_and = add(
        b(Expr::Xor(x(), y())),
        b(Expr::Mul(b(Expr::And(x(), y())), 2)),
    );
    let or_plus_and = add(b(Expr::Or(x(), y())), b(Expr::And(x(), y())));
    let twice_or_minus_xor = Expr::Sub(
        b(Expr::Mul(b(Expr::Or(x(), y())), 2)),
        b(Expr::Xor(x(), y())),
    );
    let sum = add(x(), y());
    for bits in [32, 64] {
        for lhs in [&xor_plus_twice_and, &or_plus_and, &twice_or_minus_xor] {
            assert_eq!(
                decide_at(lhs, &sum, 2, bits),
                Sat::Equal,
                "{lhs:?} at {bits}"
            );
        }
    }
    // x - y == x + ~y + 1, and -x == ~x + 1.
    let diff = Expr::Sub(x(), y());
    let diff_by_not = add(b(add(x(), b(Expr::Not(y())))), b(Expr::Const(1)));
    assert_eq!(decide_at(&diff, &diff_by_not, 2, 32), Sat::Equal);
    let negated = Expr::Neg(x());
    let not_plus_one = add(b(Expr::Not(x())), b(Expr::Const(1)));
    assert_eq!(decide_at(&negated, &not_plus_one, 1, 64), Sat::Equal);
}

#[test]
fn a_product_is_commutative_and_matches_its_polynomial_mba() {
    let xy = Expr::Prod(x(), y());
    let yx = Expr::Prod(y(), x());
    for bits in [3, 4, 5, 6] {
        assert_eq!(decide_at(&xy, &yx, 2, bits), Sat::Equal, "x*y at {bits}");
    }
    // (x & y) * (x | y) + (x & ~y) * (~x & y) == x * y
    let poly = add(
        b(Expr::Prod(b(Expr::And(x(), y())), b(Expr::Or(x(), y())))),
        b(Expr::Prod(
            b(Expr::And(x(), b(Expr::Not(y())))),
            b(Expr::And(b(Expr::Not(x())), y())),
        )),
    );
    assert_eq!(decide_at(&poly, &xy, 2, 5), Sat::Equal);
}

#[test]
fn a_product_is_beyond_the_circuit_but_not_this_procedure() {
    let xy = Expr::Prod(x(), y());
    let yx = Expr::Prod(y(), x());
    assert_eq!(
        prove_equal(&xy, &yx, 2, 6),
        None,
        "the circuit gives no answer"
    );
    assert_eq!(decide_at(&xy, &yx, 2, 6), Sat::Equal);
    // Twelve input bits are inside the 16 the enumeration walks (a proof at that width), but
    // two 12-bit leaves are not: it can only sample there.
    assert_eq!(enum_equal(&xy, &yx, 2, 6), Some(true));
    assert_eq!(enum_equal(&xy, &yx, 2, 12), None);
}

#[test]
fn a_difference_comes_back_with_an_input_that_shows_it() {
    let wrong = add(b(Expr::Xor(x(), y())), b(Expr::And(x(), y())));
    let sum = add(x(), y());
    for bits in [8, 32, 64] {
        let mask = if bits == 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };
        let Sat::Refuted(model) = decide_at(&wrong, &sum, 2, bits) else {
            panic!("(x ^ y) + (x & y) is not x + y at {bits}");
        };
        assert_ne!(wrong.eval(&model, mask), sum.eval(&model, mask));
    }
    let product = Expr::Prod(x(), y());
    let Sat::Refuted(model) = decide_at(&product, &sum, 2, 16) else {
        panic!("x * y is not x + y");
    };
    assert_ne!(product.eval(&model, 0xffff), sum.eval(&model, 0xffff));
}

#[test]
fn identical_expressions_need_no_search() {
    let f = add(
        b(Expr::Xor(x(), y())),
        b(Expr::Mul(b(Expr::And(x(), y())), 2)),
    );
    let d = prove_equal_sat(&f, &f.clone(), 2, 64, 0);
    assert_eq!((d.verdict, d.conflicts), (Sat::Equal, 0));
}

#[test]
fn the_budget_turns_a_hard_instance_into_unknown() {
    // Commutativity of a 16-bit multiplier takes far more than twenty conflicts.
    let xy = Expr::Prod(x(), y());
    let yx = Expr::Prod(y(), x());
    let d = prove_equal_sat(&xy, &yx, 2, 16, 20);
    assert_eq!(d.verdict, Sat::Unknown);
    assert!(d.conflicts >= 20);
}

#[test]
fn it_matches_the_enumeration_on_random_small_pairs() {
    let mut rng = Rng(2024);
    fn tree(rng: &mut Rng, depth: u32, leaves: usize) -> Expr {
        if depth == 0 || rng.below(5) == 0 {
            return if rng.below(4) == 0 {
                Expr::Const(rng.next() & 0xff)
            } else {
                Expr::Leaf(rng.below(leaves as u64) as usize)
            };
        }
        let l = Box::new(tree(rng, depth - 1, leaves));
        match rng.below(9) {
            0 => Expr::Add(l, Box::new(tree(rng, depth - 1, leaves))),
            1 => Expr::Sub(l, Box::new(tree(rng, depth - 1, leaves))),
            2 => Expr::Neg(l),
            3 => Expr::Mul(l, rng.next() & 0xf),
            4 => Expr::Prod(l, Box::new(tree(rng, depth - 1, leaves))),
            5 => Expr::And(l, Box::new(tree(rng, depth - 1, leaves))),
            6 => Expr::Or(l, Box::new(tree(rng, depth - 1, leaves))),
            7 => Expr::Xor(l, Box::new(tree(rng, depth - 1, leaves))),
            _ => Expr::Not(l),
        }
    }
    let (mut equal, mut different) = (0, 0);
    for round in 0..600 {
        let n = 1 + rng.below(2) as usize;
        let bits = 1 + rng.below(6) as u32;
        let lhs = tree(&mut rng, 3, n);
        // Half the time compare against a rewrite known to be equal, so equal pairs are not rare.
        let rhs = if round % 2 == 0 {
            Expr::Add(
                Box::new(Expr::Xor(Box::new(lhs.clone()), Box::new(Expr::Const(0)))),
                Box::new(Expr::Const(0)),
            )
        } else {
            tree(&mut rng, 3, n)
        };
        let exact = enum_equal(&lhs, &rhs, n, bits).expect("at most 12 input bits");
        let got = decide_at(&lhs, &rhs, n, bits);
        match got {
            Sat::Equal => {
                assert!(exact, "{lhs:?} vs {rhs:?} at {bits} bits");
                equal += 1;
            }
            Sat::Refuted(_) => {
                assert!(!exact, "{lhs:?} vs {rhs:?} at {bits} bits");
                different += 1;
            }
            Sat::Unknown => panic!("{lhs:?} vs {rhs:?} at {bits} bits ran out of budget"),
        }
    }
    assert!(
        equal > 100 && different > 100,
        "equal {equal}, different {different}"
    );
}

#[test]
fn wherever_the_circuit_answers_this_procedure_gives_the_same_answer() {
    let pairs: Vec<(Expr, Expr)> = {
        let xor_plus = add(
            b(Expr::Xor(x(), y())),
            b(Expr::Mul(b(Expr::And(x(), y())), 2)),
        );
        let sum = add(x(), y());
        let off_by_one = add(b(add(x(), y())), b(Expr::Const(1)));
        let or_minus_and = Expr::Sub(b(Expr::Or(x(), y())), b(Expr::And(x(), y())));
        let xor = Expr::Xor(x(), y());
        let twice_x = Expr::Mul(x(), 2);
        let shifted_sum = add(x(), x());
        let odd = Expr::Or(b(Expr::Mul(x(), 2)), b(Expr::Const(1)));
        let odd_other = add(b(Expr::Mul(x(), 2)), b(Expr::Const(1)));
        let and_const = Expr::And(x(), b(Expr::Const(0xf0)));
        let low = Expr::Sub(x(), b(Expr::And(x(), b(Expr::Const(0x0f)))));
        vec![
            (xor_plus.clone(), sum.clone()),
            (sum.clone(), off_by_one),
            (or_minus_and, xor),
            (twice_x, shifted_sum),
            (odd, odd_other),
            (and_const, low),
            (xor_plus, Expr::Or(x(), y())),
        ]
    };
    let mut answered = 0;
    for (lhs, rhs) in &pairs {
        for bits in [1u32, 3, 8, 16, 24, 32] {
            let Some(expected) = prove_equal(lhs, rhs, 2, bits) else {
                continue;
            };
            answered += 1;
            let got = decide_at(lhs, rhs, 2, bits);
            assert_eq!(got == Sat::Equal, expected, "{lhs:?} vs {rhs:?} at {bits}");
            assert!(matches!(got, Sat::Equal | Sat::Refuted(_)));
        }
    }
    assert!(answered >= 20, "answered {answered}");
}

#[test]
fn the_instance_stays_small_for_the_32_bit_sum() {
    let xor_plus = add(
        b(Expr::Xor(x(), y())),
        b(Expr::Mul(b(Expr::And(x(), y())), 2)),
    );
    let d = prove_equal_sat(&xor_plus, &add(x(), y()), 2, 32, BUDGET);
    assert_eq!(d.verdict, Sat::Equal);
    assert!(d.clauses < 10_000, "{} clauses", d.clauses);
}
