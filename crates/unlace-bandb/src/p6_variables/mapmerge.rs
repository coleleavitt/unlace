//! The `map <symbol> <symbol>` directive: one printed local merged onto another.
//!
//! The console resolves each name to an instance key, the storage it is printed from
//! and the instruction that defines it, and parks the pair in `PriorNames::maps`. The
//! next decompile finds the high variable that holds each instance again by that key,
//! so the pair survives the rebuild. The merge is forced, as upstream's `map variable`
//! is, but it keeps `Merge::merge`'s intersection check: two variables that are live at
//! the same time stay apart.

use crate::funcdata::Funcdata;
use crate::merge::Merge;
use crate::stablenames::{FuncdataStablenamesExt, InstanceKey, high_holding};

/// Force each mapped pair onto one variable, in the order the directives gave.
pub fn apply(merge: &mut Merge, fd: &mut Funcdata) {
    let pairs: Vec<(InstanceKey, InstanceKey)> =
        fd.unlace_prior_names().maps.iter().cloned().collect();
    for (from, to) in pairs {
        let (Some(a), Some(b)) = (high_holding(fd, &from), high_holding(fd, &to)) else {
            continue;
        };
        let _ = merge.merge(fd, a, b, false);
    }
}
