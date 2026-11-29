//! Barrier and synchronisation user ops printed as the builtins the source called.
//!
//! SLEIGH lifts PowerPC `sync L` as `sync(tmp)` with `tmp = L`, and `isync` as
//! `instructionSynchronize()`; these print as `__sync()`, `__lwsync()`, `__ptesync()`
//! or `__isync()`. MIPS `sync` is `SYNC(stype)` and prints as `_sync(stype)`, MIPS
//! `synci` is `synciCache(addr)` and prints as `_synci(addr)`, and RISC-V
//! `sfence.vma rs1,rs2` prints as `_sfence(rs1, rs2)`. The RISC-V `fence pred,succ`
//! user op carries its predecessor and successor sets; a full fence (both `rw` or both
//! `iorw`) prints as `atomic_thread_fence()`. With the option off the RISC-V fence
//! keeps its `fence()` spelling and drops the operands the spec now passes, so the
//! default output does not change. The rewrite is keyed on the user-op name and changes
//! only the spelling of the call; the PowerPC `sync` operand must be a constant, directly
//! or through one COPY, and any other value keeps the SLEIGH name.

use crate::acleintrinsics::{Arg, Intrinsic};
use crate::architecture::Architecture;
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;

/// The builtin a user op prints as, when `barrierintrinsics` is on. With the option
/// off, the only rewrite is the RISC-V `fence` spelling that drops its operands.
#[doc(hidden)]
pub fn intrinsic(fd: &Funcdata, arch: &Architecture, op: OpId, name: &[u8]) -> Option<Intrinsic> {
    let on = arch
        .unlace_options
        .get::<crate::printc::BarrierIntrinsics>()
        .0;
    let family = arch.archid.split(':').next()?;
    let o = fd.obank().get(op)?;
    let operands: Vec<VarnodeId> = (1..o.num_input()).filter_map(|i| o.get_in(i)).collect();
    if family == "RISCV" && name == b"fence" {
        return riscv_fence(fd, on, &operands);
    }
    if !on {
        return None;
    }
    if arch.archid.starts_with("PowerPC:") {
        let l = match operands.as_slice() {
            &[l] => constant(fd, l),
            _ => None,
        };
        return Some(Intrinsic {
            name: spelling(name, l)?,
            args: Vec::new(),
        });
    }
    let spelled = other_spelling(family, name)?;
    Some(Intrinsic {
        name: spelled,
        args: operands.into_iter().map(Arg::Vn).collect(),
    })
}

/// The spelling of a RISC-V `fence` user op. Off, it is always `fence()`, as before the
/// spec passed the pred and succ operands; on, only a full fence is renamed, and any
/// other fence keeps its generic spelling.
fn riscv_fence(fd: &Funcdata, on: bool, operands: &[VarnodeId]) -> Option<Intrinsic> {
    if !on {
        return Some(Intrinsic {
            name: "fence",
            args: Vec::new(),
        });
    }
    let (pred, succ) = match operands {
        &[pred, succ] => (constant(fd, pred)?, constant(fd, succ)?),
        _ => return None,
    };
    Some(Intrinsic {
        name: fence_spelling(pred, succ)?,
        args: Vec::new(),
    })
}

/// The builtin a MIPS or RISC-V user op named `name` prints as, given the processor
/// family of the architecture ID.
#[doc(hidden)]
pub fn other_spelling(family: &str, name: &[u8]) -> Option<&'static str> {
    match (family, name) {
        ("MIPS", b"SYNC") => Some("_sync"),
        ("MIPS", b"synciCache") => Some("_synci"),
        ("RISCV", b"sfence.vma") => Some("_sfence"),
        _ => None,
    }
}

/// The builtin a RISC-V `fence pred,succ` prints as: a fence ordering every prior access
/// before every later one, `rw,rw` or `iorw,iorw`, is the full fence C11 names
/// `atomic_thread_fence`. The 4-bit sets are the spec's `pred` and `succ` fields.
#[doc(hidden)]
pub fn fence_spelling(pred: u64, succ: u64) -> Option<&'static str> {
    match (pred, succ) {
        (0x3, 0x3) | (0xf, 0xf) => Some("atomic_thread_fence"),
        _ => None,
    }
}

/// The builtin a user op named `name` prints as, given the constant `l` of a
/// `sync` operand (`None` when it is not a constant).
#[doc(hidden)]
pub fn spelling(name: &[u8], l: Option<u64>) -> Option<&'static str> {
    match (name, l) {
        (b"sync", Some(0)) => Some("__sync"),
        (b"sync", Some(1)) => Some("__lwsync"),
        (b"sync", Some(2)) => Some("__ptesync"),
        (b"instructionSynchronize", None) => Some("__isync"),
        _ => None,
    }
}

/// The value of `vn` when it is a constant, or the constant a single COPY assigns it.
fn constant(fd: &Funcdata, vn: VarnodeId) -> Option<u64> {
    let v = fd.vbank().get(vn)?;
    if v.is_constant() {
        return Some(v.get_offset());
    }
    let def = fd.obank().get(v.get_def()?)?;
    if def.code() != OpCode::CPUI_COPY {
        return None;
    }
    let src = fd.vbank().get(def.get_in(0)?)?;
    src.is_constant().then(|| src.get_offset())
}

#[cfg(test)]
mod tests;
