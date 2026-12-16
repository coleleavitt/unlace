use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};
use unlace_num::opcodes::OpCode;

use super::{constant, known_bytes, shape};
use crate::context::{ArchContext, TypeOp};
use crate::funcdata::Funcdata;

/// A 4-byte constant extended to 8 bytes: sign extension copies the top bit, zero
/// extension does not.
#[test]
fn an_extended_constant_keeps_its_extension() {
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
    let mut extended = |code: OpCode, at: u64| {
        let op = fd.new_op(1, Address::new(Rc::clone(&ram), at));
        fd.obank_mut()
            .change_opcode(op, TypeOp::new(code, 0, format!("{code:?}")));
        let low = fd.new_constant(4, 0xffff_fff0);
        fd.op_set_input(op, low, 0).unwrap();
        fd.new_unique_out(8, op).unwrap()
    };
    let signed = extended(OpCode::CPUI_INT_SEXT, 0x1000);
    let unsigned = extended(OpCode::CPUI_INT_ZEXT, 0x1004);
    assert_eq!(constant(&fd, signed), Some(0xffff_ffff_ffff_fff0));
    assert_eq!(constant(&fd, unsigned), Some(0xffff_fff0));
    let bytes = |vn| known_bytes(&fd, vn, 0);
    assert_eq!(
        bytes(signed),
        [0xf0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff].map(Some)
    );
    assert_eq!(
        bytes(unsigned),
        [0xf0, 0xff, 0xff, 0xff, 0, 0, 0, 0].map(Some)
    );
}

/// The entry points are matched with any number of leading underscores, and
/// only those that take a buffer carry its slots.
#[test]
fn entry_point_shapes() {
    for name in [
        "_os_log_impl",
        "__os_log_impl",
        "os_log_error_impl",
        "_os_log_fault_impl",
    ] {
        let found = shape(name).expect(name);
        assert_eq!((found.fixed, found.buffer), (4, Some((5, 6))), "{name}");
    }
    let signpost = shape("_os_signpost_emit_with_name_impl").unwrap();
    assert_eq!((signpost.fixed, signpost.buffer), (6, Some((7, 8))));
    let kernel = shape("_os_log_internal").unwrap();
    assert_eq!((kernel.fixed, kernel.buffer), (4, None));
    for other in ["os_log_type_enabled", "_os_log_create", "os_log_implx", ""] {
        assert!(shape(other).is_none(), "{other}");
    }
}
