//! (unlace `minmax`) Branch-free min and max written as arithmetic become
//! `min(a, b)` and `max(a, b)`.
//!
//! A compiler lowers `a < b ? a : b` without a branch to the sign of the
//! difference `d = a - b`. `s = d >> (W - 1)` is arithmetic, all ones when `d`
//! is negative and zero otherwise, so:
//!
//! * `min(a, b) = b + (d & s)`, an `INT_ADD` of `b` and `d & s`;
//! * `max(a, b) = a - (d & s)`, an `INT_SUB` of `a` and `d & s`.
//!
//! The rule rewrites that op in place into `CALLOTHER(BUILTIN_MIN, a, b)` or
//! `CALLOTHER(BUILTIN_MAX, a, b)`, so every reader of its output keeps its
//! value. The sign of `d` decides the choice, which equals the signed min or max
//! only when `a - b` does not overflow; the rule is therefore behind `option
//! minmax`, off by default.

use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule};
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::userop::{BUILTIN_MAX, BUILTIN_MIN};

crate::unlace_flag!(
    /// (unlace `minmax`) Fold a branch-free min or max written as arithmetic on
    /// the sign of a difference into `min(a, b)` / `max(a, b)` (see [`crate::minmax`]).
    MinMax,
    "minmax",
    "Branch-free min and max",
    unset: false,
    shipped: false
);

/// `(l, r)` when `vn` is defined by a two-input `code` op.
fn def_binary(data: &Funcdata, vn: VarnodeId, code: OpCode) -> Option<(VarnodeId, VarnodeId)> {
    let def = data.vbank().get(vn)?.get_def()?;
    let o = data.obank().get(def)?;
    if o.code() != code || o.num_input() != 2 {
        return None;
    }
    Some((o.get_in(0)?, o.get_in(1)?))
}

/// `(a, b)` when `vn` is `a - b`: an `INT_SUB`, or the canonical form the
/// decompiler keeps for it, `a + b * -1` (an `INT_ADD` of `a` and an
/// `INT_MULT` by all ones).
fn difference(data: &Funcdata, vn: VarnodeId) -> Option<(VarnodeId, VarnodeId)> {
    if let Some(pair) = def_binary(data, vn, OpCode::CPUI_INT_SUB) {
        return Some(pair);
    }
    let (x, m) = def_binary(data, vn, OpCode::CPUI_INT_ADD)?;
    for (a, mv) in [(x, m), (m, x)] {
        if let Some((y, k)) = def_binary(data, mv, OpCode::CPUI_INT_MULT) {
            for (b, c) in [(y, k), (k, y)] {
                if is_all_ones(data, c) {
                    return Some((a, b));
                }
            }
        }
    }
    None
}

/// Is `v` a constant whose every bit is set at its own size (`-1`)?
fn is_all_ones(data: &Funcdata, v: VarnodeId) -> bool {
    let Some(c) = data.vbank().get(v) else {
        return false;
    };
    c.is_constant() && all_ones(c.get_offset(), c.get_size())
}

/// Is a `size`-byte constant of offset `value` -1? A constant's offset holds 64
/// bits, so one wider than that is never all ones.
fn all_ones(value: u64, size: int4) -> bool {
    let bits = 8 * size as u64;
    let mask = match bits {
        64 => u64::MAX,
        1..64 => (1u64 << bits) - 1,
        _ => return false,
    };
    value & mask == mask
}

/// Is `s` the sign of `a - b` smeared over the word, `INT_SRIGHT(d, W - 1)` with
/// `d = a - b`? `d` may be a different `INT_SUB` op on the same operands: the
/// decompiler keeps the two subtractions of `a - b >> W-1 & a - b` apart.
fn is_sign_smear(data: &Funcdata, s: VarnodeId, a: VarnodeId, b: VarnodeId) -> bool {
    let Some((src, amount)) = def_binary(data, s, OpCode::CPUI_INT_SRIGHT) else {
        return false;
    };
    let Some(size) = data.vbank().get(src).map(|v| v.get_size()) else {
        return false;
    };
    difference(data, src) == Some((a, b))
        && size > 0
        && data
            .vbank()
            .get(amount)
            .is_some_and(|c| c.is_constant() && c.get_offset() == 8 * size as u64 - 1)
}

/// `(a, b)` when `and` is `d & s` for `d = a - b` and `s` the sign of `d`.
fn masked_difference(data: &Funcdata, and: VarnodeId) -> Option<(VarnodeId, VarnodeId)> {
    let (l, r) = def_binary(data, and, OpCode::CPUI_INT_AND)?;
    [(l, r), (r, l)].into_iter().find_map(|(d, s)| {
        let (a, b) = difference(data, d)?;
        is_sign_smear(data, s, a, b).then_some((a, b))
    })
}

/// `(a, b)` when `m` is `-(d & s)` as `INT_MULT(d & s, -1)`: the negated term
/// of `a + -(d & s)`, the decompiler's form of `a - (d & s)`.
fn negated_masked_difference(data: &Funcdata, m: VarnodeId) -> Option<(VarnodeId, VarnodeId)> {
    let (x, k) = def_binary(data, m, OpCode::CPUI_INT_MULT)?;
    for (and, c) in [(x, k), (k, x)] {
        if is_all_ones(data, c) {
            if let Some(pair) = masked_difference(data, and) {
                return Some(pair);
            }
        }
    }
    None
}

/// The builtin id and `(a, b)` operands when `op` is the min or max arithmetic.
fn minmax_call(data: &Funcdata, op: OpId) -> Option<(uintb, (VarnodeId, VarnodeId))> {
    let o = data.obank().get(op)?;
    let (lhs, rhs) = (o.get_in(0)?, o.get_in(1)?);
    match o.code() {
        OpCode::CPUI_INT_ADD => {
            let min = [(lhs, rhs), (rhs, lhs)].into_iter().find_map(|(b, and)| {
                let (a, sub) = masked_difference(data, and)?;
                (sub == b).then_some((BUILTIN_MIN as uintb, (a, b)))
            });
            min.or_else(|| {
                [(lhs, rhs), (rhs, lhs)].into_iter().find_map(|(a, neg)| {
                    let (a2, b) = negated_masked_difference(data, neg)?;
                    (a2 == a).then_some((BUILTIN_MAX as uintb, (a, b)))
                })
            })
        }
        OpCode::CPUI_INT_SUB => {
            let (a, b) = masked_difference(data, rhs)?;
            (a == lhs).then_some((BUILTIN_MAX as uintb, (a, b)))
        }
        _ => None,
    }
}

/// `INT_ADD` and `INT_SUB` of a sign-selected difference become `min` / `max`.
pub struct RuleMinMax {
    group: String,
}

impl RuleMinMax {
    pub fn new(group: &str) -> RuleMinMax {
        RuleMinMax {
            group: group.to_string(),
        }
    }
}

impl Rule for RuleMinMax {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_INT_ADD, OpCode::CPUI_INT_SUB]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        grouplist
            .contains(&self.group)
            .then(|| Box::new(RuleMinMax::new(&self.group)) as Box<dyn Rule>)
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        if !data.get_arch().unlace_options.get::<MinMax>().0 {
            return 0;
        }
        let Some((builtin, (a, b))) = minmax_call(data, op) else {
            return 0;
        };
        let id = data.new_constant(4, builtin);
        if data.op_set_all_input(op, &[id, a, b]).is_err() {
            return 0;
        }
        data.op_set_opcode(op, crate::typeop::type_op_for(OpCode::CPUI_CALLOTHER));
        1
    }
}

#[cfg(test)]
mod tests {
    use super::all_ones;

    #[test]
    fn only_a_constant_of_at_most_eight_bytes_is_minus_one() {
        assert!(all_ones(u64::MAX, 8));
        assert!(all_ones(0xffff_ffff, 4));
        assert!(!all_ones(0xffff, 4));
        assert!(!all_ones(u64::MAX, 16), "2^64 - 1 at 128 bits");
    }
}
