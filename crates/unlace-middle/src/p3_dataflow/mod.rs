//! S3 -- Definition web: SSA/heritage + the simplification rule pools.
//!
//! Stage-aligned module group; declared flatly at the crate root via re-export in
//! `lib.rs` so public paths (`unlace_decomp::<module>`) are unchanged.

pub mod builtinframe;
pub mod calloverlap;
pub mod fillrefine;
pub mod heritage;
pub mod loadguardreads;
pub mod programslice;
pub mod revisitrefine;
