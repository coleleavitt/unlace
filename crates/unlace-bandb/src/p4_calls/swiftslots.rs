//! (unlace `swiftdispatch`) A call through a row of a Swift witness table or
//! a slot of a class vtable: the implementations the image holds for it.
//!
//! The Swift metadata pass lays each local protocol's witness table and each
//! class's metadata out as a struct (`Module.P.witness_table`,
//! `Module.C.metadata`) and lists, per row, every function a table of the
//! image puts there: each conformance's witness, or the slot's own method and
//! every override of it by a subclass. Once type recovery has typed the
//! table a `CALLIND` loads its target from, the row is known, and so are its
//! implementations. The call is annotated with them; in an executable,
//! which no other image can add a conformance or a subclass to, a row with
//! one implementation is that function, and the call is made direct
//! (`swiftdevirt`).

use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::dtype::type_metatype;
use crate::funcdata::Funcdata;

/// One dispatch row of a layout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotRow {
    /// The layout's type name (`fx.Shape.witness_table`, `fx.Animal.metadata`).
    pub layout: String,
    /// The row's byte offset in the layout.
    pub offset: i64,
    /// The member the row dispatches (`fx.Shape.area()`).
    pub member: String,
    /// A witness-table row (`false`: a vtable slot).
    pub witness: bool,
    /// Every function a table of the image holds in the row, sorted.
    pub targets: Vec<u64>,
}

/// The rows of every layout, and whether the image is closed.
#[derive(Clone, Debug, Default)]
pub struct SwiftSlots {
    pub rows: std::collections::HashMap<(String, i64), SlotRow>,
    /// The image is an executable: no other image conforms to its protocols
    /// or subclasses its classes, so its tables are every table there is.
    pub closed: bool,
}

crate::unlace_arch_state!(SwiftSlots);

crate::unlace_flag!(
    /// (unlace) In an executable, make a call through a Swift witness-table
    /// row or vtable slot that only one function of the image fills a direct
    /// call to it (`swiftdevirt`). Default-on; inert unless `swiftdispatch`
    /// typed the table.
    Swiftdevirt,
    "swiftdevirt",
    "Direct calls for single-implementation Swift dispatch in an executable",
    unset: true,
    shipped: true
);

/// The row the `CALLIND` at `op` loads its target from, when its table is
/// typed as one of the layouts.
pub fn row_of(data: &Funcdata, op: OpId) -> Option<&SlotRow> {
    let slots = data.get_arch().unlace_states.get::<SwiftSlots>()?;
    if slots.rows.is_empty() {
        return None;
    }
    let mut target = data.obank().get(op)?.get_in(0)?;
    target = through_copies(data, target);
    let load = data.obank().get(data.vbank().get(target)?.get_def()?)?;
    if load.code() != OpCode::CPUI_LOAD {
        return None;
    }
    let ptr = load.get_in(1)?;
    let (base, offset) = match data
        .vbank()
        .get(ptr)?
        .get_def()
        .and_then(|d| data.obank().get(d))
    {
        Some(def) if matches!(def.code(), OpCode::CPUI_PTRSUB | OpCode::CPUI_INT_ADD) => {
            let c = data.vbank().get(def.get_in(1)?)?;
            if !c.is_constant() {
                return None;
            }
            (def.get_in(0)?, c.get_offset() as i64)
        }
        _ => (ptr, 0),
    };
    let ty = data.vbank().get(base)?.get_type();
    if ty.get_metatype() != type_metatype::TYPE_PTR {
        return None;
    }
    let to = ty.get_ptr_to()?;
    if to.get_metatype() != type_metatype::TYPE_STRUCT {
        return None;
    }
    slots.rows.get(&(to.get_name().to_string(), offset))
}

fn through_copies(data: &Funcdata, mut vn: VarnodeId) -> VarnodeId {
    for _ in 0..8 {
        let Some(def) = data
            .vbank()
            .get(vn)
            .filter(|v| v.is_written())
            .and_then(|v| v.get_def())
            .and_then(|d| data.obank().get(d))
        else {
            break;
        };
        if def.code() != OpCode::CPUI_COPY {
            break;
        }
        match def.get_in(0) {
            Some(next) => vn = next,
            None => break,
        }
    }
    vn
}

/// The one function the row can reach, when the image is closed.
pub fn only_target(data: &Funcdata, row: &SlotRow) -> Option<u64> {
    let arch = data.get_arch();
    let closed = arch.unlace_options.get::<Swiftdevirt>().0
        && arch
            .unlace_states
            .get::<SwiftSlots>()
            .is_some_and(|s| s.closed);
    match row.targets.as_slice() {
        [only] if closed => Some(*only),
        _ => None,
    }
}

/// The comment a call through `row` carries: the member, and the
/// implementations the image holds for it, each by `name_of`.
pub fn note(row: &SlotRow, name_of: impl Fn(u64) -> String) -> String {
    const SHOWN: usize = 6;
    let what = if row.witness {
        "witness call to"
    } else {
        "virtual call to"
    };
    let kind = if row.witness {
        "witnesses"
    } else {
        "implementations"
    };
    let n = row.targets.len();
    match row.targets.as_slice() {
        [] => return format!("{what} {}: none in this image", row.member),
        [only] => {
            return format!(
                "{what} {}, implemented in this image only by {}",
                row.member,
                name_of(*only)
            );
        }
        _ => {}
    }
    let mut names: Vec<String> = row
        .targets
        .iter()
        .take(SHOWN)
        .map(|&t| name_of(t))
        .collect();
    names.dedup();
    let more = match n.saturating_sub(SHOWN) {
        0 => String::new(),
        m => format!(" and {m} more"),
    };
    format!(
        "{what} {}, one of {n} {kind} in this image: {}{more}",
        row.member,
        names.join(", ")
    )
}

#[cfg(test)]
mod tests;
