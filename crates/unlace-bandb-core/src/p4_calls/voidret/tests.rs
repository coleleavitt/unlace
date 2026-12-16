//! Unit tests for `voidret`'s call-result walk.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, SpacebaseSpace, UniqueSpace, VarnodeStorage,
    addrspace_flags, spacetype,
};
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::{ArchContext, BlockId, VarnodeId};
use crate::funcdata::Funcdata;

use super::addresses_memory;

fn funcdata() -> (Funcdata, Rc<AddrSpace>) {
    let mut manage = AddrSpaceManager::new();
    manage.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    manage
        .insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
        .unwrap();
    let reg = Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "register",
        false,
        8,
        1,
        2,
        addrspace_flags::hasphysical,
        1,
        1,
    ));
    manage.insert_space(Rc::clone(&reg)).unwrap();
    manage
        .insert_space(Rc::new(SpacebaseSpace::new(
            "stack", 3, 8, &reg, 1, true, false,
        )))
        .unwrap();
    let stack = Rc::clone(manage.get_stack_space().unwrap());
    let sp = VarnodeStorage {
        space: Some(Rc::clone(&reg)),
        offset: 0x20,
        size: 8,
    };
    manage.add_spacebase_pointer(&stack, &sp, 8, true).unwrap();
    let entry = Address::new(Rc::clone(&reg), 0x1000);
    let fd = Funcdata::new(
        "f",
        "f",
        Rc::new(ArchContext::new(manage)),
        entry,
        0x1000_0000,
        0x40,
    )
    .unwrap();
    (fd, reg)
}

fn input(fd: &mut Funcdata, reg: &Rc<AddrSpace>, off: u64) -> VarnodeId {
    let vn = fd.new_varnode(8, &Address::new(Rc::clone(reg), off), None);
    fd.set_input_varnode(vn).unwrap()
}

fn emit(
    fd: &mut Funcdata,
    reg: &Rc<AddrSpace>,
    bl: BlockId,
    pc: u64,
    code: OpCode,
    ins: &[VarnodeId],
    out: Option<int4>,
) -> Option<VarnodeId> {
    let op = fd.new_op(ins.len() as int4, Address::new(Rc::clone(reg), pc));
    fd.op_set_opcode_code(op, code);
    let out = out.map(|size| fd.new_unique_out(size, op).unwrap());
    for (slot, vn) in ins.iter().enumerate() {
        fd.op_set_input(op, *vn, slot as int4).unwrap();
    }
    fd.op_insert(op, bl, None);
    out
}

/// `buf[g()]`: the call's result is the PTRADD's index, the LOAD's address is
/// the base plus it, and the result addresses no memory itself. The base does.
#[test]
fn an_index_into_an_array_addresses_no_memory() {
    let (mut fd, reg) = funcdata();
    let root = fd.bblocks_root_pub();
    let bl = fd.bblocks_mut().new_block_basic(root);
    let base = input(&mut fd, &reg, 0x38);
    let index = input(&mut fd, &reg, 0x0);
    let one = fd.new_constant(8, 1);
    let ptr = emit(
        &mut fd,
        &reg,
        bl,
        0x1001,
        OpCode::CPUI_PTRADD,
        &[base, index, one],
        Some(8),
    )
    .unwrap();
    let space = fd.new_constant(8, 0);
    emit(
        &mut fd,
        &reg,
        bl,
        0x1002,
        OpCode::CPUI_LOAD,
        &[space, ptr],
        Some(1),
    );
    assert!(addresses_memory(&fd, base));
    assert!(!addresses_memory(&fd, index));
}
