//! C cannot assign an array: a statement whose destination prints as a whole
//! array copies its bytes instead (`emit_array_store`, `local_array_copy`).
use super::*;
use crate::dtype::DatatypeKind;
use unlace_base::space::SpacebaseSpace;

struct Fixture {
    fd: Funcdata,
    register: Rc<AddrSpace>,
    ram: Rc<AddrSpace>,
}

/// A function on a 64-bit little-endian target with a register space, a
/// default data space `ram` and a stack, and a type factory with 8-byte
/// pointers.
fn fixture() -> Fixture {
    let mut spaces = AddrSpaceManager::new();
    spaces.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    spaces
        .insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
        .unwrap();
    let register = Rc::new(AddrSpace::new(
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
    spaces.insert_space(Rc::clone(&register)).unwrap();
    let ram = Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "ram",
        false,
        8,
        1,
        3,
        addrspace_flags::hasphysical,
        1,
        1,
    ));
    spaces.insert_space(Rc::clone(&ram)).unwrap();
    spaces.set_default_code_space(ram.get_index()).unwrap();
    spaces.set_default_data_space(ram.get_index()).unwrap();
    spaces
        .insert_space(Rc::new(SpacebaseSpace::new(
            "stack", 4, 8, &register, 1, true, false,
        )))
        .unwrap();
    let types = Rc::new(crate::dtype::TypeFactoryImpl::new());
    types.set_max_basetype_size(8);
    types.set_default_alignment_map();
    types.set_size_of_int(4);
    types.set_size_of_pointer(8);
    for (name, size) in [
        ("unsigned char", 1),
        ("unsigned short", 2),
        ("unsigned int", 4),
        ("unsigned long", 8),
    ] {
        types
            .set_core_type(name, size, type_metatype::TYPE_UINT, false)
            .unwrap();
    }
    types.cache_core_types().unwrap();
    let mut context = ContextArch::new(spaces);
    context.types = Some(types);
    let fd = Funcdata::new(
        "copy",
        "copy",
        Rc::new(context),
        Address::new(Rc::clone(&ram), 0x1000),
        0x1000,
        0x40,
    )
    .unwrap();
    Fixture { fd, register, ram }
}

/// `char`, with the one-byte alignment a byte array's element has.
fn byte() -> Rc<Datatype> {
    let mut t = Datatype::new_with_align(1, 1, type_metatype::TYPE_INT);
    t.name = "char".into();
    t.display_name = "char".into();
    Rc::new(t)
}

/// `char [16]`.
fn bytes16() -> Rc<Datatype> {
    let mut a = Datatype::new_with_align(16, 1, type_metatype::TYPE_ARRAY);
    a.kind = DatatypeKind::Array {
        arrayof: byte(),
        arraysize: 16,
    };
    Rc::new(a)
}

fn pointer_to(ptrto: Rc<Datatype>) -> Rc<Datatype> {
    let mut p = Datatype::new_with_align(8, 8, type_metatype::TYPE_PTR);
    p.kind = DatatypeKind::Pointer {
        ptrto,
        spaceid: None,
        truncate: None,
        wordsize: 1,
    };
    Rc::new(p)
}

fn name(fd: &mut Funcdata, vn: crate::context::VarnodeId, name: &str) {
    let high = fd.vbank().get(vn).unwrap().get_high().unwrap();
    fd.high_bank_mut()
        .get_mut(high)
        .unwrap()
        .set_unlace_name(name);
}

fn statement(fd: &Funcdata, op: crate::context::OpId) -> String {
    let mut printer = PrintC::new();
    printer.set_output_stream();
    printer.emit_statement(fd, &bare_arch(), op);
    printer.emit_mut().output_str().to_string()
}

/// `*p = x` through a `char (*p)[16]` assigns an array; the 16 bytes of the
/// `unsigned __int128` value are copied through a compound literal instead.
#[test]
fn a_store_through_a_pointer_to_a_byte_array_copies_its_bytes() {
    let Fixture {
        mut fd,
        register,
        ram,
    } = fixture();
    let pointer = fd.new_varnode(
        8,
        &Address::new(Rc::clone(&register), 0x38),
        Some(pointer_to(bytes16())),
    );
    let value = fd.new_varnode(
        16,
        &Address::new(register, 0x1200),
        Some(named("unsigned __int128", 16, type_metatype::TYPE_UINT)),
    );
    let store = mk_op(&mut fd, 3, 0x20, OpCode::CPUI_STORE);
    let space = fd.new_constant(8, ram.get_index() as u64);
    fd.op_set_input(store, space, 0).unwrap();
    fd.op_set_input(store, pointer, 1).unwrap();
    fd.op_set_input(store, value, 2).unwrap();
    fd.set_high_level();
    name(&mut fd, pointer, "p");
    name(&mut fd, value, "x");
    let text = statement(&fd, store);
    assert!(
        text.contains("memcpy(p,&(unsigned __int128){x},0x10);"),
        "{text}"
    );
    assert!(!text.contains("*p ="), "{text}");
}

/// A 16-byte write to a global declared `char dat_4154[16]` assigns an array;
/// the array's name is the destination address of the copy.
#[test]
fn a_write_to_a_global_byte_array_copies_its_bytes() {
    let Fixture {
        mut fd,
        register,
        ram,
    } = fixture();
    let value = fd.new_varnode(
        16,
        &Address::new(register, 0x1200),
        Some(named("unsigned __int128", 16, type_metatype::TYPE_UINT)),
    );
    let global = fd.new_varnode(16, &Address::new(ram, 0x4154), Some(bytes16()));
    let copy = mk_op(&mut fd, 1, 0x20, OpCode::CPUI_COPY);
    fd.op_set_input(copy, value, 0).unwrap();
    fd.op_set_output(copy, global).unwrap();
    fd.vbank_mut()
        .get_mut(global)
        .unwrap()
        .set_flags_pub(crate::varnode::varnode_flags::persist);
    fd.set_high_level();
    name(&mut fd, value, "x");
    name(&mut fd, global, "dat_4154");
    let high = fd.vbank().get(global).unwrap().get_high().unwrap();
    fd.high_bank_mut()
        .get_mut(high)
        .unwrap()
        .set_unlace_global(true);
    let text = statement(&fd, copy);
    assert!(
        text.contains("memcpy(dat_4154,&(unsigned __int128){x},0x10);"),
        "{text}"
    );
    assert!(!text.contains("dat_4154 = "), "{text}");
}

/// A 16-byte LOAD into a local declared `char v1[16]` (a vector register byte
/// evidence typed) assigns an array; it moves the loaded bytes instead.
#[test]
fn a_load_into_a_local_byte_array_moves_its_bytes() {
    let Fixture {
        mut fd,
        register,
        ram,
    } = fixture();
    let pointer = fd.new_varnode(
        8,
        &Address::new(Rc::clone(&register), 0x38),
        Some(pointer_to(byte())),
    );
    let local = fd.new_varnode(16, &Address::new(register, 0x1200), Some(bytes16()));
    let load = mk_op(&mut fd, 2, 0x20, OpCode::CPUI_LOAD);
    let space = fd.new_constant(8, ram.get_index() as u64);
    fd.op_set_input(load, space, 0).unwrap();
    fd.op_set_input(load, pointer, 1).unwrap();
    fd.op_set_output(load, local).unwrap();
    fd.set_high_level();
    name(&mut fd, pointer, "p");
    name(&mut fd, local, "v1");
    let text = statement(&fd, load);
    assert!(text.starts_with("__builtin_memmove("), "{text}");
    assert!(text.contains("v1"), "{text}");
    assert!(text.trim_end().ends_with(",p,0x10);"), "{text}");
    assert!(!text.contains("v1 = "), "{text}");
}
