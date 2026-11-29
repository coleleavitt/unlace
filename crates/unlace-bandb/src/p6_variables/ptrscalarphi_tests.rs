use std::rc::Rc;

use unlace_num::opcodes::OpCode;

use crate::context::{ArchContext, BlockId, OpId, VarnodeId};
use crate::dtype::TypeFactoryImpl;
use crate::dtype::type_metatype as M;
use crate::funcdata::Funcdata;
use crate::funcdata_merge::FuncdataMergeExt;
use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};

struct Fixture {
    fd: Funcdata,
    ram: Rc<AddrSpace>,
    left: BlockId,
    right: BlockId,
    join: BlockId,
}

impl Fixture {
    fn new() -> Self {
        let mut spaces = AddrSpaceManager::new();
        spaces.insert_space(Rc::new(ConstantSpace::new())).unwrap();
        spaces
            .insert_space(Rc::new(UniqueSpace::new(1, 0, true)))
            .unwrap();
        let ram = Rc::new(AddrSpace::new(
            spacetype::IPTR_PROCESSOR,
            "ram",
            true,
            4,
            1,
            2,
            addrspace_flags::hasphysical,
            1,
            1,
        ));
        spaces.insert_space(Rc::clone(&ram)).unwrap();
        let factory = Rc::new(TypeFactoryImpl::new());
        factory.set_default_alignment_map();
        factory.set_max_basetype_size(8);
        for (name, size, meta) in [
            ("undefined", 1, M::TYPE_UNKNOWN),
            ("int", 4, M::TYPE_INT),
            ("uint", 4, M::TYPE_UINT),
        ] {
            factory.set_core_type(name, size, meta, false).unwrap();
        }
        factory.cache_core_types().unwrap();
        let mut arch = ArchContext::new(spaces);
        arch.types = Some(factory);
        let mut fd = Funcdata::new(
            "probe",
            "probe",
            Rc::new(arch),
            Address::new(Rc::clone(&ram), 0x1000),
            0x10000000,
            0x100,
        )
        .unwrap();
        fd.set_high_level();
        let graph = fd.bblocks_root_pub();
        let entry = fd.bblocks_mut().new_block_basic(graph);
        let left = fd.bblocks_mut().new_block_basic(graph);
        let right = fd.bblocks_mut().new_block_basic(graph);
        let join = fd.bblocks_mut().new_block_basic(graph);
        for (index, block) in [entry, left, right, join].into_iter().enumerate() {
            fd.bblocks_mut().block_mut(block).set_index(index as i32);
        }
        for (a, b) in [(entry, left), (entry, right), (left, join), (right, join)] {
            fd.bblocks_mut().add_edge(a, b);
        }
        fd.bblocks_mut().calc_forward_dominator(graph, &[entry]);
        Self {
            fd,
            ram,
            left,
            right,
            join,
        }
    }

    fn value(
        &mut self,
        block: BlockId,
        pc: u64,
        code: OpCode,
        inputs: &[VarnodeId],
        meta: M,
    ) -> (OpId, VarnodeId) {
        let op = self
            .fd
            .new_op(inputs.len() as i32, Address::new(Rc::clone(&self.ram), pc));
        self.fd.op_set_opcode_code(op, code);
        self.fd.op_set_all_input(op, inputs).unwrap();
        let out = self.fd.new_unique_out(4, op).unwrap();
        let ty = self
            .fd
            .get_arch()
            .types()
            .unwrap()
            .get_base(4, meta)
            .unwrap();
        self.fd.vn_update_type(out, ty);
        self.fd.bb_insert_op(op, block, None);
        self.fd.obank_mut().mark_alive(op);
        (op, out)
    }

    fn high(&self, vn: VarnodeId) -> crate::context::HighVariableId {
        self.fd
            .vbank()
            .get(vn)
            .unwrap()
            .get_high()
            .expect("varnode has a high")
    }
}

/// Builds `out = phi(p, x & 0xff)` where `p` is dereferenced by a LOAD in
/// its arm. Returns `(p, masked, out)`.
fn build(f: &mut Fixture, masked_first: bool) -> (VarnodeId, VarnodeId, VarnodeId) {
    let base = f.fd.new_constant(4, 0x2000);
    let p = f
        .value(f.left, 0x1010, OpCode::CPUI_COPY, &[base], M::TYPE_UINT)
        .1;
    let ram = Rc::clone(&f.ram);
    let space = f.fd.new_varnode_space(&ram);
    f.value(f.left, 0x1014, OpCode::CPUI_LOAD, &[space, p], M::TYPE_INT);
    let seed = f.fd.new_constant(4, 0x1234);
    let x = f
        .value(f.right, 0x1020, OpCode::CPUI_COPY, &[seed], M::TYPE_UINT)
        .1;
    let mask = f.fd.new_constant(4, 0xff);
    let masked = f
        .value(
            f.right,
            0x1024,
            OpCode::CPUI_INT_AND,
            &[x, mask],
            M::TYPE_UINT,
        )
        .1;
    let inputs = if masked_first {
        [masked, p]
    } else {
        [p, masked]
    };
    let out = f
        .value(
            f.join,
            0x1030,
            OpCode::CPUI_MULTIEQUAL,
            &inputs,
            M::TYPE_UINT,
        )
        .1;
    (p, masked, out)
}

#[test]
fn required_phi_merge_keeps_pointer_and_masked_scalar_apart() {
    for masked_first in [false, true] {
        let mut f = Fixture::new();
        let (p, masked, out) = build(&mut f, masked_first);
        f.fd.with_covermerge(|merge, fd| merge.merge_marker(fd))
            .unwrap();
        assert_ne!(
            f.high(p),
            f.high(masked),
            "pointer and masked scalar share a variable (masked_first={masked_first})"
        );
        let out_high = f.high(out);
        assert!(f.high(p) == out_high || f.high(masked) == out_high);
    }
}

#[test]
fn required_phi_merge_still_merges_non_conflicting_arms() {
    let mut f = Fixture::new();
    let a_seed = f.fd.new_constant(4, 1);
    let a = f
        .value(f.left, 0x1010, OpCode::CPUI_COPY, &[a_seed], M::TYPE_UINT)
        .1;
    let b_seed = f.fd.new_constant(4, 2);
    let b = f
        .value(f.right, 0x1020, OpCode::CPUI_COPY, &[b_seed], M::TYPE_UINT)
        .1;
    let out = f
        .value(
            f.join,
            0x1030,
            OpCode::CPUI_MULTIEQUAL,
            &[a, b],
            M::TYPE_UINT,
        )
        .1;
    f.fd.with_covermerge(|merge, fd| merge.merge_marker(fd))
        .unwrap();
    assert_eq!(f.high(a), f.high(out));
    assert_eq!(f.high(b), f.high(out));
}
