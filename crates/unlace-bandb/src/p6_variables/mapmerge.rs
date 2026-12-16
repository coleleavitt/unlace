//! The `map <symbol> <symbol>` directive: one printed local merged onto another.
//!
//! The console resolves each name to an instance key, the storage it is printed from
//! and the instruction that defines it, and parks the pair in `PriorNames::maps`. The
//! next decompile finds the high variable that holds each instance again by that key,
//! so the pair survives the rebuild. The merge is forced, as upstream's `map variable`
//! is, but it keeps `Merge::merge`'s intersection check: two variables that are live at
//! the same time stay apart.

use crate::context::HighVariableId;
use crate::funcdata::Funcdata;
use crate::merge::Merge;
use crate::stablenames::{FuncdataStablenamesExt, InstanceKey};

/// Force each mapped pair onto one variable, in the order the directives gave:
/// `map a b` merges `a` onto `b`, so `b` is the variable that stays.
pub fn apply(merge: &mut Merge, fd: &mut Funcdata) {
    let pairs: Vec<(InstanceKey, InstanceKey)> = fd.unlace_prior_names().maps.clone();
    for (from, to) in pairs {
        let (Some(a), Some(b)) = (holding(fd, &from), holding(fd, &to)) else {
            continue;
        };
        let _ = merge.merge(fd, b, a, false);
    }
}

/// The high variable with an instance keyed `key`: a written varnode by its
/// defining instruction, or an input by the function-entry use point the
/// printed key gives a parameter.
fn holding(fd: &Funcdata, key: &InstanceKey) -> Option<HighVariableId> {
    fd.high_bank().iter().find_map(|(high, h)| {
        let hit = (0..h.num_instances()).any(|i| {
            let vn = h.get_instance(i);
            fd.vbank().get(vn).is_some_and(|v| {
                !v.is_free()
                    && crate::stablenames::key_matches(
                        v.is_written() || v.is_input(),
                        v.get_addr(),
                        &fd.vn_use_point(vn),
                        key,
                    )
            })
        });
        hit.then_some(high)
    })
}
