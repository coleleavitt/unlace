//! (unlace `rangeswitch`) A switch case the switch variable's range excludes
//! is removed.
//!
//! Once `ActionSwitchNorm` has normalized a recovered, labelled table, its
//! `BRANCHIND` reads the switch variable and each table entry's label is the
//! value that takes it. [`ActionRangeSwitch`] asks
//! [`crate::valrange::ValueRanges`] for the variable's range in the switch
//! block (an earlier test `if (x < 4)` around a table built for `0..7`, a mask,
//! a join of constants). An out-edge none of whose labels lies in the range is
//! never taken: its entries are pointed at the default edge
//! (`JumpTable::unlace_merge_out_edge`, the `switchguardmerge` primitive), the
//! edge is removed, and the case's code goes with the unreachable blocks.
//! Hex-Rays does the same with `OPT_VALRNG_SWITCH_NCASES`.
//!
//! A table is left alone when it has no default edge, fewer than three
//! out-edges, a switch variable that is not fully consumed, or was hand-built
//! by the lowered-switch recovery; an out-edge with an unlabelled entry is kept.

use unlace_base::address::calc_mask;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::context::BlockId;
use crate::funcdata::Funcdata;
use crate::jumptable::NO_LABEL;
use crate::valrange::ValueRanges;

/// The switch block, an out-edge the range excludes, and the default edge of
/// jump table `i`.
fn dead_case(data: &Funcdata, i: int4) -> Option<(BlockId, int4, int4)> {
    let jt = data.get_jump_table(i);
    if !jt.is_labelled() || jt.unlace_lowered_var().is_some() || jt.is_override() {
        return None;
    }
    let ind = jt.get_indirect_op()?;
    let o = data.obank().get(ind)?;
    if o.code() != OpCode::CPUI_BRANCHIND {
        return None;
    }
    let s = o.get_parent()?;
    let sel = o.get_in(0)?;
    let v = data.vbank().get(sel)?;
    let mask = calc_mask(v.get_size());
    if v.is_constant() || jt.get_switch_var_consume() & mask != mask {
        return None;
    }
    let default = jt.get_default_block();
    let blk = data.bblocks_ref().block(s);
    // Removing one of two out-edges destroys the BRANCHIND and orphans the table.
    if default < 0 || default >= blk.size_out() || blk.size_out() < 3 {
        return None;
    }
    let range = ValueRanges::new(data).range_at(sel, s)?;
    for e in 0..blk.size_out() {
        if e == default {
            continue;
        }
        let indices = jt.unlace_indices_by_block(data, blk.get_out(e)).ok()?;
        if indices.is_empty() {
            continue;
        }
        let dead = indices.iter().all(|&k| {
            let label = jt.get_label_by_index(k);
            label != NO_LABEL && !range.contains_val(label & mask)
        });
        if dead {
            return Some((s, e, default));
        }
    }
    None
}

pub struct ActionRangeSwitch {
    base: ActionBase,
}

impl ActionRangeSwitch {
    pub fn boxed(g: impl Into<String>) -> Box<dyn Action> {
        Box::new(ActionRangeSwitch {
            base: ActionBase::new(0, "rangeswitch", g),
        })
    }
}

impl Action for ActionRangeSwitch {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Action>> {
        grouplist.contains(self.get_group()).then(|| {
            Box::new(ActionRangeSwitch {
                base: self.base.clone(),
            }) as Box<dyn Action>
        })
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        if !data.get_arch().unlace_options.get::<RangeSwitch>().0 {
            return 0;
        }
        for i in 0..data.num_jump_tables() {
            let Some((s, from, into)) = dead_case(data, i) else {
                continue;
            };
            let to = data.bblocks_ref().block(s).get_out(into);
            let placeholder = crate::jumptable::JumpTable::new(data.get_address().clone());
            let mut jt = std::mem::replace(data.get_jump_table_mut(i), placeholder);
            let at = jt
                .get_index_by_block(data, to, 0)
                .ok()
                .map(|k| jt.get_address_by_index(k));
            let Some(at) = at else {
                *data.get_jump_table_mut(i) = jt;
                continue;
            };
            jt.unlace_merge_out_edge(from, into, &at);
            *data.get_jump_table_mut(i) = jt;
            if data.remove_branch(s, from).is_err()
                || data.remove_unreachable_blocks(false, true).is_err()
            {
                return 0;
            }
            data.sblocks_clear();
            self.base.count += 1;
            return 0;
        }
        0
    }
}

crate::unlace_flag!(
    /// (unlace `rangeswitch`) Remove a switch case the switch variable's range excludes.
    RangeSwitch,
    "rangeswitch",
    "range-excluded switch cases",
    unset: false,
    shipped: false
);
