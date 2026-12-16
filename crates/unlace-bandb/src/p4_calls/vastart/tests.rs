//! Tests for the AAPCS64 `va_start` finder: the named-argument count and its scan.

use std::rc::Rc;

use unlace_base::address::Address;

use super::*;
use crate::context::{ArchContext, BlockId};
use crate::funcdata_spacebase::spacebase_fixtures::{build_fd, make_sp_in, reg_addr};

const SAVE: u64 = 0u64.wrapping_sub(0x100);
const LIST: u64 = 0u64.wrapping_sub(0x140);

struct Fx {
    fd: Funcdata,
    block: BlockId,
    sp: VarnodeId,
    pc: u64,
}

impl Fx {
    fn new() -> Self {
        let original = build_fd();
        let entry = original.get_address().clone();
        let manager = Rc::clone(&original.get_arch().manage);
        drop(original);
        let mut context = ArchContext::new_shared(manager);
        context
            .unlace_options
            .set(crate::vaargaapcs::VaArgAapcs::On);
        context.aapcs64_va_list = true;
        let mut fd = Funcdata::new("f", "f", Rc::new(context), entry, 0x1000_0000, 0x40).unwrap();
        let sp = make_sp_in(&mut fd);
        fd.vbank_mut().get_mut(sp).unwrap().set_spacebase();
        let root = fd.bblocks_root_pub();
        let block = fd.bblocks_mut().new_block_basic(root);
        Fx {
            fd,
            block,
            sp,
            pc: 0x1100,
        }
    }

    fn op(&mut self, code: OpCode, inputs: &[VarnodeId]) -> OpId {
        self.pc += 4;
        let op = self
            .fd
            .new_op(inputs.len() as int4, reg_addr(&self.fd, self.pc));
        self.fd.op_set_opcode_code(op, code);
        for (slot, &vn) in inputs.iter().enumerate() {
            self.fd.op_set_input(op, vn, slot as int4).unwrap();
        }
        self.fd.op_insert(op, self.block, None);
        op
    }

    /// `*(stack + at) = value` as a COPY into the stack slot.
    fn store(&mut self, at: u64, size: int4, value: VarnodeId) {
        let op = self.op(OpCode::CPUI_COPY, &[value]);
        let stack = Rc::clone(self.fd.get_arch().manage().get_stack_space().unwrap());
        self.fd
            .new_varnode_out(size, &Address::new(stack, at), op)
            .unwrap();
    }

    fn stack_ptr(&mut self, off: u64) -> VarnodeId {
        let c = self.fd.new_constant(8, off);
        let sp = self.sp;
        let op = self.op(OpCode::CPUI_INT_ADD, &[sp, c]);
        self.fd.new_unique_out(8, op).unwrap()
    }
}

#[test]
fn an_unrelated_stack_word_does_not_end_the_search() {
    let mut fx = Fx::new();
    let junk = fx.fd.new_varnode(8, &reg_addr(&fx.fd, 0x60), None);
    let junk = fx.fd.set_input_varnode(junk).unwrap();
    fx.store(0u64.wrapping_sub(0x10), 8, junk);
    for (field, off) in [
        (0, 0x40),
        (8, SAVE.wrapping_add(192)),
        (16, SAVE.wrapping_add(128)),
    ] {
        let p = fx.stack_ptr(off);
        fx.store(LIST.wrapping_add(field), 8, p);
    }
    // One named general register (-56) and one named vector register (-112).
    let offs = ((-112i64 as u32 as u64) << 32) | (-56i64 as u32 as u64);
    let c = fx.fd.new_constant(8, offs);
    fx.store(LIST.wrapping_add(24), 8, c);
    let m = find_aapcs(&fx.fd).expect("the va_start after the unrelated word");
    assert_eq!(m.list, LIST);
    assert_eq!(m.named, 2, "a named float argument counts too");
    assert_eq!(m.save_len, 192);
}

#[test]
fn named_arguments_count_both_register_files() {
    assert_eq!(aapcs_named(-56, -128), 1);
    assert_eq!(aapcs_named(-56, -112), 2);
    assert_eq!(aapcs_named(-64, -128), 0);
}

#[test]
fn a_save_area_that_wraps_past_zero_still_holds_its_spills() {
    let start = 0u64.wrapping_sub(0x10);
    assert!(in_save_area(start, start, 176));
    assert!(in_save_area(0x20, start, 176));
    assert!(!in_save_area(0xa0, start, 176));
}

#[test]
fn the_overflow_area_counts_the_named_stack_arguments() {
    // SysV: the first stack argument sits above the return address.
    assert_eq!(last_stack_slot(8, 8), None);
    assert_eq!(last_stack_slot(16, 8), Some(8));
    assert_eq!(last_stack_slot(32, 8), Some(24));
    // AAPCS64: no return address on the stack.
    assert_eq!(last_stack_slot(0, 0), None);
    assert_eq!(last_stack_slot(8, 0), Some(0));
    // A negative or misaligned offset is no overflow area.
    assert_eq!(last_stack_slot(0u64.wrapping_sub(8), 8), None);
    assert_eq!(last_stack_slot(20, 8), None);
}
