//! CFG fixtures for the value-range engine and the rules that consume it.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, FspecSpace, IopSpace, UniqueSpace, addrspace_flags,
    spacetype,
};

use crate::context::{ArchContext, TypeOp};
use crate::dtype::{Datatype, type_metatype};

use crate::context::{BlockId, OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::rangeutil::CircleRange;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use super::ubounds;

pub(crate) fn build_fd() -> Funcdata {
    build_fd_with(|_| {})
}

/// A function whose architecture `opts` has configured.
pub(crate) fn build_fd_with(opts: impl FnOnce(&mut ArchContext)) -> Funcdata {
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
    let mut ctx = ArchContext::new(m);
    opts(&mut ctx);
    let glb = Rc::new(ctx);
    let ram = Rc::clone(glb.manage().get_space_by_name("ram").unwrap());
    Funcdata::new(
        "func",
        "func",
        glb,
        Address::new(ram, 0x1000),
        0x10000000,
        0x40,
    )
    .unwrap()
}

pub(crate) fn ram(fd: &Funcdata) -> Rc<unlace_base::space::AddrSpace> {
    Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap())
}

pub(crate) fn block(fd: &mut Funcdata) -> BlockId {
    let root = fd.bblocks_ref().root.expect("bblocks root");
    fd.bblocks_mut().new_block_basic(root)
}

pub(crate) fn input(fd: &mut Funcdata, off: u64, size: int4) -> VarnodeId {
    let r = ram(fd);
    let ty = Rc::new(Datatype::new(size, type_metatype::TYPE_UNKNOWN));
    let vn = fd.new_varnode(size, &Address::new(r, off), Some(ty));
    fd.set_input_varnode(vn).unwrap()
}

pub(crate) fn konst(fd: &mut Funcdata, size: int4, v: u64) -> VarnodeId {
    fd.new_constant(size, v)
}

/// `out = opc(ins...)` appended to `bl`; `out_size` 0 for no output.
pub(crate) fn op(
    fd: &mut Funcdata,
    bl: BlockId,
    opc: OpCode,
    ins: &[VarnodeId],
    out_size: int4,
) -> (OpId, Option<VarnodeId>) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0x2000);
    let r = ram(fd);
    let addr = NEXT.fetch_add(4, Ordering::Relaxed);
    let o = fd.new_op(ins.len() as int4, Address::new(r, addr));
    fd.op_set_opcode(o, TypeOp::new(opc, 0, format!("{opc:?}")));
    for (i, &vn) in ins.iter().enumerate() {
        fd.op_set_input(o, vn, i as int4).unwrap();
    }
    let out = (out_size > 0).then(|| fd.new_unique_out(out_size, o).unwrap());
    fd.op_insert(o, bl, None);
    (o, out)
}

pub(crate) fn val(
    fd: &mut Funcdata,
    bl: BlockId,
    opc: OpCode,
    ins: &[VarnodeId],
    size: int4,
) -> VarnodeId {
    op(fd, bl, opc, ins, size).1.unwrap()
}

pub(crate) fn cbranch(fd: &mut Funcdata, bl: BlockId, cond: VarnodeId) {
    let r = ram(fd);
    let dest = fd.new_code_ref(&Address::new(r, 0x9000));
    op(fd, bl, OpCode::CPUI_CBRANCH, &[dest, cond], 0);
}

pub(crate) fn bounds(r: Option<CircleRange>) -> Option<(u64, u64)> {
    r.as_ref().and_then(ubounds)
}

/// `head: if (x <cmp> k)` with out-edge 0 to `no` and out-edge 1 to `yes`.
pub(crate) fn guard(
    fd: &mut Funcdata,
    opc: OpCode,
    x: VarnodeId,
    k: u64,
) -> (BlockId, BlockId, BlockId) {
    let head = block(fd);
    let no = block(fd);
    let yes = block(fd);
    fd.bblocks_mut().add_edge(head, no);
    fd.bblocks_mut().add_edge(head, yes);
    let size = fd.vbank().get(x).unwrap().get_size();
    let kv = konst(fd, size, k);
    let c = val(fd, head, opc, &[x, kv], 1);
    cbranch(fd, head, c);
    (head, no, yes)
}
