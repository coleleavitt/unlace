//! Hex-Rays-style renumbering of synthetic locals (`option renumberlocals`).
//!
//! The naming pass spells an unnamed local `v<N>`. With `renumberlocals on` the
//! printer renumbers those spellings from `v1` in the order the locals are met,
//! so a function's synthetic locals read `v1, v2, ...` with no gaps. A spelling
//! another identifier of the function already holds is skipped. Names that are
//! not of the `v<N>` form (parameters, recovered names, stack names) are left alone.

use std::collections::{BTreeMap, BTreeSet};

use unlace_base::error::UnlaceResult;

use unlace_num::opcodes::OpCode;

use crate::context::HighVariableId;
use crate::funcdata::Funcdata;
use crate::options::on_or_off;

/// Whether `name` is a synthetic local spelling: `v` followed by decimal digits.
pub fn is_synthetic_local_name(name: &str) -> bool {
    name.strip_prefix('v')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// The renumbered spelling of each synthetic name in `names`, numbered in the order
/// names are first met. `reserved` holds identifiers the new spellings must avoid,
/// and `taken` reports identifiers owned outside the function, such as globals.
pub fn renumber_synthetic_locals<'a>(
    names: impl IntoIterator<Item = &'a str>,
    reserved: &BTreeSet<String>,
    taken: &dyn Fn(&str) -> bool,
) -> BTreeMap<String, String> {
    let mut mapping = BTreeMap::new();
    let mut next: u64 = 1;
    for name in names {
        if !is_synthetic_local_name(name) || mapping.contains_key(name) {
            continue;
        }
        let fresh = loop {
            let candidate = format!("v{next}");
            next += 1;
            if !reserved.contains(&candidate) && !taken(&candidate) {
                break candidate;
            }
        };
        mapping.insert(name.to_owned(), fresh);
    }
    mapping
}

/// The one high every `RETURN` of `fd` returns a variable of, when a single high is returned.
pub fn sole_returned_high(fd: &Funcdata) -> Option<HighVariableId> {
    let mut returned: Vec<HighVariableId> = Vec::new();
    for i in 0..fd.bblocks_get_size() {
        for op in fd.bb_ops(fd.bblocks_get_block(i)) {
            let Some(operation) = fd.obank().get(op) else {
                continue;
            };
            if operation.code() != OpCode::CPUI_RETURN || operation.num_input() < 2 {
                continue;
            }
            let high = operation
                .get_in(1)
                .and_then(|vn| fd.vbank().get(vn))
                .and_then(|value| value.get_high());
            if let Some(high) = high.filter(|high| !returned.contains(high)) {
                returned.push(high);
            }
        }
    }
    (returned.len() == 1).then(|| returned[0])
}

/// [`renumber_synthetic_locals`] where the sole returned local, when it is synthetic, is
/// named `result` and the rest are numbered from `v1` without it.
pub fn renumber_with_result<'a, K: Copy + Eq>(
    locals: &[(K, &'a str)],
    sole_returned: Option<K>,
    reserved: &BTreeSet<String>,
    taken: &dyn Fn(&str) -> bool,
) -> BTreeMap<String, String> {
    let mut mapping = BTreeMap::new();
    let result_owner = sole_returned.filter(|sole| {
        locals
            .iter()
            .any(|(high, name)| high == sole && is_synthetic_local_name(name))
    });
    let result_free = !reserved.contains("result") && !taken("result");
    let named = result_owner.filter(|_| result_free);
    if let Some(sole) = named
        && let Some((_, name)) = locals.iter().find(|(high, _)| *high == sole)
    {
        mapping.insert((*name).to_owned(), "result".to_owned());
    }
    let rest = locals
        .iter()
        .filter(|(high, _)| Some(*high) != named)
        .map(|(_, name)| *name);
    mapping.extend(renumber_synthetic_locals(rest, reserved, taken));
    mapping
}

/// Whether `name` is the spelling of an argument register (`a0` through `a7`), the
/// name a register-storage local carries when the prototype has no parameter to hold it.
pub fn is_argument_register_name(name: &str) -> bool {
    name.strip_prefix('a')
        .is_some_and(|digits| matches!(digits, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7"))
}

/// [`renumber_with_result`] plus the argument-register carrier rule: in a function with no
/// parameters, the first local spelled as an argument register is printed `v0`, and the rest
/// are numbered from `v1` as before. `no_params` is true when the prototype declares no
/// parameter names. A carrier is left alone when `v0` is reserved or taken.
pub fn renumber_with_carriers<'a, K: Copy + Eq>(
    locals: &[(K, &'a str)],
    sole_returned: Option<K>,
    no_params: bool,
    reserved: &BTreeSet<String>,
    taken: &dyn Fn(&str) -> bool,
) -> BTreeMap<String, String> {
    let mut mapping = BTreeMap::new();
    let v0_free = !reserved.contains("v0") && !taken("v0");
    let mut v0_used = false;
    let mut rest: Vec<(K, &'a str)> = Vec::new();
    for &(high, name) in locals {
        if no_params && v0_free && !v0_used && is_argument_register_name(name) {
            v0_used = true;
            mapping.insert(name.to_owned(), "v0".to_owned());
        } else {
            rest.push((high, name));
        }
    }
    mapping.extend(renumber_with_result(&rest, sole_returned, reserved, taken));
    mapping
}

/// (unlace) The `renumberlocals on|off` option.
#[derive(Debug, Clone, Copy, Default)]
pub struct OptionRenumberLocals;

impl OptionRenumberLocals {
    /// The option name.
    pub const NAME: &'static str = "renumberlocals";

    /// Parse + validate the `on`/`off` value and return the resolved flag plus the
    /// confirmation message.
    pub fn apply(&self, p1: &str) -> UnlaceResult<(bool, String)> {
        let val = on_or_off(p1)?;
        let prop = if val { "on" } else { "off" };
        Ok((val, format!("Synthetic local renumbering turned {prop}")))
    }
}

/// The registered `renumberlocals` flag, off by default.
#[derive(Clone, Debug, PartialEq)]
pub struct RenumberLocals(pub bool);

impl crate::optionset::UnlaceOption for RenumberLocals {
    const NAME: &'static str = "renumberlocals";
    crate::unlace_option_id!();

    fn unset() -> Self {
        RenumberLocals(false)
    }

    fn shipped() -> Self {
        RenumberLocals(false)
    }

    fn parse(value: &str) -> UnlaceResult<(Self, String)> {
        let (v, msg) = crate::renumberlocals::OptionRenumberLocals.apply(value)?;
        Ok((RenumberLocals(v), msg))
    }
}

#[cfg(test)]
mod tests;
