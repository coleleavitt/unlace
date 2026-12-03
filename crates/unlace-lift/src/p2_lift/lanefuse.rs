//! (unlace `lanefuse`) Re-fuse the per-lane p-code of a vector instruction.
//!
//! The x86 SLEIGH spec writes many SSE/AVX instructions lane by lane:
//! `VADDPS ymm0, ymm0, ymm1` is eight `FLOAT_ADD`s on 4-byte slices of the
//! registers. Heritage then sees eight 4-byte reads of `ymm0` and `ymm1`, never
//! the whole register, so neither the vector argument nor the vector result
//! exists as one value, and the body prints as eight float statements. This
//! rebuilds such a run into one op on the whole registers before heritage: a
//! user-op named for the Intel intrinsic it is (`_mm256_add_ps`), reading the
//! two source vectors and writing the destination vector.
//!
//! A run is two or more ops of one opcode in one instruction whose output and
//! inputs are consecutive equal-width slices of the same storage (or
//! `SUBPIECE`s of one varnode at consecutive offsets), covering 16, 32 or 64
//! bytes. IDA 9.5's avxlifter emits one intrinsic per instruction the same way
//! (avxlifter.so 0x9c20), from the mnemonic rather than the p-code.

use unlace_base::address::Address;
use unlace_base::error::UnlaceResult;
use unlace_base::types::{int4, uint4};
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::op::pcodeop_flags;

/// First built-in id of the fused-lane user-ops.
pub const BUILTIN_LANE_BASE: uint4 = 0x1000_0100;

/// The fusable opcodes and the intrinsic operation each one names. Lane-wise
/// AND/OR/XOR are deliberately absent: compilers use them on whole registers for
/// scalar idioms (`xorps x,x` to zero, `andps` with a sign mask for `fabs`),
/// which the scalar rules read only while the lanes stay separate. Their table
/// slots are kept so the built-in ids stay stable.
const OPS: [(OpCode, &str); 10] = [
    (OpCode::CPUI_FLOAT_ADD, "add"),
    (OpCode::CPUI_FLOAT_SUB, "sub"),
    (OpCode::CPUI_FLOAT_MULT, "mul"),
    (OpCode::CPUI_FLOAT_DIV, "div"),
    (OpCode::CPUI_INT_ADD, "add"),
    (OpCode::CPUI_INT_SUB, "sub"),
    (OpCode::CPUI_INT_MULT, "mullo"),
    (OpCode::CPUI_INT_AND, "and"),
    (OpCode::CPUI_INT_OR, "or"),
    (OpCode::CPUI_INT_XOR, "xor"),
];
const LANES: [int4; 4] = [1, 2, 4, 8];
const TOTALS: [int4; 3] = [16, 32, 64];

/// Every fused-lane built-in as `(id, intrinsic name)`: the Intel ones and the
/// ACLE NEON ones.
pub fn builtins() -> Vec<(uint4, String)> {
    let mut out = neon_builtins();
    for (oi, (code, op)) in OPS.iter().enumerate() {
        for (li, lane) in LANES.iter().enumerate() {
            for (ti, total) in TOTALS.iter().enumerate() {
                if let Some(name) = name(*code, op, *lane, *total) {
                    out.push((id(oi, li, ti), name));
                }
            }
        }
    }
    out
}

/// First built-in id of the fused-lane NEON user-ops (option `neonintrin`).
pub const BUILTIN_NEON_LANE_BASE: uint4 = 0x1000_0300;
const NEON_TOTALS: [int4; 2] = [8, 16];

/// The ACLE operation each fusable opcode is.
fn neon_op(code: OpCode) -> Option<(&'static str, bool)> {
    Some(match code {
        OpCode::CPUI_FLOAT_ADD => ("add", true),
        OpCode::CPUI_FLOAT_SUB => ("sub", true),
        OpCode::CPUI_FLOAT_MULT => ("mul", true),
        OpCode::CPUI_FLOAT_DIV => ("div", true),
        OpCode::CPUI_INT_ADD => ("add", false),
        OpCode::CPUI_INT_SUB => ("sub", false),
        OpCode::CPUI_INT_MULT => ("mul", false),
        _ => return None,
    })
}

fn neon_id(oi: usize, li: usize, ti: usize) -> uint4 {
    BUILTIN_NEON_LANE_BASE + (oi * 8 + li * 2 + ti) as uint4
}

/// Every fused-lane NEON built-in as `(id, ACLE name, vector kind)`.
pub fn neon_builtin_kinds() -> Vec<(uint4, String, u8)> {
    let mut out = Vec::new();
    for (oi, (code, _)) in OPS.iter().enumerate() {
        let Some((op, float)) = neon_op(*code) else {
            continue;
        };
        for (li, lane) in LANES.iter().enumerate() {
            for (ti, total) in NEON_TOTALS.iter().enumerate() {
                if let Some((name, elem)) =
                    crate::neonintrin::fused_name(op, float, *lane as u32, *total)
                {
                    let kind = crate::neonintrin::kind_code(elem, *lane as u32);
                    out.push((neon_id(oi, li, ti), name, kind));
                }
            }
        }
    }
    out
}

/// First built-in id of the NEON duplicate-scalar built-ins (`vdupq_n_s32`).
pub const BUILTIN_NEON_DUP_BASE: uint4 = 0x1000_0380;

fn neon_dup_id(li: usize, ti: usize) -> uint4 {
    BUILTIN_NEON_DUP_BASE + (li * 2 + ti) as uint4
}

fn neon_dup_name(lane: int4, total: int4) -> String {
    let q = if total == 16 { "q" } else { "" };
    format!("vdup{q}_n_s{}", lane * 8)
}

fn neon_builtins() -> Vec<(uint4, String)> {
    let mut dups = Vec::new();
    for (li, lane) in LANES.iter().enumerate() {
        for (ti, total) in NEON_TOTALS.iter().enumerate() {
            if lane < total {
                dups.push((neon_dup_id(li, ti), neon_dup_name(*lane, *total)));
            }
        }
    }
    neon_builtin_kinds()
        .into_iter()
        .map(|(id, name, _)| (id, name))
        .chain(dups)
        .collect()
}

/// Fuse a run of lane copies of one scalar into `vdup[q]_n`: `dup v0.4s, w1`
/// lifts as four COPYs of `w1` into the four lanes of `v0`, in any order.
fn fuse_neon_dup(data: &mut Funcdata, ops: &[OpId]) -> UnlaceResult<bool> {
    let copies: Vec<(OpId, Address, int4, Address, int4)> = ops
        .iter()
        .filter_map(|&op| {
            let o = data.obank().get(op)?;
            if o.code() != OpCode::CPUI_COPY {
                return None;
            }
            let out = data.vbank().get(o.get_out()?)?;
            let src = data.vbank().get(o.get_in(0)?)?;
            if src.is_constant() || out.get_size() != src.get_size() {
                return None;
            }
            out.get_addr()
                .get_space()
                .is_some_and(|s| s.get_name() == "register")
                .then(|| {
                    (
                        op,
                        out.get_addr().clone(),
                        out.get_size(),
                        src.get_addr().clone(),
                        src.get_size(),
                    )
                })
        })
        .collect();
    if copies.len() < 2 {
        return Ok(false);
    }
    let (lane, src_addr) = (copies[0].2, copies[0].3.clone());
    if !copies
        .iter()
        .all(|c| c.2 == lane && c.3 == src_addr && c.4 == lane)
    {
        return Ok(false);
    }
    let base = copies
        .iter()
        .map(|c| c.1.get_offset())
        .min()
        .expect("copies");
    let total = lane * copies.len() as int4;
    let mut offsets: Vec<u64> = copies.iter().map(|c| c.1.get_offset() - base).collect();
    offsets.sort_unstable();
    let contiguous = offsets
        .iter()
        .enumerate()
        .all(|(k, off)| *off == k as u64 * lane as u64);
    let (Some(li), Some(ti)) = (
        LANES.iter().position(|&l| l == lane),
        NEON_TOTALS.iter().position(|&t| t == total),
    ) else {
        return Ok(false);
    };
    if !contiguous || lane >= total {
        return Ok(false);
    }
    let out_addr = copies
        .iter()
        .find(|c| c.1.get_offset() == base)
        .map(|c| c.1.clone())
        .expect("base lane");
    let first = copies[0].0;
    let src = data
        .obank()
        .get(first)
        .and_then(|o| o.get_in(0))
        .expect("copy input");
    let idc = data.new_constant(4, neon_dup_id(li, ti) as u64);
    data.op_set_opcode_code(first, OpCode::CPUI_CALLOTHER);
    if let Some(o) = data.obank_mut().get_mut(first) {
        o.clear_flag(pcodeop_flags::call);
    }
    data.op_set_all_input(first, &[idc, src])?;
    data.op_unset_output(first);
    data.new_varnode_out(total, &out_addr, first)?;
    for c in &copies[1..] {
        data.op_destroy_raw(c.0)?;
    }
    Ok(true)
}

/// (unlace `neonintrin`) Fuse every AArch64 lane run among the ops of one
/// instruction into its ACLE built-in: the same runs as [`fuse`] over 8- and
/// 16-byte registers.
pub fn fuse_neon(data: &mut Funcdata, ops: &[OpId]) -> UnlaceResult<bool> {
    let mut changed = fuse_neon_dup(data, ops)?;
    if changed {
        return Ok(true);
    }
    let mut i = 0;
    while i < ops.len() {
        let Some((oi, run, end)) = run_at(data, ops, i, true) else {
            i += 1;
            continue;
        };
        let first = run[0];
        let lane = data
            .obank()
            .get(first)
            .and_then(|o| o.get_out())
            .and_then(|v| data.vbank().get(v))
            .map(|v| v.get_size())
            .unwrap_or(0);
        let total = lane * run.len() as int4;
        let (Some(li), Some(ti)) = (
            LANES.iter().position(|&l| l == lane),
            NEON_TOTALS.iter().position(|&t| t == total),
        ) else {
            i = end;
            continue;
        };
        let Some((op, float)) = neon_op(OPS[oi].0) else {
            i = end;
            continue;
        };
        if crate::neonintrin::fused_name(op, float, lane as u32, total).is_none() {
            i = end;
            continue;
        }
        let (Some(out), Some(a), Some(b)) = operands(data, first) else {
            i = end;
            continue;
        };
        let (Some(va), Some(vb)) = (whole(data, &a, total), whole(data, &b, total)) else {
            i = end;
            continue;
        };
        let Slice::Direct(_, _, out_addr) = out else {
            i = end;
            continue;
        };
        let idc = data.new_constant(4, neon_id(oi, li, ti) as u64);
        data.op_set_opcode_code(first, OpCode::CPUI_CALLOTHER);
        if let Some(o) = data.obank_mut().get_mut(first) {
            o.clear_flag(pcodeop_flags::call);
        }
        data.op_set_all_input(first, &[idc, va, vb])?;
        data.op_unset_output(first);
        data.new_varnode_out(total, &out_addr, first)?;
        for &dead in &run[1..] {
            data.op_destroy_raw(dead)?;
        }
        changed = true;
        i = end;
    }
    Ok(changed)
}

fn id(oi: usize, li: usize, ti: usize) -> uint4 {
    BUILTIN_LANE_BASE + (oi * 16 + li * 4 + ti) as uint4
}

fn name(code: OpCode, op: &str, lane: int4, total: int4) -> Option<String> {
    let w = match total {
        16 => "",
        32 => "256",
        _ => "512",
    };
    let float = matches!(
        code,
        OpCode::CPUI_FLOAT_ADD
            | OpCode::CPUI_FLOAT_SUB
            | OpCode::CPUI_FLOAT_MULT
            | OpCode::CPUI_FLOAT_DIV
    );
    let ty = if float {
        match lane {
            4 => "ps".to_string(),
            8 => "pd".to_string(),
            _ => return None,
        }
    } else if matches!(
        code,
        OpCode::CPUI_INT_AND | OpCode::CPUI_INT_OR | OpCode::CPUI_INT_XOR
    ) {
        format!("si{}", total * 8)
    } else {
        format!("epi{}", lane * 8)
    };
    if code == OpCode::CPUI_INT_MULT && lane == 1 {
        return None;
    }
    Some(format!("_mm{w}_{op}_{ty}"))
}

/// First built-in id of the masked forms of the SLEIGH vector user-ops: user-op
/// `i` has its merge-masked form at `BUILTIN_MASK_BASE + 2*i` and its
/// zero-masked form at `+ 1`.
pub const BUILTIN_MASK_BASE: uint4 = 0x1001_0000;

/// The masked built-ins for the SLEIGH vector user-ops `(index, name)`:
/// `vaddps_avx512f_mask` and `vaddps_avx512f_maskz` beside `vaddps_avx512f`.
pub fn mask_builtins(ops: &mut dyn Iterator<Item = (uint4, &[u8])>) -> Vec<(uint4, String)> {
    let mut out = Vec::new();
    for (i, nm) in ops {
        let Ok(name) = std::str::from_utf8(nm) else {
            continue;
        };
        if crate::avxintrin::intrinsic(name, 64).is_none() {
            continue;
        }
        out.push((BUILTIN_MASK_BASE + 2 * i, format!("{name}_mask")));
        out.push((BUILTIN_MASK_BASE + 2 * i + 1, format!("{name}_maskz")));
    }
    out
}

/// One operand of a lane op: the storage it slices and the slice offset.
#[derive(Clone, PartialEq)]
enum Slice {
    /// A direct varnode at `(space index, offset)`.
    Direct(usize, u64, Address),
    /// `SUBPIECE(source, offset)`.
    Piece(VarnodeId, u64),
}

fn slice_of(data: &Funcdata, vn: VarnodeId) -> Option<Slice> {
    let v = data.vbank().get(vn)?;
    if v.is_constant() {
        return None;
    }
    if let Some(def) = v
        .get_def()
        .filter(|_| v.is_written())
        .and_then(|d| data.obank().get(d))
        && def.code() == OpCode::CPUI_SUBPIECE
    {
        let off = data.vbank().get(def.get_in(1)?)?.get_offset();
        return Some(Slice::Piece(def.get_in(0)?, off));
    }
    let addr = v.get_addr().clone();
    Some(Slice::Direct(
        addr.get_space()?.get_index() as usize,
        addr.get_offset(),
        addr,
    ))
}

fn advance(s: &Slice, by: u64) -> Slice {
    match s {
        Slice::Direct(sp, off, a) => Slice::Direct(
            *sp,
            off + by,
            Address::new(a.get_space().expect("slice space").clone(), off + by),
        ),
        Slice::Piece(v, off) => Slice::Piece(*v, off + by),
    }
}

/// The whole operand a run of slices starting at `s` covers: the source of a
/// `SUBPIECE` run, or a new varnode over `total` bytes of direct storage.
fn whole(data: &mut Funcdata, s: &Slice, total: int4) -> Option<VarnodeId> {
    match s {
        Slice::Piece(v, 0) => (data.vbank().get(*v)?.get_size() == total).then_some(*v),
        Slice::Piece(..) => None,
        Slice::Direct(_, _, addr) => Some(data.new_varnode(total, addr, None)),
    }
}

/// Fuse every lane run among the ops of one instruction (`ops`, in order).
/// Does the instruction hold a lane run over a whole vector register (fused or
/// not)? A function with one works on vectors, so its prototypes use the
/// vector model even when the run stays as lanes.
pub fn has_vector_run(data: &Funcdata, ops: &[OpId]) -> bool {
    (0..ops.len()).any(|i| {
        run_at(data, ops, i, true).is_some_and(|(_, run, _)| {
            let lane = data
                .obank()
                .get(run[0])
                .and_then(|o| o.get_out())
                .and_then(|v| data.vbank().get(v))
                .map(|v| v.get_size())
                .unwrap_or(0);
            TOTALS.contains(&(lane * run.len() as int4))
        })
    })
}

/// `vex` also stands for `lanefuse all`, which fuses legacy-SSE runs as if
/// they were VEX-encoded. `userop_name` names a SLEIGH user-op by its id.
pub fn fuse(
    data: &mut Funcdata,
    ops: &[OpId],
    vex: bool,
    userop_name: &dyn Fn(u64) -> Option<String>,
) -> UnlaceResult<bool> {
    let mut changed = fuse_userop_lanes(data, ops, userop_name)?;
    let mut i = 0;
    while i < ops.len() {
        let Some((oi, run, end)) = run_at(data, ops, i, vex) else {
            i += 1;
            continue;
        };
        let first = run[0];
        let lane = data
            .obank()
            .get(first)
            .and_then(|o| o.get_out())
            .and_then(|v| data.vbank().get(v))
            .map(|v| v.get_size())
            .unwrap_or(0);
        let total = lane * run.len() as int4;
        let (Some(li), Some(ti)) = (
            LANES.iter().position(|&l| l == lane),
            TOTALS.iter().position(|&t| t == total),
        ) else {
            i = end;
            continue;
        };
        let (code, op) = OPS[oi];
        if name(code, op, lane, total).is_none() {
            i = end;
            continue;
        }
        let (Some(out), Some(a), Some(b)) = operands(data, first) else {
            i = end;
            continue;
        };
        let (Some(va), Some(vb)) = (whole(data, &a, total), whole(data, &b, total)) else {
            i = end;
            continue;
        };
        let Slice::Direct(_, _, out_addr) = out else {
            i = end;
            continue;
        };
        // The first lane op becomes the fused op, so the instruction keeps its
        // first op (flow has already marked it as the instruction start).
        let idc = data.new_constant(4, id(oi, li, ti) as u64);
        data.op_set_opcode_code(first, OpCode::CPUI_CALLOTHER);
        if let Some(o) = data.obank_mut().get_mut(first) {
            o.clear_flag(pcodeop_flags::call);
        }
        data.op_set_all_input(first, &[idc, va, vb])?;
        data.op_unset_output(first);
        data.new_varnode_out(total, &out_addr, first)?;
        for &dead in &run[1..] {
            data.op_destroy_raw(dead)?;
        }
        changed = true;
        i = end;
    }
    Ok(changed)
}

/// The x86 spec's two-operand user-ops that it calls once per lane.
const LANE_USEROPS: [&str; 2] = ["pavgb", "pavgw"];

/// The SLEIGH user-op id a two-operand `CALLOTHER` calls, when it is one of
/// [`LANE_USEROPS`].
fn lane_userop(
    data: &Funcdata,
    op: OpId,
    userop_name: &dyn Fn(u64) -> Option<String>,
) -> Option<u64> {
    let o = data.obank().get(op)?;
    if o.code() != OpCode::CPUI_CALLOTHER || o.num_input() != 3 {
        return None;
    }
    let id = data.vbank().get(o.get_in(0)?)?;
    if !id.is_constant() || id.get_offset() >= 0x1000_0000 {
        return None;
    }
    let id = id.get_offset();
    userop_name(id)
        .is_some_and(|name| LANE_USEROPS.contains(&name.as_str()))
        .then_some(id)
}

/// The operands of the two-operand user-op call `op`: its output and inputs 1 and 2.
fn userop_operands(data: &Funcdata, op: OpId) -> Option<(Slice, Slice, Slice)> {
    let o = data.obank().get(op)?;
    let out = data.vbank().get(o.get_out()?)?.get_addr().clone();
    Some((
        Slice::Direct(out.get_space()?.get_index() as usize, out.get_offset(), out),
        slice_of(data, o.get_in(1)?)?,
        slice_of(data, o.get_in(2)?)?,
    ))
}

/// Fuse a 16-byte register written lane by lane through one SLEIGH user-op
/// (`XmmReg1[0,8] = pavgb(XmmReg1[0,8], XmmReg2[0,8]); ...`, the spec's
/// `pavgb`/`pavgw`) into one call of that user-op on the whole registers, which
/// the printer names by its intrinsic (`_mm_avg_epu8`). The run is every lane
/// of the register in order, each reading the matching slices of the same two
/// sources.
fn fuse_userop_lanes(
    data: &mut Funcdata,
    ops: &[OpId],
    userop_name: &dyn Fn(u64) -> Option<String>,
) -> UnlaceResult<bool> {
    let calls: Vec<OpId> = ops
        .iter()
        .copied()
        .filter(|&op| lane_userop(data, op, userop_name).is_some())
        .collect();
    let Some(&first) = calls.first() else {
        return Ok(false);
    };
    let id = lane_userop(data, first, userop_name);
    let lane = data
        .obank()
        .get(first)
        .and_then(|o| o.get_out())
        .and_then(|v| data.vbank().get(v))
        .map_or(0, |v| v.get_size());
    let total: int4 = 16;
    if !matches!(lane, 1 | 2) || lane * calls.len() as int4 != total {
        return Ok(false);
    }
    let Some((out0, a0, b0)) = userop_operands(data, first) else {
        return Ok(false);
    };
    for (k, &op) in calls.iter().enumerate() {
        let step = (lane as u64) * k as u64;
        let same = lane_userop(data, op, userop_name) == id
            && data
                .obank()
                .get(op)
                .and_then(|o| o.get_out())
                .and_then(|v| data.vbank().get(v))
                .is_some_and(|v| v.get_size() == lane)
            && userop_operands(data, op).is_some_and(|(out, a, b)| {
                out == advance(&out0, step) && a == advance(&a0, step) && b == advance(&b0, step)
            });
        if !same {
            return Ok(false);
        }
    }
    let (Some(va), Some(vb)) = (whole(data, &a0, total), whole(data, &b0, total)) else {
        return Ok(false);
    };
    let Slice::Direct(_, _, out_addr) = out0 else {
        return Ok(false);
    };
    let idc = data
        .obank()
        .get(first)
        .and_then(|o| o.get_in(0))
        .expect("user-op id");
    data.op_set_all_input(first, &[idc, va, vb])?;
    data.op_unset_output(first);
    data.new_varnode_out(total, &out_addr, first)?;
    for &dead in &calls[1..] {
        data.op_destroy_raw(dead)?;
    }
    Ok(true)
}

fn operands(data: &Funcdata, op: OpId) -> (Option<Slice>, Option<Slice>, Option<Slice>) {
    let Some(o) = data.obank().get(op) else {
        return (None, None, None);
    };
    let out = o.get_out().and_then(|v| {
        let v = data.vbank().get(v)?;
        let a = v.get_addr().clone();
        Some(Slice::Direct(
            a.get_space()?.get_index() as usize,
            a.get_offset(),
            a,
        ))
    });
    (
        out,
        o.get_in(0).and_then(|v| slice_of(data, v)),
        o.get_in(1).and_then(|v| slice_of(data, v)),
    )
}

/// The lane run that starts at `ops[i]`: its opcode index, its ops, and the
/// position in `ops` just past the last of them.
fn run_at(data: &Funcdata, ops: &[OpId], i: usize, vex: bool) -> Option<(usize, Vec<OpId>, usize)> {
    let o = data.obank().get(ops[i])?;
    let oi = OPS.iter().position(|(c, _)| *c == o.code())?;
    if matches!(
        o.code(),
        OpCode::CPUI_INT_AND | OpCode::CPUI_INT_OR | OpCode::CPUI_INT_XOR
    ) {
        return None;
    }
    // Legacy-encoded SSE integer lanes are left to the scalar lane rules
    // (`devectorize`, `wideslice`, `simdlane`): compilers emit them for
    // auto-vectorised scalar loops, which those rules turn back into the source.
    if !vex
        && !matches!(
            o.code(),
            OpCode::CPUI_FLOAT_ADD
                | OpCode::CPUI_FLOAT_SUB
                | OpCode::CPUI_FLOAT_MULT
                | OpCode::CPUI_FLOAT_DIV
        )
    {
        return None;
    }
    // Legacy-encoded two-lane double runs are the SLP vectoriser pairing two
    // scalar computations far more often than an `__m128d` in the source, so
    // they also stay with the scalar rules.
    if !vex && data.vbank().get(o.get_out()?)?.get_size() == 8 {
        return None;
    }
    let lane = data.vbank().get(o.get_out()?)?.get_size() as u64;
    let (Some(out0), Some(a0), Some(b0)) = operands(data, ops[i]) else {
        return None;
    };
    let mut run = vec![ops[i]];
    let mut end = i + 1;
    // Lane ops of one run may be separated by the SUBPIECEs that feed them.
    let mut j = i + 1;
    while j < ops.len() {
        let oj = data.obank().get(ops[j])?;
        if oj.code() == OpCode::CPUI_SUBPIECE
            || oj.code() == OpCode::CPUI_COPY
                && !oj
                    .get_out()
                    .and_then(|v| data.vbank().get(v))
                    .is_some_and(|v| {
                        v.get_addr()
                            .get_space()
                            .is_some_and(|s| s.get_name() == "register")
                    })
        {
            j += 1;
            continue;
        }
        if oj.code() != o.code() {
            break;
        }
        let step = lane * run.len() as u64;
        let (Some(out), Some(a), Some(b)) = operands(data, ops[j]) else {
            break;
        };
        if out != advance(&out0, step) || a != advance(&a0, step) || b != advance(&b0, step) {
            break;
        }
        run.push(ops[j]);
        j += 1;
        end = j;
    }
    (run.len() >= 2).then_some((oi, run, end))
}

/// The storage address `vn` names, if it is a register or temporary.
fn addr_of(data: &Funcdata, vn: Option<VarnodeId>) -> Option<Address> {
    let v = data.vbank().get(vn?)?;
    (!v.is_constant()).then(|| v.get_addr().clone())
}

/// Fold an AVX-512 write mask back into its instruction's user-op.
///
/// SLEIGH applies `{k}` lane by lane after the user-op: for each lane `j`,
/// `r[j] = zext(k_j) * r[j] | zext(!k_j) * src[j]` (merge) or
/// `r[j] = zext(k_j) * r[j]` (zero). This finds the user-op writing `r`, checks
/// that every lane of `r` is rewritten so, and turns the user-op into its masked
/// built-in reading `(src, k, operands...)` or `(k, operands...)`; the lane ops
/// and the mask extraction are removed.
pub fn fold_mask(data: &mut Funcdata, ops: &[OpId], evex_z: bool) -> UnlaceResult<bool> {
    let Some(pos) = ops.iter().position(|&op| {
        data.obank().get(op).is_some_and(|o| {
            o.code() == OpCode::CPUI_CALLOTHER
                && o.get_in(0)
                    .and_then(|v| data.vbank().get(v))
                    .is_some_and(|v| v.get_offset() < 0x1000_0000)
        })
    }) else {
        return Ok(false);
    };
    let call = ops[pos];
    let Some(r_addr) = addr_of(data, data.obank().get(call).and_then(|o| o.get_out())) else {
        return Ok(false);
    };
    let r_size = data
        .obank()
        .get(call)
        .and_then(|o| o.get_out())
        .and_then(|v| data.vbank().get(v))
        .map(|v| v.get_size())
        .unwrap_or(0);
    // The lane writes: ORs (merge) or MULTs (zero) into consecutive slices of r.
    let lane_writes: Vec<(usize, OpId)> = ops[pos + 1..]
        .iter()
        .enumerate()
        .filter(|&(_, &op)| {
            addr_of(data, data.obank().get(op).and_then(|o| o.get_out())).is_some_and(|a| {
                a.get_space().map(|s| s.get_index()) == r_addr.get_space().map(|s| s.get_index())
                    && a.get_offset() >= r_addr.get_offset()
                    && a.get_offset() < r_addr.get_offset() + r_size as u64
            })
        })
        .map(|(k, &op)| (pos + 1 + k, op))
        .collect();
    let Some(&(_, first_write)) = lane_writes.first() else {
        return Ok(false);
    };
    let lane = data
        .obank()
        .get(first_write)
        .and_then(|o| o.get_out())
        .and_then(|v| data.vbank().get(v))
        .map(|v| v.get_size())
        .unwrap_or(0);
    if !matches!(lane, 4 | 8) || lane_writes.len() as int4 * lane != r_size {
        return Ok(false);
    }
    let merge = data
        .obank()
        .get(first_write)
        .is_some_and(|o| o.code() == OpCode::CPUI_INT_OR);
    for (j, &(_, op)) in lane_writes.iter().enumerate() {
        let Some(o) = data.obank().get(op) else {
            return Ok(false);
        };
        let want = if merge {
            OpCode::CPUI_INT_OR
        } else {
            OpCode::CPUI_INT_MULT
        };
        let at = addr_of(data, o.get_out());
        if o.code() != want
            || at.map(|a| a.get_offset()) != Some(r_addr.get_offset() + j as u64 * lane as u64)
        {
            return Ok(false);
        }
    }
    // The merge source: the storage the second product of lane 0 reads.
    let range_end = lane_writes.last().map(|&(i, _)| i).expect("lanes");
    let unique_writes = |data: &Funcdata, op: OpId| {
        addr_of(data, data.obank().get(op).and_then(|o| o.get_out()))
            .is_some_and(|a| a.get_space().is_some_and(|s| s.get_name() == "unique"))
    };
    let mut src: Option<Address> = None;
    if merge {
        for &op in &ops[pos + 1..range_end] {
            let Some(o) = data.obank().get(op) else {
                continue;
            };
            if o.code() == OpCode::CPUI_INT_MULT
                && let Some(a) = addr_of(data, o.get_in(1))
                && a.get_space().map(|s| s.get_index()) == r_addr.get_space().map(|s| s.get_index())
                && a.get_offset() != r_addr.get_offset()
            {
                src = Some(a);
                break;
            }
        }
    }
    // The merge source is a copy the instruction makes after the user-op (of the
    // destination, or of zero under `{z}`): read what that copy reads.
    let mut src_zero = false;
    if let Some(s) = src.clone() {
        let writer = ops.iter().copied().find(|&op| {
            data.obank()
                .get(op)
                .is_some_and(|o| o.code() == OpCode::CPUI_COPY)
                && addr_of(data, data.obank().get(op).and_then(|o| o.get_out()))
                    .is_some_and(|a| a == s)
        });
        if let Some(w) = writer {
            let input = data
                .obank()
                .get(w)
                .and_then(|o| o.get_in(0))
                .and_then(|v| data.vbank().get(v));
            match input {
                Some(v) if v.is_constant() => src_zero = v.get_offset() == 0,
                Some(v) => src = Some(v.get_addr().clone()),
                None => {}
            }
        }
    }
    // A merge whose other product is by zero is zero-masking spelled as a merge.
    let zeroing = evex_z
        || src_zero
        || !merge
        || src.is_none()
            && ops[pos + 1..range_end].iter().any(|&op| {
                data.obank().get(op).is_some_and(|o| {
                    o.code() == OpCode::CPUI_INT_MULT
                        && (0..2).any(|k| {
                            o.get_in(k)
                                .and_then(|v| data.vbank().get(v))
                                .is_some_and(|v| v.is_constant() && v.get_offset() == 0)
                        })
                })
            });
    if merge && src.is_none() && !zeroing {
        return Ok(false);
    }
    // The mask: the register copied into the temporary the lane bits come from.
    let mut mask: Option<(Address, int4)> = None;
    let mut doomed = Vec::new();
    for &op in &ops[pos + 1..=range_end] {
        let Some(o) = data.obank().get(op) else {
            continue;
        };
        if lane_writes.iter().any(|&(_, w)| w == op) {
            doomed.push(op);
            continue;
        }
        if !unique_writes(data, op) {
            continue;
        }
        if o.code() == OpCode::CPUI_COPY
            && mask.is_none()
            && let Some(v) = o.get_in(0).and_then(|v| data.vbank().get(v))
            && v.get_addr()
                .get_space()
                .is_some_and(|s| s.get_name() == "register")
        {
            mask = Some((v.get_addr().clone(), v.get_size()));
        }
        doomed.push(op);
    }
    let Some((mask_addr, mask_size)) = mask else {
        return Ok(false);
    };
    let id = data
        .obank()
        .get(call)
        .and_then(|o| o.get_in(0))
        .and_then(|v| data.vbank().get(v))
        .map(|v| v.get_offset())
        .unwrap_or(0);
    let masked = BUILTIN_MASK_BASE as u64 + 2 * id + u64::from(zeroing);
    let mut inputs: Vec<VarnodeId> = Vec::new();
    inputs.push(data.new_constant(4, masked));
    if let Some(src) = src.as_ref().filter(|_| !zeroing) {
        inputs.push(data.new_varnode(r_size, src, None));
    }
    // The mask register holds one bit per lane; pass it at the width the
    // intrinsic takes (`__mmask16` for sixteen lanes).
    let lanes = lane_writes.len() as int4;
    let mask_bytes = ((lanes + 7) / 8).max(1).min(mask_size);
    inputs.push(data.new_varnode(mask_bytes, &mask_addr, None));
    let n = data.obank().get(call).map(|o| o.num_input()).unwrap_or(1);
    for k in 1..n {
        if let Some(v) = data.obank().get(call).and_then(|o| o.get_in(k)) {
            inputs.push(v);
        }
    }
    data.op_set_all_input(call, &inputs)?;
    for op in doomed {
        data.op_destroy_raw(op)?;
    }
    // `dst = COPY r` after the lanes: the masked op writes `dst` itself.
    let copy = ops[range_end + 1..].iter().copied().find(|&op| {
        data.obank().get(op).is_some_and(|o| {
            o.code() == OpCode::CPUI_COPY
                && addr_of(data, o.get_in(0)).is_some_and(|a| a == r_addr)
                && o.get_in(0)
                    .and_then(|v| data.vbank().get(v))
                    .is_some_and(|v| v.get_size() == r_size)
        })
    });
    if let Some(copy) = copy {
        let dst = addr_of(data, data.obank().get(copy).and_then(|o| o.get_out()));
        if let Some(dst) = dst {
            data.op_destroy_raw(copy)?;
            data.op_unset_output(call);
            data.new_varnode_out(r_size, &dst, call)?;
        }
    }
    Ok(true)
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.lanefuse_mask_builtins = Some(mask_builtins);
    hooks.lanefuse_builtins = Some(builtins);
}

#[cfg(test)]
mod tests;
