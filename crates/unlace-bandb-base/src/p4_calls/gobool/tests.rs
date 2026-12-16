// Tests for `unlace_gobool` (included into `mod tests` in gobool.rs).
//
// Covered:
//   - `GoBoolMode`: parse vocabulary, u8 round-trip, default.
//   - `produces_boolean`: the genuine 0/1 producers, and the near-misses.
//   - `live`: off/auto/always against the ArchContext source-language fact.
//   - `stale_low`: the concatenation shapes of any width, through copies and
//     extensions, over a boolean or a constant; `boolean_constant`.
//   - `RuleGoBoolReturn::apply_op` is inert on a function with no matching op
//     (the end-to-end rewrite is pinned by `tests/stages/unlace-gobool.toml` and
//     the corpus measurement).

use super::*;

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};

use crate::context::ArchContext;
use crate::sourcelang::SourceLang;

fn build_fd(mode: GoBoolMode, lang: SourceLang) -> Funcdata {
    let mut m = AddrSpaceManager::new();
    m.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    m.insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
        .unwrap();
    m.insert_space(Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "ram",
        false,
        8,
        1,
        2,
        addrspace_flags::hasphysical,
        1,
        1,
    )))
    .unwrap();
    let mut ctx = ArchContext::new(m);
    ctx.unlace_options.set(mode);
    ctx.source_lang = lang;
    let glb = Rc::new(ctx);
    let ram = Rc::clone(glb.manage().get_space_by_name("ram").unwrap());
    let addr = Address::new(ram, 0x1000);
    Funcdata::new("func", "func", glb, addr, 0x1000_0000, 0x40).unwrap()
}

#[test]
fn mode_parses_and_round_trips() {
    for (tok, mode) in [
        ("off", GoBoolMode::Off),
        ("auto", GoBoolMode::Auto),
        ("always", GoBoolMode::Always),
        ("on", GoBoolMode::Always),
    ] {
        let (m, msg) = parse_gobool_mode(tok).expect("parses");
        assert_eq!(m, mode, "{tok}");
        assert!(msg.contains(m.as_str()));
    }
    assert!(parse_gobool_mode("sometimes").is_err());
    assert_eq!(GoBoolMode::default(), GoBoolMode::Auto);
}

#[test]
fn boolean_producers_are_the_predicate_opcodes() {
    for c in [
        OpCode::CPUI_INT_EQUAL,
        OpCode::CPUI_INT_NOTEQUAL,
        OpCode::CPUI_INT_SLESS,
        OpCode::CPUI_BOOL_NEGATE,
        OpCode::CPUI_FLOAT_NAN,
    ] {
        assert!(produces_boolean(c), "{c:?}");
    }
    for c in [
        OpCode::CPUI_COPY,
        OpCode::CPUI_INT_ADD,
        OpCode::CPUI_PIECE,
        OpCode::CPUI_SUBPIECE,
        OpCode::CPUI_INT_ZEXT,
        OpCode::CPUI_LOAD,
    ] {
        assert!(!produces_boolean(c), "{c:?}");
    }
}

#[test]
fn live_follows_mode_and_language() {
    for (mode, lang, want) in [
        (GoBoolMode::Off, SourceLang::Go, false),
        (GoBoolMode::Auto, SourceLang::Go, true),
        (GoBoolMode::Auto, SourceLang::C, true),
        (GoBoolMode::Auto, SourceLang::Unknown, false),
        (GoBoolMode::Auto, SourceLang::Rust, false),
        (GoBoolMode::Always, SourceLang::Unknown, true),
    ] {
        let fd = build_fd(mode, lang);
        assert_eq!(live(&fd), want, "{mode:?}/{lang:?}");
    }
}

/// A `size`-byte value defined by a new (uninserted) `opc` over `ins`.
fn def(fd: &mut Funcdata, opc: OpCode, ins: &[VarnodeId], size: int4) -> VarnodeId {
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    let op = fd.new_op(ins.len() as int4, Address::new(ram, 0x1000));
    fd.op_set_opcode_code(op, opc);
    for (slot, vn) in ins.iter().enumerate() {
        fd.op_set_input(op, *vn, slot as int4).unwrap();
    }
    fd.new_unique_out(size, op).unwrap()
}

/// [`def`], with the output at the return register (`ram:0x3000` stands in for it).
fn def_reg(fd: &mut Funcdata, opc: OpCode, ins: &[VarnodeId], size: int4) -> VarnodeId {
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    let op = fd.new_op(ins.len() as int4, Address::new(Rc::clone(&ram), 0x1000));
    fd.op_set_opcode_code(op, opc);
    for (slot, vn) in ins.iter().enumerate() {
        fd.op_set_input(op, *vn, slot as int4).unwrap();
    }
    fd.new_varnode_out_unlaned(size, &Address::new(ram, 0x3000), op)
        .unwrap()
}

/// A four-byte running count, the value whose stale bytes the return keeps.
fn count(fd: &mut Funcdata) -> VarnodeId {
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    let a = fd.new_varnode(4, &Address::new(ram, 0x2000), None);
    let a = fd.set_input_varnode(a).unwrap();
    let b = fd.new_constant(4, 9);
    def(fd, OpCode::CPUI_INT_ADD, &[a, b], 4)
}

#[test]
fn a_stale_concatenation_of_any_width_returns_its_boolean() {
    let mut fd = build_fd(GoBoolMode::Always, SourceLang::C);
    // gcc: `setle al` over the count still in eax -> PIECE(SUB(count,1), count <= 1).
    let n = count(&mut fd);
    let one = fd.new_constant(4, 1);
    let hi = def(&mut fd, OpCode::CPUI_SUBPIECE, &[n, one], 3);
    let two = fd.new_constant(4, 2);
    let lo = def(&mut fd, OpCode::CPUI_INT_SLESS, &[n, two], 1);
    let piece = def(&mut fd, OpCode::CPUI_PIECE, &[hi, lo], 4);
    assert_eq!(stale_low(&fd, piece), Some(Low::Bool { lo, stale: true }));
    // Through a copy, and extended to the 8-byte register.
    let copy = def(&mut fd, OpCode::CPUI_COPY, &[piece], 4);
    let wide = def(&mut fd, OpCode::CPUI_INT_ZEXT, &[copy], 8);
    assert_eq!(stale_low(&fd, wide), Some(Low::Bool { lo, stale: true }));
    // A low byte that is not a boolean, or a high part that is not the rest.
    let add = def(&mut fd, OpCode::CPUI_INT_ADD, &[lo, lo], 1);
    let not_bool = def(&mut fd, OpCode::CPUI_PIECE, &[hi, add], 4);
    assert_eq!(stale_low(&fd, not_bool), None);
    let half = def(&mut fd, OpCode::CPUI_SUBPIECE, &[n, one], 2);
    let wide_lo = def(&mut fd, OpCode::CPUI_PIECE, &[half, lo], 3);
    let outer = def(&mut fd, OpCode::CPUI_PIECE, &[hi, wide_lo], 6);
    assert_eq!(stale_low(&fd, outer), None);
}

#[test]
fn a_stale_concatenation_over_a_constant_is_that_constant() {
    let mut fd = build_fd(GoBoolMode::Always, SourceLang::C);
    // clang: `mov al, 1` into a register it never cleared.
    let n = count(&mut fd);
    let wide = def(&mut fd, OpCode::CPUI_INT_ZEXT, &[n], 8);
    let one = fd.new_constant(4, 1);
    let hi = def(&mut fd, OpCode::CPUI_SUBPIECE, &[wide, one], 7);
    let c1 = fd.new_constant(1, 1);
    let piece = def(&mut fd, OpCode::CPUI_PIECE, &[hi, c1], 8);
    assert_eq!(stale_low(&fd, piece), Some(Low::Const(1)));
    let c2 = fd.new_constant(1, 2);
    let two = def(&mut fd, OpCode::CPUI_PIECE, &[hi, c2], 8);
    assert_eq!(stale_low(&fd, two), None);
    // The same concatenation folded to `(x & ~0xff) | 1`.
    let mask = fd.new_constant(8, 0xffff_ffff_ffff_ff00);
    let and = def(&mut fd, OpCode::CPUI_INT_AND, &[wide, mask], 8);
    let c = fd.new_constant(8, 1);
    let or = def(&mut fd, OpCode::CPUI_INT_OR, &[and, c], 8);
    assert_eq!(stale_low(&fd, or), Some(Low::Const(1)));
    let other = fd.new_constant(8, 0xffff_ffff_ffff_0000);
    let and = def(&mut fd, OpCode::CPUI_INT_AND, &[wide, other], 8);
    let or = def(&mut fd, OpCode::CPUI_INT_OR, &[and, c], 8);
    assert_eq!(stale_low(&fd, or), None);
    // A copied `0`/`1` is a boolean constant; a copied `2` is not.
    let k = fd.new_constant(4, 1);
    let copied = def(&mut fd, OpCode::CPUI_COPY, &[k], 4);
    assert!(boolean_constant(&fd, copied));
    let k = fd.new_constant(4, 2);
    let copied = def(&mut fd, OpCode::CPUI_COPY, &[k], 4);
    assert!(!boolean_constant(&fd, copied));
}

/// A live RETURN of `value`, in a block of its own.
fn ret(fd: &mut Funcdata, value: VarnodeId) -> OpId {
    let root = fd.bblocks_root_pub();
    let bl = fd.bblocks_mut().new_block_basic(root);
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    let op = fd.new_op(2, Address::new(ram, 0x1100));
    fd.op_set_opcode_code(op, OpCode::CPUI_RETURN);
    let zero = fd.new_constant(8, 0);
    fd.op_set_input(op, zero, 0).unwrap();
    fd.op_set_input(op, value, 1).unwrap();
    fd.op_insert_end(op, bl);
    op
}

#[test]
fn a_constant_low_byte_needs_a_boolean_over_stale_bytes_elsewhere() {
    let mut fd = build_fd(GoBoolMode::Always, SourceLang::C);
    let mut rule = RuleGoBoolReturn::with_group(true, "analysis");
    // gcc -O2, `long f(long x, long c) { if (c) return (x & ~0xff) | 1; return
    // x < 5; }`: `xor %dil,%dil; or $1,%rdi` and `xor %eax,%eax; setle %al`.
    let n = count(&mut fd);
    let x = def(&mut fd, OpCode::CPUI_INT_ZEXT, &[n], 8);
    let mask = fd.new_constant(8, 0xffff_ffff_ffff_ff00);
    let and = def(&mut fd, OpCode::CPUI_INT_AND, &[x, mask], 8);
    let c = fd.new_constant(8, 1);
    let or = def(&mut fd, OpCode::CPUI_INT_OR, &[and, c], 8);
    let five = fd.new_constant(8, 5);
    let lt = def(&mut fd, OpCode::CPUI_INT_SLESS, &[x, five], 1);
    let zext = def(&mut fd, OpCode::CPUI_INT_ZEXT, &[lt], 8);
    let kept = ret(&mut fd, or);
    let compared = ret(&mut fd, zext);
    // The zero-extended comparison says nothing about the other high bytes,
    // also as the concatenation over 0 that `xor %eax,%eax` leaves.
    assert_eq!(rule.apply_op(kept, &mut fd), 0);
    let zero = fd.new_constant(8, 0);
    let one = fd.new_constant(4, 1);
    let unfolded = def(&mut fd, OpCode::CPUI_SUBPIECE, &[zero, one], 7);
    let pending = def(&mut fd, OpCode::CPUI_PIECE, &[unfolded, lt], 8);
    assert_eq!(stale_low(&fd, pending), None);
    let zero = fd.new_constant(7, 0);
    let cleared = def_reg(&mut fd, OpCode::CPUI_PIECE, &[zero, lt], 8);
    fd.op_set_input(compared, cleared, 1).unwrap();
    assert_eq!(rule.apply_op(compared, &mut fd), 1);
    assert_eq!(rule.apply_op(kept, &mut fd), 0);
    assert_eq!(fd.obank().get(kept).unwrap().get_in(1), Some(or));
    // A comparison over stale bytes does, also once the rule has narrowed it.
    let one = fd.new_constant(4, 1);
    let hi = def(&mut fd, OpCode::CPUI_SUBPIECE, &[x, one], 7);
    let piece = def_reg(&mut fd, OpCode::CPUI_PIECE, &[hi, lt], 8);
    fd.op_set_input(compared, piece, 1).unwrap();
    assert_eq!(rule.apply_op(compared, &mut fd), 1);
    assert_eq!(rule.apply_op(kept, &mut fd), 1);
    let narrowed = fd.obank().get(kept).unwrap().get_in(1).unwrap();
    let narrowed = fd.vbank().get(narrowed).unwrap();
    assert!(narrowed.is_constant() && narrowed.get_offset() == 1);
}

#[test]
fn the_narrowed_return_keeps_the_register_and_a_unique_return_is_left_alone() {
    let mut fd = build_fd(GoBoolMode::Always, SourceLang::C);
    let mut rule = RuleGoBoolReturn::with_group(true, "analysis");
    let n = count(&mut fd);
    let x = def(&mut fd, OpCode::CPUI_INT_ZEXT, &[n], 8);
    let one = fd.new_constant(4, 1);
    let hi = def(&mut fd, OpCode::CPUI_SUBPIECE, &[x, one], 7);
    let five = fd.new_constant(8, 5);
    let lt = def(&mut fd, OpCode::CPUI_INT_SLESS, &[x, five], 1);
    let in_unique = def(&mut fd, OpCode::CPUI_PIECE, &[hi, lt], 8);
    let unique_ret = ret(&mut fd, in_unique);
    assert_eq!(rule.apply_op(unique_ret, &mut fd), 0);
    assert_eq!(
        fd.obank().get(unique_ret).unwrap().get_in(1),
        Some(in_unique)
    );
    let in_reg = def_reg(&mut fd, OpCode::CPUI_PIECE, &[hi, lt], 8);
    let reg_ret = ret(&mut fd, in_reg);
    assert_eq!(rule.apply_op(reg_ret, &mut fd), 1);
    let out = fd.obank().get(reg_ret).unwrap().get_in(1).unwrap();
    let out = fd.vbank().get(out).unwrap();
    assert_eq!(out.get_addr(), fd.vbank().get(in_reg).unwrap().get_addr());
    let zext = fd.obank().get(out.get_def().unwrap()).unwrap();
    assert_eq!(zext.code(), OpCode::CPUI_INT_ZEXT);
    assert_eq!(zext.get_in(0), Some(lt));
}

#[test]
fn apply_is_inert_without_a_matching_return() {
    let mut fd = build_fd(GoBoolMode::Always, SourceLang::Unknown);
    let mut rule = RuleGoBoolReturn::with_group(true, "analysis");
    // No ops exist; the per-op driver would never call us, and a direct call
    // on a dangling id must refuse cleanly.
    assert_eq!(rule.apply_op(crate::context::OpId::default(), &mut fd), 0);
    assert_eq!(rule.get_op_list(), vec![OpCode::CPUI_RETURN]);
}
