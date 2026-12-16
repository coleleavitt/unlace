//! (unlace `riscvcsr`) Print the mask of a `riscv_clear_csr` user op as the value that
//! csrc clears, not as its complement.
//!
//! The csrc sinc computes `csr &= ~x`, so the IR's mask is the `~x` that a NEGATE
//! produces. The rewrite keeps that NEGATE live (peeling it in the IR crashed the decompile),
//! and the printer reads through it here.

use crate::context::VarnodeId;
use crate::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;

/// What a `riscv_clear_csr` mask prints as: the value csrc clears, the complement of the
/// IR's mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearMask {
    /// `x`, the input of the inlined NEGATE `~x` that defines the mask.
    Value(VarnodeId),
    /// `~t`: the mask `t` is printed as a variable of its own (a NEGATE's explicit
    /// output, or any other value), so its complement is printed, not the NEGATE's
    /// input, which may have changed since `t` was set.
    Complement(VarnodeId),
    /// The complement of a constant mask (the NEGATE folded into it), at its width.
    Constant { value: u64, size: i32 },
}

/// The [`ClearMask`] of the mask `vn`.
pub fn csr_clear_mask(fd: &Funcdata, vn: VarnodeId) -> ClearMask {
    let Some(v) = fd.vbank().get(vn) else {
        return ClearMask::Complement(vn);
    };
    if v.is_constant() {
        return complement_constant(v.get_offset(), v.get_size());
    }
    let negate = v
        .get_def()
        .and_then(|d| fd.obank().get(d))
        .filter(|op| op.code() == OpCode::CPUI_INT_NEGATE && v.is_implied());
    match negate.and_then(|op| op.get_in(0)) {
        Some(x) => ClearMask::Value(x),
        None => ClearMask::Complement(vn),
    }
}

fn complement_constant(value: u64, size: i32) -> ClearMask {
    let bits = 8 * size.clamp(1, 8) as u32;
    let mask = if bits == 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    ClearMask::Constant {
        value: !value & mask,
        size,
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use unlace_base::address::Address;
    use unlace_base::space::{
        AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
    };
    use unlace_num::opcodes::OpCode;

    use super::{ClearMask, complement_constant, csr_clear_mask};
    use crate::context::{ArchContext, TypeOp};
    use crate::funcdata::Funcdata;

    /// A constant mask prints its complement, an inlined `~x` prints `x`, and a mask that
    /// is a variable of its own prints as `~t`.
    #[test]
    fn each_mask_shape_prints_the_value_csrc_clears() {
        let mut manager = AddrSpaceManager::new();
        manager.insert_space(Rc::new(ConstantSpace::new())).unwrap();
        manager
            .insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
            .unwrap();
        let ram = Rc::new(AddrSpace::new(
            spacetype::IPTR_PROCESSOR,
            "ram",
            false,
            8,
            1,
            2,
            addrspace_flags::hasphysical,
            1,
            1,
        ));
        manager.insert_space(Rc::clone(&ram)).unwrap();
        let mut fd = Funcdata::new(
            "f",
            "f",
            Rc::new(ArchContext::new(manager)),
            Address::new(Rc::clone(&ram), 0x1000),
            0x1000,
            0x100,
        )
        .unwrap();
        let constant = fd.new_constant(4, 0xffff_fff7);
        assert_eq!(
            csr_clear_mask(&fd, constant),
            ClearMask::Constant { value: 8, size: 4 }
        );
        let mut negate = |at: u64, implied: bool| {
            let op = fd.new_op(1, Address::new(Rc::clone(&ram), at));
            fd.obank_mut().change_opcode(
                op,
                TypeOp::new(OpCode::CPUI_INT_NEGATE, 0, "INT_NEGATE".to_string()),
            );
            let x = fd.new_constant(4, 8);
            fd.op_set_input(op, x, 0).unwrap();
            let out = fd.new_unique_out(4, op).unwrap();
            if implied {
                fd.vbank_mut().get_mut(out).unwrap().set_implied();
            }
            (x, out)
        };
        let (x, inlined) = negate(0x1000, true);
        let (_, held) = negate(0x1004, false);
        assert_eq!(csr_clear_mask(&fd, inlined), ClearMask::Value(x));
        assert_eq!(csr_clear_mask(&fd, held), ClearMask::Complement(held));
    }

    /// A folded `~0x8` mask (`0xfffffff7`) prints as the `8` csrc clears.
    #[test]
    fn a_constant_mask_prints_its_complement() {
        assert_eq!(
            complement_constant(0xffff_fff7, 4),
            ClearMask::Constant { value: 8, size: 4 }
        );
        assert_eq!(
            complement_constant(0xffff_ffff_ffff_fffe, 8),
            ClearMask::Constant { value: 1, size: 8 }
        );
    }
}
