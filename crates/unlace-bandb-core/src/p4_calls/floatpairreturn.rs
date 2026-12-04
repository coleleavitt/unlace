//! (unlace) Two doubles returned in two float registers are a pair of
//! doubles (P4).
//!
//! x86-64 SysV returns `_Complex double`, and any structure of two doubles, in
//! `xmm0` and `xmm1`. Return recovery joins the two trials into one 16-byte
//! value, which nothing types, so the prototype printed `undefined16 f(void)`:
//! a recompiled `f` returns a 16-byte integer in `rax:rdx`, and its caller
//! reads garbage from `xmm0:xmm1` (gcc -O0's `__complex__ double f() { ..
//! return c; }`).
//!
//! [`type_returns`] notes the function when the output is exactly two used
//! eight-byte trials, each at the start of a distinct eight-byte float-class
//! output entry, joined into one 16-byte value at every live RETURN, and
//! [`output_type`] then declares the output
//! `struct unlace_complex_double { double real; double imag; }`, the layout the
//! DWARF reader gives a complex double, where the value's own type says no more
//! than raw bytes or an integer. The value keeps its type, so the RETURN casts
//! it, which prints as a reinterpretation of its bits. Under the System V
//! classification the structure is returned the way the complex value is, so
//! the recompiled function hands its caller both halves where it reads them.

use std::rc::Rc;

use unlace_num::opcodes::OpCode;

use crate::dtype::{Datatype, TypeField, type_class, type_metatype};
use crate::fspec::ParamActive;
use crate::funcdata::Funcdata;

/// The name the pair type takes, as the DWARF reader names a complex double.
const NAME: &str = "unlace_complex_double";

/// Is `ty` the two-double pair layout?
fn pair_layout(ty: &Datatype) -> bool {
    ty.get_metatype() == type_metatype::TYPE_STRUCT
        && !ty.is_incomplete()
        && ty.get_size() == 16
        && ty.get_alignment() == 8
        && ty.get_field(2).is_none()
        && ["real", "imag"].iter().enumerate().all(|(index, name)| {
            ty.get_field(index as i32).is_some_and(|field| {
                field.name == *name
                    && field.offset == index as i32 * 8
                    && field.field_type.get_size() == 8
                    && field.field_type.get_metatype() == type_metatype::TYPE_FLOAT
            })
        })
}

/// The `struct { double real; double imag; }` the type factory holds, made on
/// first use.
fn pair_type(data: &Funcdata) -> Option<Rc<Datatype>> {
    let types = data.get_arch().types()?;
    let scalar = types.get_base(8, type_metatype::TYPE_FLOAT).ok()?;
    let mut shell = None;
    for suffix in 0..32 {
        let candidate = if suffix == 0 {
            NAME.to_owned()
        } else {
            format!("{NAME}_{suffix}")
        };
        match types.find_by_name(&candidate).ok()? {
            Some(existing) if pair_layout(&existing) => return Some(existing),
            Some(_) => continue,
            None => {
                shell = Some(types.get_type_struct(&candidate).ok()?);
                break;
            }
        }
    }
    let fields = vec![
        TypeField::new(0, 0, "real", scalar.clone()),
        TypeField::new(8, 8, "imag", scalar),
    ];
    types
        .set_fields_struct_raw(&shell?, fields, Vec::new(), 16, 8, 0)
        .ok()
}

/// Note whether the recovered output is the joined return of two eight-byte
/// float registers, a pair of doubles.
pub fn type_returns(data: &mut Funcdata, active: &ParamActive) {
    if data.get_func_proto().is_output_locked() {
        return;
    }
    let pair = pair_return(data, active);
    data.unlace_state_mut::<PairReturn>().0 = pair;
}

/// Is the output exactly two used eight-byte trials at the starts of two
/// eight-byte float-class output entries, joined into one 16-byte value at
/// every live RETURN?
fn pair_return(data: &Funcdata, active: &ParamActive) -> bool {
    let proto = data.get_func_proto();
    if !proto.has_model() || data.get_arch().arm_float_return {
        return false;
    }
    let used: Vec<_> = (0..active.get_num_trials())
        .map(|i| active.get_trial(i))
        .filter(|t| t.is_used())
        .collect();
    if used.len() != 2 || used.iter().any(|t| t.get_size() != 8) {
        return false;
    }
    let Some(list) = proto.model().output_list() else {
        return false;
    };
    let entries: Vec<usize> = used
        .iter()
        .filter_map(|t| {
            list.get_entry().iter().position(|e| {
                e.get_type() == type_class::TYPECLASS_FLOAT
                    && e.get_size() == 8
                    && e.justified_contain(t.get_address(), 8) == 0
            })
        })
        .collect();
    if entries.len() != 2 || entries[0] == entries[1] {
        return false;
    }
    let returned: Vec<_> = data
        .obank()
        .iter_code(OpCode::CPUI_RETURN)
        .filter_map(|id| {
            data.obank()
                .get(id)
                .filter(|o| !o.is_dead() && o.get_halt_type() == 0)
                .map(|o| (o.num_input(), o.get_in(1)))
        })
        .collect();
    !returned.is_empty()
        && returned.into_iter().all(|(inputs, vn)| {
            inputs == 2
                && vn
                    .and_then(|vn| data.vbank().get(vn))
                    .is_some_and(|v| v.get_size() == 16 && !v.is_type_lock())
        })
}

/// Whether [`type_returns`] last found the function returning a pair of
/// doubles. Kept across a restart: the output prototype a restart keeps was
/// recovered with it.
#[derive(Default)]
struct PairReturn(bool);
crate::unlace_func_state!(PairReturn, keep_across_clear: true);

/// The prototype's output type for a function [`type_returns`] found returning
/// a pair of doubles, when `ct`, its value's own type, says no more than raw
/// bytes (an `undefined16` array) or an integer of the pair's width; no C
/// function returns an array. Only the prototype takes the type:
/// the value keeps its own, and the RETURN reinterprets its bits.
pub fn output_type(data: &Funcdata, ct: &Rc<Datatype>) -> Option<Rc<Datatype>> {
    let raw = matches!(
        ct.get_metatype(),
        type_metatype::TYPE_UNKNOWN
            | type_metatype::TYPE_INT
            | type_metatype::TYPE_UINT
            | type_metatype::TYPE_ARRAY
    );
    if !data.unlace_state::<PairReturn>().0 || !raw || ct.get_size() != 16 {
        return None;
    }
    pair_type(data)
}
