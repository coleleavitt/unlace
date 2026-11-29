//! S6 -- Variable & storage model: HighVariables, merge, stack layout.
//!
//! Stage-aligned module group; declared flatly at the crate root via re-export in
//! `lib.rs` so public paths (`unlace_decomp::<module>`) are unchanged.

pub mod calleesaved;
pub mod coalescecap;
pub mod callargalias;
pub mod merge;
pub mod phiarm;
pub mod registerpairs; // (unlace `registerpairs`) merge the two halves of a register pair into one value
pub mod straightenpairs; // (unlace `straightenpairs`) two aligned 4-byte stack scalars join into one 8-byte hint
pub mod typemerge;
pub mod varmap;
