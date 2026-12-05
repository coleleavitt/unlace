//! (unlace `readableexpr`) Expression spelling that reads the way Hex-Rays and hand-written C do,
//! with the IR and the value of every expression unchanged.
//!
//! Three printing rules, C output only:
//!
//! * a binary operator whose operand is a binary operator of a different family (arithmetic,
//!   shift, bit operator, comparison, logical) prints the operand in parentheses even where C's
//!   precedence makes them redundant: `(x + 1) & 0xff`, `(v >> 3) & 1`, `(a & b) | c`. Readers
//!   (and `-Wparentheses`) do not carry the precedence table for `&`, `<<` and `+`;
//! * an addition of a negative signed constant prints as the subtraction of its magnitude:
//!   `x + -16` prints `x - 16`;
//! * a constant that no bit operator reads and that is below 0x10000 prints in decimal, and a shift
//!   count always does: `v << 0x10` prints `v << 16`, `memcpy(d,s,0x40)` prints `memcpy(d,s,64)`.
//!   A mask (the operand of `&`, `|`, `^`) keeps its natural base.

use unlace_base::types::uintb;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::dtype::type_metatype::TYPE_INT;
use crate::funcdata::Funcdata;
use crate::funcdata_facing::FuncdataFacingExt;
use crate::printlanguage::{OpToken, TokenType};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Arith,
    Shift,
    BitAnd,
    BitXor,
    BitOr,
    Compare,
    LogicAnd,
    LogicOr,
}

fn family(tok: &OpToken) -> Option<Family> {
    if tok.token_type != TokenType::Binary {
        return None;
    }
    Some(match tok.print1 {
        "+" | "-" | "*" | "/" | "%" => Family::Arith,
        "<<" | ">>" => Family::Shift,
        "&" => Family::BitAnd,
        "^" => Family::BitXor,
        "|" => Family::BitOr,
        "<" | "<=" | ">" | ">=" | "==" | "!=" => Family::Compare,
        "&&" => Family::LogicAnd,
        "||" => Family::LogicOr,
        _ => return None,
    })
}

/// Does the binary operator `child`, printed as an operand of the binary operator `parent`, get
/// parentheses although C's precedence does not require them?
pub fn wants_parens(parent: &OpToken, child: &OpToken) -> bool {
    use Family::*;
    let (Some(p), Some(c)) = (family(parent), family(child)) else {
        return false;
    };
    if p == c {
        return false;
    }
    match p {
        Shift => matches!(c, Arith | BitAnd | BitXor | BitOr),
        BitAnd | BitXor | BitOr => matches!(
            c,
            Arith | Shift | Compare | BitAnd | BitXor | BitOr
        ),
        Compare => matches!(c, Shift),
        LogicAnd | LogicOr => matches!(c, BitAnd | BitXor | BitOr | LogicAnd),
        Arith => false,
    }
}

fn sign_extend(val: uintb, sz: i32) -> i64 {
    let bits = u32::try_from(sz.clamp(1, 8)).unwrap_or(8) * 8;
    if bits >= 64 {
        val as i64
    } else {
        let shift = 64 - bits;
        ((val << shift) as i64) >> shift
    }
}

fn truncate(val: uintb, sz: i32) -> uintb {
    let bits = u32::try_from(sz.clamp(1, 8)).unwrap_or(8) * 8;
    if bits >= 64 {
        val
    } else {
        val & ((1u64 << bits) - 1)
    }
}

/// `lhs + constant` where the constant is a plain signed integer below zero and above -2^31.
pub struct NegatedAdd {
    pub lhs: VarnodeId,
    pub constant: VarnodeId,
    /// The magnitude of the constant, in the constant's own size.
    pub magnitude: uintb,
}

/// Is `op` an integer addition of a value and a negative signed constant that prints as a
/// subtraction?
pub fn negated_add(fd: &Funcdata, op: OpId) -> Option<NegatedAdd> {
    let o = fd.obank().get(op)?;
    if o.code() != OpCode::CPUI_INT_ADD {
        return None;
    }
    let lhs = o.get_in(0)?;
    let constant = o.get_in(1)?;
    let l = fd.vbank().get(lhs)?;
    let r = fd.vbank().get(constant)?;
    if l.is_constant() || !r.is_constant() || r.is_annotation() {
        return None;
    }
    if r.is_unsigned_print() || r.is_long_print() {
        return None;
    }
    if fd.vn_high_display_format(constant) != crate::printc::display_format::NONE {
        return None;
    }
    let ct = fd.vn_type_read_facing(constant, op);
    if ct.get_metatype() != TYPE_INT || ct.is_enum_type() || ct.is_char_print() {
        return None;
    }
    let sz = r.get_size();
    let signed = sign_extend(r.get_offset(), sz);
    if signed >= 0 || signed < -0x7fff_ffff {
        return None;
    }
    Some(NegatedAdd {
        lhs,
        constant,
        magnitude: truncate(signed.unsigned_abs(), sz),
    })
}

/// Does the integer constant `val` (`sz` bytes) that `op` reads print in decimal? A value from
/// 10 up to 0xffff that no bit operator reads, or the count of a shift.
pub fn small_decimal(fd: &Funcdata, op: OpId, val: uintb, sz: i32) -> bool {
    let v = truncate(val, sz);
    if !(10..0x10000).contains(&v) {
        return false;
    }
    let Some(o) = fd.obank().get(op) else {
        return false;
    };
    match o.code() {
        OpCode::CPUI_INT_AND | OpCode::CPUI_INT_OR | OpCode::CPUI_INT_XOR => false,
        OpCode::CPUI_INT_LEFT | OpCode::CPUI_INT_RIGHT | OpCode::CPUI_INT_SRIGHT => o
            .get_in(1)
            .and_then(|vn| fd.vbank().get(vn))
            .is_some_and(|c| c.is_constant() && truncate(c.get_offset(), c.get_size()) == v),
        _ => true,
    }
}
