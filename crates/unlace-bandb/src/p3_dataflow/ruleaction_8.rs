//! Port of `decompiler/cpp/ruleaction.cc` lines 9804-11032 — the eighth batch of
//! `Rule` classes, in C++ definition order:
//!
//! 1. [`RuleUnsigned2Float`]   — recover an unsigned int→float conversion
//! 2. [`RuleInt2FloatCollapse`] — collapse converging FLOAT_INT2FLOAT paths
//! 3. [`RuleFuncPtrEncoding`]  — strip ARM/THUMB low-bit masking on func ptrs
//! 4. [`RuleThreeWayCompare`]  — simplify three-way comparison expressions
//! 5. [`RulePopcountBoolXor`]  — boolean combinations through POPCOUNT
//! 6. [`RulePiecePathology`]   — detect pathological register concatenations
//! 7. [`RuleXorSwap`]          — simplify limited XOR chains
//! 8. [`RuleLzcountShiftBool`] — `lzcount(X) >> c => X == 0`
//! 9. [`RuleFloatSign`]        — float sign-bit manipulation → FLOAT_ABS/FLOAT_NEG
//! 10. [`RuleFloatSignCleanup`]— same, driven off the Varnode data-type
//! 11. [`RuleOrCompare`]       — `(V|W) == 0 => (V==0)&&(W==0)`
//! 12. [`RuleExpandLoad`]      — widen a LOAD to match its pointer data-type
//!
//! Each rule keeps its exact C++ `name()` string (carried as the [`RuleState`]
//! name at registration), `getOpList` contents and `applyOp` body structure (see
//! the porter rules in the wave brief).  These structs are stateless, matching
//! the C++ `Rule` subclasses which add no members; per-rule engine state
//! (counts/breakpoints/flags) lives in the [`RuleState`] the owning
//! [`ActionPool`] holds.  [`specs`] lists the rules in C++ definition order for
//! the W8 `universalAction` assembler.
//!
//! # Cross-wave stubs (the parts that cannot transcribe end-to-end yet)
//!
//! The rule *bodies* are transcribed verbatim; where a body reaches a subsystem
//! that later waves own, the call is routed through a `// STUB`-noted local
//! helper that returns the C++ guard's *failing* value, so the rule becomes a
//! faithful no-op exactly when (and only when) that guard would block it.  None
//! of these helpers invents type/flow/call behavior.
//!
//! * **STUB(W6) — opcode → `TypeOp`.**  `data.opSetOpcode(op, OPC)` resolves
//!   `glb->inst[OPC]` (the interned behavioral class carrying the op-code's
//!   property-flag word).  That table is W6; [`resolve_typeop`] reproduces the
//!   flag words for exactly the op-codes these rules set, copied verbatim from
//!   `typeop.cc`, and [`rule_set_opcode`] feeds them to the ported
//!   `Funcdata::op_set_opcode`.  This is the same local-stub pattern `flow.rs`
//!   uses (`FlowEnvironment::resolve_typeop`).
//! * **STUB(W3) — `newUniqueOut`.**  `Funcdata::op_set_output` is gated behind a
//!   missing `banks_mut()` split-borrow accessor (it returns `Err`), so the
//!   `newUniqueOut` composite (`newUnique` + `opSetOutput`) cannot complete.
//!   Rules that build a fresh op with a unique output
//!   (`RuleUnsigned2Float`/`RuleInt2FloatCollapse`/`RuleLzcountShiftBool`/
//!   `RuleOrCompare`/`RuleExpandLoad`) bail at that point via
//!   [`new_unique_out`] returning the stub error.  Recorded as losses.
//! * **STUB(W6) — type queries.**  `TypeOpFloatInt2Float::preferredZextSize`,
//!   `Varnode::getTypeReadFacing`/`getTypeDefFacing`, and `TypePointer::getPtrTo`
//!   are W6.  The local [`preferred_zext_size`] helper returns the guard-failing
//!   value so the dependent rules no-op.  `TypeOp::floatSignManipulation` is now
//!   wired to [`crate::typeop::float_sign_manipulation`] (the local
//!   [`float_sign_manipulation`] adapter extracts the op-code + constant slot-1),
//!   so `RuleFloatSign`/`RuleFloatSignCleanup` recognize `x & 0x7fff.. => ABS`
//!   and `x ^ 0x8000.. => -x` (Floating-point cast #10, Relative pointers #7).
//!
//! NEXT-LOCUS (not a float rule, so out of this wave's scope):
//! * **Floating-point convert #3** — `ulconv_win` prints `(void)` /
//!   `(float8)(uint8)(v1 - 0x10)` instead of `ulconv_win(uint8 llval)` /
//!   `(float8)(llval - 0x10)`.  The `map param 0 [register,8,8] uint8 llval`
//!   storage lock is not reflected in the recovered prototype (the rcx param
//!   stays a free `v1`), so the `(uint8)` cast is forced.  Locus: console
//!   `IfcMapParam` -> `FuncProto::setParam` register-storage param lock reaching
//!   `ActionFuncLink`/param recovery, NOT a float rule.
//! * **Mixed float/int #1** — `dldlll`'s first arg recovers as `xunknown4`
//!   (`CONCAT44(v1,a0)`) instead of `float8 a0`; the 8-byte float register pair
//!   is not merged.  Locus: float-register-pair param type recovery / merge,
//!   NOT a float-conversion ruleaction.
//! * **`FlowBlock::findCondition` (formerly STUB(W3-block)).**  Used only by
//!   `RuleInt2FloatCollapse`; transcribed here as the local [`find_condition`]
//!   helper (faithful to `block.cc:839`), so that rule now completes.
//! * **STUB(W4) — `FuncCallSpecs`.**  The W4 `Architecture` skeleton has no
//!   call-spec table, so `RulePiecePathology` no-ops.  (`funcptr_align` was the
//!   other half of this note; it is now read live from the architecture, so
//!   `RuleFuncPtrEncoding` completes on every cspec that declares `<funcptr>`.)

use std::rc::Rc;

use unlace_base::address::{calc_mask, leastsigbit_set, mostsigbit_set, popcount};
use unlace_base::error::UnlaceResult;
use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule, RuleSpec};
use crate::context::{OpId, TypeOp, VarnodeId};
use crate::dtype::Datatype;
use crate::funcdata::Funcdata;

/// The stage group every rule in this batch registers against (the C++
/// `Rule::getGroup()` for these classes is the analysis family; the worked
/// `DummyConstFold` example uses the same string).  `clone_rule` gates on it.
const RULE_GROUP: &str = "analysis";

// =============================================================================
// Local STUB helpers (see the module docs)
// =============================================================================

/// Resolve an [`OpCode`] to the [`TypeOp`] behavioral class the C++
/// `opSetOpcode` fetches from `glb->inst[opc]`.
///
/// The property-flag word (which `PcodeOp::setOpcode` caches into the op's
/// `flags`, and which then governs `code()`/`isBoolOutput()`/`isCommutative()`
/// of the rewritten op) comes from the canonical port of that table
/// ([`crate::typeop::seam_type_op_for`], reproduced verbatim from `typeop.cc`),
/// which answers for every op-code.
#[doc(hidden)]
pub fn resolve_typeop(opc: OpCode) -> TypeOp {
    crate::typeop::seam_type_op_for(opc)
}

/// `data.opSetOpcode(op, opc)` — the C++ `Funcdata::opSetOpcode(PcodeOp*,OpCode)`
/// overload, resolving the op-code to its W6 [`TypeOp`] via [`resolve_typeop`].
/// // STUB(W6): `glb->inst[opc]`.
#[doc(hidden)]
pub fn rule_set_opcode(data: &mut Funcdata, op: OpId, opc: OpCode) {
    data.op_set_opcode(op, resolve_typeop(opc));
}

/// `data.newUniqueOut(s, op)` — allocate a fresh unique-space output Varnode for
/// `op` (C++ `Funcdata::newUniqueOut`).
///
/// STUB(W3): the C++ body is `Varnode *outvn = newUnique(s); opSetOutput(op,outvn)`.
/// `Funcdata::op_set_output` is itself gated behind a not-yet-ported `banks_mut`
/// split-borrow accessor and returns `Err`; this surface propagates that error so
/// the dependent rule aborts its transformation cleanly.  Recorded as a loss.
fn new_unique_out(data: &mut Funcdata, s: int4, op: OpId) -> UnlaceResult<VarnodeId> {
    let outvn = data.new_unique(s, None);
    data.op_set_output(op, outvn)?;
    Ok(outvn)
}

/// Lone descendant of a Varnode (C++ `Varnode::loneDescend`): the single reading
/// op, or `None` if there are zero or more than one.
fn lone_descend(data: &Funcdata, vn: VarnodeId) -> Option<OpId> {
    let v = data.vbank().get(vn).expect("lone_descend: stale vn");
    let mut iter = v.descend_iter();
    let first = iter.next()?;
    if iter.next().is_some() {
        return None; // More than 1 descendant
    }
    Some(first)
}

/// Snapshot the descendant op ids of a Varnode in beginDescend order, so the
/// rule can iterate while mutating (the C++ holds a `list::const_iterator`).
fn descend_ops(data: &Funcdata, vn: VarnodeId) -> Vec<OpId> {
    data.vbank()
        .get(vn)
        .expect("descend_ops: stale vn")
        .descend_iter()
        .collect()
}

/// Last op of a basic block (C++ `BlockBasic::lastOp` = `op.back()`); `None` for
/// an empty block or a non-basic FlowBlock.
fn last_op_of(data: &Funcdata, bl: crate::context::BlockId) -> Option<OpId> {
    match data.bblocks_ref().block(bl).kind() {
        crate::block::BlockKind::Basic(bd) => bd.op_tail,
        _ => None,
    }
}

/// `FlowBlock::findCondition(bl1, edge1, bl2, edge2, slot1)` (C++ `block.cc:839`).
///
/// Find the conditional block that decides between two control-flow edges.  There
/// must be a unique path from the conditional block through the first edge, and a
/// second unique path through the second edge; otherwise `None`.  On success the
/// output slot of the conditional leading to the first edge is returned alongside
/// the block id (the C++ passes this back through `slot1`).
fn find_condition(
    data: &Funcdata,
    mut bl1: crate::context::BlockId,
    mut edge1: int4,
    mut bl2: crate::context::BlockId,
    mut edge2: int4,
) -> Option<(crate::context::BlockId, int4)> {
    let g = data.bblocks_ref();
    let mut cond = g.block(bl1).get_in(edge1);
    while g.block(cond).size_out() != 2 {
        if g.block(cond).size_out() != 1 {
            return None;
        }
        bl1 = cond;
        edge1 = 0;
        cond = g.block(bl1).get_in(0);
    }
    while cond != g.block(bl2).get_in(edge2) {
        bl2 = g.block(bl2).get_in(edge2);
        if g.block(bl2).size_out() != 1 {
            return None;
        }
        edge2 = 0;
    }
    let slot1 = g.block(bl1).get_in_rev_index(edge1);
    Some((cond, slot1))
}

/// C++ `Varnode::getSpaceFromConst` (`varnode.hh:427`): decode the AddrSpace a
/// constant-space Varnode encodes (the LOAD/STORE space operand).  The C++ stores
/// the raw `AddrSpace *` in the offset; the Rust port (LOSS-015) stores the
/// space's manager index, resolved back here through the function's space manager.
fn space_from_const(data: &Funcdata, vn: VarnodeId) -> Option<Rc<unlace_base::space::AddrSpace>> {
    let idx = data.vbank().get(vn)?.get_offset();
    let manage = data.get_arch().manage();
    if idx >= manage.num_spaces() as uintb {
        return None;
    }
    manage.get_space(idx as i32).map(Rc::clone)
}

/// `TypeOp::floatSignManipulation(op)` (C++ `typeop.cc:154`): classify `op` as a
/// floating-point sign-bit manipulation and return the equivalent FLOAT_ABS /
/// FLOAT_NEG op-code, or `CPUI_MAX` if it is not one.
///
/// The classifier proper lives in [`crate::typeop::float_sign_manipulation`]
/// (`x & 0x7fff.. => ABS`, `x ^ 0x8000.. => NEG`).  This adapter extracts the
/// op-code and the constant slot-1 `(size, offset)` (`op->getIn(1)` when constant)
/// the C++ inspects, then delegates — matching the C++ which reads `op->getIn(1)`
/// for both INT_AND and INT_XOR.
///
/// (unlace) Returns the mask's slot with the op-code, the input the caller
/// removes. Besides a constant slot 1, the mask may be a lane of a read-only
/// RAM read in either slot ([`crate::floatpoolconst::read_only_bits`]): SSE
/// `andps`/`xorps` take their `fabs`/negation mask from `.rodata`, and with
/// `option readonly` off it is never folded to the constant the C++ expects.
fn float_sign_manipulation(data: &Funcdata, op: OpId) -> (OpCode, int4) {
    let o = data.obank().get(op).expect("fsm: stale op");
    let opc = o.code();
    // The classifier only fires for INT_AND / INT_XOR with a constant slot 1; for
    // any other op-code in1 is irrelevant, so resolve it lazily.
    if opc != OpCode::CPUI_INT_AND && opc != OpCode::CPUI_INT_XOR {
        return (OpCode::CPUI_MAX, 1);
    }
    let in1 = o.get_in(1);
    let in1const = in1.and_then(|vn| {
        let v = data.vbank().get(vn).expect("fsm: in1 vn");
        if v.is_constant() {
            Some((v.get_size(), v.get_offset()))
        } else {
            None
        }
    });
    if in1const.is_some() {
        return (crate::typeop::float_sign_manipulation(opc, in1const), 1);
    }
    for slot in [1, 0] {
        let bits = o
            .get_in(slot)
            .and_then(|vn| crate::floatpoolconst::read_only_bits(data, vn));
        if bits.is_none() {
            continue;
        }
        let res = crate::typeop::float_sign_manipulation(opc, bits);
        if res != OpCode::CPUI_MAX {
            return (res, slot);
        }
    }
    (OpCode::CPUI_MAX, 1)
}

/// `TypeOpFloatInt2Float::preferredZextSize(inSize)` (C++ `typeop.cc:1893`): the
/// preferred size for the INT_ZEXT feeding an unsigned FLOAT_INT2FLOAT.
///
/// Full upstream body (the W6 stub note no longer
/// applies — `RuleUnsigned2Float`/`RuleInt2FloatCollapse` complete through
/// `new_unique_out`, so the exact zext size is load-bearing).
fn preferred_zext_size(in_size: int4) -> int4 {
    if in_size < 4 {
        4
    } else if in_size < 8 {
        8
    } else {
        in_size + 1
    }
}

/// `data.getArch()->funcptr_align` (C++) — the bit position decoded from the
/// compiler spec's `<funcptr align="N"/>`, 0 when the cspec declares none.
fn funcptr_align(data: &Funcdata) -> int4 {
    data.get_arch().funcptr_align
}

/// Helper: the LESSEQUAL op-code corresponding to a LESS op-code (C++
/// `(OpCode)(lessform+1)`).  The CPUI enum lays each `*_LESS` immediately before
/// its `*_LESSEQUAL`, so the C++ uses `lessform+1`.  Replicated explicitly
/// (rather than via raw arithmetic on the enum) for type-safety while preserving
/// the exact mapping.
fn lessequal_after(opc: OpCode) -> OpCode {
    match opc {
        OpCode::CPUI_INT_LESS => OpCode::CPUI_INT_LESSEQUAL,
        OpCode::CPUI_INT_SLESS => OpCode::CPUI_INT_SLESSEQUAL,
        OpCode::CPUI_FLOAT_LESS => OpCode::CPUI_FLOAT_LESSEQUAL,
        other => panic!("lessequal_after: not a LESS op-code: {other:?}"),
    }
}

// =============================================================================
// RuleUnsigned2Float (ruleaction.cc:9804)
// =============================================================================

/// \brief Recover an unsigned integer to floating-point conversion
/// (C++ `RuleUnsigned2Float`, name `"unsigned2float"`).
pub struct RuleUnsigned2Float;

impl Rule for RuleUnsigned2Float {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_FLOAT_INT2FLOAT]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RuleUnsigned2Float))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let invn = data
            .obank()
            .get(op)
            .expect("u2f: stale op")
            .get_in(0)
            .expect("u2f: null in0");
        if !data
            .vbank()
            .get(invn)
            .expect("u2f: stale invn")
            .is_written()
        {
            return 0;
        }
        let orop = data
            .vbank()
            .get(invn)
            .expect("u2f")
            .get_def()
            .expect("u2f: invn def");
        if data.obank().get(orop).expect("u2f: stale orop").code() != OpCode::CPUI_INT_OR {
            return 0;
        }
        let or_in0 = data
            .obank()
            .get(orop)
            .expect("u2f")
            .get_in(0)
            .expect("u2f: orop in0");
        let or_in1 = data
            .obank()
            .get(orop)
            .expect("u2f")
            .get_in(1)
            .expect("u2f: orop in1");
        if !data.vbank().get(or_in0).expect("u2f").is_written()
            || !data.vbank().get(or_in1).expect("u2f").is_written()
        {
            return 0;
        }
        let mut shiftop = data
            .vbank()
            .get(or_in0)
            .expect("u2f")
            .get_def()
            .expect("u2f: in0 def");
        let andop;
        if data.obank().get(shiftop).expect("u2f").code() != OpCode::CPUI_INT_RIGHT {
            andop = shiftop;
            shiftop = data
                .vbank()
                .get(or_in1)
                .expect("u2f")
                .get_def()
                .expect("u2f: in1 def");
        } else {
            andop = data
                .vbank()
                .get(or_in1)
                .expect("u2f")
                .get_def()
                .expect("u2f: in1 def");
        }
        if data.obank().get(shiftop).expect("u2f").code() != OpCode::CPUI_INT_RIGHT {
            return 0;
        }
        // Shift right by exactly 1
        let sh_in1 = data
            .obank()
            .get(shiftop)
            .expect("u2f")
            .get_in(1)
            .expect("u2f: shift in1");
        if !data.vbank().get(sh_in1).expect("u2f").constant_match(1) {
            return 0;
        }
        let basevn = data
            .obank()
            .get(shiftop)
            .expect("u2f")
            .get_in(0)
            .expect("u2f: shift in0");
        if data.vbank().get(basevn).expect("u2f").is_free() {
            return 0;
        }
        let mut andop = andop;
        if data.obank().get(andop).expect("u2f").code() == OpCode::CPUI_INT_ZEXT {
            let zin = data
                .obank()
                .get(andop)
                .expect("u2f")
                .get_in(0)
                .expect("u2f: zext in0");
            if !data.vbank().get(zin).expect("u2f").is_written() {
                return 0;
            }
            andop = data
                .vbank()
                .get(zin)
                .expect("u2f")
                .get_def()
                .expect("u2f: zext def");
        }
        if data.obank().get(andop).expect("u2f").code() != OpCode::CPUI_INT_AND {
            return 0;
        }
        // Mask off least significant bit
        let and_in1 = data
            .obank()
            .get(andop)
            .expect("u2f")
            .get_in(1)
            .expect("u2f: and in1");
        if !data.vbank().get(and_in1).expect("u2f").constant_match(1) {
            return 0;
        }
        let mut vn = data
            .obank()
            .get(andop)
            .expect("u2f")
            .get_in(0)
            .expect("u2f: and in0");
        if basevn != vn {
            if !data.vbank().get(vn).expect("u2f").is_written() {
                return 0;
            }
            let subop = data
                .vbank()
                .get(vn)
                .expect("u2f")
                .get_def()
                .expect("u2f: vn def");
            if data.obank().get(subop).expect("u2f").code() != OpCode::CPUI_SUBPIECE {
                return 0;
            }
            let sub_in1 = data
                .obank()
                .get(subop)
                .expect("u2f")
                .get_in(1)
                .expect("u2f: sub in1");
            if data.vbank().get(sub_in1).expect("u2f").get_offset() != 0 {
                return 0;
            }
            vn = data
                .obank()
                .get(subop)
                .expect("u2f")
                .get_in(0)
                .expect("u2f: sub in0");
            if basevn != vn {
                return 0;
            }
        }
        let outvn = data
            .obank()
            .get(op)
            .expect("u2f")
            .get_out()
            .expect("u2f: op out");
        for addop in descend_ops(data, outvn) {
            if data.obank().get(addop).expect("u2f").code() != OpCode::CPUI_FLOAT_ADD {
                continue;
            }
            if data.obank().get(addop).expect("u2f").get_in(0) != Some(outvn) {
                continue;
            }
            if data.obank().get(addop).expect("u2f").get_in(1) != Some(outvn) {
                continue;
            }
            let base_size = data.vbank().get(basevn).expect("u2f").get_size();
            let addr = data.obank().get(addop).expect("u2f").get_addr().clone();
            let zextop = data.new_op(1, addr);
            rule_set_opcode(data, zextop, OpCode::CPUI_INT_ZEXT);
            //   -- STUB(W3): newUniqueOut; STUB(W6): preferredZextSize.
            match new_unique_out(data, preferred_zext_size(base_size), zextop) {
                Ok(zextout) => {
                    rule_set_opcode(data, addop, OpCode::CPUI_FLOAT_INT2FLOAT);
                    data.op_remove_input(addop, 1);
                    data.op_set_input(zextop, basevn, 0)
                        .expect("u2f: opSetInput");
                    data.op_set_input(addop, zextout, 0)
                        .expect("u2f: opSetInput");
                    data.op_insert_before(zextop, addop);
                    return 1;
                }
                Err(_) => {
                    // STUB(W3): newUniqueOut unavailable; abort this transformation.
                    return 0;
                }
            }
        }
        0
    }
}

// =============================================================================
// RuleInt2FloatCollapse (ruleaction.cc:9866)
// =============================================================================

/// \brief Collapse equivalent FLOAT_INT2FLOAT computations along converging
/// data-flow paths (C++ `RuleInt2FloatCollapse`, name `"int2floatcollapse"`).
pub struct RuleInt2FloatCollapse;

impl Rule for RuleInt2FloatCollapse {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_FLOAT_INT2FLOAT]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RuleInt2FloatCollapse))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let in0 = data
            .obank()
            .get(op)
            .expect("i2fc: stale op")
            .get_in(0)
            .expect("i2fc: null in0");
        if !data.vbank().get(in0).expect("i2fc").is_written() {
            return 0;
        }
        let zextop = data
            .vbank()
            .get(in0)
            .expect("i2fc")
            .get_def()
            .expect("i2fc: in0 def");
        if data.obank().get(zextop).expect("i2fc").code() != OpCode::CPUI_INT_ZEXT {
            return 0;
        }
        let basevn = data
            .obank()
            .get(zextop)
            .expect("i2fc")
            .get_in(0)
            .expect("i2fc: zext in0");
        if data.vbank().get(basevn).expect("i2fc").is_free() {
            return 0;
        }
        let opout = data
            .obank()
            .get(op)
            .expect("i2fc")
            .get_out()
            .expect("i2fc: op out");
        let multiop = match lone_descend(data, opout) {
            Some(m) => m,
            None => return 0,
        };
        // Output comes together with 1 other flow
        if data.obank().get(multiop).expect("i2fc").code() != OpCode::CPUI_MULTIEQUAL {
            return 0;
        }
        if data.obank().get(multiop).expect("i2fc").num_input() != 2 {
            return 0;
        }
        let slot = data.obank().get(multiop).expect("i2fc").get_slot(opout);
        let otherout = data
            .obank()
            .get(multiop)
            .expect("i2fc")
            .get_in(1 - slot)
            .expect("i2fc: multiop other in");
        if !data.vbank().get(otherout).expect("i2fc").is_written() {
            return 0;
        }
        let op2 = data
            .vbank()
            .get(otherout)
            .expect("i2fc")
            .get_def()
            .expect("i2fc: otherout def");
        // The other flow must be a signed FLOAT_INT2FLOAT
        if data.obank().get(op2).expect("i2fc").code() != OpCode::CPUI_FLOAT_INT2FLOAT {
            return 0;
        }
        // taking the same input
        if Some(basevn) != data.obank().get(op2).expect("i2fc").get_in(0) {
            return 0;
        }
        // int4 dir2unsigned;  // Control path to unsigned conversion
        let outbl = data
            .obank()
            .get(multiop)
            .expect("i2fc")
            .get_parent()
            .expect("i2fc: multiop parent");
        let (cond, dir2unsigned) = match find_condition(data, outbl, slot, outbl, 1 - slot) {
            Some(pair) => pair,
            None => return 0,
        };
        let cbranch = match last_op_of(data, cond) {
            Some(c) => c,
            None => return 0,
        };
        if data.obank().get(cbranch).expect("i2fc").code() != OpCode::CPUI_CBRANCH {
            return 0;
        }
        let cbr_in1 = match data.obank().get(cbranch).expect("i2fc").get_in(1) {
            Some(v) => v,
            None => return 0,
        };
        if !data.vbank().get(cbr_in1).expect("i2fc").is_written() {
            return 0;
        }
        if data.obank().get(cbranch).expect("i2fc").is_boolean_flip() {
            return 0;
        }
        let compare = data
            .vbank()
            .get(cbr_in1)
            .expect("i2fc")
            .get_def()
            .expect("i2fc: cbranch cond def");
        if data.obank().get(compare).expect("i2fc").code() != OpCode::CPUI_INT_SLESS {
            return 0;
        }
        let cmp_in0 = data
            .obank()
            .get(compare)
            .expect("i2fc")
            .get_in(0)
            .expect("i2fc: compare in0");
        let cmp_in1 = data
            .obank()
            .get(compare)
            .expect("i2fc")
            .get_in(1)
            .expect("i2fc: compare in1");
        let basevn_size = data.vbank().get(basevn).expect("i2fc").get_size();
        // If condition is (basevn < 0)
        if data.vbank().get(cmp_in1).expect("i2fc").constant_match(0) {
            if cmp_in0 != basevn {
                return 0;
            }
            // True branch must be the unsigned FLOAT_INT2FLOAT
            if dir2unsigned != 1 {
                return 0;
            }
        }
        // If condition is (-1 < basevn)
        else if data
            .vbank()
            .get(cmp_in0)
            .expect("i2fc")
            .constant_match(calc_mask(basevn_size))
        {
            if cmp_in1 != basevn {
                return 0;
            }
            // True branch must be to signed FLOAT_INT2FLOAT
            if dir2unsigned == 1 {
                return 0;
            }
        }
        // else return 0;
        else {
            return 0;
        }
        // BlockBasic *outbl = multiop->getParent();   (already captured as `outbl`)
        data.op_uninsert(multiop);
        // Redefine the MULTIEQUAL as unsigned FLOAT_INT2FLOAT
        rule_set_opcode(data, multiop, OpCode::CPUI_FLOAT_INT2FLOAT);
        data.op_remove_input(multiop, 0);
        let multiop_addr = data.obank().get(multiop).expect("i2fc").get_addr().clone();
        let newzext = data.new_op(1, multiop_addr);
        rule_set_opcode(data, newzext, OpCode::CPUI_INT_ZEXT);
        let newout = match new_unique_out(data, preferred_zext_size(basevn_size), newzext) {
            Ok(v) => v,
            Err(_) => return 0,
        };
        data.op_set_input(newzext, basevn, 0)
            .expect("i2fc: opSetInput newzext");
        data.op_set_input(multiop, newout, 0)
            .expect("i2fc: opSetInput multiop");
        // Reinsert modified MULTIEQUAL after any other MULTIEQUAL
        data.op_insert_begin(multiop, outbl);
        data.op_insert_before(newzext, multiop);
        1
    }
}

// =============================================================================
// RuleFuncPtrEncoding (ruleaction.cc:9929)
// =============================================================================

/// \brief Eliminate ARM/THUMB style masking of the low order bits on function
/// pointers (C++ `RuleFuncPtrEncoding`, name `"funcptrencoding"`).
pub struct RuleFuncPtrEncoding;

impl Rule for RuleFuncPtrEncoding {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_CALLIND]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RuleFuncPtrEncoding))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let align: int4 = funcptr_align(data);
        if align == 0 {
            return 0;
        }
        let vn = data
            .obank()
            .get(op)
            .expect("fpe: stale op")
            .get_in(0)
            .expect("fpe: null in0");
        if !data.vbank().get(vn).expect("fpe").is_written() {
            return 0;
        }
        let andop = data
            .vbank()
            .get(vn)
            .expect("fpe")
            .get_def()
            .expect("fpe: vn def");
        if data.obank().get(andop).expect("fpe").code() != OpCode::CPUI_INT_AND {
            return 0;
        }
        let maskvn = data
            .obank()
            .get(andop)
            .expect("fpe")
            .get_in(1)
            .expect("fpe: and in1");
        if !data.vbank().get(maskvn).expect("fpe").is_constant() {
            return 0;
        }
        let val = data.vbank().get(maskvn).expect("fpe").get_offset();
        let testmask = calc_mask(data.vbank().get(maskvn).expect("fpe").get_size());
        let mut slide: uintb = !0u64;
        slide = slide.wrapping_shl(align as u32);
        if (testmask & slide) == val {
            // Eliminate the mask
            data.op_remove_input(andop, 1);
            rule_set_opcode(data, andop, OpCode::CPUI_COPY);
            return 1;
        }
        0
    }
}

// =============================================================================
// RuleThreeWayCompare (ruleaction.cc:9964)
// =============================================================================

/// \brief Simplify expressions involving three-way comparisons
/// (C++ `RuleThreeWayCompare`, name `"threewaycomp"`).
pub struct RuleThreeWayCompare;

impl RuleThreeWayCompare {
    /// \brief Make sure comparisons match properly for a three-way
    /// (C++ `RuleThreeWayCompare::testCompareEquivalence`).
    ///
    /// Returns 0 if correct, 1 if correct but \b lessop/\b lessequalop roles must
    /// be swapped, -1 if not the correct configuration.
    pub fn test_compare_equivalence(data: &Funcdata, lessop: OpId, lessequalop: OpId) -> int4 {
        let less_code = data.obank().get(lessop).expect("3way: stale lessop").code();
        let lesseq_code = data
            .obank()
            .get(lessequalop)
            .expect("3way: stale lessequalop")
            .code();
        let mut two_less_than: bool;
        if less_code == OpCode::CPUI_INT_LESS {
            if lesseq_code == OpCode::CPUI_INT_LESSEQUAL {
                two_less_than = false;
            } else if lesseq_code == OpCode::CPUI_INT_LESS {
                two_less_than = true;
            } else {
                return -1;
            }
        } else if less_code == OpCode::CPUI_INT_SLESS {
            if lesseq_code == OpCode::CPUI_INT_SLESSEQUAL {
                two_less_than = false;
            } else if lesseq_code == OpCode::CPUI_INT_SLESS {
                two_less_than = true;
            } else {
                return -1;
            }
        } else if less_code == OpCode::CPUI_FLOAT_LESS {
            if lesseq_code == OpCode::CPUI_FLOAT_LESSEQUAL {
                two_less_than = false;
            } else {
                return -1; // No partial form for floating-point comparison
            }
        } else {
            return -1;
        }
        let a1 = data
            .obank()
            .get(lessop)
            .expect("3way")
            .get_in(0)
            .expect("3way: less in0");
        let a2 = data
            .obank()
            .get(lessequalop)
            .expect("3way")
            .get_in(0)
            .expect("3way: lesseq in0");
        let b1 = data
            .obank()
            .get(lessop)
            .expect("3way")
            .get_in(1)
            .expect("3way: less in1");
        let b2 = data
            .obank()
            .get(lessequalop)
            .expect("3way")
            .get_in(1)
            .expect("3way: lesseq in1");
        let mut res: int4 = 0;
        if a1 != a2 {
            let a1v = data.vbank().get(a1).expect("3way");
            let a2v = data.vbank().get(a2).expect("3way");
            if (!a1v.is_constant()) || (!a2v.is_constant()) {
                return -1;
            }
            let a1off = a1v.get_offset();
            let a2off = a2v.get_offset();
            if (a1off != a2off) && two_less_than {
                if a2off.wrapping_add(1) == a1off {
                    two_less_than = false; // -lessequalop- is LESSTHAN, equiv to LESSEQUAL
                } else if a1off.wrapping_add(1) == a2off {
                    two_less_than = false; // -lessop- is LESSTHAN, equiv to LESSEQUAL
                    res = 1; // we need to swap
                } else {
                    return -1;
                }
            }
        }
        if b1 != b2 {
            let b1v = data.vbank().get(b1).expect("3way");
            let b2v = data.vbank().get(b2).expect("3way");
            if (!b1v.is_constant()) || (!b2v.is_constant()) {
                return -1;
            }
            let b1off = b1v.get_offset();
            let b2off = b2v.get_offset();
            if (b1off != b2off) && two_less_than {
                if b1off.wrapping_add(1) == b2off {
                    two_less_than = false;
                } else if b2off.wrapping_add(1) == b1off {
                    two_less_than = false;
                    res = 1; // we need to swap
                }
            } else {
                return -1;
            }
        }
        if two_less_than {
            return -1;
        }
        res
    }

    /// \brief Detect a three-way calculation (C++
    /// `RuleThreeWayCompare::detectThreeWay`).  Returns the less-than op, or
    /// `None` if no three-way was detected; sets `is_partial`.
    pub fn detect_three_way(data: &Funcdata, op: OpId, is_partial: &mut bool) -> Option<OpId> {
        let zext1: OpId;
        let zext2: OpId;
        let addop: OpId;
        let vn2 = data
            .obank()
            .get(op)
            .expect("3way: stale op")
            .get_in(1)
            .expect("3way: op in1");
        if data.vbank().get(vn2).expect("3way").is_constant() {
            // Form 1 : (z + z) - 1
            let mask = calc_mask(data.vbank().get(vn2).expect("3way").get_size());
            if mask != data.vbank().get(vn2).expect("3way").get_offset() {
                return None;
            }
            let vn1 = data
                .obank()
                .get(op)
                .expect("3way")
                .get_in(0)
                .expect("3way: op in0");
            if !data.vbank().get(vn1).expect("3way").is_written() {
                return None;
            }
            addop = data
                .vbank()
                .get(vn1)
                .expect("3way")
                .get_def()
                .expect("3way: vn1 def");
            if data.obank().get(addop).expect("3way").code() != OpCode::CPUI_INT_ADD {
                return None;
            }
            let t0 = data
                .obank()
                .get(addop)
                .expect("3way")
                .get_in(0)
                .expect("3way: add in0");
            if !data.vbank().get(t0).expect("3way").is_written() {
                return None;
            }
            zext1 = data
                .vbank()
                .get(t0)
                .expect("3way")
                .get_def()
                .expect("3way: t0 def");
            if data.obank().get(zext1).expect("3way").code() != OpCode::CPUI_INT_ZEXT {
                return None;
            }
            let t1 = data
                .obank()
                .get(addop)
                .expect("3way")
                .get_in(1)
                .expect("3way: add in1");
            if !data.vbank().get(t1).expect("3way").is_written() {
                return None;
            }
            zext2 = data
                .vbank()
                .get(t1)
                .expect("3way")
                .get_def()
                .expect("3way: t1 def");
            if data.obank().get(zext2).expect("3way").code() != OpCode::CPUI_INT_ZEXT {
                return None;
            }
        } else if data.vbank().get(vn2).expect("3way").is_written() {
            let tmpop = data
                .vbank()
                .get(vn2)
                .expect("3way")
                .get_def()
                .expect("3way: vn2 def");
            let tmp_code = data.obank().get(tmpop).expect("3way").code();
            if tmp_code == OpCode::CPUI_INT_ZEXT {
                // Form 2 : (z - 1) + z
                zext2 = tmpop; // Second zext is already matched
                let vn1 = data
                    .obank()
                    .get(op)
                    .expect("3way")
                    .get_in(0)
                    .expect("3way: op in0");
                if !data.vbank().get(vn1).expect("3way").is_written() {
                    return None;
                }
                addop = data
                    .vbank()
                    .get(vn1)
                    .expect("3way")
                    .get_def()
                    .expect("3way: vn1 def");
                if data.obank().get(addop).expect("3way").code() != OpCode::CPUI_INT_ADD {
                    // Partial form: (z + z)
                    zext1 = addop;
                    if data.obank().get(zext1).expect("3way").code() != OpCode::CPUI_INT_ZEXT {
                        return None;
                    }
                    *is_partial = true;
                } else {
                    let t1 = data
                        .obank()
                        .get(addop)
                        .expect("3way")
                        .get_in(1)
                        .expect("3way: add in1");
                    if !data.vbank().get(t1).expect("3way").is_constant() {
                        return None;
                    }
                    let mask = calc_mask(data.vbank().get(t1).expect("3way").get_size());
                    if mask != data.vbank().get(t1).expect("3way").get_offset() {
                        return None;
                    }
                    let t0 = data
                        .obank()
                        .get(addop)
                        .expect("3way")
                        .get_in(0)
                        .expect("3way: add in0");
                    if !data.vbank().get(t0).expect("3way").is_written() {
                        return None;
                    }
                    zext1 = data
                        .vbank()
                        .get(t0)
                        .expect("3way")
                        .get_def()
                        .expect("3way: t0 def");
                    if data.obank().get(zext1).expect("3way").code() != OpCode::CPUI_INT_ZEXT {
                        return None;
                    }
                }
            } else if tmp_code == OpCode::CPUI_INT_ADD {
                // Form 3 : z + (z - 1)
                addop = tmpop; // Matched the add
                let vn1 = data
                    .obank()
                    .get(op)
                    .expect("3way")
                    .get_in(0)
                    .expect("3way: op in0");
                if !data.vbank().get(vn1).expect("3way").is_written() {
                    return None;
                }
                zext1 = data
                    .vbank()
                    .get(vn1)
                    .expect("3way")
                    .get_def()
                    .expect("3way: vn1 def");
                if data.obank().get(zext1).expect("3way").code() != OpCode::CPUI_INT_ZEXT {
                    return None;
                }
                let t1 = data
                    .obank()
                    .get(addop)
                    .expect("3way")
                    .get_in(1)
                    .expect("3way: add in1");
                if !data.vbank().get(t1).expect("3way").is_constant() {
                    return None;
                }
                let mask = calc_mask(data.vbank().get(t1).expect("3way").get_size());
                if mask != data.vbank().get(t1).expect("3way").get_offset() {
                    return None;
                }
                let t0 = data
                    .obank()
                    .get(addop)
                    .expect("3way")
                    .get_in(0)
                    .expect("3way: add in0");
                if !data.vbank().get(t0).expect("3way").is_written() {
                    return None;
                }
                zext2 = data
                    .vbank()
                    .get(t0)
                    .expect("3way")
                    .get_def()
                    .expect("3way: t0 def");
                if data.obank().get(zext2).expect("3way").code() != OpCode::CPUI_INT_ZEXT {
                    return None;
                }
            } else {
                return None;
            }
        } else {
            return None;
        }
        let zv1 = data
            .obank()
            .get(zext1)
            .expect("3way")
            .get_in(0)
            .expect("3way: zext1 in0");
        if !data.vbank().get(zv1).expect("3way").is_written() {
            return None;
        }
        let zv2 = data
            .obank()
            .get(zext2)
            .expect("3way")
            .get_in(0)
            .expect("3way: zext2 in0");
        if !data.vbank().get(zv2).expect("3way").is_written() {
            return None;
        }
        let mut lessop = data
            .vbank()
            .get(zv1)
            .expect("3way")
            .get_def()
            .expect("3way: zv1 def");
        let mut lessequalop = data
            .vbank()
            .get(zv2)
            .expect("3way")
            .get_def()
            .expect("3way: zv2 def");
        let opc = data.obank().get(lessop).expect("3way").code();
        if (opc != OpCode::CPUI_INT_LESS)
            && (opc != OpCode::CPUI_INT_SLESS)
            && (opc != OpCode::CPUI_FLOAT_LESS)
        {
            std::mem::swap(&mut lessop, &mut lessequalop);
        }
        let form = RuleThreeWayCompare::test_compare_equivalence(data, lessop, lessequalop);
        if form < 0 {
            return None;
        }
        if form == 1 {
            std::mem::swap(&mut lessop, &mut lessequalop);
        }
        Some(lessop)
    }
}

impl Rule for RuleThreeWayCompare {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![
            OpCode::CPUI_INT_SLESS,
            OpCode::CPUI_INT_SLESSEQUAL,
            OpCode::CPUI_INT_EQUAL,
            OpCode::CPUI_INT_NOTEQUAL,
        ]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RuleThreeWayCompare))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let mut const_slot: int4 = 0;
        let mut tmpvn = data
            .obank()
            .get(op)
            .expect("3way: stale op")
            .get_in(0)
            .expect("3way: in0");
        if !data.vbank().get(tmpvn).expect("3way").is_constant() {
            const_slot = 1;
            tmpvn = data
                .obank()
                .get(op)
                .expect("3way")
                .get_in(1)
                .expect("3way: in1");
            if !data.vbank().get(tmpvn).expect("3way").is_constant() {
                return 0;
            }
        }
        let val = data.vbank().get(tmpvn).expect("3way").get_offset();
        let tmp_size = data.vbank().get(tmpvn).expect("3way").get_size();
        // Encode const value (-1,0,1,2) as highest 3 bits of form (000,001,010,011)
        let mut form: int4;
        if val <= 2 {
            form = (val as int4) + 1;
        } else if val == calc_mask(tmp_size) {
            form = 0;
        } else {
            return 0;
        }
        let tmpvn = data
            .obank()
            .get(op)
            .expect("3way")
            .get_in(1 - const_slot)
            .expect("3way: in");
        if !data.vbank().get(tmpvn).expect("3way").is_written() {
            return 0;
        }
        let tmpdef = data
            .vbank()
            .get(tmpvn)
            .expect("3way")
            .get_def()
            .expect("3way: tmpvn def");
        if data.obank().get(tmpdef).expect("3way").code() != OpCode::CPUI_INT_ADD {
            return 0;
        }
        let mut is_partial = false;
        let lessop = match RuleThreeWayCompare::detect_three_way(data, tmpdef, &mut is_partial) {
            Some(l) => l,
            None => return 0,
        };
        if is_partial {
            if form == 0 {
                return 0; // -1 const value is now out of range
            }
            form -= 1;
        }
        form <<= 1;
        if const_slot == 1 {
            form += 1;
        }
        let lessform = data.obank().get(lessop).expect("3way").code();
        // form <<= 2; encode base op as final 2 bits
        form <<= 2;
        let opcode = data.obank().get(op).expect("3way").code();
        if opcode == OpCode::CPUI_INT_SLESSEQUAL {
            form += 1;
        } else if opcode == OpCode::CPUI_INT_EQUAL {
            form += 2;
        } else if opcode == OpCode::CPUI_INT_NOTEQUAL {
            form += 3;
        }
        let bvn = data
            .obank()
            .get(lessop)
            .expect("3way")
            .get_in(0)
            .expect("3way: less in0");
        let avn = data
            .obank()
            .get(lessop)
            .expect("3way")
            .get_in(1)
            .expect("3way: less in1");
        {
            let av = data.vbank().get(avn).expect("3way");
            if (!av.is_constant()) && av.is_free() {
                return 0;
            }
        }
        {
            let bv = data.vbank().get(bvn).expect("3way");
            if (!bv.is_constant()) && bv.is_free() {
                return 0;
            }
        }
        // The LESSEQUAL op-code is `(OpCode)(lessform+1)` in the CPUI enum.
        let lessequal_form = lessequal_after(lessform);
        match form {
            1 | 21 => {
                // always true
                rule_set_opcode(data, op, OpCode::CPUI_INT_EQUAL);
                let c0 = data.new_constant(1, 0);
                let c1 = data.new_constant(1, 0);
                data.op_set_input(op, c0, 0).expect("3way: set");
                data.op_set_input(op, c1, 1).expect("3way: set");
            }
            4 | 16 => {
                // always false
                rule_set_opcode(data, op, OpCode::CPUI_INT_NOTEQUAL);
                let c0 = data.new_constant(1, 0);
                let c1 = data.new_constant(1, 0);
                data.op_set_input(op, c0, 0).expect("3way: set");
                data.op_set_input(op, c1, 1).expect("3way: set");
            }
            2 | 5 | 6 | 12 => {
                // a < b
                rule_set_opcode(data, op, lessform);
                data.op_set_input(op, avn, 0).expect("3way: set");
                data.op_set_input(op, bvn, 1).expect("3way: set");
            }
            13 | 19 | 20 | 23 => {
                // a <= b (LESSEQUAL form)
                rule_set_opcode(data, op, lessequal_form);
                data.op_set_input(op, avn, 0).expect("3way: set");
                data.op_set_input(op, bvn, 1).expect("3way: set");
            }
            8 | 17 | 18 | 22 => {
                // a > b
                rule_set_opcode(data, op, lessform);
                data.op_set_input(op, bvn, 0).expect("3way: set");
                data.op_set_input(op, avn, 1).expect("3way: set");
            }
            0 | 3 | 7 | 9 => {
                // a >= b (LESSEQUAL form)
                rule_set_opcode(data, op, lessequal_form);
                data.op_set_input(op, bvn, 0).expect("3way: set");
                data.op_set_input(op, avn, 1).expect("3way: set");
            }
            10 | 14 => {
                // a == b
                let eqform = if lessform == OpCode::CPUI_FLOAT_LESS {
                    OpCode::CPUI_FLOAT_EQUAL // float form
                } else {
                    OpCode::CPUI_INT_EQUAL // or integer form
                };
                rule_set_opcode(data, op, eqform);
                data.op_set_input(op, avn, 0).expect("3way: set");
                data.op_set_input(op, bvn, 1).expect("3way: set");
            }
            11 | 15 => {
                // a != b
                let neform = if lessform == OpCode::CPUI_FLOAT_LESS {
                    OpCode::CPUI_FLOAT_NOTEQUAL // float form
                } else {
                    OpCode::CPUI_INT_NOTEQUAL // or integer form
                };
                rule_set_opcode(data, op, neform);
                data.op_set_input(op, avn, 0).expect("3way: set");
                data.op_set_input(op, bvn, 1).expect("3way: set");
            }
            _ => {
                return 0;
            }
        }
        1
    }
}

// =============================================================================
// RulePopcountBoolXor (ruleaction.cc:10280)
// =============================================================================

/// \brief Simplify boolean expressions combined through POPCOUNT
/// (C++ `RulePopcountBoolXor`, name `"popcountboolxor"`).
pub struct RulePopcountBoolXor;

impl RulePopcountBoolXor {
    /// \brief Extract the boolean Varnode producing the bit at `bit_pos` of `vn`
    /// (C++ `RulePopcountBoolXor::getBooleanResult`).
    ///
    /// Returns the boolean Varnode, or `None`; passes back `const_res` (0/1 for a
    /// constant, -1 if no boolean value found).
    pub fn get_boolean_result(
        data: &Funcdata,
        mut vn: VarnodeId,
        mut bit_pos: int4,
        const_res: &mut int4,
    ) -> Option<VarnodeId> {
        *const_res = -1;
        let mut mask: uintb = 1u64.wrapping_shl(bit_pos as u32);
        loop {
            let v = data.vbank().get(vn).expect("pcbx: stale vn");
            if v.is_constant() {
                *const_res = ((v.get_offset() >> bit_pos) & 1) as int4;
                return None;
            }
            if !v.is_written() {
                return None;
            }
            if bit_pos == 0 && v.get_size() == 1 && v.get_nz_mask() == mask {
                return Some(vn);
            }
            let op = v.get_def().expect("pcbx: vn def");
            let code = data.obank().get(op).expect("pcbx").code();
            match code {
                OpCode::CPUI_INT_AND => {
                    let in1 = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(1)
                        .expect("pcbx: and in1");
                    if !data.vbank().get(in1).expect("pcbx").is_constant() {
                        return None;
                    }
                    vn = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(0)
                        .expect("pcbx: and in0");
                }
                OpCode::CPUI_INT_XOR | OpCode::CPUI_INT_OR => {
                    let vn0 = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(0)
                        .expect("pcbx: in0");
                    let vn1 = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(1)
                        .expect("pcbx: in1");
                    let nz0 = data.vbank().get(vn0).expect("pcbx").get_nz_mask();
                    let nz1 = data.vbank().get(vn1).expect("pcbx").get_nz_mask();
                    if (nz0 & mask) != 0 {
                        if (nz1 & mask) != 0 {
                            return None; // Don't have a unique path
                        }
                        vn = vn0;
                    } else if (nz1 & mask) != 0 {
                        vn = vn1;
                    } else {
                        return None;
                    }
                }
                OpCode::CPUI_INT_ZEXT | OpCode::CPUI_INT_SEXT => {
                    vn = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(0)
                        .expect("pcbx: ext in0");
                    if bit_pos >= data.vbank().get(vn).expect("pcbx").get_size() * 8 {
                        return None;
                    }
                }
                OpCode::CPUI_SUBPIECE => {
                    let in1 = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(1)
                        .expect("pcbx: sub in1");
                    let sa = (data.vbank().get(in1).expect("pcbx").get_offset() as int4) * 8;
                    bit_pos += sa;
                    mask = mask.wrapping_shl(sa as u32);
                    vn = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(0)
                        .expect("pcbx: sub in0");
                }
                OpCode::CPUI_PIECE => {
                    let vn0 = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(0)
                        .expect("pcbx: pc in0");
                    let vn1 = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(1)
                        .expect("pcbx: pc in1");
                    let sa = data.vbank().get(vn1).expect("pcbx").get_size() * 8;
                    if bit_pos >= sa {
                        vn = vn0;
                        bit_pos -= sa;
                        mask >>= sa as u32;
                    } else {
                        vn = vn1;
                    }
                }
                OpCode::CPUI_INT_LEFT => {
                    let vn1 = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(1)
                        .expect("pcbx: shl in1");
                    if !data.vbank().get(vn1).expect("pcbx").is_constant() {
                        return None;
                    }
                    let sa = data.vbank().get(vn1).expect("pcbx").get_offset() as int4;
                    if sa > bit_pos {
                        return None;
                    }
                    bit_pos -= sa;
                    mask >>= sa as u32;
                    vn = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(0)
                        .expect("pcbx: shl in0");
                }
                OpCode::CPUI_INT_RIGHT | OpCode::CPUI_INT_SRIGHT => {
                    let vn1 = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(1)
                        .expect("pcbx: shr in1");
                    if !data.vbank().get(vn1).expect("pcbx").is_constant() {
                        return None;
                    }
                    let sa = data.vbank().get(vn1).expect("pcbx").get_offset() as int4;
                    vn = data
                        .obank()
                        .get(op)
                        .expect("pcbx")
                        .get_in(0)
                        .expect("pcbx: shr in0");
                    bit_pos += sa;
                    if bit_pos >= data.vbank().get(vn).expect("pcbx").get_size() * 8 {
                        return None;
                    }
                    mask = mask.wrapping_shl(sa as u32);
                }
                _ => {
                    return None;
                }
            }
        }
    }
}

impl Rule for RulePopcountBoolXor {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_POPCOUNT]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RulePopcountBoolXor))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let out_vn = data
            .obank()
            .get(op)
            .expect("pcbx: stale op")
            .get_out()
            .expect("pcbx: out");
        for base_op in descend_ops(data, out_vn) {
            if data.obank().get(base_op).expect("pcbx").code() != OpCode::CPUI_INT_AND {
                continue;
            }
            let tmp_vn = data
                .obank()
                .get(base_op)
                .expect("pcbx")
                .get_in(1)
                .expect("pcbx: and in1");
            let tv = data.vbank().get(tmp_vn).expect("pcbx");
            if !tv.is_constant() {
                continue;
            }
            if tv.get_offset() != 1 {
                continue;
            }
            if tv.get_size() != 1 {
                continue;
            }
            let in_vn = data
                .obank()
                .get(op)
                .expect("pcbx")
                .get_in(0)
                .expect("pcbx: op in0");
            if !data.vbank().get(in_vn).expect("pcbx").is_written() {
                return 0;
            }
            let nz = data.vbank().get(in_vn).expect("pcbx").get_nz_mask();
            let count = popcount(nz);
            if count == 1 {
                let least_pos = leastsigbit_set(nz);
                let mut const_res: int4 = 0;
                let b1 =
                    RulePopcountBoolXor::get_boolean_result(data, in_vn, least_pos, &mut const_res);
                let b1 = match b1 {
                    Some(b) => b,
                    None => continue,
                };
                rule_set_opcode(data, base_op, OpCode::CPUI_COPY);
                data.op_remove_input(base_op, 1);
                data.op_set_input(base_op, b1, 0).expect("pcbx: set");
                return 1;
            }
            if count == 2 {
                let pos0 = leastsigbit_set(nz);
                let pos1 = mostsigbit_set(nz);
                let mut const_res0: int4 = 0;
                let mut const_res1: int4 = 0;
                let b1 =
                    RulePopcountBoolXor::get_boolean_result(data, in_vn, pos0, &mut const_res0);
                if b1.is_none() && const_res0 != 1 {
                    continue;
                }
                let b2 =
                    RulePopcountBoolXor::get_boolean_result(data, in_vn, pos1, &mut const_res1);
                if b2.is_none() && const_res1 != 1 {
                    continue;
                }
                if b1.is_none() && b2.is_none() {
                    continue;
                }
                let b1 = b1.unwrap_or_else(|| data.new_constant(1, 1));
                let b2 = b2.unwrap_or_else(|| data.new_constant(1, 1));
                rule_set_opcode(data, base_op, OpCode::CPUI_INT_XOR);
                data.op_set_input(base_op, b1, 0).expect("pcbx: set");
                data.op_set_input(base_op, b2, 1).expect("pcbx: set");
                return 1;
            }
        }
        0
    }
}

// =============================================================================
// RulePiecePathology (ruleaction.cc:10437)
// =============================================================================

/// \brief Search for concatenations with unlikely things to inform return/
/// parameter consumption calculation (C++ `RulePiecePathology`, name
/// `"piecepathology"`).
pub struct RulePiecePathology;

impl Rule for RulePiecePathology {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_PIECE]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        // C++ getGroup() == "protorecovery" (coreaction.cc), not RULE_GROUP/"analysis".
        if !grouplist.contains("protorecovery") && !grouplist.contains("piecepathology") {
            return None;
        }
        Some(Box::new(RulePiecePathology))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let vn = data
            .obank()
            .get(op)
            .expect("pp: stale op")
            .get_in(0)
            .expect("pp: in0");
        if !data.vbank().get(vn).expect("pp").is_written() {
            return 0;
        }
        let sub_op = data
            .vbank()
            .get(vn)
            .expect("pp")
            .get_def()
            .expect("pp: vn def");
        let opc = data.obank().get(sub_op).expect("pp").code();
        // The remaining checks (isPathology / contiguous-register INDIRECT) and
        // the forward trace all consult FuncCallSpecs / FuncProto consumption
        // bookkeeping (data.getCallSpecs / fProto->isOutputActive /
        // setInputBytesConsumed / setReturnBytesConsumed), which is the W4 call-
        // specification subsystem and is not ported.  Without it the rule cannot
        // confirm a pathology and so no-ops, exactly as the C++ does when no
        // pathology is detected.  STUB(W4): FuncCallSpecs / FuncProto.
        if opc == OpCode::CPUI_SUBPIECE {
            let sub_in1 = data
                .obank()
                .get(sub_op)
                .expect("pp")
                .get_in(1)
                .expect("pp: sub in1");
            if data.vbank().get(sub_in1).expect("pp").get_offset() == 0 {
                return 0;
            }
            // STUB(W4): the C++ isPathology(subOp->getIn(0),data) guard is unported; defer.
            0
        } else if opc == OpCode::CPUI_INDIRECT {
            // STUB(W4) for the rest of this arm.
            if !data.obank().get(sub_op).expect("pp").is_indirect_creation() {
                return 0;
            }
            0
        } else {
            0
        }
    }
}

// =============================================================================
// RuleXorSwap (ruleaction.cc:10629)
// =============================================================================

/// \brief Simplify limited chains of XOR operations (C++ `RuleXorSwap`, name
/// `"xorswap"`).
pub struct RuleXorSwap;

impl Rule for RuleXorSwap {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_INT_XOR]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RuleXorSwap))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        for i in 0..2 {
            let vn = data
                .obank()
                .get(op)
                .expect("xs: stale op")
                .get_in(i)
                .expect("xs: in");
            if !data.vbank().get(vn).expect("xs").is_written() {
                continue;
            }
            let op2 = data
                .vbank()
                .get(vn)
                .expect("xs")
                .get_def()
                .expect("xs: vn def");
            if data.obank().get(op2).expect("xs").code() != OpCode::CPUI_INT_XOR {
                continue;
            }
            let othervn = data
                .obank()
                .get(op)
                .expect("xs")
                .get_in(1 - i)
                .expect("xs: other");
            let vn0 = data
                .obank()
                .get(op2)
                .expect("xs")
                .get_in(0)
                .expect("xs: op2 in0");
            let vn1 = data
                .obank()
                .get(op2)
                .expect("xs")
                .get_in(1)
                .expect("xs: op2 in1");
            if othervn == vn0 && !data.vbank().get(vn1).expect("xs").is_free() {
                data.op_remove_input(op, 1);
                rule_set_opcode(data, op, OpCode::CPUI_COPY);
                data.op_set_input(op, vn1, 0).expect("xs: set");
                return 1;
            } else if othervn == vn1 && !data.vbank().get(vn0).expect("xs").is_free() {
                data.op_remove_input(op, 1);
                rule_set_opcode(data, op, OpCode::CPUI_COPY);
                data.op_set_input(op, vn0, 0).expect("xs: set");
                return 1;
            }
        }
        0
    }
}

// =============================================================================
// RuleLzcountShiftBool (ruleaction.cc:10667)
// =============================================================================

/// \brief Simplify equality checks that use lzcount:
/// `lzcount(X) >> c => X == 0` (C++ `RuleLzcountShiftBool`, name
/// `"lzcountshiftbool"`).
pub struct RuleLzcountShiftBool;

impl Rule for RuleLzcountShiftBool {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_LZCOUNT]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RuleLzcountShiftBool))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let out_vn = data
            .obank()
            .get(op)
            .expect("lsb: stale op")
            .get_out()
            .expect("lsb: out");
        let in0 = data
            .obank()
            .get(op)
            .expect("lsb")
            .get_in(0)
            .expect("lsb: in0");
        let in0_size = data.vbank().get(in0).expect("lsb").get_size();
        let max_return: uintb = 8u64 * (in0_size as uintb);
        if popcount(max_return) != 1 {
            return 0;
        }
        for base_op in descend_ops(data, out_vn) {
            let code = data.obank().get(base_op).expect("lsb").code();
            if code != OpCode::CPUI_INT_RIGHT && code != OpCode::CPUI_INT_SRIGHT {
                continue;
            }
            let vn1 = data
                .obank()
                .get(base_op)
                .expect("lsb")
                .get_in(1)
                .expect("lsb: shift in1");
            if !data.vbank().get(vn1).expect("lsb").is_constant() {
                continue;
            }
            let shift = data.vbank().get(vn1).expect("lsb").get_offset();
            if (max_return >> shift) == 1 {
                let base_addr = data.obank().get(base_op).expect("lsb").get_addr().clone();
                let new_op = data.new_op(2, base_addr);
                rule_set_opcode(data, new_op, OpCode::CPUI_INT_EQUAL);
                let b = data.new_constant(in0_size, 0);
                let op_in0 = data
                    .obank()
                    .get(op)
                    .expect("lsb")
                    .get_in(0)
                    .expect("lsb: op in0");
                data.op_set_input(new_op, op_in0, 0).expect("lsb: set");
                data.op_set_input(new_op, b, 1).expect("lsb: set");
                // Varnode* eqResVn = data.newUniqueOut(1, newOp);  -- STUB(W3)
                let eq_res_vn = match new_unique_out(data, 1, new_op) {
                    Ok(v) => v,
                    Err(_) => return 0, // STUB(W3): newUniqueOut unavailable
                };
                data.op_insert_before(new_op, base_op);
                data.op_remove_input(base_op, 1);
                let base_out = data
                    .obank()
                    .get(base_op)
                    .expect("lsb")
                    .get_out()
                    .expect("lsb: base out");
                if data.vbank().get(base_out).expect("lsb").get_size() == 1 {
                    rule_set_opcode(data, base_op, OpCode::CPUI_COPY);
                } else {
                    rule_set_opcode(data, base_op, OpCode::CPUI_INT_ZEXT);
                }
                data.op_set_input(base_op, eq_res_vn, 0).expect("lsb: set");
                return 1;
            }
        }
        0
    }
}

// =============================================================================
// RuleFloatSign (ruleaction.cc:10729)
// =============================================================================

/// \brief Convert floating-point sign-bit manipulation into FLOAT_ABS or
/// FLOAT_NEG, by participation in float operations (C++ `RuleFloatSign`, name
/// `"floatsign"`).
pub struct RuleFloatSign;

impl Rule for RuleFloatSign {
    fn get_op_list(&self) -> Vec<OpCode> {
        // The exact 18-element list from the C++ getOpList, in order.
        vec![
            OpCode::CPUI_FLOAT_EQUAL,
            OpCode::CPUI_FLOAT_NOTEQUAL,
            OpCode::CPUI_FLOAT_LESS,
            OpCode::CPUI_FLOAT_LESSEQUAL,
            OpCode::CPUI_FLOAT_NAN,
            OpCode::CPUI_FLOAT_ADD,
            OpCode::CPUI_FLOAT_DIV,
            OpCode::CPUI_FLOAT_MULT,
            OpCode::CPUI_FLOAT_SUB,
            OpCode::CPUI_FLOAT_NEG,
            OpCode::CPUI_FLOAT_ABS,
            OpCode::CPUI_FLOAT_SQRT,
            OpCode::CPUI_FLOAT_FLOAT2FLOAT,
            OpCode::CPUI_FLOAT_CEIL,
            OpCode::CPUI_FLOAT_FLOOR,
            OpCode::CPUI_FLOAT_ROUND,
            OpCode::CPUI_FLOAT_INT2FLOAT,
            OpCode::CPUI_FLOAT_TRUNC,
        ]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RuleFloatSign))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let mut res: int4 = 0;
        let opc = data.obank().get(op).expect("fs: stale op").code();
        if opc != OpCode::CPUI_FLOAT_INT2FLOAT {
            let vn = data
                .obank()
                .get(op)
                .expect("fs")
                .get_in(0)
                .expect("fs: in0");
            if data.vbank().get(vn).expect("fs").is_written() {
                let sign_op = data
                    .vbank()
                    .get(vn)
                    .expect("fs")
                    .get_def()
                    .expect("fs: vn def");
                // OpCode resCode = TypeOp::floatSignManipulation(signOp);  -- STUB(W6)
                let (res_code, slot) = float_sign_manipulation(data, sign_op);
                if res_code != OpCode::CPUI_MAX {
                    data.op_remove_input(sign_op, slot);
                    rule_set_opcode(data, sign_op, res_code);
                    res = 1;
                }
            }
            if data.obank().get(op).expect("fs").num_input() == 2 {
                let vn = data
                    .obank()
                    .get(op)
                    .expect("fs")
                    .get_in(1)
                    .expect("fs: in1");
                if data.vbank().get(vn).expect("fs").is_written() {
                    let sign_op = data
                        .vbank()
                        .get(vn)
                        .expect("fs")
                        .get_def()
                        .expect("fs: vn def");
                    let (res_code, slot) = float_sign_manipulation(data, sign_op);
                    if res_code != OpCode::CPUI_MAX {
                        data.op_remove_input(sign_op, slot);
                        rule_set_opcode(data, sign_op, res_code);
                        res = 1;
                    }
                }
            }
        }
        if data.obank().get(op).expect("fs").is_bool_output() || opc == OpCode::CPUI_FLOAT_TRUNC {
            return res;
        }
        let outvn = data
            .obank()
            .get(op)
            .expect("fs")
            .get_out()
            .expect("fs: out");
        for read_op in descend_ops(data, outvn) {
            // OpCode resCode = TypeOp::floatSignManipulation(readOp);  -- STUB(W6)
            let (res_code, slot) = float_sign_manipulation(data, read_op);
            if res_code != OpCode::CPUI_MAX {
                data.op_remove_input(read_op, slot);
                rule_set_opcode(data, read_op, res_code);
                res = 1;
            }
        }
        res
    }
}

// =============================================================================
// RuleFloatSignCleanup (ruleaction.cc:10793)
// =============================================================================

/// \brief Convert floating-point sign-bit manipulation into FLOAT_ABS or
/// FLOAT_NEG, driven by the Varnode data-type (C++ `RuleFloatSignCleanup`, name
/// `"floatsigncleanup"`).
pub struct RuleFloatSignCleanup;

impl Rule for RuleFloatSignCleanup {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_INT_AND, OpCode::CPUI_INT_XOR]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        // C++ getGroup() == "cleanup" (coreaction.cc), not RULE_GROUP/"analysis".
        if !grouplist.contains("cleanup") && !grouplist.contains("floatsigncleanup") {
            return None;
        }
        Some(Box::new(RuleFloatSignCleanup))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        use crate::dtype::type_metatype;
        let outvn = data
            .obank()
            .get(op)
            .expect("fsc: stale op")
            .get_out()
            .expect("fsc: out");
        if data
            .vbank()
            .get(outvn)
            .expect("fsc")
            .get_type()
            .get_metatype()
            != type_metatype::TYPE_FLOAT
        {
            return 0;
        }
        let (opc, slot) = float_sign_manipulation(data, op);
        if opc == OpCode::CPUI_MAX {
            return 0;
        }
        data.op_remove_input(op, slot);
        rule_set_opcode(data, op, opc);
        1
    }
}

// =============================================================================
// RuleOrCompare (ruleaction.cc:10818)
// =============================================================================

/// \brief Simplify INT_OR in comparisons with 0 (C++ `RuleOrCompare`, name
/// `"orcompare"`).
///
/// `(V | W) == 0` => `(V == 0) && (W == 0)`,
/// `(V | W) != 0` => `(V != 0) || (W != 0)`.
pub struct RuleOrCompare;

/// (unlace) The stack word a varnode reads, as (space index, offset): a LOAD of
/// a stack slot (its pointer resolves through the spacebase), a COPY of one, or
/// a varnode in the stack space itself (a free or input stack word).
fn stack_word(data: &Funcdata, vn: VarnodeId, depth: u32) -> Option<(i32, uintb)> {
    let v = data.vbank().get(vn)?;
    if let Some(def) = v.get_def() {
        match data.obank().get(def).map(|o| o.code()) {
            Some(OpCode::CPUI_LOAD) => {
                let (space, off) =
                    crate::ruleaction_4::RuleLoadVarnode::check_spacebase(data, def)?;
                return (space.get_type() == unlace_base::space::spacetype::IPTR_SPACEBASE)
                    .then(|| (space.get_index(), off));
            }
            Some(OpCode::CPUI_COPY) if depth < 2 => {
                let src = data.obank().get(def)?.get_in(0)?;
                return stack_word(data, src, depth + 1);
            }
            _ => {}
        }
    }
    let space = v.get_space();
    (space.get_type() == unlace_base::space::spacetype::IPTR_SPACEBASE)
        .then(|| (space.get_index(), v.get_offset()))
}

/// (unlace) Whether `V | W`, with `V = x ^ y` and `W = z ^ u`, is a two-word
/// equality whose two word pairs are adjacent stack words, or an adjacent stack
/// word pair against two constants (`x` above `z` and
/// `y` above `u`, or the other way round): the shape pairparam's XOR trigger
/// joins (`RuleDoubleInputPair`). `RuleOrCompare` leaves such an OR alone, so
/// the join can run once the words are inputs; it splits the OR otherwise.
fn two_word_stack_equality(data: &Funcdata, v: VarnodeId, w: VarnodeId) -> bool {
    let xor_inputs = |vn: VarnodeId| -> Option<(VarnodeId, VarnodeId)> {
        let def = data.vbank().get(vn)?.get_def()?;
        let o = data.obank().get(def)?;
        (o.code() == OpCode::CPUI_INT_XOR).then_some(())?;
        Some((o.get_in(0)?, o.get_in(1)?))
    };
    let (Some((x, y)), Some((z, u))) = (xor_inputs(v), xor_inputs(w)) else {
        return false;
    };
    let size = data.vbank().get(x).map(|vx| vx.get_size());
    if size.is_none() || size != data.vbank().get(y).map(|vy| vy.get_size()) {
        return false;
    }
    let size = size.unwrap_or(0) as uintb;
    // A word is a stack word (Some), a constant (None), or neither (no match).
    let word = |vn: VarnodeId| -> Option<Option<(i32, uintb)>> {
        if data.vbank().get(vn)?.is_constant() {
            Some(None)
        } else {
            stack_word(data, vn, 0).map(Some)
        }
    };
    let (Some(x), Some(y), Some(z), Some(u)) = (word(x), word(y), word(z), word(u)) else {
        return false;
    };
    let adjacent = |p: Option<(i32, uintb)>, q: Option<(i32, uintb)>| match (p, q) {
        (Some(p), Some(q)) => {
            p.0 == q.0 && (p.1.wrapping_sub(q.1) == size || q.1.wrapping_sub(p.1) == size)
        }
        _ => false,
    };
    let pair = |p: Option<(i32, uintb)>, q: Option<(i32, uintb)>| {
        adjacent(p, q) || (p.is_none() && q.is_none())
    };
    (adjacent(x, z) && pair(y, u)) || (adjacent(x, u) && pair(y, z))
}

impl Rule for RuleOrCompare {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_INT_OR]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(RULE_GROUP) {
            return None;
        }
        Some(Box::new(RuleOrCompare))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let outvn = data
            .obank()
            .get(op)
            .expect("oc: stale op")
            .get_out()
            .expect("oc: out");
        let mut has_compares = false;
        for comp_op in descend_ops(data, outvn) {
            let opc = data.obank().get(comp_op).expect("oc").code();
            if opc != OpCode::CPUI_INT_EQUAL && opc != OpCode::CPUI_INT_NOTEQUAL {
                return 0;
            }
            let cin1 = data
                .obank()
                .get(comp_op)
                .expect("oc")
                .get_in(1)
                .expect("oc: comp in1");
            if !data.vbank().get(cin1).expect("oc").constant_match(0) {
                return 0;
            }
            has_compares = true;
        }
        if !has_compares {
            return 0;
        }
        let v = data
            .obank()
            .get(op)
            .expect("oc")
            .get_in(0)
            .expect("oc: in0");
        let w = data
            .obank()
            .get(op)
            .expect("oc")
            .get_in(1)
            .expect("oc: in1");
        if data.vbank().get(v).expect("oc").is_free() {
            return 0;
        }
        if data.vbank().get(w).expect("oc").is_free() {
            return 0;
        }
        if data
            .get_arch()
            .unlace_options
            .get::<unlace_bandb_base::borrowcompare::PairParams>()
            .0
            && two_word_stack_equality(data, v, w)
        {
            return 0;
        }
        let v_size = data.vbank().get(v).expect("oc").get_size();
        let w_size = data.vbank().get(w).expect("oc").get_size();
        // iterate the (snapshotted) descendants, advancing before modifying each.
        for equal_op in descend_ops(data, outvn) {
            let opc = data.obank().get(equal_op).expect("oc").code();
            let zero_v = data.new_constant(v_size, 0);
            let zero_w = data.new_constant(w_size, 0);
            let addr = data.obank().get(equal_op).expect("oc").get_addr().clone();
            let eq_v = data.new_op(2, addr.clone());
            rule_set_opcode(data, eq_v, opc);
            data.op_set_input(eq_v, v, 0).expect("oc: set");
            data.op_set_input(eq_v, zero_v, 1).expect("oc: set");
            let eq_w = data.new_op(2, addr);
            rule_set_opcode(data, eq_w, opc);
            data.op_set_input(eq_w, w, 0).expect("oc: set");
            data.op_set_input(eq_w, zero_w, 1).expect("oc: set");
            // Varnode* eq_V_out = data.newUniqueOut(1, eq_V); eq_W_out likewise  -- STUB(W3)
            let eq_v_out = match new_unique_out(data, 1, eq_v) {
                Ok(o) => o,
                Err(_) => return 0, // STUB(W3): newUniqueOut unavailable
            };
            let eq_w_out = match new_unique_out(data, 1, eq_w) {
                Ok(o) => o,
                Err(_) => return 0,
            };
            data.op_insert_before(eq_v, equal_op);
            data.op_insert_before(eq_w, equal_op);
            // change INT_EQUAL -> BOOL_AND, INT_NOTEQUAL -> BOOL_OR
            let newopc = if opc == OpCode::CPUI_INT_EQUAL {
                OpCode::CPUI_BOOL_AND
            } else {
                OpCode::CPUI_BOOL_OR
            };
            rule_set_opcode(data, equal_op, newopc);
            data.op_set_input(equal_op, eq_v_out, 0).expect("oc: set");
            data.op_set_input(equal_op, eq_w_out, 1).expect("oc: set");
        }
        1
    }
}

// =============================================================================
// RuleExpandLoad (ruleaction.cc:10889)
// =============================================================================

/// \brief Convert LOAD size to match pointer data-type (C++ `RuleExpandLoad`,
/// name `"expandload"`).
///
/// (unlace) Only the AND form is taken, and only into a field a declared record
/// lays out, reached through a pointer whose type is locked; the truncation
/// form is never taken.  Both read bytes the program never reads (see
/// [`crate::narrowload`]).
pub struct RuleExpandLoad;

impl RuleExpandLoad {
    /// \brief Check that all uses of `vn` are of the form `(V & C) == D`
    /// (C++ `RuleExpandLoad::checkAndComparison`).
    pub fn check_and_comparison(data: &Funcdata, vn: VarnodeId) -> bool {
        for op in descend_ops(data, vn) {
            if data.obank().get(op).expect("el").code() != OpCode::CPUI_INT_AND {
                return false;
            }
            let in1 = data
                .obank()
                .get(op)
                .expect("el")
                .get_in(1)
                .expect("el: and in1");
            if !data.vbank().get(in1).expect("el").is_constant() {
                return false;
            }
            let out = data
                .obank()
                .get(op)
                .expect("el")
                .get_out()
                .expect("el: and out");
            let comp_op = match lone_descend(data, out) {
                Some(c) => c,
                None => return false,
            };
            let opc = data.obank().get(comp_op).expect("el").code();
            if opc != OpCode::CPUI_INT_EQUAL && opc != OpCode::CPUI_INT_NOTEQUAL {
                return false;
            }
            let cin1 = data
                .obank()
                .get(comp_op)
                .expect("el")
                .get_in(1)
                .expect("el: comp in1");
            if !data.vbank().get(cin1).expect("el").is_constant() {
                return false;
            }
        }
        true
    }

    /// \brief Expand the constants in the previously scanned `(V & C) == D` forms
    /// (C++ `RuleExpandLoad::modifyAndComparison`).
    ///
    /// Change the size and data-type of all the AND/EQUAL constants in these
    /// expressions: replace the input `oldVn` with the bigger `newVn` and shift
    /// each constant up by `offset` *bytes*.
    fn modify_and_comparison(
        data: &mut Funcdata,
        old_vn: VarnodeId,
        new_vn: VarnodeId,
        dt: &Rc<Datatype>,
        offset: int4,
    ) {
        let shift = 8 * offset; // Convert to shift amount (bits)
        let dt_size = dt.get_size();
        // Snapshot descendants before mutating (the C++ advances the iterator
        // before modifying each op).
        for and_op in descend_ops(data, old_vn) {
            let and_out = data
                .obank()
                .get(and_op)
                .expect("mac: stale and")
                .get_out()
                .expect("mac: and out");
            let comp_op = lone_descend(data, and_out)
                .expect("mac: checkAndComparison guaranteed lone descend");
            let and_c = data
                .obank()
                .get(and_op)
                .expect("mac: stale and")
                .get_in(1)
                .expect("mac: and in1");
            let and_off = data
                .vbank()
                .get(and_c)
                .expect("mac: stale and const")
                .get_offset();
            let new_and_off = and_off << shift;
            let new_and_const = data.new_constant(dt_size, new_and_off);
            data.vbank_mut()
                .get_mut(new_and_const)
                .expect("mac: stale new and const")
                .update_type(Rc::clone(dt));
            data.op_set_input(and_op, new_vn, 0)
                .expect("mac: opSetInput and 0");
            data.op_set_input(and_op, new_and_const, 1)
                .expect("mac: opSetInput and 1");
            let comp_c = data
                .obank()
                .get(comp_op)
                .expect("mac: stale comp")
                .get_in(1)
                .expect("mac: comp in1");
            let comp_off = data
                .vbank()
                .get(comp_c)
                .expect("mac: stale comp const")
                .get_offset();
            let new_comp_off = comp_off << shift;
            let new_comp_const = data.new_constant(dt_size, new_comp_off);
            data.vbank_mut()
                .get_mut(new_comp_const)
                .expect("mac: stale new comp const")
                .update_type(Rc::clone(dt));
            data.op_set_input(comp_op, new_comp_const, 1)
                .expect("mac: opSetInput comp 1");
        }
    }
}

/// A PTRSUB, possibly indexed through PTRADDs, names an object of the pointed-to size
/// (C++ `RuleExpandLoad::isFieldReference`).
fn is_field_reference(data: &Funcdata, mut ptr: VarnodeId) -> bool {
    loop {
        if !data
            .vbank()
            .get(ptr)
            .expect("is_field_reference: stale ptr")
            .is_written()
        {
            return false;
        }
        let def = data
            .vbank()
            .get(ptr)
            .expect("is_field_reference: stale ptr")
            .get_def()
            .expect("is_field_reference: written ptr has no def");
        let op = data
            .obank()
            .get(def)
            .expect("is_field_reference: stale def");
        match op.code() {
            OpCode::CPUI_PTRADD => {
                ptr = op.get_in(0).expect("is_field_reference: PTRADD input");
            }
            OpCode::CPUI_PTRSUB => return true,
            _ => return false,
        }
    }
}

impl Rule for RuleExpandLoad {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_LOAD]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        // C++ getGroup() == "cleanup" (coreaction.cc), not RULE_GROUP/"analysis".
        if !grouplist.contains("cleanup") && !grouplist.contains("expandload") {
            return None;
        }
        Some(Box::new(RuleExpandLoad))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        use crate::dtype::type_metatype;

        let out_vn = data
            .obank()
            .get(op)
            .expect("el: stale op")
            .get_out()
            .expect("el: out");
        let out_size = data
            .vbank()
            .get(out_vn)
            .expect("el: stale outVn")
            .get_size();
        let mut root_ptr = data
            .obank()
            .get(op)
            .expect("el: stale op")
            .get_in(1)
            .expect("el: load ptr");
        let mut add_op: Option<OpId> = None;
        let mut offset: int4 = 0;
        let el_type: Rc<Datatype>;
        let root_v = data.vbank().get(root_ptr).expect("el: stale rootPtr");
        if root_v.is_written() {
            let def_op = root_v.get_def().expect("el: written rootPtr has def");
            let def_code = data.obank().get(def_op).expect("el: stale defOp").code();
            let def_in1 = data.obank().get(def_op).expect("el: stale defOp").get_in(1);
            let def_in1_const = def_in1
                .map(|v| {
                    data.vbank()
                        .get(v)
                        .expect("el: stale defOp in1")
                        .is_constant()
                })
                .unwrap_or(false);
            if def_code == OpCode::CPUI_INT_ADD && def_in1_const {
                add_op = Some(def_op);
                let new_root = data
                    .obank()
                    .get(def_op)
                    .expect("el: stale defOp")
                    .get_in(0)
                    .expect("el: defOp in0");
                let off = data
                    .vbank()
                    .get(def_in1.unwrap())
                    .expect("el: stale defOp in1")
                    .get_offset();
                if off > 16 {
                    return 0; // INT_ADD offset must be small
                }
                offset = off as int4;
                // used only once
                let def_out = data
                    .obank()
                    .get(def_op)
                    .expect("el: stale defOp")
                    .get_out()
                    .expect("el: defOp out");
                if lone_descend(data, def_out).is_none() {
                    return 0;
                }
                root_ptr = new_root;
                el_type = Rc::clone(
                    data.vbank()
                        .get(root_ptr)
                        .expect("el: stale rootPtr")
                        .get_type_read_facing(def_op),
                );
            } else {
                el_type = Rc::clone(
                    data.vbank()
                        .get(root_ptr)
                        .expect("el: stale rootPtr")
                        .get_type_read_facing(op),
                );
            }
        } else {
            el_type = Rc::clone(
                data.vbank()
                    .get(root_ptr)
                    .expect("el: stale rootPtr")
                    .get_type_read_facing(op),
            );
        }
        if el_type.get_metatype() != type_metatype::TYPE_PTR {
            return 0;
        }
        let el_type = match el_type.get_ptr_to() {
            Some(p) => p,
            None => return 0,
        };
        if !el_type.is_enum_type() && !is_field_reference(data, root_ptr) {
            return 0;
        }
        // pointer data-type must be bigger
        if el_type.get_size() <= out_size {
            return 0;
        }
        if el_type.get_size() < out_size + offset {
            return 0;
        }
        let meta = el_type.get_metatype();
        if meta == type_metatype::TYPE_UNKNOWN
            || meta == type_metatype::TYPE_STRUCT
            || meta == type_metatype::TYPE_ARRAY
            || meta == type_metatype::TYPE_UNION
            || meta == type_metatype::TYPE_PARTIALSTRUCT
            || meta == type_metatype::TYPE_PARTIALUNION
        {
            return 0;
        }
        if !RuleExpandLoad::check_and_comparison(data, out_vn)
            || !crate::narrowload::widens_into_declared_field(data, root_ptr)
        {
            return 0;
        }
        let space_const = data
            .obank()
            .get(op)
            .expect("el: stale op")
            .get_in(0)
            .expect("el: load space");
        let spc = match space_from_const(data, space_const) {
            Some(s) => s,
            None => return 0,
        };
        let lsb_cut: int4 = if spc.is_big_endian() {
            el_type.get_size() - out_size - offset
        } else {
            offset
        };

        // Modify the LOAD.
        let new_out = data.new_unique(el_type.get_size(), Some(Rc::clone(&el_type)));
        data.op_set_output(op, new_out)
            .expect("el: opSetOutput newOut");
        if let Some(add) = add_op {
            data.op_set_input(op, root_ptr, 1)
                .expect("el: opSetInput rootPtr");
            data.op_destroy(add);
        }
        let dt = if meta != type_metatype::TYPE_INT && meta != type_metatype::TYPE_UINT {
            data.get_arch()
                .types()
                .expect("el: types factory")
                .get_base(el_type.get_size(), type_metatype::TYPE_UINT)
                .expect("el: getBase UINT")
        } else {
            Rc::clone(&el_type)
        };
        RuleExpandLoad::modify_and_comparison(data, out_vn, new_out, &dt, lsb_cut);
        1
    }
}

// =============================================================================
// Rule registration (W8 universalAction reads these IN C++ DEFINITION ORDER)
// =============================================================================

/// The [`RuleSpec`] rows for this batch, in C++ definition order.  The `group`
/// field is the stage group the rule registers against (the analysis family, as
/// in `coreaction.cc`'s `universalAction`); W8 wraps each in a [`RuleState`]
/// carrying the rule's exact C++ `name()` string.
pub fn specs() -> Vec<RuleSpec> {
    vec![
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RuleUnsigned2Float),
        },
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RuleInt2FloatCollapse),
        },
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RuleFuncPtrEncoding),
        },
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RuleThreeWayCompare),
        },
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RulePopcountBoolXor),
        },
        // Registered "protorecovery" (coreaction.cc / universalaction.rs), not RULE_GROUP.
        RuleSpec {
            group: "protorecovery",
            ctor: || Box::new(RulePiecePathology),
        },
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RuleXorSwap),
        },
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RuleLzcountShiftBool),
        },
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RuleFloatSign),
        },
        // Registered "cleanup" (coreaction.cc / universalaction.rs), not RULE_GROUP.
        RuleSpec {
            group: "cleanup",
            ctor: || Box::new(RuleFloatSignCleanup),
        },
        RuleSpec {
            group: RULE_GROUP,
            ctor: || Box::new(RuleOrCompare),
        },
        // Registered "cleanup" (coreaction.cc / universalaction.rs), not RULE_GROUP.
        RuleSpec {
            group: "cleanup",
            ctor: || Box::new(RuleExpandLoad),
        },
    ]
}

#[cfg(test)]
mod tests;
