//! A vector type outranks the undefined-byte array of its size (unlace `vectorvote`, P5).
//!
//! A value wider than the largest base type has no base type of its own: `getBase`
//! makes it an array of undefined bytes (`undefined1[16]`, printed `char[16]`). The
//! Intel and NEON vector types a vector user-op gives its operands and result
//! (`__m128d`, `__m256i`, `int32x4_t`) are opaque named types of metatype
//! `TYPE_UNKNOWN`, which `typeOrder` ranks below every array. So a 16-byte LOAD's
//! placeholder output, or the byte array a 16-byte STORE asks for, beat the
//! `__m128d` the intrinsic reading or writing the same value requires, and the
//! recompiled call passed `unsigned __int128` where the intrinsic takes `__m128d`.
//!
//! With `ctypes` on the placeholder, which carries no information but the size,
//! ranks below a vector type of the same size, also behind the same depth of
//! pointers (`__m128 *` over `undefined1 (*)[16]`), in `getLocalType`'s fold and in
//! `propagateTypeEdge`. Every other pair keeps `typeOrder`. Like `calltargettype`,
//! the rule acts only where the output is to be C (`ctypes`, which `auto` sets at
//! every size): `undefined1[16]` is Ghidra's vocabulary for a value it has no type
//! for, which C can neither pass to an intrinsic nor assign, and without `ctypes`
//! (an explicit `--mode reliable`, the XML and stage corpora) the vector values keep
//! it.
//!
//! The rest of this module, used by `ActionSetCasts` and the C printer, makes a
//! vector-typed value read as C, whichever way `ctypes` is set: an intrinsic
//! argument of another type is cast to the vector type, and an integer form that
//! computes a vector (`CONCAT88`) is cast to it.

use crate::context::OpId;
use crate::dtype::{Datatype, type_metatype};
use crate::funcdata::Funcdata;
use crate::funcdata_facing::FuncdataFacingExt;
use std::rc::Rc;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

/// Whether `t` is the undefined-byte array `getBase` builds for an oversize unknown.
pub fn is_placeholder(t: &Datatype) -> bool {
    t.get_metatype() == type_metatype::TYPE_ARRAY
        && t.get_array_base().is_some_and(|e| {
            e.get_size() == 1
                && e.get_metatype() == type_metatype::TYPE_UNKNOWN
                && e.get_typedef().is_none()
        })
}

/// Whether `t` is a vector type wider than every base type (`__m128d`, `int32x4_t`).
pub fn is_named_opaque(t: &Datatype) -> bool {
    t.get_metatype() == type_metatype::TYPE_UNKNOWN
        && t.get_size() > 8
        && crate::avxintrin::is_vector_type_name(t.get_name())
}

/// `Some(order)` when one of `a`, `b` is a named opaque type and the other the
/// placeholder array of its size (behind the same pointers): the named type ranks
/// first. `None` leaves the pair to `typeOrder`.
pub fn order(a: &Datatype, b: &Datatype) -> Option<std::cmp::Ordering> {
    let mut pair: Option<(Rc<Datatype>, Rc<Datatype>)> = None;
    loop {
        let (x, y) = match &pair {
            Some((x, y)) => (&**x, &**y),
            None => (a, b),
        };
        if x.get_metatype() != type_metatype::TYPE_PTR
            || y.get_metatype() != type_metatype::TYPE_PTR
        {
            break;
        }
        pair = Some((x.get_ptr_to()?, y.get_ptr_to()?));
    }
    let (a, b) = match &pair {
        Some((x, y)) => (&**x, &**y),
        None => (a, b),
    };
    if a.get_size() != b.get_size() {
        return None;
    }
    if is_named_opaque(a) && is_placeholder(b) {
        Some(std::cmp::Ordering::Less)
    } else if is_placeholder(a) && is_named_opaque(b) {
        Some(std::cmp::Ordering::Greater)
    } else {
        None
    }
}

/// `typeOrder`, with the vector rule when `on`: negative when `a` ranks before `b`.
pub fn type_order(on: bool, a: &Datatype, b: &Datatype) -> i32 {
    match on.then(|| order(a, b)).flatten() {
        Some(std::cmp::Ordering::Less) => -1,
        Some(std::cmp::Ordering::Greater) => 1,
        _ => a.type_order(b).unwrap_or(0),
    }
}

/// Whether `lvarvote`'s winner `vote` replaces the fold's type `fold` in
/// `getLocalType`. With the vector rule `on`, a vector type the fold picked
/// stands against the placeholder array of its size, which is no type the
/// value has however many 16-byte LOADs ask for it.
pub fn vote_replaces(on: bool, fold: Option<&Datatype>, vote: &Datatype) -> bool {
    !(on && fold.is_some_and(|f| order(f, vote) == Some(std::cmp::Ordering::Less)))
}

/// Whether the vector rule applies in `data`: the output is to be C (`ctypes`).
pub fn applies(data: &Funcdata) -> bool {
    data.get_arch()
        .unlace_options
        .get::<crate::coreoptions::CTypes>()
        .0
}

/// The cast a vector user-op's argument `slot` of `op` needs, when the op requires
/// the vector type `reqtype` (`ActionSetCasts`). `castStandard` never casts to a
/// `TYPE_UNKNOWN` type, but C does not convert an integer, a byte array or another
/// vector kind to `__m128d` implicitly.
pub fn argument_cast(
    data: &Funcdata,
    op: OpId,
    slot: int4,
    reqtype: &Rc<Datatype>,
    curtype: &Rc<Datatype>,
) -> Option<Rc<Datatype>> {
    if !is_named_opaque(reqtype) || Rc::ptr_eq(curtype, reqtype) {
        return None;
    }
    let vn = data.vbank().get(data.obank().get(op)?.get_in(slot)?)?;
    (vn.get_size() == reqtype.get_size()).then(|| Rc::clone(reqtype))
}

/// The vector type `op`'s result has when `op` is an integer form (`CONCAT88`,
/// `ZEXT816`, `^`, a 16-byte constant) the printer spells as `unsigned __int128`:
/// the expression then needs a cast to it, as an argument (`_mm_div_pd((__m128d)
/// CONCAT88(..), ..)`) or as a value assigned to a vector variable.
pub fn integer_form_result(data: &Funcdata, op: OpId) -> Option<Rc<Datatype>> {
    let o = data.obank().get(op)?;
    let out = o.get_out()?;
    let ty = data.vn_type_def_facing(out);
    if !is_named_opaque(&ty) || data.vbank().get(out)?.get_size() != ty.get_size() {
        return None;
    }
    let integer = match o.code() {
        OpCode::CPUI_COPY => o
            .get_in(0)
            .and_then(|v| data.vbank().get(v))
            .is_some_and(|v| v.is_constant()),
        code => matches!(
            code,
            OpCode::CPUI_PIECE
                | OpCode::CPUI_SUBPIECE
                | OpCode::CPUI_INT_ZEXT
                | OpCode::CPUI_INT_SEXT
                | OpCode::CPUI_INT_AND
                | OpCode::CPUI_INT_OR
                | OpCode::CPUI_INT_XOR
                | OpCode::CPUI_INT_NEGATE
                | OpCode::CPUI_INT_LEFT
                | OpCode::CPUI_INT_RIGHT
                | OpCode::CPUI_INT_SRIGHT
                | OpCode::CPUI_INT_ADD
                | OpCode::CPUI_INT_SUB
                | OpCode::CPUI_INT_MULT
        ),
    };
    integer.then_some(ty)
}

#[cfg(test)]
mod tests;
