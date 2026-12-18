//! S3 -- Definition web: SSA/heritage + the simplification rule pools.
//!
//! Stage-aligned module group; declared flatly at the crate root via re-export in
//! `lib.rs` so public paths (`unlace_decomp::<module>`) are unchanged.

pub mod addcarrychain;
pub mod addrcompare;
pub mod alloca; // (unlace) a dynamic stack allocation becomes alloca(size)
pub mod arraystride;
pub mod bitfieldarith; // (unlace `bitfieldarith`) pure-arithmetic bitfield get and set
pub mod bitidioms;
pub mod booleanmask;
pub mod boxedcompare;
pub mod cancelbytearithmetic;
pub mod cmpmerge;
pub mod compareform;
pub mod condconst;
pub mod condexe;
#[doc(hidden)]
pub mod constantbytes;
pub mod constspaceload;
pub mod copyrun;
pub mod deadcascade;
pub mod devectorize;
pub mod egraph; // (unlace `egraph`) equality saturation over MBA trees
pub mod flagcompare;
pub mod flattenjns;
pub mod floatidentity;
pub mod floatnegation;
pub mod floatnegpiece;
pub mod floatquiet;
pub mod globalstorekeep;
pub mod haltloopguard;
pub mod indirectanchor; // (unlace) an op inserted after a guard INDIRECT anchors to the op it speaks for
pub mod inputrefinement;
pub mod inputtile;
pub mod intfloatround;
pub mod latecse;
pub mod loopcounterstore;
pub mod maskjoin;
pub mod mba; // (unlace `mba`) linear mixed boolean-arithmetic simplification
pub mod mbaoracle; // (unlace) value fingerprints for the planned simplest-form MBA oracle (#1136)
pub mod memoryguard;
pub mod minmax;
pub mod mulblob; // (unlace) keep a widened multiply operand a value, not an aggregate
pub mod multiregargs;
pub mod nzmknown; // (unlace `nzmknown`) known-bits refinement of the nonzero masks
pub mod octeoneffects;
pub mod opaquearms;
pub mod opaqueimplied;
pub mod ovlesssimplify;
pub mod pairphi; // (unlace `pairlocal`) a 64-bit local held in a register pair joins at its phis
pub mod partialglobalload;
pub mod persistcalls;
pub mod phithread;
pub mod pointeestorekeep;
pub mod prunedssa;
pub mod rangebranch; // (unlace `rangebranch`) range-decided comparisons
pub mod rangefold;
pub mod rangemask; // (unlace `rangemask`) range-redundant masks and extensions
pub mod rangeswitch; // (unlace `rangeswitch`) range-excluded switch cases
pub mod renamereads;
pub mod repstring;
pub mod ruleaction_2;
pub mod ruleaction_7;
pub mod satconvert;
pub mod satmul;
pub mod sccp; // (unlace `sccp`) sparse conditional constant propagation solver
pub mod selectdiv;
pub mod setnz;
pub mod sfofxor;
pub mod simdlane;
pub mod spillstoreguard;
pub mod splitstorekeep;
pub mod stackreadscope;
pub mod storecopyeffects;
pub mod storestring;
pub mod strlenscan;
pub mod tiedstorekeep;
pub mod u2freturn;
pub mod valrange; // (unlace) on-demand value ranges with branch facts
pub mod vecpairstore; // (unlace `vecpairstore`) a 16-byte store of two 8-byte scalars is two stores
pub mod volatileload;
pub mod wideslice;
pub mod wrapsplit;
pub mod x87truncate;
