//! Sever the conditional branches that sparse conditional constant propagation
//! proves constant (option `sccp`, default off).
//!
//! The solver in `unlace_bandb_base::sccp` runs over a plain graph. This action
//! lowers the function into that graph. An arithmetic, copy or phi output becomes
//! an operation the solver evaluates on unsigned values of its width; every other
//! output (a LOAD, a call result, a function input) is `External` and never
//! constant. A CBRANCH becomes a branch on its condition, a block with one
//! successor a goto, and a block with none an exit. A block with a switch (three
//! or more successors, or two without a CBRANCH) makes the whole function
//! unlowerable, so the action leaves that function alone.
//!
//! The dead edges of reachable blocks are then severed with
//! `Funcdata::remove_branch`, the repair `ActionDeterminedBranch` uses for a
//! constant condition. `ActionUnreachable` removes the blocks that lose their
//! last in-edge. Like `opaquepredicate`, the action stands down during
//! jump-table recovery, whose copy of the function lacks the edges back from the
//! table's targets.

use std::collections::BTreeMap;

use unlace_bandb_base::sccp::{SccpDef, SccpGraph, SccpTerm, SccpValue, solve_sccp};
use unlace_base::address::calc_mask;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::context::{BlockId, OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// Value evaluations the solver may make before the action gives up on a function.
const WORK_LIMIT: u64 = 1 << 20;

type Eval = fn(&[u64]) -> u64;

/// Input count of the ops the solver evaluates.
fn arity(code: OpCode) -> Option<int4> {
    match code {
        OpCode::CPUI_INT_2COMP | OpCode::CPUI_INT_NEGATE => Some(1),
        OpCode::CPUI_INT_ADD
        | OpCode::CPUI_INT_SUB
        | OpCode::CPUI_INT_MULT
        | OpCode::CPUI_INT_AND
        | OpCode::CPUI_INT_OR
        | OpCode::CPUI_INT_XOR
        | OpCode::CPUI_INT_LEFT
        | OpCode::CPUI_INT_RIGHT
        | OpCode::CPUI_INT_EQUAL
        | OpCode::CPUI_INT_NOTEQUAL
        | OpCode::CPUI_INT_LESS
        | OpCode::CPUI_INT_LESSEQUAL => Some(2),
        _ => None,
    }
}

/// The unsigned evaluation of an op. The solver wraps the result to the output
/// width. Signed comparisons and signed shifts are not evaluated here.
fn eval_for(code: OpCode) -> Option<Eval> {
    let eval: Eval = match code {
        OpCode::CPUI_INT_2COMP => |a: &[u64]| a[0].wrapping_neg(),
        OpCode::CPUI_INT_NEGATE => |a: &[u64]| !a[0],
        OpCode::CPUI_INT_ADD => |a: &[u64]| a[0].wrapping_add(a[1]),
        OpCode::CPUI_INT_SUB => |a: &[u64]| a[0].wrapping_sub(a[1]),
        OpCode::CPUI_INT_MULT => |a: &[u64]| a[0].wrapping_mul(a[1]),
        OpCode::CPUI_INT_AND => |a: &[u64]| a[0] & a[1],
        OpCode::CPUI_INT_OR => |a: &[u64]| a[0] | a[1],
        OpCode::CPUI_INT_XOR => |a: &[u64]| a[0] ^ a[1],
        OpCode::CPUI_INT_LEFT => |a: &[u64]| {
            u32::try_from(a[1])
                .ok()
                .and_then(|s| a[0].checked_shl(s))
                .unwrap_or(0)
        },
        OpCode::CPUI_INT_RIGHT => |a: &[u64]| {
            u32::try_from(a[1])
                .ok()
                .and_then(|s| a[0].checked_shr(s))
                .unwrap_or(0)
        },
        OpCode::CPUI_INT_EQUAL => |a: &[u64]| u64::from(a[0] == a[1]),
        OpCode::CPUI_INT_NOTEQUAL => |a: &[u64]| u64::from(a[0] != a[1]),
        OpCode::CPUI_INT_LESS => |a: &[u64]| u64::from(a[0] < a[1]),
        OpCode::CPUI_INT_LESSEQUAL => |a: &[u64]| u64::from(a[0] <= a[1]),
        _ => return None,
    };
    Some(eval)
}

/// The function lowered to the solver's graph. `index` maps a basic block to its
/// graph id, and `ids` maps a varnode to its value.
struct Lower<'a> {
    data: &'a Funcdata,
    index: BTreeMap<BlockId, usize>,
    values: Vec<SccpValue>,
    ids: BTreeMap<VarnodeId, usize>,
}

impl Lower<'_> {
    /// The value an op reads. A varnode that no op defines is a constant, or an
    /// input the solver cannot see through.
    fn input(&mut self, vn: VarnodeId) -> Option<usize> {
        if let Some(&id) = self.ids.get(&vn) {
            return Some(id);
        }
        let data = self.data;
        let v = data.vbank().get(vn)?;
        let def = if v.is_constant() {
            SccpDef::Const(v.get_offset() & calc_mask(v.get_size()))
        } else {
            SccpDef::External
        };
        self.values.push(SccpValue { block: 0, def });
        let id = self.values.len() - 1;
        self.ids.insert(vn, id);
        Some(id)
    }

    fn index_of(&self, bb: BlockId) -> Option<usize> {
        self.index.get(&bb).copied()
    }

    /// The solver definition of the op that defines an output.
    fn def_of(&mut self, op: OpId) -> Option<SccpDef> {
        let data = self.data;
        let o = data.obank().get(op)?;
        let out = o.get_out()?;
        let mask = calc_mask(data.vbank().get(out)?.get_size());
        let code = o.code();
        let n = o.num_input();
        match code {
            OpCode::CPUI_COPY | OpCode::CPUI_INT_ZEXT if n == 1 => {
                Some(SccpDef::Copy(self.input(o.get_in(0)?)?))
            }
            OpCode::CPUI_MULTIEQUAL => {
                let flow = data.bblocks_ref().block(o.get_parent()?);
                if flow.size_in() != n {
                    return None;
                }
                let mut ins = Vec::with_capacity(n as usize);
                for slot in 0..n {
                    let pred = self.index_of(flow.get_in(slot))?;
                    ins.push((pred, self.input(o.get_in(slot)?)?));
                }
                Some(SccpDef::Phi(ins))
            }
            _ => {
                let (Some(want), Some(eval)) = (arity(code), eval_for(code)) else {
                    return Some(SccpDef::External);
                };
                if n != want {
                    return Some(SccpDef::External);
                }
                let mut inputs = Vec::with_capacity(want as usize);
                for slot in 0..want {
                    inputs.push(self.input(o.get_in(slot)?)?);
                }
                Some(SccpDef::Op { inputs, eval, mask })
            }
        }
    }

    /// How a block leaves. Its CBRANCH, if any, must be the last op.
    fn term_of(&mut self, bb: BlockId) -> Option<SccpTerm> {
        let data = self.data;
        let flow = data.bblocks_ref().block(bb);
        let last = data.bb_op_tail(bb).and_then(|op| data.obank().get(op));
        if last.is_some_and(|o| o.code() == OpCode::CPUI_CBRANCH) {
            let o = last?;
            if flow.size_out() != 2 || o.num_input() != 2 {
                return None;
            }
            let cond = self.input(o.get_in(1)?)?;
            let out0 = self.index_of(flow.get_out(0))?;
            let out1 = self.index_of(flow.get_out(1))?;
            if out0 == out1 {
                return Some(SccpTerm::Goto(out0));
            }
            // Out 0 is the edge a true condition kills and out 1 the one it takes,
            // and a boolean flip swaps them. This matches `ActionDeterminedBranch`.
            let (taken, fallthru) = if o.is_boolean_flip() {
                (out0, out1)
            } else {
                (out1, out0)
            };
            return Some(SccpTerm::Branch {
                cond,
                taken,
                fallthru,
            });
        }
        match flow.size_out() {
            0 => Some(SccpTerm::Exit),
            1 => Some(SccpTerm::Goto(self.index_of(flow.get_out(0))?)),
            _ => None,
        }
    }
}

/// Lower a function to the solver graph. Graph block 0 is the entry, and the
/// returned blocks map each graph id back to its basic block.
fn lower(data: &Funcdata) -> Option<(SccpGraph, Vec<BlockId>)> {
    let entry = data
        .bblocks_ref()
        .get_start_block(data.bblocks_root_pub())
        .ok()?;
    let mut blocks = vec![entry];
    for i in 0..data.bblocks_get_size() {
        let bb = data.bblocks_get_block(i);
        if bb != entry {
            blocks.push(bb);
        }
    }
    let index: BTreeMap<BlockId, usize> =
        blocks.iter().enumerate().map(|(i, &bb)| (bb, i)).collect();
    let mut low = Lower {
        data,
        index,
        values: Vec::new(),
        ids: BTreeMap::new(),
    };
    // Every defined output gets its id before any definition is lowered, so a
    // phi or a use can name a value that is defined later in the block order.
    let mut defs = Vec::new();
    for (bi, &bb) in blocks.iter().enumerate() {
        for op in data.bb_ops(bb) {
            let Some(out) = data.obank().get(op)?.get_out() else {
                continue;
            };
            if low.ids.contains_key(&out) {
                return None;
            }
            low.values.push(SccpValue {
                block: bi,
                def: SccpDef::External,
            });
            let vi = low.values.len() - 1;
            low.ids.insert(out, vi);
            defs.push((vi, op));
        }
    }
    for (vi, op) in defs {
        let def = low.def_of(op).or_else(|| {
            eprintln!("SCCP fail def {:?}", data.obank().get(op).map(|o| o.code()));
            None
        })?;
        low.values[vi].def = def;
    }
    let mut terms = Vec::with_capacity(blocks.len());
    for &bb in &blocks {
        terms.push(low.term_of(bb).or_else(|| {
            eprintln!(
                "SCCP fail term {:?}",
                data.bb_op_tail(bb)
                    .and_then(|op| data.obank().get(op))
                    .map(|o| (o.code(), o.num_input()))
            );
            None
        })?);
    }
    Some((
        SccpGraph {
            values: low.values,
            terms,
        },
        blocks,
    ))
}

/// Sever the branches that sparse conditional constant propagation proves
/// constant (option `sccp`).
pub struct ActionSccpFold {
    base: ActionBase,
}

impl ActionSccpFold {
    pub fn boxed(g: impl Into<String>) -> Box<dyn Action> {
        Box::new(ActionSccpFold {
            base: ActionBase::new(0, "sccpfold", g),
        })
    }
}

impl Action for ActionSccpFold {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Action>> {
        if !grouplist.contains(self.get_group()) {
            return None;
        }
        Some(Box::new(ActionSccpFold {
            base: self.base.clone(),
        }))
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        let on = data
            .get_arch()
            .unlace_options
            .get::<crate::coreoptions::Sccp>()
            .0;
        if !on || data.is_jumptable_recovery_on() {
            return 0;
        }
        let Some((graph, blocks)) = lower(data) else {
            eprintln!("SCCP lower-none");
            return 0;
        };
        let Ok(solution) = solve_sccp(&graph, WORK_LIMIT) else {
            eprintln!("SCCP solve-err");
            return 0;
        };
        let dead = solution.dead_edges(&graph);
        eprintln!("SCCP ok blocks={} dead={}", blocks.len(), dead.len());
        let fname = data.get_name().to_string();
        for (from, to) in dead {
            let lat = match graph.terms[from] {
                unlace_bandb_base::sccp::SccpTerm::Branch { cond, .. } => solution.values[cond],
                _ => unlace_bandb_base::sccp::SccpLat::Top,
            };
            eprintln!(
                "SCCP edge fn={} from={} to={} cond={:?}",
                fname, from, to, lat
            );
            let (bb, target) = (blocks[from], blocks[to]);
            let slot = {
                let flow = data.bblocks_ref().block(bb);
                (0..flow.size_out()).find(|&j| flow.get_out(j) == target)
            };
            let Some(num) = slot else {
                continue;
            };
            if data.remove_branch(bb, num).is_ok() {
                self.base.count += 1;
            }
        }
        0
    }
}
