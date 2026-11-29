//! (unlace `riscvcsr`) Print the mask of a `riscv_clear_csr` user op as the value that
//! csrc clears, not as its complement.
//!
//! The csrc sinc computes `csr &= ~x`, so the IR's mask is the `~x` that a NEGATE
//! produces. The rewrite keeps that NEGATE live (peeling it in the IR crashed the decompile),
//! and the printer reads through it here.

use crate::context::VarnodeId;
use crate::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;

/// The value a `riscv_clear_csr` mask prints as: `x` when `vn` is the `~x` a NEGATE
/// defines, else `vn` itself.
pub fn csr_clear_mask(fd: &Funcdata, vn: VarnodeId) -> VarnodeId {
    let def = fd.vbank().get(vn).and_then(|v| v.get_def());
    match def.and_then(|d| fd.obank().get(d)) {
        Some(op) if op.code() == OpCode::CPUI_INT_NEGATE => op.get_in(0).unwrap_or(vn),
        _ => vn,
    }
}
