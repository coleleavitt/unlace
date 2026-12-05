//! (unlace `siteprotounify`) One declared prototype for the calls of a callee that no
//! prototype locks, and the casts that keep every call compiling against it.
//!
//! # The symptom
//!
//! A callee the image defines without a symbol, and that nothing locked, is declared
//! from its call sites (`callprototypes`): one parameter per argument of the first
//! widest call, each with the type it has *at that call*. Every other call of the
//! same callee is then compiled against a declaration made from a sibling:
//!
//! ```text
//!   extern unsigned long sub_1420(unsigned long,char **);
//!   dat_4028 = sub_1420(v4,&v5);      // v4 is a char *: makes integer from pointer
//! ```
//!
//! and `sub_1170(a,b,c,d)` beside `sub_1170(a)`: too few arguments. GCC 14 and later
//! reject both, and so the function cannot be recompiled, however right its body is.
//!
//! # The rule
//!
//! [`unify`] reads every live call of the callee, not just the widest.
//!
//! * Calls that pass different numbers of arguments cannot share a prototype that is
//!   also a definition of what was passed: the callee is declared with the list that
//!   takes whatever each call passes (`UNLACE_ANY_ARGS`), as a callee with unknown
//!   parameters already is. Before, such a body never recompiled.
//! * A parameter some call fills with a pointer is a pointer: the declaration says so
//!   and the calls that pass an integer there cast it ([`cast`]). Pointers to types C
//!   does not convert implicitly between give `void *`. A constant `0` is a null
//!   pointer constant and never conflicts. Parameters no call fills with a pointer
//!   keep the type of the first widest call, which is what the declaration said
//!   before.
//! * A pointer one call passes where another passes a float, a structure or an
//!   integer of another width has no single C spelling; those callees take
//!   `UNLACE_ANY_ARGS` too.
//!
//! The function's own recursive calls are checked against its own parameters the same
//! way ([`own_parameter_cast`]): the definition is printed from the function's
//! prototype, so an argument of the other class (`walk(*a0,a1)` with `long *a0`)
//! needs the cast the definition's type asks for.

use std::rc::Rc;

use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::OpId;
use crate::dtype::{Datatype, TypeFactory, type_metatype};
use crate::funcdata::Funcdata;
use crate::op::PcodeOp;
use crate::typequal::DatatypeQualExt;

/// What the calls of one callee agree on.
pub enum Unified {
    /// The parameter types the declaration gives, one per argument.
    Typed(Vec<Rc<Datatype>>),
    /// The calls cannot share a parameter list.
    AnyArgs,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Pointer,
    Integer,
    Other,
}

fn class(ty: &Datatype) -> Class {
    use type_metatype::*;
    match ty.get_metatype() {
        TYPE_PTR | TYPE_PTRREL => Class::Pointer,
        TYPE_INT | TYPE_UINT | TYPE_UNKNOWN | TYPE_BOOL | TYPE_ENUM_INT | TYPE_ENUM_UINT => {
            Class::Integer
        }
        _ => Class::Other,
    }
}

fn strip(ty: &Rc<Datatype>) -> Rc<Datatype> {
    let mut ty = Rc::clone(ty);
    while let Some(next) = ty.qualified_base().or_else(|| ty.get_typedef()) {
        let next = Rc::clone(next);
        ty = next;
    }
    ty
}

/// Whether a pointer to `a` converts to a pointer to `b` without a cast in C, as far
/// as GCC rejects it: signedness of an integer never matters (a warning only), a
/// `void *` takes any pointer, and two records are one type.
fn pointee_compatible(a: &Rc<Datatype>, b: &Rc<Datatype>) -> bool {
    use type_metatype::*;
    let (a, b) = (strip(a), strip(b));
    if Rc::ptr_eq(&a, &b) {
        return true;
    }
    let (ma, mb) = (a.get_metatype(), b.get_metatype());
    if ma == TYPE_VOID || mb == TYPE_VOID {
        return true;
    }
    if matches!(ma, TYPE_PTR | TYPE_PTRREL) || matches!(mb, TYPE_PTR | TYPE_PTRREL) {
        return match (a.get_ptr_to(), b.get_ptr_to()) {
            (Some(pa), Some(pb)) if class(&a) == Class::Pointer && class(&b) == Class::Pointer => {
                pointee_compatible(&pa, &pb)
            }
            _ => false,
        };
    }
    let integral = |m| {
        matches!(
            m,
            TYPE_INT | TYPE_UINT | TYPE_UNKNOWN | TYPE_ENUM_INT | TYPE_ENUM_UINT
        )
    };
    if integral(ma) && integral(mb) {
        return a.get_size() == b.get_size();
    }
    if ma != mb {
        return false;
    }
    match ma {
        TYPE_FLOAT | TYPE_BOOL => a.get_size() == b.get_size(),
        // Records and arrays: the factory holds a declaration and its completed
        // definition side by side, and a layout superseded by a later one prints
        // as the survivor, so two of them are never told apart here.
        _ => true,
    }
}

/// Whether an argument of type `site` needs a cast to meet a parameter of type
/// `declared`: one is a pointer and the other an integer, or both are pointers
/// to types C does not convert between.
fn needs_cast(declared: &Rc<Datatype>, site: &Rc<Datatype>) -> bool {
    match (class(declared), class(site)) {
        (Class::Pointer, Class::Pointer) => match (declared.get_ptr_to(), site.get_ptr_to()) {
            (Some(d), Some(s)) => !pointee_compatible(&d, &s),
            _ => false,
        },
        (Class::Pointer, Class::Integer) | (Class::Integer, Class::Pointer) => {
            declared.get_size() == site.get_size()
        }
        _ => false,
    }
}

struct Arg {
    ty: Rc<Datatype>,
    size: int4,
    zero: bool,
}

fn argument(fd: &Funcdata, op: &PcodeOp, slot: int4) -> Option<Arg> {
    let vn = fd.vbank().get(op.get_in(slot)?)?;
    Some(Arg {
        ty: Rc::clone(vn.get_type()),
        size: vn.get_size(),
        zero: vn.is_constant() && vn.get_offset() == 0,
    })
}

/// The one set of parameter types the calls `sites` of a callee share, or the
/// verdict that they have none. `None` when a call's argument has no Varnode.
pub fn unify(fd: &Funcdata, types: &dyn TypeFactory, sites: &[&PcodeOp]) -> Option<Unified> {
    let widest = sites
        .iter()
        .copied()
        .reduce(|a, b| if b.num_input() > a.num_input() { b } else { a })?;
    if sites.iter().any(|s| s.num_input() != widest.num_input()) {
        return Some(Unified::AnyArgs);
    }
    let mut out = Vec::new();
    for slot in 1..widest.num_input() {
        let first = argument(fd, widest, slot)?;
        let mut args = vec![first];
        for site in sites.iter().filter(|s| !std::ptr::eq(**s, widest)) {
            args.push(argument(fd, site, slot)?);
        }
        let real: Vec<&Arg> = args.iter().filter(|a| !a.zero).collect();
        let pointers: Vec<&&Arg> = real
            .iter()
            .filter(|a| class(&a.ty) == Class::Pointer)
            .collect();
        if pointers.is_empty() {
            out.push(Rc::clone(&args[0].ty));
            continue;
        }
        let chosen = pointers[0];
        if real.iter().any(|a| class(&a.ty) == Class::Other)
            || real.iter().any(|a| a.size != chosen.size)
        {
            return Some(Unified::AnyArgs);
        }
        let agree = pointers
            .iter()
            .all(|p| match (chosen.ty.get_ptr_to(), p.ty.get_ptr_to()) {
                (Some(c), Some(p)) => pointee_compatible(&c, &p),
                _ => false,
            });
        if agree {
            out.push(Rc::clone(&chosen.ty));
        } else {
            let word = chosen.ty.get_word_size().unwrap_or(1);
            let Ok(void) = types.get_type_void() else {
                return Some(Unified::AnyArgs);
            };
            let Ok(ptr) = types.get_type_pointer(chosen.size, void, word) else {
                return Some(Unified::AnyArgs);
            };
            out.push(ptr);
        }
    }
    Some(Unified::Typed(out))
}

/// The live `CALL`s of `fd` to the function at `entry`.
fn live_sites<'a>(fd: &'a Funcdata, entry: &unlace_base::address::Address) -> Vec<&'a PcodeOp> {
    (0..fd.num_calls())
        .filter_map(|index| {
            let call = fd.get_call_specs(index);
            let op = fd.obank().get(call.get_op())?;
            (!op.is_dead() && op.code() == OpCode::CPUI_CALL && call.get_entry_address() == entry)
                .then_some(op)
        })
        .collect()
}

/// The cast an argument of the CALL `op` needs to meet the parameter the callee's
/// declaration gives it ([`unify`]), for a callee declared from its call sites.
#[doc(hidden)]
pub fn cast(data: &Funcdata, op: OpId, slot: int4) -> Option<Rc<Datatype>> {
    if slot < 1 {
        return None;
    }
    let this = data.obank().get(op)?;
    let arg = argument(data, this, slot)?;
    if arg.zero || class(&arg.ty) != Class::Integer {
        return None;
    }
    let style = data.get_arch().unlace_name_style();
    let index = data.get_call_specs_index(op)?;
    let call = data.get_call_specs(index);
    let proto = call.proto();
    if proto.has_store() && proto.is_input_locked() && proto.is_output_locked() {
        return None;
    }
    let name = call.fspec_printed_name(style);
    let entry = call.get_entry_address();
    if name != crate::database::unlace_function_name(entry)
        && name != crate::database::ghidra_function_name(entry)
    {
        return None;
    }
    if crate::callwide::call_prototype(data, call, &name)
        .ok()?
        .is_some()
    {
        return None;
    }
    let sites = live_sites(data, entry);
    let arch = data.get_arch();
    let Some(Unified::Typed(declared)) = unify(data, arch.types()?, &sites) else {
        return None;
    };
    let declared = declared.get((slot - 1) as usize)?;
    (class(declared) == Class::Pointer && arg.size == declared.get_size())
        .then(|| Rc::clone(declared))
}

/// The cast an argument of a recursive call needs to meet the parameter of the
/// function's own prototype, which is what its definition prints.
#[doc(hidden)]
pub fn own_parameter_cast(data: &Funcdata, op: OpId, slot: int4) -> Option<Rc<Datatype>> {
    if slot < 1 {
        return None;
    }
    let index = data.get_call_specs_index(op)?;
    let call = data.get_call_specs(index);
    if call.get_entry_address() != data.get_address() {
        return None;
    }
    let proto = data.get_func_proto();
    if !proto.has_store() || proto.is_dotdotdot() {
        return None;
    }
    let param = proto.get_param(slot - 1)?;
    let declared = crate::indirectargs::source_type(proto, param)?;
    let this = data.obank().get(op)?;
    let arg = argument(data, this, slot)?;
    (!arg.zero && arg.size == declared.get_size() && needs_cast(&declared, &arg.ty))
        .then_some(declared)
}
