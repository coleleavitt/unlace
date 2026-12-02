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

/// A four-byte running count, the value whose stale bytes the return keeps.
fn count(fd: &mut Funcdata) -> VarnodeId {
    let a = fd.new_constant(4, 7);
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
    assert_eq!(stale_low(&fd, piece), Some(Low::Bool(lo)));
    // Through a copy, and extended to the 8-byte register.
    let copy = def(&mut fd, OpCode::CPUI_COPY, &[piece], 4);
    let wide = def(&mut fd, OpCode::CPUI_INT_ZEXT, &[copy], 8);
    assert_eq!(stale_low(&fd, wide), Some(Low::Bool(lo)));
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

#[test]
fn apply_is_inert_without_a_matching_return() {
    let mut fd = build_fd(GoBoolMode::Always, SourceLang::Unknown);
    let mut rule = RuleGoBoolReturn::with_group(true, "analysis");
    // No ops exist; the per-op driver would never call us, and a direct call
    // on a dangling id must refuse cleanly.
    assert_eq!(rule.apply_op(crate::context::OpId::default(), &mut fd), 0);
    assert_eq!(rule.get_op_list(), vec![OpCode::CPUI_RETURN]);
}
