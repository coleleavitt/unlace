//! P3 unsigned-to-float conversion split over two returns (unlace `u2freturn`,
//! Hex-Rays `U2F`).
//!
//! x86-64 has no unsigned 64-bit to float instruction, so gcc converts `x`
//! with a branch on its sign: a non-negative `x` takes the signed `cvtsi2sd`,
//! a negative one is halved (keeping the low bit), converted and doubled.
//! `RuleInt2FloatCollapse` folds the two conversions into one unsigned
//! conversion when they meet in a MULTIEQUAL, but at `-O2` each arm ends in its
//! own `ret` and there is no join, so unlace prints
//! `if (0 <= (long)x) return (double)(long)x; return (double)x;`.  Hex-Rays'
//! block rule `U2F` (hexx64 `sub_187870`) merges the arms before structuring.
//!
//! [`ActionU2fReturn`] takes a CBRANCH whose two successors each have it as
//! their only predecessor and end in a RETURN.  When one arm holds the signed
//! `FLOAT_INT2FLOAT(x)` and the other the unsigned `FLOAT_INT2FLOAT(ZEXT(x))`
//! of the same size, and the branch sends only non-negative `x` to the signed
//! one (`selectdiv::x_set`), the signed conversion's input becomes `ZEXT(x)`:
//! the two agree for every such `x`.  Then, if the two arms compute equal
//! RETURN inputs from equal values and do nothing else (no call, store or
//! CALLOTHER, no write that leaves the block), the branch condition becomes
//! the constant that selects the unsigned arm and `ActionDeterminedBranch`
//! removes the other edge.

use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode;

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::context::{BlockId, OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::rangeutil::CircleRange;
use crate::selectdiv::{def_of, input, last_op, same, size, source, x_set};

fn ops_of(data: &Funcdata, bl: BlockId) -> Vec<OpId> {
    let mut out = Vec::new();
    if let crate::block::BlockKind::Basic(bd) = data.bblocks_ref().block(bl).kind() {
        let mut cur = bd.op_head;
        while let Some(op) = cur {
            out.push(op);
            cur = data.bb_op_next(op);
        }
    }
    out
}

/// The `(signed, unsigned)` conversions in `(a, b)`: `FLOAT_INT2FLOAT(x)` in
/// one, `FLOAT_INT2FLOAT(ZEXT(x))` of the same size in the other, with the arm
/// of the signed one.
fn conversions(data: &Funcdata, arms: [BlockId; 2]) -> Option<(OpId, OpId, VarnodeId, usize)> {
    let convs = |bl: BlockId| -> Vec<OpId> {
        ops_of(data, bl)
            .into_iter()
            .filter(|&op| {
                data.obank().get(op).map(|o| o.code()) == Some(OpCode::CPUI_FLOAT_INT2FLOAT)
            })
            .collect()
    };
    let found = [convs(arms[0]), convs(arms[1])];
    for s_arm in 0..2 {
        for &s in &found[s_arm] {
            let x = input(data, s, 0)?;
            if def_of(data, x, OpCode::CPUI_INT_ZEXT).is_some() {
                continue;
            }
            for &u in &found[1 - s_arm] {
                let Some(ext) = def_of(data, input(data, u, 0)?, OpCode::CPUI_INT_ZEXT) else {
                    continue;
                };
                let same_out = match (
                    data.obank().get(s).and_then(|o| o.get_out()),
                    data.obank().get(u).and_then(|o| o.get_out()),
                ) {
                    (Some(a), Some(b)) => size(data, a) == size(data, b),
                    _ => false,
                };
                if same_out && same(data, input(data, ext, 0)?, x) {
                    return Some((s, u, x, s_arm));
                }
            }
        }
    }
    None
}

/// Do `a` (computed in `ba`) and `b` (in `bb`) hold the same value: the same
/// varnode, equal constants, or the same pure op over equal values.
fn equal_value(
    data: &Funcdata,
    a: VarnodeId,
    b: VarnodeId,
    blocks: (BlockId, BlockId),
    depth: u32,
) -> bool {
    if a == b {
        return true;
    }
    let (Some(va), Some(vb)) = (data.vbank().get(a), data.vbank().get(b)) else {
        return false;
    };
    if va.get_size() != vb.get_size() {
        return false;
    }
    if va.is_constant() || vb.is_constant() {
        return va.is_constant() && vb.is_constant() && va.get_offset() == vb.get_offset();
    }
    if depth == 0 {
        return false;
    }
    let (Some(da), Some(db)) = (va.get_def(), vb.get_def()) else {
        return false;
    };
    let (Some(oa), Some(ob)) = (data.obank().get(da), data.obank().get(db)) else {
        return false;
    };
    if oa.get_parent() != Some(blocks.0)
        || ob.get_parent() != Some(blocks.1)
        || oa.code() != ob.code()
        || oa.num_input() != ob.num_input()
        || !pure(oa.code())
        || oa.is_call()
    {
        return false;
    }
    (0..oa.num_input()).all(|s| match (oa.get_in(s), ob.get_in(s)) {
        (Some(x), Some(y)) => equal_value(data, x, y, blocks, depth - 1),
        _ => false,
    })
}

fn pure(code: OpCode) -> bool {
    !matches!(
        code,
        OpCode::CPUI_STORE
            | OpCode::CPUI_CALL
            | OpCode::CPUI_CALLIND
            | OpCode::CPUI_CALLOTHER
            | OpCode::CPUI_INDIRECT
            | OpCode::CPUI_MULTIEQUAL
            | OpCode::CPUI_NEW
            | OpCode::CPUI_BRANCH
            | OpCode::CPUI_CBRANCH
            | OpCode::CPUI_BRANCHIND
            | OpCode::CPUI_RETURN
    )
}

/// Does every op of `bl` but its RETURN compute a value read only inside `bl`,
/// without a side effect?
fn local_only(data: &Funcdata, bl: BlockId, ret: OpId) -> bool {
    ops_of(data, bl).into_iter().all(|op| {
        if op == ret {
            return true;
        }
        let Some(o) = data.obank().get(op) else {
            return false;
        };
        if !pure(o.code()) || o.is_call() {
            return false;
        }
        let Some(out) = o.get_out().and_then(|v| data.vbank().get(v)) else {
            return true;
        };
        !out.is_persist()
            && !out.is_addr_tied()
            && out
                .descend_iter()
                .all(|d| data.obank().get(d).and_then(|d| d.get_parent()) == Some(bl))
    })
}

/// Are the two RETURN blocks interchangeable?
fn equivalent_returns(data: &Funcdata, arms: [BlockId; 2]) -> bool {
    let (Some(r0), Some(r1)) = (last_op(data, arms[0]), last_op(data, arms[1])) else {
        return false;
    };
    let (Some(o0), Some(o1)) = (data.obank().get(r0), data.obank().get(r1)) else {
        return false;
    };
    if o0.code() != OpCode::CPUI_RETURN
        || o1.code() != OpCode::CPUI_RETURN
        || o0.num_input() != o1.num_input()
    {
        return false;
    }
    local_only(data, arms[0], r0)
        && local_only(data, arms[1], r1)
        && (0..o0.num_input()).all(|s| match (o0.get_in(s), o1.get_in(s)) {
            (Some(a), Some(b)) => equal_value(data, a, b, (arms[0], arms[1]), 16),
            _ => false,
        })
}

/// Fold every sign-split unsigned conversion that ends in two returns.
#[doc(hidden)]
pub fn u2freturn_apply(data: &mut Funcdata) -> int4 {
    let mut count = 0;
    for i in 0..data.bblocks_get_size() {
        let bl = data.bblocks_get_block(i);
        let Some(branch) = last_op(data, bl) else {
            continue;
        };
        if data.obank().get(branch).map(|o| o.code()) != Some(OpCode::CPUI_CBRANCH)
            || data.bblocks_ref().block(bl).size_out() != 2
        {
            continue;
        }
        let arms = [
            data.bblocks_ref().block(bl).get_out(0),
            data.bblocks_ref().block(bl).get_out(1),
        ];
        if arms[0] == arms[1]
            || arms.iter().any(|&a| {
                let b = data.bblocks_ref().block(a);
                a == bl || b.size_in() != 1 || b.size_out() != 0
            })
        {
            continue;
        }
        let Some(cond) = input(data, branch, 1) else {
            continue;
        };
        if data.vbank().get(cond).is_some_and(|v| v.is_constant()) {
            continue;
        }
        let flip = data.obank().get(branch).unwrap().is_boolean_flip();
        let value_to = |edge: usize| (edge == 1) != flip;
        if let Some((signed, unsigned, x, s_arm)) = conversions(data, arms) {
            let n = size(data, x);
            let nonneg = (1..=8)
                .contains(&n)
                .then(|| CircleRange::new(0, 1 << (n * 8 - 1), n, 1));
            if nonneg.is_some_and(|nn| {
                x_set(data, cond, value_to(s_arm), x).is_some_and(|r| nn.contains(&r))
            }) {
                let ext_size = input(data, unsigned, 0).map_or(0, |v| size(data, v));
                let addr = data.obank().get(signed).unwrap().get_addr().clone();
                let ext = data.new_op(1, addr);
                data.op_set_opcode(ext, crate::typeop::type_op_for(OpCode::CPUI_INT_ZEXT));
                let ext_out = data.new_unique_out(ext_size, ext).expect("u2freturn: zext");
                data.op_set_input(ext, source(data, x), 0)
                    .expect("u2freturn: zext input");
                data.op_insert_before(ext, signed);
                data.op_set_input(signed, ext_out, 0)
                    .expect("u2freturn: conversion input");
                count += 1;
            }
        }
        if unsigned_in_both(data, arms) && equivalent_returns(data, arms) {
            let keep = data.new_constant(1, value_to(0) as uintb);
            data.op_set_input(branch, keep, 1)
                .expect("u2freturn: branch");
            count += 1;
        }
    }
    count
}

/// Does each arm hold an unsigned `FLOAT_INT2FLOAT(ZEXT(_))`?
fn unsigned_in_both(data: &Funcdata, arms: [BlockId; 2]) -> bool {
    arms.iter().all(|&bl| {
        ops_of(data, bl).into_iter().any(|op| {
            data.obank().get(op).map(|o| o.code()) == Some(OpCode::CPUI_FLOAT_INT2FLOAT)
                && input(data, op, 0)
                    .and_then(|v| def_of(data, v, OpCode::CPUI_INT_ZEXT))
                    .is_some()
        })
    })
}

/// Runs [`u2freturn_apply`] when option `u2freturn` is on.  Group `unreachable`
/// with `ActionDeterminedBranch`, which removes the edge it decides.
pub struct ActionU2fReturn {
    base: ActionBase,
}

impl ActionU2fReturn {
    pub fn boxed(g: impl Into<String>) -> Box<dyn Action> {
        Box::new(ActionU2fReturn {
            base: ActionBase::new(0, "u2freturn", g),
        })
    }
}

impl Action for ActionU2fReturn {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Action>> {
        grouplist.contains(self.get_group()).then(|| {
            Box::new(ActionU2fReturn {
                base: self.base.clone(),
            }) as Box<dyn Action>
        })
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        if !data.get_arch().unlace_options.get::<U2fReturn>().0 {
            return 0;
        }
        self.base.count += u2freturn_apply(data);
        0
    }
}

crate::unlace_flag!(
    /// (unlace) Merge an unsigned-to-float conversion that gcc splits on the sign of the value into two returns, Hex-Rays U2F. (option `u2freturn`).
    U2fReturn,
    "u2freturn",
    "split unsigned-to-float return merge",
    unset: false,
    shipped: false
);
