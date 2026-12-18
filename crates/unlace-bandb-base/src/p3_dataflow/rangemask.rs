//! (unlace `rangemask`) A mask or a truncate-and-extend that cannot change a
//! value, given the value's range, becomes a copy of the value.
//!
//! [`RuleRangeMask`] asks [`crate::valrange::ValueRanges`] for the range of
//! `x` where the op reads it and rewrites
//!
//! * `x & M` to `x` when every value in the range has no bit outside `M`
//!   (the non-zero-mask rule `RuleAndMask` sees only the bits `x` may have from
//!   its own definition; the range also knows the branches that control the
//!   block, joins, and loop counters);
//! * `ZEXT(SUB(x, 0))` to `x` when the range lies below `2^(8 * piece)` and the
//!   extension is as wide as `x`;
//! * `SEXT(SUB(x, 0))` to `x` when the signed range fits the piece's signed
//!   range and the extension is as wide as `x`.
//!
//! These print as `x & 0xff`, `(uint)(byte)x` and `(int)(char)x` around a
//! value that never needed them. In action group `unreachable`, and waiting for
//! every jump table to be labelled, like `rangebranch`.

use unlace_base::address::calc_mask;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule};
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::valrange::{ValueRanges, possible_bits, sbounds, ubounds};

pub struct RuleRangeMask {
    group: String,
}

impl RuleRangeMask {
    pub fn new(group: &str) -> RuleRangeMask {
        RuleRangeMask {
            group: group.to_string(),
        }
    }
}

fn size(data: &Funcdata, vn: VarnodeId) -> int4 {
    data.vbank().get(vn).map_or(0, |v| v.get_size())
}

fn is_const(data: &Funcdata, vn: VarnodeId) -> bool {
    data.vbank().get(vn).is_some_and(|v| v.is_constant())
}

/// The value `op` passes through unchanged, when its range proves it does.
pub fn redundant(data: &Funcdata, op: OpId) -> Option<VarnodeId> {
    let o = data.obank().get(op)?;
    let out = o.get_out()?;
    let bytes = size(data, out);
    if !(1..=8).contains(&bytes) || !crate::valrange::switches_labelled(data) {
        return None;
    }
    match o.code() {
        OpCode::CPUI_INT_AND if o.num_input() == 2 => {
            let (x, m) = (o.get_in(0)?, o.get_in(1)?);
            if is_const(data, x) || !is_const(data, m) {
                return None;
            }
            let mask = data.vbank().get(m)?.get_offset() & calc_mask(bytes);
            let r = ValueRanges::new(data).range_at_op(x, op)?;
            (possible_bits(&r) & !mask == 0).then_some(x)
        }
        OpCode::CPUI_INT_ZEXT | OpCode::CPUI_INT_SEXT => {
            let piece = o.get_in(0)?;
            let sub = data.vbank().get(piece)?.get_def()?;
            let s = data.obank().get(sub)?;
            if s.code() != OpCode::CPUI_SUBPIECE {
                return None;
            }
            let (x, at) = (s.get_in(0)?, s.get_in(1)?);
            if data.vbank().get(at)?.get_offset() != 0
                || size(data, x) != bytes
                || is_const(data, x)
            {
                return None;
            }
            let bits = 8 * size(data, piece) as u32;
            let r = ValueRanges::new(data).range_at_op(x, op)?;
            let fits = if o.code() == OpCode::CPUI_INT_ZEXT {
                ubounds(&r).is_some_and(|(_, hi)| hi >> bits == 0)
            } else {
                let half = 1i64 << (bits - 1);
                sbounds(&r).is_some_and(|(lo, hi)| lo >= -half && hi < half)
            };
            fits.then_some(x)
        }
        _ => None,
    }
}

impl Rule for RuleRangeMask {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![
            OpCode::CPUI_INT_AND,
            OpCode::CPUI_INT_ZEXT,
            OpCode::CPUI_INT_SEXT,
        ]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        grouplist
            .contains(&self.group)
            .then(|| Box::new(RuleRangeMask::new(&self.group)) as Box<dyn Rule>)
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        if !data.get_arch().unlace_options.get::<RangeMask>().0 {
            return 0;
        }
        let Some(x) = redundant(data, op) else {
            return 0;
        };
        let n = data.obank().get(op).map_or(0, |o| o.num_input());
        for slot in (1..n).rev() {
            data.op_remove_input(op, slot);
        }
        if data.op_set_input(op, x, 0).is_err() {
            return 0;
        }
        data.op_set_opcode(op, crate::typeop::type_op_for(OpCode::CPUI_COPY));
        1
    }
}

crate::unlace_flag!(
    /// (unlace `rangemask`) Drop a mask or truncate-and-extend a value's range
    /// makes redundant.
    RangeMask,
    "rangemask",
    "range-redundant masks and extensions",
    unset: false,
    shipped: false
);

#[cfg(test)]
mod tests;
