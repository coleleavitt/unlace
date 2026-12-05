//! Bridge from the `ruleaction_3` rule pool to the bounded equivalence checker in
//! `p3_dataflow/ruleequiv.rs` (#1803).
//!
//! The checker proves equations over its own `Expr` trees. A hand-written `Expr` model of a
//! rule can drift from what the rule does to `Funcdata`, so this bridge writes no model by hand:
//! it builds a real op tree out of one-byte varnodes, lowers the tree rooted at a chosen
//! varnode to an `Expr`, runs the actual rule on the op, lowers the same root again, and asks
//! `verify_rule` whether the two trees agree on every value of every input at width 8. Because
//! every varnode is one byte, the checker's width is the varnode width and the check is exact,
//! not a bounded sample. A rule that rewrites the op into something else is therefore caught
//! by the same test that runs it (see `a_rule_that_drops_the_zero_is_refuted`).
//!
//! Lowering covers the integer opcodes whose semantics `Expr` has (add, sub, mult, and, or, xor,
//! the three shifts, the comparisons, carry/scarry/sborrow, 2comp, negate, the bool ops on 0/1
//! values, copy). A rule over sub-register pieces (zext, sext, piece, subpiece), indirect or
//! multiequal ops, or boolean dedup is not modelled; `UNMODELLED` names them and a count test
//! makes a new rule in the pool choose a side.
//!
//! The model of the opcode table is itself checked: `collapse_constants_agrees_with_the_model`
//! folds every modelled opcode over a grid of constants through `RuleCollapseConstants`
//! (which evaluates with the engine's own `OpBehavior`) and asks the checker whether the folded
//! constant equals the lowered `Expr`.

use super::*;
use crate::p3_dataflow::ruleequiv::{
    BinOp, Counterexample, Expr, Outcome, Rule as EquivRule, UnOp, fail_list, verify_rule,
};

const WIDTH: u32 = 8;

/// A float-format provider with none registered: the integer behaviors never ask for one.
struct NoFormats;

impl unlace_num::opbehavior::FloatFormatProvider for NoFormats {
    fn get_float_format(&self, _size: i32) -> Option<&unlace_num::float::FloatFormat> {
        None
    }
}

/// The harness function of `tests.rs`, with the op-behavior table installed so that
/// `RuleCollapseConstants` can evaluate ops the way the engine does.
fn build_fd_with_behaviors() -> Fd {
    let mut glb = ArchContext::new(build_manager());
    let provider: Rc<dyn unlace_num::opbehavior::FloatFormatProvider> = Rc::new(NoFormats);
    unlace_num::opbehavior::register_instructions(&mut glb.opbehaviors, &provider);
    let glb = Rc::new(glb);
    let ram = Rc::clone(glb.manage().get_space_by_name("ram").unwrap());
    let addr = Address::new(ram, 0x1000);
    let mut fd = Funcdata::new("func", "func", glb, addr, 0x10000000, 0x40).unwrap();
    let root = fd.bblocks_root_pub();
    let block = fd.bblocks_mut().new_block_basic(root);
    Fd { fd, block }
}
const BUDGET: u64 = 1 << 20;

/// Rules of the pool this bridge does not model, and why.
const UNMODELLED: &[(&str, &str)] = &[
    (
        "RuleBooleanDedup",
        "needs boolean-valued inputs of two ops sharing a subexpression",
    ),
    ("RuleBoolZext", "zext changes the varnode size"),
    (
        "RuleLogic2Bool",
        "bool ops assume 0/1 inputs, which the checker does not constrain",
    ),
    (
        "RuleIndirectCollapse",
        "INDIRECT is a marker, not arithmetic",
    ),
    (
        "RuleMultiCollapse",
        "MULTIEQUAL is a marker, not arithmetic",
    ),
    ("RuleShiftPiece", "PIECE and zext change the varnode size"),
    (
        "RuleTransformCpool",
        "constant-pool references are not arithmetic",
    ),
    (
        "RulePropagateCopy",
        "rewrites readers of a copy, not the copy",
    ),
];

/// Rules that have at least one instance below.
const MODELLED: &[&str] = &[
    "RuleBooleanNegate",
    "RuleTrivialShift",
    "RuleIdentityEl",
    "RuleShift2Mult",
    "RuleSignShift",
    "RuleTestSign",
    "RuleCarryElim",
    "RuleSub2Add",
    "Rule2Comp2Mult",
    "RuleXorCollapse",
    "RuleAddMultCollapse",
    "RuleSborrow",
    "RuleScarry",
    "RuleCollapseConstants",
];

fn k(value: u64) -> Expr {
    Expr::Const(value)
}

fn bin(op: BinOp, lhs: Expr, rhs: Expr) -> Expr {
    Expr::Bin(op, Box::new(lhs), Box::new(rhs))
}

fn un(op: UnOp, inner: Expr) -> Expr {
    Expr::Un(op, Box::new(inner))
}

/// Lowers op trees of one-byte varnodes to `Expr`. Free varnodes become variables, numbered in
/// the order they are first met, and the numbering is shared by every lowering done with the
/// same value, so a tree before a rule and after it use the same variable for the same input.
#[derive(Default)]
struct Lowering {
    inputs: Vec<VarnodeId>,
}

impl Lowering {
    fn varnode(&mut self, fd: &Funcdata, vn: VarnodeId) -> Expr {
        assert_eq!(
            vn_size(fd, vn),
            1,
            "the bridge models one-byte varnodes only"
        );
        if vn_is_constant(fd, vn) {
            return Expr::Const(vn_offset(fd, vn));
        }
        match vn_def(fd, vn) {
            Some(op) => self.op(fd, op),
            None => {
                let index = match self.inputs.iter().position(|&seen| seen == vn) {
                    Some(index) => index,
                    None => {
                        self.inputs.push(vn);
                        self.inputs.len() - 1
                    }
                };
                Expr::Var(index)
            }
        }
    }

    fn op(&mut self, fd: &Funcdata, op: OpId) -> Expr {
        let opc = op_code(fd, op);
        let mut args = Vec::new();
        for slot in 0..op_num_input(fd, op) {
            let vn = op_in(fd, op, slot).expect("a lowered op has all its inputs");
            args.push(self.varnode(fd, vn));
        }
        let mut args = args.into_iter();
        let mut next = || {
            args.next()
                .unwrap_or_else(|| panic!("{opc:?} is missing an input"))
        };
        match opc {
            OpCode::CPUI_COPY => next(),
            OpCode::CPUI_INT_ADD => bin(BinOp::Add, next(), next()),
            OpCode::CPUI_INT_SUB => bin(BinOp::Sub, next(), next()),
            OpCode::CPUI_INT_MULT => bin(BinOp::Mul, next(), next()),
            OpCode::CPUI_INT_AND => bin(BinOp::And, next(), next()),
            OpCode::CPUI_INT_OR | OpCode::CPUI_BOOL_OR => bin(BinOp::Or, next(), next()),
            OpCode::CPUI_INT_XOR | OpCode::CPUI_BOOL_XOR => bin(BinOp::Xor, next(), next()),
            OpCode::CPUI_BOOL_AND => bin(BinOp::And, next(), next()),
            OpCode::CPUI_BOOL_NEGATE => bin(BinOp::Xor, next(), k(1)),
            OpCode::CPUI_INT_LEFT => bin(BinOp::Shl, next(), next()),
            OpCode::CPUI_INT_RIGHT => bin(BinOp::Shr, next(), next()),
            OpCode::CPUI_INT_SRIGHT => bin(BinOp::Sar, next(), next()),
            OpCode::CPUI_INT_EQUAL => bin(BinOp::Eq, next(), next()),
            OpCode::CPUI_INT_NOTEQUAL => bin(BinOp::Ne, next(), next()),
            OpCode::CPUI_INT_LESS => bin(BinOp::Ult, next(), next()),
            OpCode::CPUI_INT_SLESS => bin(BinOp::Slt, next(), next()),
            // a <= b is not (b < a), as a 0/1 value.
            OpCode::CPUI_INT_LESSEQUAL => {
                let (a, b) = (next(), next());
                bin(BinOp::Xor, bin(BinOp::Ult, b, a), k(1))
            }
            OpCode::CPUI_INT_SLESSEQUAL => {
                let (a, b) = (next(), next());
                bin(BinOp::Xor, bin(BinOp::Slt, b, a), k(1))
            }
            OpCode::CPUI_INT_2COMP => un(UnOp::Neg, next()),
            OpCode::CPUI_INT_NEGATE => un(UnOp::Not, next()),
            // Carry out of a + b: the sum wrapped below a.
            OpCode::CPUI_INT_CARRY => {
                let (a, b) = (next(), next());
                bin(BinOp::Ult, bin(BinOp::Add, a.clone(), b), a)
            }
            // Signed overflow of a + b: a and b agree in sign and the sum does not.
            OpCode::CPUI_INT_SCARRY => {
                let (a, b) = (next(), next());
                let sum = bin(BinOp::Add, a.clone(), b.clone());
                let agree = un(UnOp::Not, bin(BinOp::Xor, a.clone(), b));
                let flipped = bin(BinOp::Xor, a, sum);
                bin(
                    BinOp::Shr,
                    bin(BinOp::And, agree, flipped),
                    k(u64::from(WIDTH - 1)),
                )
            }
            // Signed overflow of a - b: a and b differ in sign and the difference differs from a.
            OpCode::CPUI_INT_SBORROW => {
                let (a, b) = (next(), next());
                let diff = bin(BinOp::Sub, a.clone(), b.clone());
                let differ = bin(BinOp::Xor, a.clone(), b);
                let flipped = bin(BinOp::Xor, a, diff);
                bin(
                    BinOp::Shr,
                    bin(BinOp::And, differ, flipped),
                    k(u64::from(WIDTH - 1)),
                )
            }
            other => panic!("the bridge has no model for {other:?}"),
        }
    }
}

fn input(fd: &mut Fd, n: u64) -> VarnodeId {
    make_input(fd, 0x100 + 0x10 * n, 1)
}

fn konst(fd: &mut Fd, value: u64) -> VarnodeId {
    fd.new_constant(1, value)
}

/// Appends `out = opc(ins)` to the function's block with a fresh one-byte output, using the
/// production opcode table so the op carries the flags a rule would see.
fn emit(fd: &mut Fd, opc: OpCode, ins: &[VarnodeId]) -> (OpId, VarnodeId) {
    let addr = pc(fd);
    let op = fd.new_op(ins.len() as int4, addr);
    fd.op_set_opcode(op, crate::typeop::seam_type_op_for(opc));
    let bl = fd.block;
    fd.bb_insert_op(op, bl, None);
    for (slot, &vn) in ins.iter().enumerate() {
        wire(fd, op, vn, slot as int4);
    }
    let out = fd.fd.new_unique_out(1, op).expect("newUniqueOut");
    (op, out)
}

fn leak(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

/// Builds an instance, lowers the tree under the returned root, runs `rule` on the returned
/// op, lowers the same root again, and returns the equation before == after.
fn instance(
    name: &'static str,
    rule: &mut dyn Rule,
    build: impl FnOnce(&mut Fd) -> (OpId, VarnodeId),
) -> EquivRule {
    let mut fd = build_fd_with_behaviors();
    let (op, root) = build(&mut fd);
    let mut lowering = Lowering::default();
    let lhs = lowering.varnode(&fd, root);
    assert_ne!(
        rule.apply_op(op, &mut fd),
        0,
        "{name}: the rule should fire here"
    );
    let rhs = lowering.varnode(&fd, root);
    EquivRule {
        name,
        arity: lowering.inputs.len(),
        lhs,
        rhs,
    }
}

/// `x op c` for one operator, rooted at the op itself.
fn unary_const(opc: OpCode, c: u64) -> impl FnOnce(&mut Fd) -> (OpId, VarnodeId) {
    move |fd| {
        let x = input(fd, 0);
        let c = konst(fd, c);
        emit(fd, opc, &[x, c])
    }
}

fn pool() -> Vec<(&'static str, EquivRule)> {
    let mut out: Vec<(&'static str, EquivRule)> = Vec::new();
    let mut add = |rule: &'static str, eq: EquivRule| out.push((rule, eq));

    for (opc, c) in [
        (OpCode::CPUI_INT_LEFT, 0),
        (OpCode::CPUI_INT_LEFT, 8),
        (OpCode::CPUI_INT_LEFT, 255),
        (OpCode::CPUI_INT_RIGHT, 0),
        (OpCode::CPUI_INT_RIGHT, 9),
        (OpCode::CPUI_INT_SRIGHT, 0),
    ] {
        let name = leak(format!("trivial_shift_{opc:?}_{c}"));
        add(
            "RuleTrivialShift",
            instance(name, &mut RuleTrivialShift, unary_const(opc, c)),
        );
    }

    for (opc, c) in [
        (OpCode::CPUI_INT_ADD, 0),
        (OpCode::CPUI_INT_XOR, 0),
        (OpCode::CPUI_INT_OR, 0),
        (OpCode::CPUI_INT_MULT, 1),
        (OpCode::CPUI_INT_MULT, 0),
        (OpCode::CPUI_BOOL_XOR, 0),
        (OpCode::CPUI_BOOL_OR, 0),
    ] {
        let name = leak(format!("identity_el_{opc:?}_{c}"));
        add(
            "RuleIdentityEl",
            instance(name, &mut RuleIdentityEl, unary_const(opc, c)),
        );
    }

    for shift in [1u64, 2, 3, 7, 8] {
        let name = leak(format!("shift2mult_{shift}"));
        let build = move |fd: &mut Fd| {
            let (x, y) = (input(fd, 0), input(fd, 1));
            let amount = konst(fd, shift);
            let (op, shifted) = emit(fd, OpCode::CPUI_INT_LEFT, &[x, amount]);
            let (_, sum) = emit(fd, OpCode::CPUI_INT_ADD, &[shifted, y]);
            (op, sum)
        };
        add("RuleShift2Mult", instance(name, &mut RuleShift2Mult, build));
    }

    // V >> 7 feeding arithmetic or a compare against a constant becomes (V s>> 7) * -1.
    type Consumer = (&'static str, OpCode, u64);
    let consumers: [Consumer; 3] = [
        ("add", OpCode::CPUI_INT_ADD, 0x11),
        ("equal", OpCode::CPUI_INT_EQUAL, 1),
        ("notequal", OpCode::CPUI_INT_NOTEQUAL, 0),
    ];
    for (label, opc, c) in consumers {
        let name = leak(format!("sign_shift_into_{label}"));
        let build = move |fd: &mut Fd| {
            let x = input(fd, 0);
            let seven = konst(fd, 7);
            let (op, shifted) = emit(fd, OpCode::CPUI_INT_RIGHT, &[x, seven]);
            let other = konst(fd, c);
            let (_, root) = emit(fd, opc, &[shifted, other]);
            (op, root)
        };
        add("RuleSignShift", instance(name, &mut RuleSignShift, build));
    }

    // (V s>> 7) ==/!= 0 or -1 becomes a signed compare with zero.
    for (opc, c) in [
        (OpCode::CPUI_INT_EQUAL, 0),
        (OpCode::CPUI_INT_EQUAL, 0xFF),
        (OpCode::CPUI_INT_NOTEQUAL, 0),
        (OpCode::CPUI_INT_NOTEQUAL, 0xFF),
    ] {
        let name = leak(format!("test_sign_{opc:?}_{c:#x}"));
        let build = move |fd: &mut Fd| {
            let x = input(fd, 0);
            let seven = konst(fd, 7);
            let (op, sign) = emit(fd, OpCode::CPUI_INT_SRIGHT, &[x, seven]);
            let other = konst(fd, c);
            let (_, root) = emit(fd, opc, &[sign, other]);
            (op, root)
        };
        add("RuleTestSign", instance(name, &mut RuleTestSign, build));
    }

    for c in [0u64, 1, 0x80, 0xFF] {
        let name = leak(format!("carry_elim_{c:#x}"));
        add(
            "RuleCarryElim",
            instance(
                name,
                &mut RuleCarryElim,
                unary_const(OpCode::CPUI_INT_CARRY, c),
            ),
        );
    }

    add(
        "RuleSub2Add",
        instance("sub2add_variable", &mut RuleSub2Add, |fd| {
            let (x, y) = (input(fd, 0), input(fd, 1));
            emit(fd, OpCode::CPUI_INT_SUB, &[x, y])
        }),
    );
    add(
        "RuleSub2Add",
        instance(
            "sub2add_constant",
            &mut RuleSub2Add,
            unary_const(OpCode::CPUI_INT_SUB, 5),
        ),
    );

    add(
        "Rule2Comp2Mult",
        instance("twocomp2mult", &mut Rule2Comp2Mult, |fd| {
            let x = input(fd, 0);
            emit(fd, OpCode::CPUI_INT_2COMP, &[x])
        }),
    );

    // (V ^ W) ==/!= 0 becomes V ==/!= W; (V ^ c) ==/!= d becomes V ==/!= (c ^ d).
    for cmp in [OpCode::CPUI_INT_EQUAL, OpCode::CPUI_INT_NOTEQUAL] {
        let name = leak(format!("xor_collapse_variable_{cmp:?}"));
        let build = move |fd: &mut Fd| {
            let (x, y) = (input(fd, 0), input(fd, 1));
            let (_, xored) = emit(fd, OpCode::CPUI_INT_XOR, &[x, y]);
            let zero = konst(fd, 0);
            emit(fd, cmp, &[xored, zero])
        };
        add(
            "RuleXorCollapse",
            instance(name, &mut RuleXorCollapse, build),
        );
        let name = leak(format!("xor_collapse_constant_{cmp:?}"));
        let build = move |fd: &mut Fd| {
            let x = input(fd, 0);
            let mask = konst(fd, 0x5A);
            let (_, xored) = emit(fd, OpCode::CPUI_INT_XOR, &[x, mask]);
            let want = konst(fd, 0x33);
            emit(fd, cmp, &[xored, want])
        };
        add(
            "RuleXorCollapse",
            instance(name, &mut RuleXorCollapse, build),
        );
    }

    // ((V + c) + d) and ((V * c) * d) fold the constants, including across a wrap.
    for (opc, c, d) in [
        (OpCode::CPUI_INT_ADD, 3, 5),
        (OpCode::CPUI_INT_ADD, 0xF0, 0x20),
        (OpCode::CPUI_INT_MULT, 3, 5),
        (OpCode::CPUI_INT_MULT, 0x40, 3),
    ] {
        let name = leak(format!("add_mult_collapse_{opc:?}_{c:#x}_{d:#x}"));
        let build = move |fd: &mut Fd| {
            let x = input(fd, 0);
            let c = konst(fd, c);
            let (_, inner) = emit(fd, opc, &[x, c]);
            let d = konst(fd, d);
            emit(fd, opc, &[inner, d])
        };
        add(
            "RuleAddMultCollapse",
            instance(name, &mut RuleAddMultCollapse, build),
        );
    }

    // sborrow(a, b) compared with the sign of a - b is a signed compare of a with b.
    for cmp in [OpCode::CPUI_INT_NOTEQUAL, OpCode::CPUI_INT_EQUAL] {
        for zero_first in [false, true] {
            let name = leak(format!("sborrow_{cmp:?}_zero_first_{zero_first}"));
            let build = move |fd: &mut Fd| {
                let (a, b) = (input(fd, 0), input(fd, 1));
                // The lifted form of a - b: a + b * -1.
                let minus_one = konst(fd, 0xFF);
                let (_, negated) = emit(fd, OpCode::CPUI_INT_MULT, &[b, minus_one]);
                let (_, diff) = emit(fd, OpCode::CPUI_INT_ADD, &[a, negated]);
                let zero = konst(fd, 0);
                let sign_ins = if zero_first {
                    [zero, diff]
                } else {
                    [diff, zero]
                };
                let (_, sign) = emit(fd, OpCode::CPUI_INT_SLESS, &sign_ins);
                let (op, borrow) = emit(fd, OpCode::CPUI_INT_SBORROW, &[a, b]);
                let (_, root) = emit(fd, cmp, &[borrow, sign]);
                (op, root)
            };
            add("RuleSborrow", instance(name, &mut RuleSborrow, build));
        }
    }
    add(
        "RuleSborrow",
        instance(
            "sborrow_zero",
            &mut RuleSborrow,
            unary_const(OpCode::CPUI_INT_SBORROW, 0),
        ),
    );

    // scarry(a, c) compared with the sign of a + c is a signed compare of a with -c.
    for cmp in [OpCode::CPUI_INT_NOTEQUAL, OpCode::CPUI_INT_EQUAL] {
        for c in [1u64, 0x7F, 0x80, 0xFF] {
            let name = leak(format!("scarry_{cmp:?}_{c:#x}"));
            let build = move |fd: &mut Fd| {
                let a = input(fd, 0);
                let c = konst(fd, c);
                let (_, sum) = emit(fd, OpCode::CPUI_INT_ADD, &[a, c]);
                let zero = konst(fd, 0);
                let (_, sign) = emit(fd, OpCode::CPUI_INT_SLESS, &[sum, zero]);
                let (op, carry) = emit(fd, OpCode::CPUI_INT_SCARRY, &[a, c]);
                let (_, root) = emit(fd, cmp, &[carry, sign]);
                (op, root)
            };
            add("RuleScarry", instance(name, &mut RuleScarry, build));
        }
    }
    add(
        "RuleScarry",
        instance(
            "scarry_zero",
            &mut RuleScarry,
            unary_const(OpCode::CPUI_INT_SCARRY, 0),
        ),
    );

    // A boolean compared with 0 or 1 is the boolean or its negation.
    for (cmp, c) in [
        (OpCode::CPUI_INT_EQUAL, 0),
        (OpCode::CPUI_INT_NOTEQUAL, 0),
        (OpCode::CPUI_INT_EQUAL, 1),
        (OpCode::CPUI_INT_NOTEQUAL, 1),
    ] {
        let name = leak(format!("boolean_negate_{cmp:?}_{c}"));
        let build = move |fd: &mut Fd| {
            let (u, v) = (input(fd, 0), input(fd, 1));
            let (_, flag) = emit(fd, OpCode::CPUI_INT_SLESS, &[u, v]);
            let c = konst(fd, c);
            emit(fd, cmp, &[flag, c])
        };
        add(
            "RuleBooleanNegate",
            instance(name, &mut RuleBooleanNegate, build),
        );
    }

    // Every modelled opcode folded over a grid of constants.
    let grid = [
        (0u64, 0u64),
        (1, 0xFF),
        (0x80, 1),
        (0x7F, 0x80),
        (200, 9),
        (3, 7),
        (0xFF, 0xFF),
    ];
    let binary = [
        OpCode::CPUI_INT_ADD,
        OpCode::CPUI_INT_SUB,
        OpCode::CPUI_INT_MULT,
        OpCode::CPUI_INT_AND,
        OpCode::CPUI_INT_OR,
        OpCode::CPUI_INT_XOR,
        OpCode::CPUI_INT_LEFT,
        OpCode::CPUI_INT_RIGHT,
        OpCode::CPUI_INT_SRIGHT,
        OpCode::CPUI_INT_EQUAL,
        OpCode::CPUI_INT_NOTEQUAL,
        OpCode::CPUI_INT_LESS,
        OpCode::CPUI_INT_SLESS,
        OpCode::CPUI_INT_LESSEQUAL,
        OpCode::CPUI_INT_SLESSEQUAL,
        OpCode::CPUI_INT_CARRY,
        OpCode::CPUI_INT_SCARRY,
        OpCode::CPUI_INT_SBORROW,
    ];
    for opc in binary {
        for (a, b) in grid {
            let name = leak(format!("collapse_{opc:?}_{a:#x}_{b:#x}"));
            let build = move |fd: &mut Fd| {
                let (a, b) = (konst(fd, a), konst(fd, b));
                emit(fd, opc, &[a, b])
            };
            add(
                "RuleCollapseConstants",
                instance(name, &mut RuleCollapseConstants, build),
            );
        }
    }
    for opc in [OpCode::CPUI_INT_2COMP, OpCode::CPUI_INT_NEGATE] {
        for (a, _) in grid {
            let name = leak(format!("collapse_{opc:?}_{a:#x}"));
            let build = move |fd: &mut Fd| {
                let a = konst(fd, a);
                emit(fd, opc, &[a])
            };
            add(
                "RuleCollapseConstants",
                instance(name, &mut RuleCollapseConstants, build),
            );
        }
    }
    out
}

/// Instances the bridge finds unsound. Empty means every modelled rule verified.
const KNOWN_UNSOUND: &[&str] = &[];

#[test]
fn rule_pool_bridge_fail_list() {
    let pool = pool();
    let equations: Vec<EquivRule> = pool.into_iter().map(|(_, eq)| eq).collect();
    let results = fail_list(&equations, WIDTH..=WIDTH, BUDGET);
    let failed: Vec<&str> = results
        .iter()
        .filter(|(_, outcome)| !matches!(outcome, Outcome::Verified { .. }))
        .map(|(name, _)| *name)
        .collect();
    let detail: Vec<String> = results
        .iter()
        .filter(|(_, outcome)| !matches!(outcome, Outcome::Verified { .. }))
        .map(|(name, outcome)| format!("{name}: {outcome:?}"))
        .collect();
    assert_eq!(failed, KNOWN_UNSOUND, "fail list:\n{}", detail.join("\n"));
}

#[test]
fn every_modelled_rule_has_an_instance() {
    let pool = pool();
    for rule in MODELLED {
        assert!(
            pool.iter().any(|(owner, _)| owner == rule),
            "{rule} is listed as modelled but has no instance"
        );
    }
    for (owner, _) in &pool {
        assert!(
            MODELLED.contains(owner),
            "{owner} has an instance but is not listed"
        );
    }
}

#[test]
fn a_new_rule_in_the_pool_must_choose_modelled_or_not() {
    assert_eq!(
        MODELLED.len() + UNMODELLED.len(),
        specs().len(),
        "ruleaction_3 registers a rule the bridge neither models nor excuses"
    );
}

#[test]
fn the_bridge_reads_the_rewritten_ops_not_a_stored_model() {
    // x - y becomes x + (y * -1): the lowered after-tree has exactly that shape.
    let mut fd = build_fd();
    let (x, y) = (input(&mut fd, 0), input(&mut fd, 1));
    let (op, root) = emit(&mut fd, OpCode::CPUI_INT_SUB, &[x, y]);
    let mut lowering = Lowering::default();
    let before = lowering.varnode(&fd, root);
    assert_eq!(before, bin(BinOp::Sub, Expr::Var(0), Expr::Var(1)));
    assert_eq!(RuleSub2Add.apply_op(op, &mut fd), 1);
    let after = lowering.varnode(&fd, root);
    assert_eq!(
        after,
        bin(
            BinOp::Add,
            Expr::Var(0),
            bin(BinOp::Mul, Expr::Var(1), k(0xFF))
        )
    );
}

/// A shift rule that forgets the zero: every shift by a constant becomes a copy of the input.
struct DropsTheZero;

impl Rule for DropsTheZero {
    fn clone_rule(&self, _grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        Some(Box::new(DropsTheZero))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        data.op_remove_input(op, 1);
        set_opcode(data, op, OpCode::CPUI_COPY);
        1
    }
}

#[test]
fn a_rule_that_drops_the_zero_is_refuted() {
    // x << 8 is 0 for every x, but the broken rule leaves x. At width 8 the first
    // disagreeing assignment is x = 1.
    let wrong = instance(
        "shift_by_width_left_alone",
        &mut DropsTheZero,
        unary_const(OpCode::CPUI_INT_LEFT, 8),
    );
    assert_eq!(
        verify_rule(&wrong, WIDTH..=WIDTH, BUDGET),
        Outcome::Refuted(Counterexample {
            width: WIDTH,
            vars: vec![1],
            lhs: 0,
            rhs: 1,
        })
    );
    // The real rule on the same instance verifies.
    let right = instance(
        "shift_by_width_to_zero",
        &mut RuleTrivialShift,
        unary_const(OpCode::CPUI_INT_LEFT, 8),
    );
    assert_eq!(
        verify_rule(&right, WIDTH..=WIDTH, BUDGET),
        Outcome::Verified { cases: 256 }
    );
}
