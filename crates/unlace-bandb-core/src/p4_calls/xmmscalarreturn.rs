//! (unlace `vectorabi`) A scalar float returned in the low lane of `xmm0` is a
//! `float` or a `double`, not the whole vector register.
//!
//! A function with vector operations is evaluated under the `vectorabi` model,
//! whose output list holds the whole 16-, 32- and 64-byte `xmm0`/`ymm0`/`zmm0`
//! beside the scalar `XMM0_Qa`. When the body writes all of `xmm0` somewhere
//! (`pxor %xmm0,%xmm0`, `movaps %xmm1,%xmm0`), heritage hands the RETURN the
//! whole register, and the fill-in prefers the widest entry the trials cover:
//! gcc -O3's mean absolute deviation, `float func0(float *, int)`, came out
//! `undefined16 sub_1140(..)` returning `*(unsigned __int128 *)v6`, which a
//! caller compiled from that C reads from `rax:rdx` instead of `xmm0`. The
//! 8-byte `XMM0_Qa` has the same problem one lane down: a gcc -O2 `float`
//! whose `xmm0` last held a lane of a horizontal sum came out `unsigned long`
//! returning `CONCAT44(v3, SQRT(v1) * 0.5f)`.
//!
//! A scalar SSE instruction (`divss`, `addsd`, `cvtsi2ss`, `sqrtsd`) writes
//! the low 4 or 8 bytes of its destination and leaves the rest as it was. So
//! [`narrow_scalar`] narrows the return to that lane when, at every exit, the
//! low lane is a scalar float result and the bytes above it are left over
//! ([`stale_upper`]): the RETURN's value is `PIECE(upper, lane)` or
//! `ZEXT(lane)` through copies and merges (one trial over the whole register),
//! or the low-lane trial holds the scalar result beside trials for the bytes
//! above it (the register refined into pieces). What a call left in the
//! register is neutral at an exit. A pair the function builds on purpose (a
//! `float _Complex`), and a vector whose upper lanes only the return reads
//! (`_mm_div_ss(_mm_add_ps(a, b), b)`), keep the whole register. A declared
//! output is never touched.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::dtype::type_class;
use crate::fspec::{ParamActive, ParamEntry};
use crate::funcdata::Funcdata;

/// How many defining ops one walk may visit.
const MAX_STEPS: usize = 256;

/// What the exits' values say about the lane they return.
#[derive(Default)]
struct Lanes {
    /// The widths of the low lanes seen.
    widths: Vec<i32>,
    /// Whether some lane is a float operation or a load, not only a constant,
    /// the incoming register or what a call left there.
    computed: bool,
}

impl Lanes {
    fn note(&mut self, n: i32, computed: bool) {
        if !self.widths.contains(&n) {
            self.widths.push(n);
        }
        self.computed |= computed;
    }

    /// The one width every lane has, when some lane is computed.
    fn width(&self) -> Option<i32> {
        match self.widths[..] {
            [n] if self.computed => Some(n),
            _ => None,
        }
    }
}

/// Is `vn`, an `n`-byte value, a scalar float result on every path: a float
/// operation, a load, a constant, the incoming register or what a call left
/// there, through copies and merges? `found` is set when some path is a float
/// operation or a load.
fn scalar_lane(
    data: &Funcdata,
    vn: VarnodeId,
    found: &mut bool,
    seen: &mut Vec<VarnodeId>,
    steps: &mut usize,
) -> bool {
    if seen.contains(&vn) {
        return true;
    }
    if *steps == 0 {
        return false;
    }
    *steps -= 1;
    seen.push(vn);
    let Some(value) = data.vbank().get(vn) else {
        return false;
    };
    if value.is_constant() || value.is_input() {
        return true;
    }
    let Some(op) = value.get_def().and_then(|d| data.obank().get(d)) else {
        return false;
    };
    match op.code() {
        OpCode::CPUI_COPY | OpCode::CPUI_MULTIEQUAL => {
            op.num_input() > 0
                && (0..op.num_input()).all(|k| {
                    op.get_in(k)
                        .is_some_and(|v| scalar_lane(data, v, found, seen, steps))
                })
        }
        OpCode::CPUI_FLOAT_ADD
        | OpCode::CPUI_FLOAT_SUB
        | OpCode::CPUI_FLOAT_MULT
        | OpCode::CPUI_FLOAT_DIV
        | OpCode::CPUI_FLOAT_NEG
        | OpCode::CPUI_FLOAT_ABS
        | OpCode::CPUI_FLOAT_SQRT
        | OpCode::CPUI_FLOAT_INT2FLOAT
        | OpCode::CPUI_FLOAT_FLOAT2FLOAT
        | OpCode::CPUI_FLOAT_CEIL
        | OpCode::CPUI_FLOAT_FLOOR
        | OpCode::CPUI_FLOAT_ROUND
        | OpCode::CPUI_LOAD => {
            *found = true;
            true
        }
        OpCode::CPUI_INDIRECT | OpCode::CPUI_CALL | OpCode::CPUI_CALLIND => true,
        _ => false,
    }
}

/// Does `vn` carry unchanged, through copies, merges and lane extracts, the
/// function's incoming vector in the register `entry` names: an input some op
/// reads whole, not only lane by lane?
fn from_input(
    data: &Funcdata,
    vn: VarnodeId,
    entry: &ParamEntry,
    seen: &mut Vec<VarnodeId>,
    steps: &mut usize,
) -> bool {
    if seen.contains(&vn) || *steps == 0 {
        return false;
    }
    *steps -= 1;
    seen.push(vn);
    let Some(value) = data.vbank().get(vn) else {
        return false;
    };
    if value.is_input() {
        return entry.intersects(value.get_addr(), value.get_size())
            && value.descend_iter().any(|r| {
                data.obank().get(r).is_some_and(|o| {
                    !matches!(
                        o.code(),
                        OpCode::CPUI_SUBPIECE
                            | OpCode::CPUI_COPY
                            | OpCode::CPUI_MULTIEQUAL
                            | OpCode::CPUI_INDIRECT
                            | OpCode::CPUI_PIECE
                            | OpCode::CPUI_RETURN
                    )
                })
            });
    }
    let Some(op) = value.get_def().and_then(|d| data.obank().get(d)) else {
        return false;
    };
    let inputs: Vec<VarnodeId> = match op.code() {
        OpCode::CPUI_COPY | OpCode::CPUI_MULTIEQUAL => {
            (0..op.num_input()).filter_map(|k| op.get_in(k)).collect()
        }
        OpCode::CPUI_SUBPIECE | OpCode::CPUI_INDIRECT => op.get_in(0).into_iter().collect(),
        _ => return false,
    };
    inputs
        .into_iter()
        .any(|v| from_input(data, v, entry, seen, steps))
}

/// Are the bytes `vn` puts above the returned lane only left over? Every value
/// the function computed that reaches them, through copies, merges and pieces,
/// must be a lane cut out of a wider value (a SUBPIECE), and none may be the
/// incoming vector ([`from_input`]). A lane cut from a register's carried state
/// ([`carried`]: a loop accumulator assembled lane by lane) is left over; a
/// lane cut from a vector an operation computed is left over only when
/// something other than the return reads those bytes too (a lane of the vector
/// a horizontal sum adds up). A second member the function computes to return
/// (the imaginary part of a `float _Complex`, `y` of a `struct { float x, y; }`
/// packed by `unpcklps`) is copied whole into the upper lane, and the upper
/// lanes of `_mm_div_ss(_mm_add_ps(a, b), b)` are read by the return alone;
/// both keep the register whole. `exits` are the whole-register values the
/// RETURNs read, whose builders are not other readers.
fn stale_upper(data: &Funcdata, vn: VarnodeId, entry: &ParamEntry, exits: &[VarnodeId]) -> bool {
    if from_input(data, vn, entry, &mut Vec::new(), &mut { MAX_STEPS }) {
        return false;
    }
    let mut chain: Vec<VarnodeId> = Vec::new();
    let mut cuts: Vec<(VarnodeId, u64, u64)> = Vec::new();
    let mut work = vec![vn];
    while let Some(v) = work.pop() {
        if chain.contains(&v) {
            continue;
        }
        if chain.len() >= MAX_STEPS {
            return false;
        }
        chain.push(v);
        let Some(value) = data.vbank().get(v) else {
            return false;
        };
        if value.is_constant() || value.is_input() {
            continue;
        }
        let Some(op) = value.get_def().and_then(|d| data.obank().get(d)) else {
            return false;
        };
        match op.code() {
            OpCode::CPUI_COPY
            | OpCode::CPUI_MULTIEQUAL
            | OpCode::CPUI_PIECE
            | OpCode::CPUI_INT_ZEXT => {
                work.extend((0..op.num_input()).filter_map(|k| op.get_in(k)))
            }
            OpCode::CPUI_SUBPIECE => match low_piece(data, op, value.get_size()) {
                Some(low) => work.push(low),
                None => {
                    let (Some(whole), Some(at)) = (op.get_in(0), op.get_in(1)) else {
                        return false;
                    };
                    if !carried(data, whole) {
                        let at = data.vbank().get(at).map_or(0, |c| c.get_offset());
                        cuts.push((whole, at, value.get_size() as u64));
                    }
                }
            },
            OpCode::CPUI_INDIRECT | OpCode::CPUI_CALL | OpCode::CPUI_CALLIND => {}
            _ => return false,
        }
    }
    if cuts.is_empty() {
        return true;
    }
    let elsewhere = |o: &crate::op::PcodeOp| {
        o.code() != OpCode::CPUI_RETURN
            && o.get_out()
                .is_none_or(|out| !chain.contains(&out) && !exits.contains(&out))
    };
    let chain_read = chain.iter().any(|&v| {
        data.vbank().get(v).is_some_and(|n| {
            n.descend_iter()
                .any(|r| data.obank().get(r).is_some_and(elsewhere))
        })
    });
    let cut_read = cuts.iter().any(|&(whole, at, size)| {
        data.vbank().get(whole).is_some_and(|n| {
            n.descend_iter().any(|r| {
                data.obank().get(r).is_some_and(|o| {
                    if !elsewhere(o) {
                        return false;
                    }
                    if o.code() != OpCode::CPUI_SUBPIECE {
                        return true;
                    }
                    let start = o
                        .get_in(1)
                        .and_then(|c| data.vbank().get(c))
                        .map_or(0, |c| c.get_offset());
                    let len = o
                        .get_out()
                        .and_then(|v| data.vbank().get(v))
                        .map_or(0, |v| v.get_size() as u64);
                    start < at + size && at < start + len
                })
            })
        })
    });
    chain_read || cut_read
}

/// Is `vn` a register's state carried along rather than one operation's result:
/// a constant, an input, or the output of a piece, merge, copy, extension or
/// indirect effect? A lane cut from it (a loop accumulator's upper lanes,
/// assembled lane by lane) is what the register held before, not a vector the
/// function computed to return.
fn carried(data: &Funcdata, vn: VarnodeId) -> bool {
    let Some(value) = data.vbank().get(vn) else {
        return false;
    };
    if value.is_constant() || value.is_input() {
        return true;
    }
    value
        .get_def()
        .and_then(|d| data.obank().get(d))
        .is_some_and(|o| {
            matches!(
                o.code(),
                OpCode::CPUI_PIECE
                    | OpCode::CPUI_MULTIEQUAL
                    | OpCode::CPUI_COPY
                    | OpCode::CPUI_INT_ZEXT
                    | OpCode::CPUI_INDIRECT
            )
        })
}

/// When the SUBPIECE `op` cuts `size` bytes out of `PIECE(hi, lo)` that are
/// exactly `lo` or exactly `hi`, that part: the cut is that value itself, not a
/// lane of a wider one.
fn low_piece(data: &Funcdata, op: &crate::op::PcodeOp, size: i32) -> Option<VarnodeId> {
    let at = data.vbank().get(op.get_in(1)?)?;
    if !at.is_constant() {
        return None;
    }
    let whole = data.vbank().get(op.get_in(0)?)?;
    let piece = data.obank().get(whole.get_def()?)?;
    if piece.code() != OpCode::CPUI_PIECE {
        return None;
    }
    let (hi, lo) = (piece.get_in(0)?, piece.get_in(1)?);
    let (hi_size, lo_size) = (
        data.vbank().get(hi)?.get_size(),
        data.vbank().get(lo)?.get_size(),
    );
    match at.get_offset() {
        0 if size == lo_size => Some(lo),
        k if k == lo_size as u64 && size == hi_size => Some(hi),
        _ => None,
    }
}

/// Is `vn`, the `size`-byte register at one exit, a narrower scalar lane with
/// the bytes above it left over on every path: `PIECE(upper, lane)`,
/// `ZEXT(lane)`, or what a call left there, through copies and merges? Each
/// lane's width is noted.
fn whole_register(
    data: &Funcdata,
    vn: VarnodeId,
    size: i32,
    entry: &ParamEntry,
    lanes: &mut Lanes,
    seen: &mut Vec<VarnodeId>,
    steps: &mut usize,
) -> bool {
    if seen.contains(&vn) {
        return true;
    }
    if *steps == 0 {
        return false;
    }
    *steps -= 1;
    seen.push(vn);
    let Some(value) = data.vbank().get(vn) else {
        return false;
    };
    let Some(op) = value.get_def().and_then(|d| data.obank().get(d)) else {
        return false;
    };
    let lane = |v: Option<VarnodeId>, lanes: &mut Lanes, steps: &mut usize| {
        let Some(v) = v else { return false };
        let Some(n) = data.vbank().get(v).map(|l| l.get_size()) else {
            return false;
        };
        let mut found = false;
        if !matches!(n, 4 | 8)
            || n >= size
            || !scalar_lane(data, v, &mut found, &mut Vec::new(), steps)
        {
            return false;
        }
        lanes.note(n, found);
        true
    };
    match op.code() {
        OpCode::CPUI_COPY | OpCode::CPUI_MULTIEQUAL => {
            op.num_input() > 0
                && (0..op.num_input()).all(|k| {
                    op.get_in(k)
                        .is_some_and(|v| whole_register(data, v, size, entry, lanes, seen, steps))
                })
        }
        OpCode::CPUI_PIECE => {
            lane(op.get_in(1), lanes, steps)
                && op
                    .get_in(0)
                    .is_some_and(|hi| stale_upper(data, hi, entry, seen))
        }
        OpCode::CPUI_INT_ZEXT => lane(op.get_in(0), lanes, steps),
        OpCode::CPUI_INDIRECT | OpCode::CPUI_CALL | OpCode::CPUI_CALLIND => true,
        _ => false,
    }
}

/// The scalar float entry of the output list (`XMM0_Qa`) and the wider entries
/// on the same register the `vectorabi` model added, on an image whose default
/// model `vectorabi` widens (x86-64 SysV), whichever model `data` is evaluated
/// under.
fn entries(data: &Funcdata) -> Option<(ParamEntry, Vec<ParamEntry>)> {
    let proto = data.get_func_proto();
    if proto.is_output_locked() || !proto.has_model() {
        return None;
    }
    let arch = data.get_arch();
    let vector = arch.vector_fp.as_ref()?;
    let default = arch.default_fp()?;
    let model = proto.model();
    if !Rc::ptr_eq(vector, model) && !Rc::ptr_eq(default, model) {
        return None;
    }
    let list = model.output_list()?;
    let float = |e: &&ParamEntry| e.get_type() == type_class::TYPECLASS_FLOAT;
    let scalar = list
        .get_entry()
        .iter()
        .filter(float)
        .find(|e| e.get_size() == 8)?
        .clone();
    let wide: Vec<ParamEntry> = list
        .get_entry()
        .iter()
        .filter(float)
        .filter(|e| {
            e.get_size() > 8
                && e.get_space().get_index() == scalar.get_space().get_index()
                && e.get_base() == scalar.get_base()
        })
        .cloned()
        .collect();
    Some((scalar, wide))
}

/// Narrow the function's return to the scalar float in the low lane of the
/// vector register, as the module documentation describes. Runs on the fully
/// checked trials, before the output fill-in.
pub fn narrow_scalar(data: &mut Funcdata, active: &mut ParamActive, returns: &[OpId]) {
    let Some((scalar, wide)) = entries(data) else {
        return;
    };
    let live: Vec<OpId> = returns
        .iter()
        .copied()
        .filter(|&id| {
            data.obank()
                .get(id)
                .is_some_and(|o| !o.is_dead() && o.get_halt_type() == 0)
        })
        .collect();
    if live.is_empty() {
        return;
    }
    let widest = wide
        .iter()
        .max_by_key(|e| e.get_size())
        .cloned()
        .unwrap_or_else(|| scalar.clone());
    // The active trials in the register, with their offsets in it.
    let inside: Vec<(i32, i32)> = (0..active.get_num_trials())
        .filter_map(|i| {
            let t = active.get_trial(i);
            if !t.is_active() {
                return None;
            }
            let off = widest.justified_contain(t.get_address(), t.get_size());
            (off >= 0).then_some((i, off))
        })
        .collect();
    let Some(&(low, _)) = inside.iter().find(|&&(_, off)| off == 0) else {
        return;
    };
    let size = active.get_trial(low).get_size();
    let slot = active.get_trial(low).get_slot();
    let value_at = |id: OpId| data.obank().get(id).and_then(|o| o.get_in(slot));
    if inside.len() == 1 && size > 4 {
        // One trial over the whole register.
        let mut lanes = Lanes::default();
        let proven = live.iter().all(|&id| {
            let mut steps = MAX_STEPS;
            value_at(id).is_some_and(|vn| {
                whole_register(
                    data,
                    vn,
                    size,
                    &widest,
                    &mut lanes,
                    &mut Vec::new(),
                    &mut steps,
                )
            })
        });
        let Some(n) = lanes.width().filter(|_| proven) else {
            return;
        };
        let lane = Address::new(scalar.get_space().clone(), scalar.get_base());
        for &id in &live {
            let Some(op) = data.obank().get(id) else {
                continue;
            };
            let (at, Some(vn)) = (op.get_addr().clone(), op.get_in(slot)) else {
                continue;
            };
            let sub = data.new_op(2, at);
            data.op_set_opcode_code(sub, OpCode::CPUI_SUBPIECE);
            let zero = data.new_constant(4, 0);
            let _ = data.op_set_input(sub, vn, 0);
            let _ = data.op_set_input(sub, zero, 1);
            let Ok(out) = data.new_varnode_out(n, &lane, sub) else {
                continue;
            };
            if let Some(v) = data.vbank_mut().get_mut(out) {
                v.set_write_mask();
            }
            data.op_insert_before(sub, id);
            let _ = data.op_set_input(id, out, slot);
        }
        active.shrink(low, lane, n);
        return;
    }
    // The register refined into pieces: the low lane beside the bytes above.
    let upper: Vec<i32> = inside
        .iter()
        .filter(|&&(_, off)| off >= size)
        .map(|&(i, _)| i)
        .collect();
    if upper.is_empty() || inside.len() != upper.len() + 1 || !matches!(size, 4 | 8) {
        return;
    }
    let mut found = false;
    let scalar_low = live.iter().all(|&id| {
        value_at(id).is_some_and(|vn| {
            scalar_lane(data, vn, &mut found, &mut Vec::new(), &mut { MAX_STEPS })
        })
    });
    if !scalar_low || !found {
        return;
    }
    let carried = upper.iter().all(|&i| {
        let s = active.get_trial(i).get_slot();
        live.iter().all(|&id| {
            data.obank()
                .get(id)
                .and_then(|o| o.get_in(s))
                .is_some_and(|vn| stale_upper(data, vn, &widest, &[]))
        })
    });
    if !carried {
        return;
    }
    for i in upper {
        active.get_trial_mut(i).mark_inactive();
    }
}

#[cfg(test)]
mod tests {
    use super::Lanes;

    #[test]
    fn the_lanes_narrow_to_one_computed_width() {
        let mut lanes = Lanes::default();
        lanes.note(8, false);
        assert_eq!(lanes.width(), None, "a call's leftover alone says nothing");
        lanes.note(8, true);
        lanes.note(8, false);
        assert_eq!(lanes.width(), Some(8));
        lanes.note(4, true);
        assert_eq!(lanes.width(), None, "a float and a double disagree");
    }
}
