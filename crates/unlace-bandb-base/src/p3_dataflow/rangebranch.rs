//! (unlace `rangebranch`) A comparison the value ranges of its inputs decide
//! becomes the constant it always yields.
//!
//! [`RuleRangeBranch`] asks [`crate::valrange::ValueRanges`] for the range of
//! each input of an integer comparison in the comparison's block: the
//! definition range (masks, extensions, arithmetic, joins, and loop-carried
//! values when option `rangeloop` is on) narrowed by every branch fact that
//! controls the block. When the ranges fix the outcome (`x < 20` where every
//! value of `x` is below 10, `i == n` where the two ranges are disjoint), the
//! comparison becomes a `COPY` of `true` or `false`, and
//! `ActionDeterminedBranch` removes a branch on it. `rangefold` folds the
//! subset of these where a dominating branch tested the same varnode against
//! a constant.
//!
//! A comparison that is, through values each read only once, the last reader
//! of a function input is kept: folding it would leave the input unread and
//! prototype recovery would drop a parameter the function has.
//!
//! The rule is in action group `unreachable`, which the reduced jump-table
//! pipeline leaves out, and it waits until `ActionSwitchNorm` has labelled
//! every jump table (`valrange::switches_labelled`): label recovery re-reads
//! the switch's bounds check, which this rule may decide away.

use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule};
use crate::context::OpId;
use crate::funcdata::Funcdata;
use crate::valrange::ValueRanges;

pub struct RuleRangeBranch {
    group: String,
}

impl RuleRangeBranch {
    pub fn new(group: &str) -> RuleRangeBranch {
        RuleRangeBranch {
            group: group.to_string(),
        }
    }
}

/// The most ops a sole-reader walk follows back from a comparison.
const SOLE_READ_DEPTH: usize = 8;

/// Is `op` (through a chain of values each read only by the next) the only
/// reader of a function input? Folding it would leave the input unread, and
/// prototype recovery would drop the parameter.
fn sole_reader_of_input(data: &Funcdata, op: OpId) -> bool {
    let mut work: Vec<(OpId, usize)> = vec![(op, 0)];
    while let Some((cur, depth)) = work.pop() {
        let Some(o) = data.obank().get(cur) else {
            continue;
        };
        for i in 0..o.num_input() {
            let Some(v) = o.get_in(i).and_then(|vn| data.vbank().get(vn)) else {
                continue;
            };
            if v.is_constant() || v.descend_iter().count() != 1 {
                continue;
            }
            if v.is_input() {
                return true;
            }
            if let Some(def) = v.get_def()
                && depth < SOLE_READ_DEPTH
            {
                work.push((def, depth + 1));
            }
        }
    }
    false
}

/// The value comparison `op` always has, when its inputs' ranges fix it.
pub fn decided(data: &Funcdata, op: OpId) -> Option<bool> {
    let o = data.obank().get(op)?;
    if o.num_input() != 2 || o.get_out().is_none() {
        return None;
    }
    let all_const = (0..2).all(|i| {
        o.get_in(i)
            .and_then(|v| data.vbank().get(v))
            .is_some_and(|v| v.is_constant())
    });
    if all_const || !crate::valrange::switches_labelled(data) {
        return None;
    }
    let value = ValueRanges::new(data).decide_compare(op)?;
    (!sole_reader_of_input(data, op)).then_some(value)
}

impl Rule for RuleRangeBranch {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![
            OpCode::CPUI_INT_EQUAL,
            OpCode::CPUI_INT_NOTEQUAL,
            OpCode::CPUI_INT_LESS,
            OpCode::CPUI_INT_LESSEQUAL,
            OpCode::CPUI_INT_SLESS,
            OpCode::CPUI_INT_SLESSEQUAL,
        ]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        grouplist
            .contains(&self.group)
            .then(|| Box::new(RuleRangeBranch::new(&self.group)) as Box<dyn Rule>)
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        if !data.get_arch().unlace_options.get::<RangeBranch>().0 {
            return 0;
        }
        let Some(value) = decided(data, op) else {
            return 0;
        };
        let k = data.new_constant(1, value as uintb);
        data.op_remove_input(op, 1);
        if data.op_set_input(op, k, 0).is_err() {
            return 0;
        }
        data.op_set_opcode(op, crate::typeop::type_op_for(OpCode::CPUI_COPY));
        1
    }
}

crate::unlace_flag!(
    /// (unlace `rangebranch`) Fold a comparison its inputs' value ranges decide.
    RangeBranch,
    "rangebranch",
    "range-decided comparisons",
    unset: false,
    shipped: false
);

#[cfg(test)]
mod tests;
