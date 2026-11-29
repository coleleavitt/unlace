//! Carrying an isolated local to the next decompile of its function.
//!
//! An isolated Symbol (`isolate <name>`, C++ `Symbol::setIsolated`) is not
//! merged with other variables by choice: `Merge::mergeTestAdjacent` refuses a
//! variable whose Symbol is isolated. The isolation is stated on a decompile
//! that has finished, and the next decompile builds its Symbols again. A
//! register local's Symbol is seeded with its use point and keeps the flag;
//! a stack local and a parameter are rebuilt by the analysis, the parameter
//! after the merges have run. Those two are carried here by storage and
//! width, and the merge reads the carried set beside the Symbols.

use crate::stablenames::FuncdataStablenamesExt;
use std::collections::BTreeSet;

use unlace_base::address::Address;
use unlace_base::types::int4;

use crate::context::HighVariableId;
use crate::database::{EntryRef, symbol_category};
use crate::funcdata::Funcdata;

/// The storage and width of each isolated Symbol of `fd` that is a parameter
/// or holds its storage for the whole function, with the ones `fd` was itself given.
#[allow(clippy::mutable_key_type)]
pub fn carried(fd: &Funcdata) -> BTreeSet<(Address, int4)> {
    let mut out = fd.unlace_prior_names().isolated.clone();
    let Some(lm) = fd.get_scope_local().filter(|lm| lm.has_isolated_symbols()) else {
        return out;
    };
    for (sym, addr, size, _) in lm.named_symbol_storage() {
        let symbol = lm.database().symbol(sym);
        let whole = lm.symbol_category(sym) == symbol_category::FUNCTION_PARAMETER
            || symbol.mapentry.iter().any(|&entry| {
                matches!(entry, EntryRef::Mapped { .. })
                    && lm.database().entry(lm.scope_id(), entry).uselimit.empty()
            });
        if symbol.is_isolated() && whole {
            out.insert((addr, size));
        }
    }
    out
}

/// Is `high` a variable the previous decompile isolated ([`carried`]): does
/// it hold the function input or the address-tied storage of one?
#[allow(clippy::mutable_key_type)]
pub fn holds(fd: &Funcdata, high: HighVariableId) -> bool {
    let isolated = &fd.unlace_prior_names().isolated;
    if isolated.is_empty() {
        return false;
    }
    let Some(h) = fd.high_bank().get(high) else {
        return false;
    };
    (0..h.num_instances())
        .filter_map(|i| fd.vbank().get(h.get_instance(i)))
        .any(|v| {
            (v.is_input() || v.is_addr_tied())
                && isolated.contains(&(v.get_addr().clone(), v.get_size()))
        })
}

/// Fill this pass's hooks ([`crate::passhooks`]).
/// Is `high` an instance a `split` directive keeps out of merges: one of its instances
/// has the storage the directive names and is defined or used at its instruction
/// ([`PriorNames::splits`]). A split is refused the same way an isolated local is.
pub fn split_holds(fd: &Funcdata, high: HighVariableId) -> bool {
    let splits = &fd.unlace_prior_names().splits;
    if splits.is_empty() {
        return false;
    }
    let Some(h) = fd.high_bank().get(high) else {
        return false;
    };
    (0..h.num_instances()).any(|i| {
        let vn = h.get_instance(i);
        fd.vbank().get(vn).is_some_and(|v| {
            !v.is_free()
                && v.is_written()
                && splits.contains(&(v.get_addr().clone(), fd.vn_use_point(vn)))
        })
    })
}

/// The isolated-local hook: an isolated local, or a split instance, is not merged.
fn holds_or_split(fd: &Funcdata, high: HighVariableId) -> bool {
    holds(fd, high) || split_holds(fd, high)
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.isolated_holds = Some(holds_or_split);
}
