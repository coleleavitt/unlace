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
//! `tab + index * size` (a `PTRADD` or the `INT_ADD`/`INT_MULT` it is before
//! pointer recovery) with the same table and element size, so reading the entry at
//! the head of the merge block reads exactly what the predecessor did.

use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule};
use crate::context::{BlockId, OpId, VarnodeId};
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

/// `vn` with the COPYs that define it skipped.
fn through(data: &Funcdata, mut vn: VarnodeId) -> VarnodeId {
    for _ in 0..4 {
        let Some(c) = def_of(data, vn, OpCode::CPUI_COPY) else {
            break;
        };
        match data.obank().get(c).and_then(|o| o.get_in(0)) {
            Some(src) => vn = src,
            None => break,
        }
    }
    vn
}

fn constant(data: &Funcdata, vn: VarnodeId) -> Option<(int4, u64)> {
    let v = data
        .vbank()
        .get(through(data, vn))
        .filter(|v| v.is_constant())?;
    Some((v.get_size(), v.get_offset()))
}

/// Does the jump at the end of `bl` read `vn` through copies and casts only?
fn jump_reads(data: &Funcdata, bl: BlockId, vn: VarnodeId) -> bool {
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

/// How a read forms its address from the table and the index.
#[derive(Clone, PartialEq, Eq)]
enum Form {
    /// `PTRADD(base, index, size)` over this pointer varnode.
    PtrAdd(VarnodeId, (int4, u64)),
    /// `INT_ADD(INT_MULT(index, size), table)` with this constant table address.
    Scaled((int4, u64), (int4, u64)),
}

/// One input's table read.
struct Read {
    load: OpId,
    index: VarnodeId,
    form: Form,
    /// The variable-index op that goes away with the old address.
    space: VarnodeId,
}

/// `(index, form)` of the address `ptr`, when it is `table + index * size`.
fn address_of(data: &Funcdata, ptr: VarnodeId) -> Option<(VarnodeId, Form)> {
    if let Some(p) = def_of(data, ptr, OpCode::CPUI_PTRADD) {
        let o = data.obank().get(p)?;
        return Some((
            o.get_in(1)?,
            Form::PtrAdd(o.get_in(0)?, constant(data, o.get_in(2)?)?),
        ));
    }
    let add = data.obank().get(def_of(data, ptr, OpCode::CPUI_INT_ADD)?)?;
    let (a, b) = (add.get_in(0)?, add.get_in(1)?);
    let (scaled, table) = if constant(data, b).is_some() {
        (a, b)
    } else {
        (b, a)
    };
    let mult = data
        .obank()
        .get(def_of(data, scaled, OpCode::CPUI_INT_MULT)?)?;
    Some((
        mult.get_in(0)?,
        Form::Scaled(constant(data, table)?, constant(data, mult.get_in(1)?)?),
    ))
}

impl RuleLoadPhi {
    fn read_of(data: &Funcdata, phi: OpId, slot: int4, pred: BlockId) -> Option<Read> {
        let why = |msg: &str| {
            if trace() {
                eprintln!("loadphi: input {slot}: {msg}");
            }
        };
        let mut vn = data.obank().get(phi)?.get_in(slot)?;
        let mut reader = phi;
        // Copies heritage leaves between the load and the phi go with them.
        for _ in 0..4 {
            let Some(copy) = def_of(data, vn, OpCode::CPUI_COPY) else {
                break;
            };
            if data.descend_snapshot(vn) != [reader]
                || data.obank().get(copy)?.get_parent() != Some(pred)
            {
                why("a copy of the loaded value has another reader");
                return None;
            }
            vn = data.obank().get(copy)?.get_in(0)?;
            reader = copy;
        }
        let Some(load) = def_of(data, vn, OpCode::CPUI_LOAD) else {
            why("not defined by a LOAD");
            return None;
        };
        if data.descend_snapshot(vn) != [reader] {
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
        let Some((index, form)) = address_of(data, ptr) else {
            if trace() {
                let d = data
                    .vbank()
                    .get(ptr)
                    .and_then(|v| v.get_def())
                    .and_then(|d| data.obank().get(d));
                let name = |v: Option<VarnodeId>| {
                    v.and_then(|v| data.vbank().get(v)).map(|v| {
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
                };
                eprintln!(
                    "loadphi: input {slot}: the address is {:?} of {:?}",
                    d.map(|o| o.code()),
                    d.map(|o| (0..o.num_input())
                        .map(|i| name(o.get_in(i)))
                        .collect::<Vec<_>>())
                );
            }
            why("the address is not table + index * size");
            return None;
        };
        if data.descend_snapshot(ptr) != [load] {
            why("the address has another reader");
            return None;
        }
        Some(Read {
            load,
            index,
            form,
            space: lo.get_in(0)?,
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
        if n < 2 || data.bblocks_ref().block(bl).size_in() != n || !jump_reads(data, bl, out) {
            return 0;
        }
        let mut reads = Vec::with_capacity(n as usize);
        for i in 0..n {
            let pred = data.bblocks_ref().block(bl).get_in(i);
            if data.bblocks_ref().block(pred).size_out() != 1 {
                return 0;
            }
            let Some(r) = Self::read_of(data, op, i, pred) else {
                return 0;
            };
            reads.push(r);
        }
        // The loads must agree on space, width, element size, index width and table.
        let size = |data: &Funcdata, v: VarnodeId| data.vbank().get(v).map_or(0, |v| v.get_size());
        let first = &reads[0];
        let Some(space0) = constant(data, first.space) else {
            return 0;
        };
        let (out_size, idx_size) = (size(data, out), size(data, first.index));
        let mut same_table = true;
        for r in &reads {
            if constant(data, r.space) != Some(space0)
                || size(data, r.index) != idx_size
                || data
                    .obank()
                    .get(r.load)
                    .and_then(|l| l.get_out())
                    .map(|v| size(data, v))
                    != Some(out_size)
            {
                return 0;
            }
            same_table &= r.form == first.form;
        }
        // A pointer base the paths spell separately must be one constant offset.
        let ptrsub_of = |data: &Funcdata, base: VarnodeId| {
            def_of(data, base, OpCode::CPUI_PTRSUB).and_then(|d| {
                let b = data.obank().get(d)?;
                Some((constant(data, b.get_in(0)?)?, constant(data, b.get_in(1)?)?))
            })
        };
        if !same_table {
            let bases: Vec<_> = reads
                .iter()
                .map(|r| match r.form {
                    Form::PtrAdd(base, esz) => ptrsub_of(data, base).map(|c| (c, esz)),
                    Form::Scaled(..) => None,
                })
                .collect();
            if bases[0].is_none() || bases.iter().any(|b| *b != bases[0]) {
                return 0;
            }
        }
        let Some(addr) = data.obank().get(op).map(|o| o.get_addr().clone()) else {
            return 0;
        };
        // Build everything unlinked first: i = MULTIEQUAL(indices), the address
        // from the first read's form over i, and out = LOAD(address).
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
        let ptr_size = size(
            data,
            data.obank()
                .get(first.load)
                .and_then(|l| l.get_in(1))
                .unwrap_or(first.space),
        );
        let mut chain: Vec<OpId> = Vec::new();
        let ptr = match first.form {
            Form::PtrAdd(base, (esz_size, esz)) => {
                let base = if same_table {
                    base
                } else {
                    let Some(bo) = def_of(data, base, OpCode::CPUI_PTRSUB) else {
                        return 0;
                    };
                    let (Some(a), Some(b)) = (
                        data.obank().get(bo).and_then(|o| o.get_in(0)),
                        data.obank().get(bo).and_then(|o| o.get_in(1)),
                    ) else {
                        return 0;
                    };
                    let bsize = size(data, base);
                    let ps = data.new_op(2, addr.clone());
                    data.op_set_opcode_code(ps, OpCode::CPUI_PTRSUB);
                    let Ok(pout) = data.new_unique_out(bsize, ps) else {
                        return 0;
                    };
                    let (ca, cb) = (data.clone_varnode(a), data.clone_varnode(b));
                    if data.op_set_input(ps, ca, 0).is_err()
                        || data.op_set_input(ps, cb, 1).is_err()
                    {
                        return 0;
                    }
                    chain.push(ps);
                    pout
                };
                let pa = data.new_op(3, addr.clone());
                data.op_set_opcode_code(pa, OpCode::CPUI_PTRADD);
                let Ok(pout) = data.new_unique_out(ptr_size, pa) else {
                    return 0;
                };
                let esz = data.new_constant(esz_size, esz);
                if data.op_set_input(pa, base, 0).is_err()
                    || data.op_set_input(pa, iout, 1).is_err()
                    || data.op_set_input(pa, esz, 2).is_err()
                {
                    return 0;
                }
                chain.push(pa);
                pout
            }
            Form::Scaled((tsize, table), (ssize, scale)) => {
                let mul = data.new_op(2, addr.clone());
                data.op_set_opcode_code(mul, OpCode::CPUI_INT_MULT);
                let Ok(mout) = data.new_unique_out(idx_size, mul) else {
                    return 0;
                };
                let sc = data.new_constant(ssize, scale);
                if data.op_set_input(mul, iout, 0).is_err()
                    || data.op_set_input(mul, sc, 1).is_err()
                {
                    return 0;
                }
                chain.push(mul);
                let add = data.new_op(2, addr.clone());
                data.op_set_opcode_code(add, OpCode::CPUI_INT_ADD);
                let Ok(aout) = data.new_unique_out(ptr_size, add) else {
                    return 0;
                };
                let tb = data.new_constant(tsize, table);
                if data.op_set_input(add, mout, 0).is_err()
                    || data.op_set_input(add, tb, 1).is_err()
                {
                    return 0;
                }
                chain.push(add);
                aout
            }
        };
        let space = data.clone_varnode(first.space);
        // The phi becomes the load, below the block's other phis.
        data.op_insert_begin(mi, bl);
        data.op_uninsert(op);
        let Some(anchor) = first_non_phi(data, bl) else {
            // Cannot happen: the block ends in the jump. Put the phi back.
            data.op_insert_begin(op, bl);
            return 0;
        };
        for c in chain {
            data.op_insert_before(c, anchor);
        }
        data.op_set_opcode_code(op, OpCode::CPUI_LOAD);
        if data.op_set_all_input(op, &[space, ptr]).is_err() {
            return 0;
        }
        data.op_insert_before(op, anchor);
        1
    }
}

/// The first op of `bl` that is not a MULTIEQUAL.
fn first_non_phi(data: &Funcdata, bl: BlockId) -> Option<OpId> {
    data.bb_ops(bl).into_iter().find(|&o| {
        data.obank()
            .get(o)
            .is_some_and(|o| o.code() != OpCode::CPUI_MULTIEQUAL)
    })
}
