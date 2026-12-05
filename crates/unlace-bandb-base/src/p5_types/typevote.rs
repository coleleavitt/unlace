//! (unlace `typevote`) A variable the type passes leave `undefinedN` takes the
//! type its uses vote for.
//!
//! Type propagation leaves a variable `undefinedN` when no typed operation
//! reaches it, and the merge passes add copies after type inference that
//! start untyped, so `undefined4 v4;` printed even where `v4` is shifted into
//! an instruction word. [`ActionTypeVote`] runs once every variable is final,
//! before casts. Every op that writes or reads an instance of a variable
//! whose type is `undefinedN` votes: signed compares, divides, remainders,
//! arithmetic shifts, sign extensions and signed overflow vote signed; the
//! unsigned forms and zero extension vote unsigned; a copy from or to an
//! integer-typed value votes that value's signedness; other integer
//! arithmetic, bitwise operations, shifts and equality tests vote "numeric",
//! which only weighs against float; float operations vote float. Signed or
//! unsigned votes give `int`/`uint` of the variable's size (signed on a tie);
//! float votes at 4 or 8 bytes give `float`/`double`. A variable with no
//! signed, unsigned or winning float vote stays undefined, so arithmetic that
//! does not say a signedness claims none.
//!
//! When a vote weighs two readings of a variable (signed against unsigned, or a
//! float against an integer), it keeps the witness that separates them: a value
//! read both ways, found by `typewitness`. Each witness goes into a run-wide
//! ledger (`VOTE_RECORDS`, one per thread) with the function, the high
//! variable and the reading chosen. `UNLACE_TYPEVOTE_TRACE` prints each one.
//! It changes nothing.
//!
//! The prototype is not changed: a value that reaches a RETURN is skipped,
//! and a parameter takes only an unsigned vote, since an undefined parameter
//! already prints as unsigned in the signature. Type-locked variables are
//! skipped. A piece of a union also prints as `undefinedN`, but its type
//! carries the union's field reads and is kept.

use std::rc::Rc;

use unlace_num::opcodes::OpCode;

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::context::{OpId, VarnodeId};
use crate::dtype::{Datatype, type_metatype};
use crate::funcdata::Funcdata;
use crate::typewitness::{self, Counterexample, Reading};

#[derive(Default)]
struct Votes {
    signed: i32,
    unsigned: i32,
    numeric: i32,
    float: i32,
}

impl Votes {
    fn integer(&mut self, ct: &Datatype, weight: i32) {
        match ct.get_metatype() {
            type_metatype::TYPE_INT => self.signed += weight,
            type_metatype::TYPE_UINT => self.unsigned += weight,
            _ => {}
        }
    }

    /// The vote of `op` on its output (`slot == None`) or input `slot`.
    fn op(&mut self, data: &Funcdata, op: OpId, slot: Option<i32>) {
        use OpCode::*;
        let Some(o) = data.obank().get(op) else {
            return;
        };
        match o.code() {
            CPUI_INT_SLESS | CPUI_INT_SLESSEQUAL | CPUI_INT_SDIV | CPUI_INT_SREM
            | CPUI_INT_SCARRY | CPUI_INT_SBORROW => self.signed += 2,
            CPUI_INT_SEXT if slot == Some(0) => self.signed += 2,
            CPUI_INT_SRIGHT if slot != Some(1) => self.signed += 2,
            CPUI_INT_LESS | CPUI_INT_LESSEQUAL | CPUI_INT_DIV | CPUI_INT_REM | CPUI_INT_CARRY => {
                self.unsigned += 2
            }
            CPUI_INT_ZEXT if slot == Some(0) => self.unsigned += 1,
            CPUI_INT_RIGHT if slot != Some(1) => self.unsigned += 1,
            CPUI_INT_ADD | CPUI_INT_SUB | CPUI_INT_MULT | CPUI_INT_2COMP | CPUI_INT_LEFT
            | CPUI_INT_AND | CPUI_INT_OR | CPUI_INT_XOR | CPUI_INT_NEGATE | CPUI_INT_EQUAL
            | CPUI_INT_NOTEQUAL | CPUI_INT_ZEXT | CPUI_INT_SEXT | CPUI_INT_RIGHT
            | CPUI_INT_SRIGHT => self.numeric += 1,
            CPUI_FLOAT_ADD
            | CPUI_FLOAT_SUB
            | CPUI_FLOAT_MULT
            | CPUI_FLOAT_DIV
            | CPUI_FLOAT_LESS
            | CPUI_FLOAT_LESSEQUAL
            | CPUI_FLOAT_EQUAL
            | CPUI_FLOAT_NOTEQUAL
            | CPUI_FLOAT_NEG
            | CPUI_FLOAT_ABS
            | CPUI_FLOAT_SQRT
            | CPUI_FLOAT_FLOAT2FLOAT
            | CPUI_FLOAT_TRUNC => self.float += 2,
            CPUI_COPY => {
                let other = if slot.is_none() {
                    o.get_in(0)
                } else {
                    o.get_out()
                };
                if let Some(t) = other.and_then(|v| data.vbank().get(v)) {
                    self.integer(t.get_type(), 3);
                }
            }
            _ => {}
        }
    }
}

/// Does `vn` flow into a RETURN, directly or through copies, joins into a
/// register pair, extensions and truncations?
fn reaches_return(data: &Funcdata, vn: VarnodeId, depth: u32) -> bool {
    data.descend_snapshot(vn).into_iter().any(|d| {
        match data.obank().get(d).map(|o| (o.code(), o.get_out())) {
            Some((OpCode::CPUI_RETURN, _)) => true,
            Some((
                OpCode::CPUI_COPY
                | OpCode::CPUI_PIECE
                | OpCode::CPUI_INT_ZEXT
                | OpCode::CPUI_SUBPIECE,
                Some(out),
            )) if depth > 0 => reaches_return(data, out, depth - 1),
            _ => false,
        }
    })
}

/// Is the `UNLACE_TYPEVOTE_TRACE` dump on?
fn trace_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| unlace_base::env::var_os("UNLACE_TYPEVOTE_TRACE").is_some())
}

thread_local! {
    /// The run-wide ledger of ambiguous votes (one per decompiler thread).
    pub(crate) static VOTE_RECORDS: std::cell::RefCell<Vec<VoteRecord>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// One ambiguous vote: the function and high variable it types, its width in
/// bytes, and the witness that separates the reading it chose from the one it
/// rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoteRecord {
    pub(crate) func: u64,
    pub(crate) high: u32,
    pub(crate) size: i32,
    pub(crate) witness: Counterexample,
    /// The voted variable's instances ([`instance_key`]): the high's id changes when later
    /// passes rebuild the high variables, its instances' storage and defining address do not.
    pub(crate) keys: Vec<InstanceKey>,
}

/// One instance of a variable: its space index, offset and size, and the address of the op
/// that defines it (`u64::MAX` for a function input).
pub(crate) type InstanceKey = (i64, u64, i32, u64);

/// The [`InstanceKey`] of `vn`.
pub(crate) fn instance_key(data: &Funcdata, vn: VarnodeId) -> Option<InstanceKey> {
    let v = data.vbank().get(vn)?;
    let at = v.get_addr();
    let def = match v.get_def() {
        Some(op) => data.obank().get(op)?.get_addr().get_offset(),
        None => u64::MAX,
    };
    Some((at.get_space()?.get_index() as i64, at.get_offset(), v.get_size(), def))
}

/// Print a recorded witness when `UNLACE_TYPEVOTE_TRACE` is set: the value, how
/// it reads as a signed integer, an unsigned integer and a float of its width,
/// and the two readings the vote weighed. It changes nothing.
fn trace_witness(rec: &VoteRecord) {
    if !trace_on() {
        return;
    }
    let w = &rec.witness;
    let size = rec.size;
    let bytes = w.width_bits / 8;
    let signed = typewitness::signed_value(w.value, w.width_bits);
    let float = typewitness::float_value(w.value, bytes)
        .map_or_else(|| String::from("n/a"), |f| format!("{f:e}"));
    eprintln!(
        "typevote: undefined{size} at {:#x} high {}: {:?} vs {:?}: witness {:#x} reads {signed} signed, {} unsigned, {float} float; chose {:?}",
        rec.func, rec.high, w.chosen, w.rejected, w.value, w.value, w.chosen
    );
}

/// The comment text for the last recorded vote on `high` of the function at
/// `func`, when that vote weighed two readings. The printer shows it above the
/// declaration under `typewitness`.
pub fn witness_text(func: u64, high: u32) -> Option<String> {
    VOTE_RECORDS.with(|records| {
        records
            .borrow()
            .iter()
            .rev()
            .find(|rec| rec.func == func && rec.high == high)
            .map(record_text)
    })
}

/// The comment text for the last recorded vote of the function at `func` on a variable one of
/// whose instances is among `keys` ([`instance_key`]). Unlike [`witness_text`] it does not
/// depend on the high variable's id, which the passes after the vote renumber.
pub(crate) fn witness_text_for_instances(func: u64, keys: &[InstanceKey]) -> Option<String> {
    VOTE_RECORDS.with(|records| {
        records
            .borrow()
            .iter()
            .rev()
            .find(|rec| rec.func == func && rec.keys.iter().any(|k| keys.contains(k)))
            .map(record_text)
    })
}

/// [`witness_text_for_instances`] for the high variable `high` of `data`.
pub fn witness_text_at(data: &Funcdata, high: crate::context::HighVariableId) -> Option<String> {
    let h = data.high_bank().get(high)?;
    let keys: Vec<InstanceKey> = (0..h.num_instances())
        .filter_map(|i| instance_key(data, h.get_instance(i)))
        .collect();
    witness_text_for_instances(data.get_address().get_offset(), &keys)
}

fn record_text(rec: &VoteRecord) -> String {
    let w = &rec.witness;
    let float = typewitness::float_value(w.value, w.width_bits / 8)
        .map_or_else(|| String::from("n/a"), |f| format!("{f:e}"));
    format!(
        "/* typewitness: {:#x} reads {} signed, {} unsigned, {float} float; chose {:?} over {:?} */",
        w.value,
        typewitness::signed_value(w.value, w.width_bits),
        w.value,
        w.chosen,
        w.rejected
    )
}

/// The type a vote settled on, with the witness when the vote weighed two readings.
struct Voted {
    ty: Rc<Datatype>,
    witness: Option<Counterexample>,
}

/// The voted type for the variable made of `instances`, all of `size` bytes.
fn vote(data: &Funcdata, instances: &[VarnodeId], size: i32) -> Option<Voted> {
    let mut v = Votes::default();
    for &vn in instances {
        let n = data.vbank().get(vn)?;
        if let Some(def) = n.get_def() {
            v.op(data, def, None);
        }
        for d in data.descend_snapshot(vn) {
            let slot = data
                .obank()
                .get(d)
                .and_then(|o| (0..o.num_input()).find(|&i| o.get_in(i) == Some(vn)));
            v.op(data, d, slot);
        }
    }
    let types = data.get_arch().types()?;
    let ints = v.signed + v.unsigned + v.numeric;
    let bits = (size.clamp(1, 8) as u32) * 8;
    if v.float > 0 && v.float >= ints && matches!(size, 4 | 8) {
        // Floats win over the integer reading: the witness separates the float
        // from the signed integer it rejects.
        let witness = (ints > 0)
            .then(|| typewitness::counterexample(bits, Reading::Float, Reading::Signed))
            .flatten();
        return types
            .get_base(size, type_metatype::TYPE_FLOAT)
            .ok()
            .map(|ty| Voted { ty, witness });
    }
    if v.signed == 0 && v.unsigned == 0 {
        return None;
    }
    let (meta, chosen, rejected) = if v.unsigned > v.signed {
        (type_metatype::TYPE_UINT, Reading::Unsigned, Reading::Signed)
    } else {
        (type_metatype::TYPE_INT, Reading::Signed, Reading::Unsigned)
    };
    // Both signednesses voted: the sign-bit witness separates them. Otherwise an
    // integer choice against a float vote is separated by the float witness.
    let witness = if v.signed > 0 && v.unsigned > 0 {
        typewitness::counterexample(bits, chosen, rejected)
    } else if v.float > 0 {
        typewitness::counterexample(bits, chosen, Reading::Float)
    } else {
        None
    };
    types
        .get_base(size, meta)
        .ok()
        .map(|ty| Voted { ty, witness })
}

/// Type each leftover undefined variable by its uses (see the module docs).
pub struct ActionTypeVote {
    base: ActionBase,
}

impl ActionTypeVote {
    pub fn boxed(g: &str) -> Box<dyn Action> {
        Box::new(ActionTypeVote {
            base: ActionBase::new(0, "typevote", g),
        })
    }
}

impl Action for ActionTypeVote {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Action>> {
        grouplist.contains(self.get_group()).then(|| {
            Box::new(ActionTypeVote {
                base: self.base.clone(),
            }) as Box<dyn Action>
        })
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        unlace_middle::debug_assert_settled!(data, Merge);
        if !data
            .get_arch()
            .unlace_options
            .get::<crate::typevote::TypeVote>()
            .0
        {
            return 0;
        }
        // A rerun of the same function (a restart, a second decompile in this thread) starts
        // its ledger afresh.
        let func = data.get_address().get_offset();
        VOTE_RECORDS.with(|r| r.borrow_mut().retain(|rec| rec.func != func));
        let mut seen = std::collections::BTreeSet::new();
        let all: Vec<VarnodeId> = data.vbank().iter_loc().collect();
        for vn in all {
            let Some(h) = data.vbank().get(vn).and_then(|v| v.get_high()) else {
                continue;
            };
            if !seen.insert(h) {
                continue;
            }
            let Some(ht) = data.high_get_type(vn) else {
                continue;
            };
            if ht.get_metatype() != type_metatype::TYPE_UNKNOWN
                || !matches!(ht.get_size(), 1 | 2 | 4 | 8)
            {
                continue;
            }
            let Some(hv) = data.high_bank().get(h) else {
                continue;
            };
            let instances: Vec<VarnodeId> = (0..hv.num_instances())
                .map(|i| hv.get_instance(i))
                .collect();
            if instances.iter().any(|&i| {
                data.vbank().get(i).is_none_or(|n| {
                    n.is_type_lock() || n.is_constant() || n.get_size() != ht.get_size()
                })
            }) {
                continue;
            }
            let input = instances
                .iter()
                .any(|&i| data.vbank().get(i).is_some_and(|n| n.is_input()));
            if instances.iter().any(|&i| reaches_return(data, i, 3)) {
                continue;
            }
            let Some(voted) = vote(data, &instances, ht.get_size()) else {
                continue;
            };
            if input && voted.ty.get_metatype() != type_metatype::TYPE_UINT {
                continue;
            }
            let ct = voted.ty;
            if let Some(w) = voted.witness {
                let rec = VoteRecord {
                    func: data.get_address().get_offset(),
                    high: h.0,
                    size: ht.get_size(),
                    witness: w,
                    keys: instances
                        .iter()
                        .filter_map(|&i| instance_key(data, i))
                        .collect(),
                };
                trace_witness(&rec);
                VOTE_RECORDS.with(|r| r.borrow_mut().push(rec));
            }
            for i in instances {
                if let Some(n) = data.vbank_mut().get_mut(i) {
                    n.update_type(Rc::clone(&ct));
                }
            }
            if let Some(hh) = data.high_bank_mut().get_mut(h) {
                hh.type_dirty();
            }
            self.base.count += 1;
        }
        0
    }
}

crate::unlace_flag!(
    /// (unlace `typevote`) A variable left `undefinedN` takes the type the ops
    /// on it vote for (`p5_types/typevote.rs`). Default on.
    TypeVote,
    "typevote",
    "Type vote for leftover undefined variables",
    unset: false,
    shipped: true
);

#[cfg(test)]
mod witness_text_tests {
    use super::*;

    #[test]
    fn witness_text_finds_the_last_vote_on_a_high() {
        let rec = VoteRecord {
            func: 0x1000,
            high: 7,
            size: 4,
            witness: Counterexample {
                value: 1,
                width_bits: 32,
                chosen: Reading::Float,
                rejected: Reading::Signed,
            },
            keys: vec![(1, 0x20, 4, 0x1004)],
        };
        VOTE_RECORDS.with(|r| r.borrow_mut().push(rec));
        let text = witness_text(0x1000, 7).expect("the vote on high 7 was recorded");
        assert!(text.starts_with("/* typewitness: 0x1 reads 1 signed, 1 unsigned"));
        assert!(text.ends_with("chose Float over Signed */"));
        assert_eq!(witness_text(0x1000, 8), None);
        assert_eq!(witness_text(0x2000, 7), None);
    }

    #[test]
    fn witness_text_follows_the_instances_when_the_high_is_renumbered() {
        // The vote saw the variable as high 7; a later pass renumbered it, but one of its
        // instances is still the register at 0x20 written at 0x1004.
        VOTE_RECORDS.with(|r| {
            r.borrow_mut().push(VoteRecord {
                func: 0x1000,
                high: 7,
                size: 4,
                witness: Counterexample {
                    value: 1,
                    width_bits: 32,
                    chosen: Reading::Float,
                    rejected: Reading::Signed,
                },
                keys: vec![(1, 0x20, 4, 0x1004)],
            })
        });
        let same = [(1, 0x20, 4, 0x1004), (1, 0x30, 4, 0x1010)];
        let text = witness_text_for_instances(0x1000, &same).expect("an instance matches");
        assert!(text.starts_with("/* typewitness: 0x1 reads 1 signed"));
        // The same storage written elsewhere, or another size, is another variable.
        assert_eq!(witness_text_for_instances(0x1000, &[(1, 0x20, 4, 0x1008)]), None);
        assert_eq!(witness_text_for_instances(0x1000, &[(1, 0x20, 8, 0x1004)]), None);
        assert_eq!(witness_text_for_instances(0x2000, &same), None);
    }
}
