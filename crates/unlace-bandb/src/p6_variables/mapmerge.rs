//! The `map <symbol> <symbol>` directive: one printed local merged onto another.
//!
//! The console resolves each name to an instance key, the storage it is printed from
//! and the instruction that defines it, and parks the pair in `PriorNames::maps`. The
//! next decompile finds the high variable that holds each instance again by that key,
//! so the pair survives the rebuild. The merge is forced, as upstream's `map variable`
//! is, but it keeps `Merge::merge`'s intersection check: two variables that are live at
//! the same time stay apart.

use unlace_base::address::Address;

use crate::funcdata::Funcdata;
use crate::merge::Merge;
use crate::stablenames::FuncdataStablenamesExt;

/// Force each mapped pair onto one variable, in the order the directives gave.
pub fn apply(merge: &mut Merge, fd: &mut Funcdata) {
    let pairs: Vec<((Address, Address), (Address, Address))> =
        fd.unlace_prior_names().maps.iter().cloned().collect();
    for (from, to) in pairs {
        let find = |key: &(Address, Address)| {
            fd.high_bank().iter().find_map(|(high, h)| {
                let hit = (0..h.num_instances()).any(|i| {
                    let vn = h.get_instance(i);
                    fd.vbank().get(vn).is_some_and(|v| {
                        !v.is_free()
                            && v.is_written()
                            && v.get_addr() == &key.0
                            && fd.vn_use_point(vn) == key.1
                    })
                });
                hit.then_some(high)
            })
        };
        let (Some(a), Some(b)) = (find(&from), find(&to)) else {
            continue;
        };
        let _ = merge.merge(fd, a, b, false);
    }
}
