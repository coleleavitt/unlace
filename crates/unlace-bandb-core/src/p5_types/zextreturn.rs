//! (unlace) A narrow value a function returns zero-extended is unsigned where the
//! calling convention extends a return by the sign of its type (P5).
//!
//! Dead-code analysis counts only the possibly-nonzero bits of a RETURN as
//! consumed, so sub-variable flow trims a return the function zero-extends to
//! the narrow value it extends: ARM `ldrh r0,[r1]; bx lr` returns the 2-byte
//! load, and `add r1,r1,#1; and r0,r1,#0xffff` the 2-byte sum. The type fold then
//! types that value by its own ops, and an addition or a byte of unknown type
//! reads as signed (`short`, `char`). C promotes a signed return value by
//! sign-extension, so a caller of `short Next(void)` computed `-32768 * 100 >> 16`
//! where the binary multiplies 32768.
//!
//! The trim records, on each RETURN it narrows, whether the bits it dropped were
//! known zero and the convention extends a value of that width by its type's
//! sign: `inttype` in the compiler spec (ARM, PowerPC, SPARC), or the rule
//! `narrowext` states (RISC-V and LoongArch below 32 bits, and MIPS and Apple
//! arm64 under `compiler`). There a zero-extended return is unsigned, or never
//! sets its sign bit. [`unsigned_return_vote`] offers the unsigned integer of the
//! value's width for it, where the fold says no more than a signed or unknown
//! integer and the value's sign bit may be set. Every RETURN must carry the
//! record, since the function returns one type. Conventions that leave the bits
//! above a narrow return unspecified (x86, AArch64) or always zero-extend it say
//! nothing about its sign, and keep the fold's type. Where the rule
//! sign-extends a 32-bit return whatever its sign (RISC-V and LoongArch LP64), a
//! zero-extended word whose sign bit may be set is no 32-bit value at all, and
//! [`zero_extended_word`] makes the trim keep the whole register. Under the
//! other conventions only the callers can tell: one that computes with more of
//! the register relies on the zero-extension, and `voidret` has the function
//! decompiled again, returning the register at the widest width its callers
//! read: the convention does not make the narrow type set those bytes, so a
//! narrower C return type would leave them to chance when the printed function
//! is compiled.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::dtype::{Datatype, type_metatype};
use crate::fspec::ParamListStandard;
use crate::funcdata::Funcdata;
use crate::op::pcodeop_addlflags::unlace_zextreturn;

/// Did trimming the RETURN input `vn` to the `size`-byte value under `mask`
/// drop only known-zero bits, where the convention extends that value by sign?
/// `storage` is a non-constant input of a RETURN, which names the register.
#[doc(hidden)]
pub fn unsigned_trim(
    data: &Funcdata,
    vn: VarnodeId,
    storage: VarnodeId,
    mask: u64,
    size: i32,
) -> bool {
    if !crate::subflow::drops_only_zero_bits(data, vn, mask) {
        return false;
    }
    let Some((narrow, list)) = narrow_output(data, storage, size) else {
        return false;
    };
    // x86 says nothing of a value's sign, but a function that zero-extends the
    // narrow value itself (`movzbl`, `movzwl`) says it is unsigned.
    explicit_narrow_zext(data, vn, size)
        || crate::narrowext::extends_by_sign(data.get_arch().narrow_ext.output, list, &narrow, size)
}

/// Is `vn` a piece of a value the function computed by arithmetic or logic,
/// looking through copies, pieces and extensions?
fn computed_in_wider_register(data: &Funcdata, vn: VarnodeId) -> bool {
    let mut cur = vn;
    for _ in 0..8 {
        let Some(def) = data
            .vbank()
            .get(cur)
            .and_then(|v| v.get_def())
            .and_then(|d| data.obank().get(d))
        else {
            return false;
        };
        match def.code() {
            OpCode::CPUI_COPY
            | OpCode::CPUI_SUBPIECE
            | OpCode::CPUI_INT_ZEXT
            | OpCode::CPUI_INT_SEXT => match def.get_in(0) {
                Some(input) => cur = input,
                None => return false,
            },
            OpCode::CPUI_INT_ADD
            | OpCode::CPUI_INT_SUB
            | OpCode::CPUI_INT_MULT
            | OpCode::CPUI_INT_NEGATE
            | OpCode::CPUI_INT_2COMP
            | OpCode::CPUI_INT_XOR
            | OpCode::CPUI_INT_AND
            | OpCode::CPUI_INT_OR
            | OpCode::CPUI_INT_LEFT
            | OpCode::CPUI_INT_RIGHT
            | OpCode::CPUI_INT_SRIGHT
            | OpCode::CPUI_INT_DIV
            | OpCode::CPUI_INT_SDIV
            | OpCode::CPUI_INT_REM
            | OpCode::CPUI_INT_SREM => return true,
            _ => return false,
        }
    }
    false
}

/// Does the x86 function itself zero-extend a loaded or passed `size`-byte value
/// into `vn` (`movzbl %dil,%eax`, `movzwl (%rdi),%eax`)? The value is then
/// unsigned whatever the type fold made of it, and a narrow unsigned type reads
/// it as the binary's callers do.
fn explicit_narrow_zext(data: &Funcdata, vn: VarnodeId, size: i32) -> bool {
    if !data.get_arch().x86_image || !(1..=2).contains(&size) {
        return false;
    }
    let mut cur = vn;
    for _ in 0..6 {
        let Some(def) = data
            .vbank()
            .get(cur)
            .and_then(|v| v.get_def())
            .and_then(|d| data.obank().get(d))
        else {
            return false;
        };
        let Some(input) = def.get_in(0) else {
            return false;
        };
        match def.code() {
            OpCode::CPUI_COPY => cur = input,
            OpCode::CPUI_INT_ZEXT => {
                let Some(width) = data.vbank().get(input).map(|i| i.get_size()) else {
                    return false;
                };
                if width == size {
                    // A byte or halfword the function took from memory or a
                    // parameter keeps its narrow unsigned type; one it computed
                    // in a wider register does not (gcc -O0 `not %eax; movzbl
                    // %al,%eax`): a function compiled from the narrow type
                    // need not set the bytes above it.
                    return !computed_in_wider_register(data, input);
                }
                if width < size {
                    return false;
                }
                cur = input;
            }
            _ => return false,
        }
    }
    false
}

/// Would trimming the RETURN input `vn` to the `size`-byte value under `mask`
/// drop a zero-extension no narrow type extends as the binary does? Where the
/// `narrowext` rule sign-extends a return of that width whatever its type (a
/// 32-bit value on RISC-V and LoongArch LP64), one whose sign bit may be set.
/// Where the convention extends it neither so nor by its type's sign (x86-64,
/// AArch64), one whose callers compute with more of the register than the value
/// ([`read_width`]), whatever its sign: those conventions leave the bits above
/// a narrow return unspecified, so a `bool` or `unsigned char` function
/// compiled from the printed C need not set the bytes the binary's callers read. The RETURN must then keep
/// the whole register. Such a trim that no caller has yet computed with wider
/// is noted on `data`, so that `voidret` can ask the callers.
#[doc(hidden)]
pub fn zero_extended_word(
    data: &mut Funcdata,
    vn: VarnodeId,
    storage: VarnodeId,
    mask: u64,
    size: i32,
) -> bool {
    if !(1..8).contains(&size) || !crate::subflow::drops_only_zero_bits(data, vn, mask) {
        return false;
    }
    let sign = data
        .vbank()
        .get(vn)
        .is_some_and(|v| v.get_nz_mask() >> (size * 8 - 1) & 1 != 0);
    let rule = data.get_arch().narrow_ext.output;
    let Some((narrow, any, by_type)) = narrow_output(data, storage, size).map(|(narrow, list)| {
        let any = crate::narrowext::sign_extends_any(rule, list, &narrow, size);
        let by_type = crate::narrowext::extends_by_sign(rule, list, &narrow, size);
        (narrow, any, by_type)
    }) else {
        return false;
    };
    if any || by_type {
        return any && sign;
    }
    if read_width(data, &narrow, size).is_some() {
        return true;
    }
    if (size == 1 && zero_extended_truth(data, vn))
        || (zero_extended_sign(data, size, sign) && !explicit_narrow_zext(data, vn, size))
    {
        // The pair `rdx:rax` returns its low register alone, or is trimmed as
        // before when some RETURN does not.
        return !data.vbank().get(vn).is_some_and(|v| v.get_addr().is_join())
            || strip_high_of_narrow_pair(data);
    }
    data.unlace_note_zext_word(narrow, size, sign);
    false
}

/// Is the register-wide `vn` a truth value the x86 function zero-extended
/// itself: only its low bit may be set? (Asked of a trim to one byte: one to
/// a 32-bit value keeps the width a 32-bit write already gives the register.)
/// `setcc` writes one byte, so the wider
/// zero (`xor eax,eax` before it, `movzx eax,al` after) is code the compiler
/// added for a return type wider than `bool` -- C's comparisons are `int` --
/// and a `bool` function compiled from the printed C sets only `al`, which
/// callers of the binary's function read at the width it extended to.
fn zero_extended_truth(data: &Funcdata, vn: VarnodeId) -> bool {
    data.get_arch().x86_image && data.vbank().get(vn).is_some_and(|v| v.get_nz_mask() == 1)
}

/// Does the x86 function zero-extend a `size`-byte value whose sign bit may be
/// set (`sign`)? A narrow C return type is signed (`char`, `short`), and its
/// promotion in the printed callers sign-extends what the binary's callers read
/// zero-extended: `(-(a < b) & 0x7f) + 0xd` is 13 or 140, not -116. Only the
/// register holds it; the printed function returns it at the register's width.
fn zero_extended_sign(data: &Funcdata, size: i32, sign: bool) -> bool {
    sign && size <= 2 && data.get_arch().x86_image
}

/// How many bytes of the register holding the `size`-byte value at `narrow`
/// the function's callers compute with, when more than the value
/// ([`Funcdata::unlace_wide_return`]).
fn read_width(data: &Funcdata, narrow: &Address, size: i32) -> Option<i32> {
    data.unlace_wide_return()
        .filter(|(addr, width)| wider_over(addr, *width, narrow, size))
        .map(|(_, width)| *width)
}

/// Does `[addr, addr+width)` hold `[narrow, narrow+size)` and more?
#[doc(hidden)]
pub fn wider_over(addr: &Address, width: i32, narrow: &Address, size: i32) -> bool {
    let (Some(a), Some(n)) = (addr.get_space(), narrow.get_space()) else {
        return false;
    };
    a.get_index() == n.get_index()
        && width > size
        && addr.get_offset() <= narrow.get_offset()
        && narrow.get_offset() + size as u64 <= addr.get_offset() + width as u64
}

/// The low `size` bytes of the non-constant RETURN input `storage`, and the
/// prototype's output list they are read against.
fn narrow_output(
    data: &Funcdata,
    storage: VarnodeId,
    size: i32,
) -> Option<(Address, &ParamListStandard)> {
    let v = data.vbank().get(storage)?;
    let addr = v.get_addr();
    if v.is_constant() || size >= v.get_size() {
        return None;
    }
    // A pair held in join space (x86-64 `RDX:RAX`): the narrow value is the low
    // bytes of its low register.
    let (space, offset, width) = if addr.is_join() {
        if !data.get_arch().x86_image {
            return None;
        }
        let rec = data.get_arch().manage().find_join(addr.get_offset()).ok()?;
        let lo = rec.get_piece(rec.num_pieces() - 1);
        (Rc::clone(lo.space.as_ref()?), lo.offset, lo.size as i32)
    } else {
        (
            Rc::clone(addr.get_space()?),
            addr.get_offset(),
            v.get_size(),
        )
    };
    if size >= width {
        return None;
    }
    let skip = if space.is_big_endian() {
        (width - size) as u64
    } else {
        0
    };
    let narrow = Address::new(space, offset + skip);
    let proto = data.get_func_proto();
    let list = proto
        .has_model()
        .then(|| proto.model().output_list())
        .flatten()?;
    Some((narrow, list))
}

/// (unlace) A pair `RDX:RAX` whose low register the function zero-extends from
/// a narrow value that a narrow C type would misread ([`zero_extended_word`]
/// refuses its trim) returns that register alone: the high register holds what
/// `cltd`, `cqto` or `idiv` left in it, as gcc -O0 and clang -O0 leave it
/// after every division. Without this the pair stays a 16-byte return. Every
/// RETURN of the function takes it or none does, since the function returns one
/// type: false, with nothing changed, when a RETURN's pair or value does not fit.
fn strip_high_of_narrow_pair(data: &mut Funcdata) -> bool {
    if !data.get_arch().x86_image {
        return false;
    }
    let mut fixes: Vec<(OpId, VarnodeId, OpId)> = Vec::new();
    for retop in data
        .obank()
        .iter_code(OpCode::CPUI_RETURN)
        .collect::<Vec<_>>()
    {
        let Some(o) = data.obank().get(retop) else {
            continue;
        };
        if o.is_dead() || o.get_halt_type() != 0 || o.num_input() != 2 {
            continue;
        }
        let Some(joined) = o.get_in(1) else { continue };
        let Some(v) = data.vbank().get(joined) else {
            return false;
        };
        if !v.get_addr().is_join() {
            return false;
        }
        if crate::rustabi::holds_scalar_pair(data, joined) {
            return false;
        }
        let Some(piece) = v
            .get_def()
            .and_then(|d| data.obank().get(d).map(|p| (d, p)))
            .filter(|(_, p)| p.code() == OpCode::CPUI_PIECE && p.num_input() == 2)
        else {
            return false;
        };
        let (def, piece) = piece;
        let Some(lo) = piece.get_in(1) else {
            return false;
        };
        let Some(nz) = data.vbank().get(lo).map(|l| l.get_nz_mask()) else {
            return false;
        };
        let size = match nz {
            1..=0xff => 1,
            0x100..=0xffff => 2,
            _ => return false,
        };
        let sign = (nz >> (size * 8 - 1)) & 1 != 0;
        if !(size == 1 && nz == 1)
            && (!zero_extended_sign(data, size, sign) || explicit_narrow_zext(data, lo, size))
        {
            return false;
        }
        fixes.push((retop, lo, def));
    }
    if fixes.is_empty() {
        return false;
    }
    let mut scratch: Vec<OpId> = Vec::new();
    for (retop, lo, piece) in fixes {
        if data.op_set_input(retop, lo, 1).is_err() {
            continue;
        }
        let unused = data
            .obank()
            .get(piece)
            .and_then(|o| o.get_out())
            .and_then(|v| data.vbank().get(v))
            .is_some_and(|v| v.has_no_descend());
        if unused {
            data.op_destroy_recursive(piece, &mut scratch);
        }
    }
    true
}

/// Record on the RETURN `op`, just trimmed, whether the trim was [`unsigned_trim`].
#[doc(hidden)]
pub fn note_trimmed_return(data: &mut Funcdata, op: OpId, unsigned: bool) {
    let Some(o) = data.obank_mut().get_mut(op) else {
        return;
    };
    if o.code() != OpCode::CPUI_RETURN {
        return;
    }
    if unsigned {
        o.set_additional_flag(unlace_zextreturn);
    } else {
        o.clear_additional_flag(unlace_zextreturn);
    }
}

/// The unsigned integer `vn` is, when every RETURN hands it back as an
/// [`unsigned_trim`] and `ct`, the fold's type, is a signed or unknown integer.
/// Also when the function keeps the whole register for callers that compute
/// with it ([`zero_extended_word`]) and `vn`, returned in it, is a word its
/// upper half leaves zero.
#[doc(hidden)]
pub fn unsigned_return_vote(
    data: &Funcdata,
    vn: VarnodeId,
    ct: &Rc<Datatype>,
) -> Option<Rc<Datatype>> {
    let v = data.vbank().get(vn)?;
    let size = v.get_size();
    if !matches!(
        ct.get_metatype(),
        type_metatype::TYPE_INT | type_metatype::TYPE_UNKNOWN
    ) {
        return None;
    }
    if v.is_type_lock() || data.get_func_proto().is_output_locked() {
        return None;
    }
    let returned = v.descend_iter().any(|op| {
        data.obank()
            .get(op)
            .is_some_and(|o| o.code() == OpCode::CPUI_RETURN && o.get_in(1) == Some(vn))
    });
    if !returned {
        return None;
    }
    let whole = data
        .unlace_wide_return()
        .is_some_and(|(addr, width)| *width == size && addr == v.get_addr());
    if whole && size > 4 && v.get_nz_mask() >> 32 == 0 {
        return data
            .get_arch()
            .types()?
            .get_base(size, type_metatype::TYPE_UINT)
            .ok();
    }
    if !(1..8).contains(&size) || v.get_nz_mask() >> (size * 8 - 1) & 1 == 0 {
        return None;
    }
    let mut any = false;
    for op in data.obank().iter_code(OpCode::CPUI_RETURN) {
        let o = data.obank().get(op)?;
        if o.is_dead() || o.get_halt_type() != 0 || o.num_input() < 2 {
            continue;
        }
        let width = o
            .get_in(1)
            .and_then(|r| data.vbank().get(r))
            .map(|r| r.get_size());
        if o.get_addlflags() & unlace_zextreturn == 0 || width != Some(size) {
            return None;
        }
        any = true;
    }
    if !any {
        return None;
    }
    data.get_arch()
        .types()?
        .get_base(size, type_metatype::TYPE_UINT)
        .ok()
}
