//! (unlace) A shift by exactly the operand's width, printed so that C defines it.
//!
//! A double-width shift (`shld`, `shrd`, an `__int128` `x >> n`) is lifted as
//! `(lo >> n) | (hi << (W - n))` with `n` masked to below `W`. At `n == 0` the
//! amount `W - n` is `W`, and p-code defines a shift by the width as zero, so the
//! lifted value is `lo`. C does not: `hi << 64` of a 64-bit operand is undefined,
//! and the instruction the compiler emits for it masks the count to zero and
//! leaves `hi` in place, so the printed `a1 << 0x40 - (a2 & 0x3f)` ORs `hi` into
//! the result when the count is zero.
//!
//! [`plan`] selects a shift of a 4- or 8-byte value whose implied count is
//! `W - y` with `y` known to be below `W`; the printer then shifts by one bit
//! first and by `W - 1 - y` after, which is `W - y` bits in all, every one of
//! them defined, and zero when `y` is zero.

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;

/// The operands of one shift by `W - y`.
#[doc(hidden)]
pub struct FullWidthShift {
    /// The shifted value.
    pub lhs: VarnodeId,
    /// `y`, the value subtracted from the width.
    pub below: VarnodeId,
    /// `W - 1`, the amount of the second shift when `y` is zero.
    pub rest: u64,
}

/// `op`, a shift of a 4- or 8-byte value by an implied `W - y` with `y < W`.
#[doc(hidden)]
pub fn plan(fd: &Funcdata, op: OpId) -> Option<FullWidthShift> {
    let shift = fd.obank().get(op)?;
    if !matches!(
        shift.code(),
        OpCode::CPUI_INT_LEFT | OpCode::CPUI_INT_RIGHT | OpCode::CPUI_INT_SRIGHT
    ) || shift.num_input() != 2
    {
        return None;
    }
    let (lhs, count) = (shift.get_in(0)?, shift.get_in(1)?);
    let value = fd.vbank().get(lhs)?;
    let width = value.get_size();
    if !matches!(width, 4 | 8) {
        return None;
    }
    let bits = u64::try_from(width).ok()? * 8;
    let amount = fd.vbank().get(count)?;
    if !amount.is_implied() {
        return None;
    }
    let sub = fd.obank().get(amount.get_def()?)?;
    if sub.code() != OpCode::CPUI_INT_SUB || sub.num_input() != 2 {
        return None;
    }
    let (top, below) = (sub.get_in(0)?, sub.get_in(1)?);
    let top = fd.vbank().get(top).filter(|v| v.is_constant())?;
    let y = fd.vbank().get(below)?;
    if top.get_offset() != bits || y.is_constant() || y.get_nz_mask() >= bits {
        return None;
    }
    Some(FullWidthShift {
        lhs,
        below,
        rest: bits - 1,
    })
}
