use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};
use unlace_num::opcodes::OpCode;
use unlace_sleigh::globalcontext::ContextInternal;
use unlace_sleigh::loadimage::LoadImage;
use unlace_sleigh::sleigh::Sleigh;

use super::{MAX_DEPTH, MAX_JOIN_INPUTS, MAX_VISITS, pointer_receiver_type, table_interface};
use crate::architecture::Architecture;
use crate::context::{ArchContext, TypeOp};
use crate::dtype::{Datatype, type_metatype};
use crate::funcdata::Funcdata;

struct NoImage;

impl LoadImage for NoImage {
    fn get_file_name(&self) -> &str {
        "none"
    }
    fn load_fill(&mut self, _ptr: &mut [u8], _addr: &Address) -> UnlaceResult<()> {
        Err(UnlaceError::data_unavail("none"))
    }
    fn get_arch_type(&self) -> Vec<u8> {
        Vec::new()
    }
    fn adjust_vma(&mut self, _adjust: i64) {}
}

fn space(tp: spacetype, name: &str, index: i32) -> Rc<AddrSpace> {
    Rc::new(AddrSpace::new(
        tp,
        name,
        false,
        8,
        1,
        index,
        addrspace_flags::hasphysical,
        1,
        1,
    ))
}

/// A join of joins: `MAX_DEPTH` levels, each `MAX_JOIN_INPUTS` copies of the level below.
/// The query gives up once it has visited `MAX_VISITS` values instead of walking every
/// path through the tree.
#[test]
fn a_join_of_joins_is_visited_within_the_budget() {
    let mut arch = Architecture::new(
        "x86:LE:64:default",
        Sleigh::new(Box::new(NoImage), Box::new(ContextInternal::new())),
    );
    arch.build_typegrp();
    arch.types_impl().setup_sizes(Some(8), 4, 8);
    arch.build_core_types().unwrap();
    let mut manager = AddrSpaceManager::new();
    manager.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    manager
        .insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
        .unwrap();
    let ram = space(spacetype::IPTR_PROCESSOR, "ram", 2);
    let register = space(spacetype::IPTR_PROCESSOR, "register", 3);
    manager.insert_space(Rc::clone(&ram)).unwrap();
    manager.insert_space(Rc::clone(&register)).unwrap();
    let mut fd = Funcdata::new(
        "f",
        "f",
        Rc::new(ArchContext::new(manager)),
        Address::new(Rc::clone(&ram), 0x1000),
        0x1000,
        0x100,
    )
    .unwrap();
    let unknown = || Some(Rc::new(Datatype::new(8, type_metatype::TYPE_UNKNOWN)));
    let copy = fd.new_op(1, Address::new(Rc::clone(&ram), 0x1000));
    fd.obank_mut()
        .change_opcode(copy, TypeOp::new(OpCode::CPUI_COPY, 0, "COPY".to_string()));
    let zero = fd.new_constant(8, 0x10);
    fd.op_set_input(copy, zero, 0).unwrap();
    let leaf = fd.new_varnode(8, &Address::new(Rc::clone(&register), 0), unknown());
    fd.op_set_output(copy, leaf).unwrap();
    let mut value = fd.obank().get(copy).unwrap().get_out().unwrap();
    for level in 1..=u64::from(MAX_DEPTH) {
        let op = fd.new_op(
            MAX_JOIN_INPUTS,
            Address::new(Rc::clone(&ram), 0x1000 + level),
        );
        fd.obank_mut().change_opcode(
            op,
            TypeOp::new(OpCode::CPUI_MULTIEQUAL, 0, "MULTIEQUAL".to_string()),
        );
        for slot in 0..MAX_JOIN_INPUTS {
            fd.op_set_input(op, value, slot).unwrap();
        }
        let out = fd.new_varnode(8, &Address::new(Rc::clone(&register), level * 8), unknown());
        fd.op_set_output(op, out).unwrap();
        value = fd.obank().get(op).unwrap().get_out().unwrap();
    }
    let mut visits = MAX_VISITS;
    assert_eq!(
        table_interface(&fd, &arch, value, MAX_DEPTH, &mut visits),
        None
    );
    assert_eq!(visits, 0);
}

#[test]
fn pointer_methods_name_their_receiver_struct() {
    assert_eq!(
        pointer_receiver_type("bufio.(*Writer).Flush").as_deref(),
        Some("bufio.Writer")
    );
    assert_eq!(
        pointer_receiver_type("compress/flate.(*huffmanBitWriter).flush").as_deref(),
        Some("compress/flate.huffmanBitWriter")
    );
    assert_eq!(pointer_receiver_type("io.nopCloserWriterTo.WriteTo"), None);
    assert_eq!(pointer_receiver_type("main.describe"), None);
    assert_eq!(pointer_receiver_type("p.(*Box[go.shape.int]).Get"), None);
}
