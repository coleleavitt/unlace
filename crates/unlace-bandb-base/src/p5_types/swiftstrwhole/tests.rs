use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use super::*;
use crate::context::{ArchContext, OpId, VarnodeId};

#[test]
fn a_literal_agrees_only_with_its_own_count_word() {
    // "meaning_guess": a small string, the count word its first eight bytes.
    assert!(text_agrees(b"meaning_guess", 0x5f676e696e61656d));
    assert!(!text_agrees(b"meaning_guess", 0x5f676e696e61656e));
    assert!(text_agrees(b"", 0));
    assert!(text_agrees("caf\u{e9}".as_bytes(), 0xa9c3666163));
    // Thirty bytes: an immortal count word, ASCII.
    let long = b"character_trace_freehand_intro";
    assert!(text_agrees(long, 0xd000_0000_0000_001e));
    assert!(!text_agrees(long, 0xd000_0000_0000_001d));
    assert!(!text_agrees(long, 0x1000_0000_0000_001e));
    assert!(!text_agrees(&[0xff, 0xfe], 0xfeff));
}

fn fd() -> Funcdata {
    let mut m = AddrSpaceManager::new();
    m.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    m.insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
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
    m.insert_space(Rc::clone(&ram)).unwrap();
    Funcdata::new(
        "f",
        "f",
        Rc::new(ArchContext::new(m)),
        Address::new(ram, 0x1000),
        0x1000_0000,
        0x40,
    )
    .unwrap()
}

fn emit(fd: &mut Funcdata, code: OpCode, inputs: &[VarnodeId], out: int4) -> VarnodeId {
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    let op: OpId = fd.new_op(inputs.len() as int4, Address::new(ram, 0x1100));
    fd.op_set_opcode_code(op, code);
    for (slot, &vn) in inputs.iter().enumerate() {
        fd.op_set_input(op, vn, slot as int4).unwrap();
    }
    fd.new_unique_out(out, op).unwrap()
}

fn value(fd: &Funcdata, vn: VarnodeId) -> Result<Word, Stop> {
    word(fd, vn, &Vec::new(), &mut 0)
}

#[test]
fn an_object_word_built_by_or_is_one_constant() {
    // `r = 0x636172745f72; obj = r | 0xef65000000000000`: "character_trace".
    let mut fd = fd();
    let low = fd.new_constant(8, 0x6361_7274_5f72);
    let r = emit(&mut fd, OpCode::CPUI_COPY, &[low], 8);
    let tag = fd.new_constant(8, 0xef65_0000_0000_0000);
    let obj = emit(&mut fd, OpCode::CPUI_INT_OR, &[r, tag], 8);
    let object = value(&fd, obj).unwrap();
    assert_eq!(object, Word::Const(0xef65_6361_7274_5f72));
    let Word::Const(object) = object else {
        unreachable!()
    };
    assert_eq!(
        decode_small(0x6574_6361_7261_6863, object).unwrap().bytes,
        b"character_trace"
    );
}

#[test]
fn shifts_pieces_and_pointer_offsets_fold() {
    let mut fd = fd();
    let half = fd.new_constant(4, 0x6863_6174);
    let by = fd.new_constant(4, 32);
    let wide = emit(&mut fd, OpCode::CPUI_INT_ZEXT, &[half], 8);
    let shifted = emit(&mut fd, OpCode::CPUI_INT_LEFT, &[wide, by], 8);
    assert_eq!(value(&fd, shifted), Ok(Word::Const(0x6863_6174_0000_0000)));
    let hi = fd.new_constant(4, 0xe500_0000);
    let lo = fd.new_constant(4, 0x6d);
    let piece = emit(&mut fd, OpCode::CPUI_PIECE, &[hi, lo], 8);
    assert_eq!(value(&fd, piece), Ok(Word::Const(0xe500_0000_0000_006d)));
    // `&lit[-0x20] | 1 << 63`, the immortal object word of a literal at 0x1000.
    let lit = fd.new_constant(8, 0x1000);
    let back = fd.new_constant(8, (-0x20i64) as u64);
    let one = fd.new_constant(8, 1);
    let biased = emit(&mut fd, OpCode::CPUI_PTRADD, &[lit, back, one], 8);
    let tag = fd.new_constant(8, 1 << 63);
    let object = emit(&mut fd, OpCode::CPUI_INT_OR, &[biased, tag], 8);
    assert_eq!(value(&fd, object), Ok(Word::Const(0x8000_0000_0000_0fe0)));
}

#[test]
fn a_narrowing_copy_keeps_only_its_own_bytes() {
    let mut fd = fd();
    let wide = fd.new_constant(8, 0x1122_3344_5566_7788);
    let narrow = emit(&mut fd, OpCode::CPUI_CAST, &[wide], 4);
    assert_eq!(value(&fd, narrow), Ok(Word::Const(0x5566_7788)));
}

#[test]
fn a_word_with_an_unknown_input_has_no_value() {
    let mut fd = fd();
    let unknown = fd.new_unique(8, None);
    let tag = fd.new_constant(8, 0xef65_0000_0000_0000);
    let obj = emit(&mut fd, OpCode::CPUI_INT_OR, &[unknown, tag], 8);
    assert_eq!(value(&fd, obj), Err(Stop::Fail));
    // A literal is a word only as a whole; no arithmetic on it is.
    assert_eq!(small_count_word(b"dialogue_tap"), 0x6575_676f_6c61_6964);
}
