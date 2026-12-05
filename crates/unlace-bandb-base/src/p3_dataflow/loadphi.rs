//! (unlace `loadphi`) A dispatch table read on each path to a shared indirect jump.
//!
//! A computed `goto *tab[i]` in several places is factored by the compiler (gcc
//! at -O0 and -O1) into one shared `jmp rax`: each path loads its own table
//! entry and the dispatch block merges the loaded addresses,
//!
//! ```text
//! A:  rax1 = *(tab + i1 * 8)      B:  rax2 = *(tab + i2 * 8)
//! D:  rax  = MULTIEQUAL(rax1, rax2); BRANCHIND rax
//! ```
//!
//! The merged value is the jump target itself, so the jump-table model sees a
//! switch over code addresses and prints `switch((unsigned long)v1)` with the
//! table's contents as labels, which only names the right cases while the image
//! sits at its link address. [`RuleLoadPhi`] moves the load past the merge:
//! `i = MULTIEQUAL(i1, i2); rax = *(tab + i * 8)`. The jump is then the usual
//! table dispatch over the index (`switchtrim` reads its rows), and the cases are
//! the table's indices.
//!
//! Only a merge block that ends in `BRANCHIND` reading the merged value is
//! rewritten, and only when each input is a `LOAD` that is the last memory
//! operation of its own single-exit predecessor, from the same space at
//! `base + index * size` with the same base and element size, so reading the
//! entry at the head of the merge block reads exactly what the predecessor did.

use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule};
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// Move the table loads of a shared dispatch below their merge.
pub struct RuleLoadPhi {
    group: String,
}

impl RuleLoadPhi {
    pub fn new(group: &str) -> RuleLoadPhi {
        RuleLoadPhi {
            group: group.to_string(),
        }
    }
}

fn trace() -> bool {
    unlace_base::env::var_os("UNLACE_LOADPHI_TRACE").is_some()
}

fn def_of(data: &Funcdata, vn: VarnodeId, code: OpCode) -> Option<OpId> {
    let d = data.vbank().get(vn).filter(|v| v.is_written())?.get_def()?;
    (data.obank().get(d)?.code() == code).then_some(d)
}

fn constant(data: &Funcdata, vn: VarnodeId) -> Option<(i32, u64)> {
    let v = data.vbank().get(vn).filter(|v| v.is_constant())?;
    Some((v.get_size(), v.get_offset()))
}

/// Does the jump at the end of `bl` read `vn` through copies and casts only?
fn jump_reads(data: &Funcdata, bl: crate::context::BlockId, vn: VarnodeId) -> bool {
    let Some(tail) = data.bb_op_tail(bl) else {
        return false;
    };
    let Some(o) = data.obank().get(tail) else {
        return false;
    };
    if o.code() != OpCode::CPUI_BRANCHIND {
        return false;
    }
    let mut cur = o.get_in(0);
    for _ in 0..4 {
        let Some(c) = cur else { return false };
        if c == vn {
            return true;
        }
        let Some(d) = data
            .vbank()
            .get(c)
            .filter(|v| v.is_written())
            .and_then(|v| v.get_def())
            .and_then(|d| data.obank().get(d))
        else {
            return false;
        };
        if !matches!(d.code(), OpCode::CPUI_COPY | OpCode::CPUI_CAST) {
            return false;
        }
        cur = d.get_in(0);
    }
    false
}

/// One input's table read: the load, the address op, base, index, element size.
struct Read {
    load: OpId,
    ptradd: OpId,
    base: VarnodeId,
    index: VarnodeId,
}

fn side_effect(code: OpCode) -> bool {
    matches!(
        code,
        OpCode::CPUI_STORE
            | OpCode::CPUI_CALL
            | OpCode::CPUI_CALLIND
            | OpCode::CPUI_CALLOTHER
            | OpCode::CPUI_INDIRECT
            | OpCode::CPUI_RETURN
            | OpCode::CPUI_BRANCHIND
            | OpCode::CPUI_CBRANCH
    )
}

impl RuleLoadPhi {
    fn read_of(
        data: &Funcdata,
        phi: OpId,
        slot: int4,
        pred: crate::context::BlockId,
    ) -> Option<Read> {
        let why = |msg: &str| {
            if trace() {
                eprintln!("loadphi: input {slot}: {msg}");
            }
        };
        let vn = data.obank().get(phi)?.get_in(slot)?;
        let Some(load) = def_of(data, vn, OpCode::CPUI_LOAD) else {
            why("not defined by a LOAD");
            return None;
        };
        if data.descend_snapshot(vn) != [phi] {
            why("the loaded value has another reader");
            return None;
        }
        let lo = data.obank().get(load)?;
        if lo.get_parent() != Some(pred) {
            why("the LOAD is not in the predecessor block");
            return None;
        }
        let ptr = lo.get_in(1)?;
        // Nothing after the load in its block touches memory or leaves it.
        let ops = data.bb_ops(pred);
        let at = ops.iter().position(|&o| o == load)?;
        if ops[at + 1..]
            .iter()
            .any(|&o| data.obank().get(o).is_none_or(|o| side_effect(o.code())))
        {
            why("a memory operation follows the LOAD");
            return None;
        }
        let Some(ptradd) = def_of(data, ptr, OpCode::CPUI_PTRADD) else {
            if trace() {
                let d = data
                    .vbank()
                    .get(ptr)
                    .and_then(|v| v.get_def())
                    .and_then(|d| data.obank().get(d));
                eprintln!(
                    "loadphi: input {slot}: the address is {:?} of {:?}",
                    d.map(|o| o.code()),
                    d.map(|o| (0..o.num_input())
                        .map(|i| {
                            o.get_in(i).and_then(|v| data.vbank().get(v)).map(|v| {
                                v.get_def()
                                    .and_then(|d| data.obank().get(d))
                                    .map(|d| format!("{:?}", d.code()))
                                    .unwrap_or_else(|| {
                                        if v.is_constant() {
                                            format!("const {:#x}", v.get_offset())
                                        } else {
                                            "input".to_string()
                                        }
                                    })
                            })
                        })
                        .collect::<Vec<_>>())
                );
            }
            why("the address is not a PTRADD");
            return None;
        };
        if data.descend_snapshot(ptr) != [load] {
            why("the address has another reader");
            return None;
        }
        let po = data.obank().get(ptradd)?;
        Some(Read {
            load,
            ptradd,
            base: po.get_in(0)?,
            index: po.get_in(1)?,
        })
    }
}

impl Rule for RuleLoadPhi {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_MULTIEQUAL]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        grouplist
            .contains(&self.group)
            .then(|| Box::new(RuleLoadPhi::new(&self.group)) as Box<dyn Rule>)
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let Some(o) = data.obank().get(op) else {
            return 0;
        };
        let n = o.num_input();
        let (Some(out), Some(bl)) = (o.get_out(), o.get_parent()) else {
            return 0;
        };
        let jump = jump_reads(data, bl, out);
        if trace() && jump {
            eprintln!(
                "loadphi: phi with {n} inputs in a block of {} predecessors",
                data.bblocks_ref().block(bl).size_in()
            );
        }
        if n < 2 || data.bblocks_ref().block(bl).size_in() != n || !jump {
            return 0;
        }
        let mut reads = Vec::with_capacity(n as usize);
        for i in 0..n {
            let pred = data.bblocks_ref().block(bl).get_in(i);
            if data.bblocks_ref().block(pred).size_out() != 1 {
                return 0;
            }
            let Some(r) = Self::read_of(data, op, i, pred) else {
                if trace() {
                    eprintln!(
                        "loadphi: input {i} is not a table read at the end of its predecessor"
                    );
                }
                return 0;
            };
            reads.push(r);
        }
        // The loads must agree on space, width, element size, index width and base.
        let size = |data: &Funcdata, v: VarnodeId| data.vbank().get(v).map_or(0, |v| v.get_size());
        let first = &reads[0];
        let (Some(l0), Some(p0)) = (data.obank().get(first.load), data.obank().get(first.ptradd))
        else {
            return 0;
        };
        let (Some(space_in), Some(esz_in)) = (l0.get_in(0), p0.get_in(2)) else {
            return 0;
        };
        let (Some(space0), Some(esz0)) = (constant(data, space_in), constant(data, esz_in)) else {
            return 0;
        };
        let (out_size, idx_size, base_size) = (
            size(data, out),
            size(data, first.index),
            size(data, first.base),
        );
        let mut same_base = true;
        let mut const_bases = Vec::new();
        for r in &reads {
            let (Some(l), Some(p)) = (data.obank().get(r.load), data.obank().get(r.ptradd)) else {
                return 0;
            };
            if l.get_in(0).and_then(|s| constant(data, s)) != Some(space0)
                || p.get_in(2).and_then(|e| constant(data, e)) != Some(esz0)
                || size(data, r.index) != idx_size
                || l.get_out().map(|v| size(data, v)) != Some(out_size)
            {
                return 0;
            }
            same_base &= r.base == first.base;
            // A base the paths spell separately must be one constant offset.
            const_bases.push(def_of(data, r.base, OpCode::CPUI_PTRSUB).and_then(|d| {
                let b = data.obank().get(d)?;
                Some((constant(data, b.get_in(0)?)?, constant(data, b.get_in(1)?)?))
            }));
        }
        let uniform_const_base =
            const_bases[0].is_some() && const_bases.iter().all(|b| *b == const_bases[0]);
        if !same_base && !uniform_const_base {
            return 0;
        }
        let Some(addr) = data.obank().get(op).map(|o| o.get_addr().clone()) else {
            return 0;
        };
        // Build everything unlinked first: i = MULTIEQUAL(indices),
        // [base = PTRSUB(a, b)], ptr = PTRADD(base, i, size), out = LOAD(ptr).
        let mi = data.new_op(n, addr.clone());
        data.op_set_opcode_code(mi, OpCode::CPUI_MULTIEQUAL);
        let Ok(iout) = data.new_unique_out(idx_size, mi) else {
            return 0;
        };
        for (i, r) in reads.iter().enumerate() {
            if data.op_set_input(mi, r.index, i as int4).is_err() {
                return 0;
            }
        }
        let mut new_base_op = None;
        let base = if same_base {
            first.base
        } else {
            let Some(bo) = def_of(data, first.base, OpCode::CPUI_PTRSUB) else {
                return 0;
            };
            let (Some(a), Some(b)) = (
                data.obank().get(bo).and_then(|o| o.get_in(0)),
                data.obank().get(bo).and_then(|o| o.get_in(1)),
            ) else {
                return 0;
            };
            let ps = data.new_op(2, addr.clone());
            data.op_set_opcode_code(ps, OpCode::CPUI_PTRSUB);
            let Ok(pout) = data.new_unique_out(base_size, ps) else {
                return 0;
            };
            let (ca, cb) = (data.clone_varnode(a), data.clone_varnode(b));
            if data.op_set_input(ps, ca, 0).is_err() || data.op_set_input(ps, cb, 1).is_err() {
                return 0;
            }
            new_base_op = Some(ps);
            pout
        };
        let ptradd = data.new_op(3, addr);
        data.op_set_opcode_code(ptradd, OpCode::CPUI_PTRADD);
        let Ok(pout) = data.new_unique_out(base_size, ptradd) else {
            return 0;
        };
        let esz = data.clone_varnode(esz_in);
        if data.op_set_input(ptradd, base, 0).is_err()
            || data.op_set_input(ptradd, iout, 1).is_err()
            || data.op_set_input(ptradd, esz, 2).is_err()
        {
            return 0;
        }
        let space = data.clone_varnode(space_in);
        // The phi becomes the load, below the block's other phis.
        data.op_insert_begin(mi, bl);
        data.op_uninsert(op);
        let Some(anchor) = first_non_phi(data, bl) else {
            // Cannot happen: the block ends in the jump. Put the phi back.
            data.op_insert_begin(op, bl);
            return 0;
        };
        if let Some(ps) = new_base_op {
            data.op_insert_before(ps, anchor);
        }
        data.op_insert_before(ptradd, anchor);
        data.op_set_opcode_code(op, OpCode::CPUI_LOAD);
        if data.op_set_all_input(op, &[space, pout]).is_err() {
            return 0;
        }
        data.op_insert_before(op, anchor);
        1
    }
}

/// The first op of `bl` that is not a MULTIEQUAL.
fn first_non_phi(data: &Funcdata, bl: crate::context::BlockId) -> Option<OpId> {
    data.bb_ops(bl).into_iter().find(|&o| {
        data.obank()
            .get(o)
            .is_some_and(|o| o.code() != OpCode::CPUI_MULTIEQUAL)
    })
}
