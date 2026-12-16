//! Tests for `addrcompare_apply` (unlace `addrcompare`): equality and ordering of two stack
//! addresses of one frame fold on their displacements.

use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, FspecSpace, IopSpace, UniqueSpace, addrspace_flags,
    spacetype,
};
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use super::*;
use crate::context::{ArchContext, VarnodeId};
use crate::dtype::{Datatype, type_metatype};
use crate::varnode::{DefOpInfo, VarnodeBank};

fn build_manager() -> AddrSpaceManager {
    let mut m = AddrSpaceManager::new();
    m.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    m.insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
        .unwrap();
    m.insert_space(Rc::new(IopSpace::new(2))).unwrap();
    m.insert_space(Rc::new(FspecSpace::new(3))).unwrap();
    m.insert_space(Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "ram",
        false,
        8,
        1,
        4,
        addrspace_flags::hasphysical,
        1,
        1,
    )))
    .unwrap();
    m
}

fn build_fd() -> Funcdata {
    let mut ctx = ArchContext::new(build_manager());
    let glb = Rc::new(ctx);
    let ram = Rc::clone(glb.manage().get_space_by_name("ram").unwrap());
    let addr = Address::new(ram, 0x1000);
    Funcdata::new("func", "func", glb, addr, 0x10000000, 0x40).unwrap()
}

fn unk(size: int4) -> Rc<Datatype> {
    Rc::new(Datatype::new(size, type_metatype::TYPE_UNKNOWN))
}

fn no_replace()
-> impl FnMut(&mut VarnodeBank, VarnodeId, VarnodeId) -> unlace_base::error::UnlaceResult<()> {
    |_: &mut VarnodeBank, _: VarnodeId, _: VarnodeId| Ok(())
}

fn formal_input(fd: &mut Funcdata, off: u64, size: int4) -> VarnodeId {
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    let vn = fd.new_varnode(size, &Address::new(ram, off), None);
    fd.set_input_varnode(vn).unwrap()
}

/// `out = opc(inputs)` at a fresh address, `out` a new unique of `size` bytes.
fn emit(fd: &mut Funcdata, opc: OpCode, inputs: &[VarnodeId], size: int4) -> (OpId, VarnodeId) {
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    static NEXT: AtomicU64 = AtomicU64::new(0x100);
    let off = NEXT.fetch_add(4, Ordering::Relaxed);
    let op = fd
        .obank_mut()
        .create_at(inputs.len() as int4, Address::new(ram, off));
    fd.obank_mut().mark_alive(op);
    fd.obank_mut()
        .change_opcode(op, crate::typeop::type_op_for(opc));
    for (slot, &vn) in inputs.iter().enumerate() {
        fd.vbank_mut().add_descend(vn, op).unwrap();
        fd.obank_mut()
            .get_mut(op)
            .unwrap()
            .set_input(Some(vn), slot as int4);
    }
    let out = fd.new_unique(size, Some(unk(size)));
    let seq = fd.obank().get(op).unwrap().get_seq_num().clone();
    let out = fd
        .vbank_mut()
        .set_def(
            out,
            DefOpInfo {
                id: op,
                seqnum: seq,
            },
            &mut no_replace(),
        )
        .unwrap();
    fd.obank_mut().get_mut(op).unwrap().set_output(Some(out));
    (op, out)
}

/// A frame pointer: a formal spacebase value, read by the comparisons below.
fn frame_pointer(fd: &mut Funcdata) -> VarnodeId {
    let sp = formal_input(fd, 0x3000, 8);
    fd.vbank_mut().get_mut(sp).unwrap().set_spacebase();
    sp
}

/// `sp + k` as an `INT_ADD` of the spacebase with a constant, at 8 bytes.
fn frame_address(fd: &mut Funcdata, sp: VarnodeId, k: u64) -> VarnodeId {
    let c = fd.new_constant(8, k);
    emit(fd, OpCode::CPUI_INT_ADD, &[sp, c], 8).1
}

/// The op that defines `vn`, after a fold.
fn def_of(fd: &Funcdata, vn: VarnodeId) -> OpId {
    fd.vbank().get(vn).unwrap().get_def().unwrap()
}

fn folded_value(fd: &Funcdata, op: OpId) -> Option<u64> {
    let o = fd.obank().get(op).unwrap();
    if o.code() != OpCode::CPUI_COPY {
        return None;
    }
    let k = o.get_in(0)?;
    Some(fd.vbank().get(k).unwrap().get_offset())
}

#[test]
fn ordering_of_frame_displacements_folds() {
    let mut fd = build_fd();
    let sp = frame_pointer(&mut fd);
    let a = frame_address(&mut fd, sp, 4);
    let b = frame_address(&mut fd, sp, u64::MAX - 7); // sp - 8
    let (_, lt_u) = emit(&mut fd, OpCode::CPUI_INT_LESS, &[a, b], 1);
    let (_, lt_s) = emit(&mut fd, OpCode::CPUI_INT_SLESS, &[b, a], 1);
    let (_, le_s) = emit(&mut fd, OpCode::CPUI_INT_SLESSEQUAL, &[a, a], 1);
    let n = addrcompare_apply(&mut fd);
    assert_eq!(n, 3);
    assert_eq!(
        folded_value(&fd, def_of(&fd, lt_u)),
        Some(0),
        "4 < -8 is false"
    );
    assert_eq!(
        folded_value(&fd, def_of(&fd, lt_s)),
        Some(1),
        "-8 < 4 is true"
    );
    assert_eq!(
        folded_value(&fd, def_of(&fd, le_s)),
        Some(1),
        "4 <= 4 is true"
    );
}

#[test]
fn ordering_on_a_16_bit_frame_is_left_alone() {
    let mut fd = build_fd();
    let sp = formal_input(&mut fd, 0x3000, 2);
    fd.vbank_mut().get_mut(sp).unwrap().set_spacebase();
    let c4 = fd.new_constant(2, 4);
    let a = emit(&mut fd, OpCode::CPUI_INT_ADD, &[sp, c4], 2).1;
    let cm8 = fd.new_constant(2, 0xfff8);
    let b = emit(&mut fd, OpCode::CPUI_INT_ADD, &[sp, cm8], 2).1;
    // With sp = 0x7ffc, b = 0x7ff4 and a = 0x8000: signed, a < b although 4 > -8.
    let (lt_s, _) = emit(&mut fd, OpCode::CPUI_INT_SLESS, &[b, a], 1);
    let (lt_u, _) = emit(&mut fd, OpCode::CPUI_INT_LESS, &[a, b], 1);
    let (eq, _) = emit(&mut fd, OpCode::CPUI_INT_EQUAL, &[a, b], 1);
    assert_eq!(addrcompare_apply(&mut fd), 1);
    assert_eq!(fd.obank().get(lt_s).unwrap().code(), OpCode::CPUI_INT_SLESS);
    assert_eq!(fd.obank().get(lt_u).unwrap().code(), OpCode::CPUI_INT_LESS);
    assert_eq!(folded_value(&fd, eq), Some(0));
}

#[test]
fn equality_of_frame_addresses_still_folds() {
    let mut fd = build_fd();
    let sp = frame_pointer(&mut fd);
    let a = frame_address(&mut fd, sp, 4);
    let b = frame_address(&mut fd, sp, 12);
    let (_, eq) = emit(&mut fd, OpCode::CPUI_INT_EQUAL, &[a, b], 8);
    let (_, ne) = emit(&mut fd, OpCode::CPUI_INT_NOTEQUAL, &[a, b], 8);
    addrcompare_apply(&mut fd);
    assert_eq!(folded_value(&fd, def_of(&fd, eq)), Some(0));
    assert_eq!(folded_value(&fd, def_of(&fd, ne)), Some(1));
}
