//! (unlace `noreturnfeedback`, default off) The no-return verdicts a library
//! name brings, fed back into the propagation.
//!
//! `noreturn_propagate` runs beside the naming consumers of the same Listing
//! (`syscallwrappers`, `flirt`, `fid`), and a name they give only flags its
//! function no-return at the commit's rename arm, after the propagation has
//! closed. On a stripped static glibc image `syscallwrappers` names `_exit`
//! there, and `__run_exit_handlers`, which ends in `call _exit`, stayed
//! returning although the propagation concludes it once `_exit` is terminal.
//!
//! IDA re-plans every caller of a function the moment it is marked no-return
//! (`reanalyze_callers`). Here the consumer run keeps its Listing when some
//! consumer named an unflagged function with a no-return name ([`pending`]);
//! after the commit, [`Pending::conclude`] seeds the propagation with every
//! function the commit flagged, so only names the rename arm accepted count,
//! and returns what it concludes beyond them. One run closes the loop: the
//! propagation is its own fixpoint, and the naming consumers read bytes and
//! call edges, never the no-return set.

use std::collections::BTreeSet;

use unlace_decomp::architecture::Architecture;

use crate::listing::Listing;
use crate::pass::{AnalysisCtx, AnalysisOutput, NoReturnFact};

/// A Listing kept past the commit, with the functions its consumers concluded.
pub struct Pending {
    listing: Listing,
    concluded: BTreeSet<u64>,
}

/// Keep `listing` when a consumer gave one of its functions that nothing
/// concluded a name on the no-return list.
pub fn pending(listing: Listing, outs: &[(&'static str, AnalysisOutput)]) -> Option<Pending> {
    let concluded: BTreeSet<u64> = outs
        .iter()
        .flat_map(|(_, out)| out.noreturn.iter().map(|fact| fact.addr))
        .collect();
    let named = outs.iter().flat_map(|(_, out)| &out.fid_names).any(|m| {
        !concluded.contains(&m.addr)
            && listing
                .function_at(m.addr)
                .is_some_and(|f| !f.has_no_return)
            && crate::loader::noreturn::listed_noreturn(&m.name)
    });
    named.then_some(Pending { listing, concluded })
}

impl Pending {
    /// The functions the propagation concludes no-return once every Listing
    /// function `flagged` answers for is terminal, less those already flagged.
    pub fn conclude(
        &self,
        bytes: &[u8],
        arch: &Architecture,
        flagged: &dyn Fn(u64) -> bool,
    ) -> Vec<NoReturnFact> {
        let Some(terminal) = self.terminals(flagged) else {
            return Vec::new();
        };
        let Ok(file) = crate::loadimage_object::parse_object(bytes) else {
            return Vec::new();
        };
        let ctx = AnalysisCtx {
            file: &file,
            bytes,
            image: None,
            arch,
            listing: Some(&self.listing),
            image_path: None,
        };
        super::propagate_from(&ctx, &self.listing, &terminal)
            .into_iter()
            .filter(|fact| !terminal.contains(&fact.addr))
            .collect()
    }

    /// The Listing functions `flagged` answers for, or `None` when each of them
    /// was already terminal to the consumers' propagation.
    fn terminals(&self, flagged: &dyn Fn(u64) -> bool) -> Option<BTreeSet<u64>> {
        let terminal: BTreeSet<u64> = self
            .listing
            .functions()
            .map(|(&entry, _)| entry)
            .filter(|&entry| flagged(entry))
            .collect();
        let known = |entry: &u64| {
            self.concluded.contains(entry)
                || self
                    .listing
                    .function_at(*entry)
                    .is_some_and(|f| f.has_no_return)
        };
        (!terminal.iter().all(known)).then_some(terminal)
    }
}

#[cfg(test)]
mod tests;
