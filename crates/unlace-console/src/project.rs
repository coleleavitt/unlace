//! Shared **whole-binary decompile core**: the decompile loop
//! ([`decompile_targets`] / [`decompile_pulled`] / [`FuncResult`] /
//! [`render_c`]) and the artifact builders (`<name>.c` / `<name>.h` /
//! `<name>.asm` / `README.md`) the in-browser export uses.
//!
//! Targets can be pulled one at a time ([`decompile_pulled`]), steered by
//! [`FuncResult::callee_hints`], with the README rendered from a snapshot
//! ([`ReadmeFacts`] / [`render_readme`] / [`render_readme_streaming`]) rather
//! than from the program, and the disassembly driven in bounded steps
//! ([`crate::project_stream`]).
//!
//! Used by both the `unlace` CLI (`unlace-cli`'s `decompile-all` and
//! `decompile-graph` surfaces) and the `unlace_wasm` in-browser front-end —
//! moved here from `unlace-cli` so a `wasm32-wasip1` build can reach it without
//! `unlace-cli`'s subprocess machinery.  The callers keep their own argument
//! parsing / program loading (`load_program` / `resolve_targets` stay in
//! `unlace-cli`); everything here operates on an already-loaded
//! [`ConsoleProgram`] and the resolved [`FunctionEntry`] target list.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use unlace_base::address::Address;
use unlace_decomp::decompile_drive::{
    GlobalInfo, LineMapping, TypeInfo, VarInfo, extract_type_definitions, extract_variables,
    print_c, print_c_prototype, print_c_with_provenance, print_c_with_srcmap,
};
use unlace_decomp::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;
// `ConsoleProgram::sections` documents its `flags` word as exactly the
// `unlace_sleigh::loadimage::section_flags` constant set (UNALLOC=1, NOLOAD=2,
// CODE=4, DATA=8, READONLY=16).  unlace-console depends on unlace-sleigh, so the
// real constants are used directly here (unlace-cli, which deliberately does not
// depend on unlace-sleigh, used to mirror the stable, upstream-fixed CODE bit).
use unlace_sleigh::loadimage::section_flags;

use crate::engine::{ConsoleProgram, EntryProvenance, FunctionEntry, ObjectLocation};
pub use crate::stringoverlaps::GlobalAliasNames;
use unlace_decomp::printc::ArchPrintExt;

/// `dat_` blocks larger than this are truncated in the `.asm` data tail (the
/// printer's `dat_<hex>` names carry no size; the label only marks the start).
const DAT_SIZE_CAP: u64 = 32;

pub const DEFAULT_FN_BUDGET_SECONDS: u64 = 120;
pub const FAST_WHOLE_BINARY_FN_BUDGET_SECONDS: u64 = 10;

pub fn default_fn_budget_seconds(mode: &str, whole_binary: bool) -> u64 {
    if mode == "fast" && whole_binary {
        FAST_WHOLE_BINARY_FN_BUDGET_SECONDS
    } else {
        DEFAULT_FN_BUDGET_SECONDS
    }
}

/// One decompiled function's result (success carries `code`; failure carries
/// `error`).
#[derive(Clone)]
pub struct FuncResult {
    pub stack_objects: Vec<unlace_decomp::stackobjectinfo::StackObjectInfo>,
    pub name: String,
    /// User-facing address, in the target's address units for a raw image.
    pub address: u64,
    /// Engine address, always stored as a byte offset.
    pub byte_address: u64,
    /// The entry's byte extent, carried through from
    /// [`FunctionEntry::size`](crate::engine::FunctionEntry::size) so this
    /// surface and the `functions` inventory report ONE number with one meaning.
    ///
    /// An inventory fact, not a decompile result: it is reported even when the
    /// function errored, and it does NOT come from the recovered
    /// `Funcdata::get_size()`, which is the caller's requested flow bound and so
    /// is `0` on every whole-binary run (the bound is always "unbounded").
    pub size: i64,
    pub code: Option<String>,
    pub error: Option<String>,
    /// The `.h` prototype line (`<ret> <name>(<params>);`), captured only when
    /// the caller asked for it (`want_proto`): the WASM export's header, and
    /// `decompile-graph`'s per-function row.  Always `None` on the
    /// `decompile-all` path, which does not serialize prototypes.
    pub proto: Option<String>,
    /// Actual C identifier used by project definitions and prototypes. Selection
    /// names and aliases retain their inventory meaning, including in streams.
    pub emitted_c_name: Option<String>,
    /// Complete declarations for named callees, retained when bodies stream out.
    pub call_declarations: Vec<String>,
    /// Private project/worker contracts for live callwide proofs.
    pub callwide_prototypes: Vec<unlace_decomp::callwide::ExportPrototype>,
    pub variables: Vec<VarInfo>,
    /// (unlace `structdefs`) The composite/enum/typedef definitions this
    /// function's C names, in definition-before-use order. Empty unless the
    /// option is on — the same decision that prints them above the body.
    pub types: Vec<TypeInfo>,
    /// (unlace `globalref`) The globals the C names by address (`&dat_2b080`),
    /// with the declaration the project header gives each. Never serialized
    /// into `decompile-all --json`; the WASM export's header declares them.
    pub globals: Vec<GlobalInfo>,
    /// (unlace `calltargettype`) The calls through fields of synthesized records,
    /// which the project header declares where they all agree.
    pub field_calls: Vec<unlace_decomp::calltargettype::FieldDecl>,
    pub line_mappings: Vec<LineMapping>,
    /// (unlace, issue #197) Every OTHER name this entry carries — a generic
    /// `sub_<addr>` placeholder, an ELF weak/strong twin, a PE
    /// decorated/undecorated pair.  Carried through from
    /// [`crate::engine::FunctionEntry`] so collapsing the enumeration to one
    /// record per entry loses no name; empty for a target the caller named
    /// itself (`--addr` on an address the enumeration does not know).
    pub aliases: Vec<String>,
    /// Original object-file coordinate for a relocatable definition.
    pub object_location: Option<ObjectLocation>,
    /// (unlace) Byte addresses this function reaches: the entry address
    /// of every direct `CALL`, plus every constant that names a known function
    /// entry living in code (the address-taken case — `_start` hands `main` to
    /// `__libc_start_main` as a pointer).  Thumb-bit normalized, sorted,
    /// deduped, and never containing this function's own entry.
    ///
    /// A SCHEDULING HINT for streaming exports, which decompile a function's
    /// callees before unrelated functions so the output fills in
    /// entry-point-first.  It is NOT the CLI's call-edge model (`CallGraph` in
    /// unlace-cli, which answers reference questions from the xref index over the
    /// whole image) and is never serialized into any exported document.  Empty on
    /// every error record, and on every run that did not ask for it
    /// ([`DecompileOptions::want_callee_hints`]).
    pub callee_hints: Vec<u64>,
    /// (unlace `structsynth`) What this decompile asked the synthesized-structure
    /// ledger, recorded only by a `--jobs` worker whose architecture carries the
    /// shard hook, so the parent can name every `struct_N` as the serial run
    /// does. `None` everywhere else.
    pub synth: Option<unlace_decomp::structsynth::shard::FunctionRecord>,
    /// Internal facts from this render, reconciled only by buffered drivers.
    pub pointerargs: Option<unlace_decomp::pointerargs::Record>,
    /// The analysis warnings `code` carries as comments, each at the address
    /// the engine recorded it at (in the target's address units). Empty on
    /// every error record.
    pub warnings: Vec<unlace_decomp::functionwarnings::Warning>,
    /// The token source map, captured only when the caller asked for it
    /// ([`DecompileOptions::want_tokens`]).
    pub detail: Option<Box<crate::inspect::FuncDetail>>,
}

impl FuncResult {
    /// (unlace outlang) How many jumps this body takes that the Rust back-end had
    /// no form for, each rendered as a diverging `panic!` whose path is not a
    /// translation of the binary.
    ///
    /// Derived from the rendered text rather than carried as a counter, because
    /// the text is the one thing every surface holds: the forked `decomp_dbg`
    /// transcript, the in-process record, a `--jobs` worker's framed result and
    /// the WASM document all round-trip `code` and none of them round-trip
    /// engine state. Zero for C output, which spells the jump as a real `goto`.
    pub fn unstructured_gotos(&self) -> usize {
        self.code
            .as_deref()
            .map_or(0, unlace_decomp::langrust::count_unstructured_gotos)
    }

    /// The address of the global data token `index` of the token map names: a
    /// named global symbol ([`crate::inspect::FuncDetail::token_globals`]),
    /// else a global the decompiler names by its address ([`Self::globals`])
    /// that a variable token with no row spells.
    pub fn token_global(&self, index: usize) -> Option<u64> {
        let detail = self.detail.as_deref()?;
        let token = detail.tokens.get(index)?;
        let named = detail
            .token_globals
            .get(index)
            .copied()
            .flatten()
            .and_then(|g| detail.globals.get(g))
            .map(|g| g.address);
        named.or_else(|| {
            let plain = token.kind == unlace_decomp::prettyprint::TokenKind::Variable
                && token.var.is_none();
            self.globals
                .iter()
                .find(|g| plain && g.name == token.text)
                .map(|g| g.address)
        })
    }
}

/// Reconcile calls only after the buffered driver's accepted results are final.
/// Workers carry facts without applying them to an incomplete shard. Calls are
/// consumed, so a second reconciliation changes nothing. A recorded site that
/// no longer matches the text leaves only that argument uncast; every
/// successful result still supplies the declarations it printed.
pub fn reconcile_pointer_arguments(results: &mut [FuncResult]) {
    use unlace_decomp::pointerargs;
    if !results
        .iter()
        .any(|r| r.pointerargs.as_ref().is_some_and(|r| !r.calls.is_empty()))
    {
        return;
    }
    let definitions = pointerargs::definitions(
        results
            .iter()
            .filter(|r| r.error.is_none() && r.code.is_some())
            .filter_map(|r| r.pointerargs.as_ref()),
    );
    for result in results.iter_mut() {
        let Some(record) = &mut result.pointerargs else {
            continue;
        };
        let edits = pointerargs::insertions(record, &definitions);
        record.calls.clear();
        let Some(original) = result.code.as_deref().filter(|_| result.error.is_none()) else {
            continue;
        };
        if edits.is_empty() {
            continue;
        }
        if let Some(detail) = result.detail.as_mut() {
            detail.cast_tree_arguments(original, &edits);
        }
        let applied = pointerargs::apply(original, &edits);
        if applied.code != original
            && let Some(detail) = result.detail.as_mut().filter(|d| d.tokens_error.is_none())
        {
            let mut skipped: Vec<_> = applied.skipped.iter().map(|(edit, _)| edit).collect();
            let mut inserted = edits.clone();
            inserted.retain(|edit| match skipped.iter().position(|left| *left == edit) {
                Some(at) => {
                    skipped.swap_remove(at);
                    false
                }
                None => true,
            });
            detail.insert_casts(original, &inserted, &applied.code);
        }
        result.code = Some(applied.code);
    }
}

/// The run-level verdict of a non-empty decompile batch.
///
/// Per-function failures stay isolated records while at least one body was
/// produced. A selected batch that produced no body at all is different: there
/// is no decompilation for the caller to consume, so every CLI whole-binary
/// surface reports one run-level error after preserving its records/artifacts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchOutcome {
    selected: usize,
    bodies: usize,
}

impl BatchOutcome {
    pub fn of(results: &[FuncResult]) -> Self {
        Self::new(
            results.len(),
            results.iter().filter(|r| r.code.is_some()).count(),
        )
    }

    pub fn new(selected: usize, bodies: usize) -> Self {
        debug_assert!(bodies <= selected);
        Self { selected, bodies }
    }

    pub fn all_failed_error(self, binary: &str) -> Option<String> {
        (self.selected > 0 && self.bodies == 0).then(|| {
            let function = if self.selected == 1 {
                "function"
            } else {
                "functions"
            };
            let record = if self.selected == 1 {
                "record"
            } else {
                "records"
            };
            format!(
                "decompilation produced zero function bodies for {} selected {function} in \
                 {binary}; see the per-function error {record}",
                self.selected
            )
        })
    }
}

/// What a decompile batch captures beyond the C itself.
///
/// `single_target` is an explicit input rather than a count: it gates the
/// `--assert` plane's unqualified directives (a directive that names no function
/// binds to "the function under decompile", which is only unambiguous when the
/// run selected exactly one), and a pull-based batch does not know its own
/// length up front.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecompileOptions {
    pub no_vars: bool,
    pub want_proto: bool,
    pub want_provenance: bool,
    /// Collect [`FuncResult::callee_hints`] — a streaming scheduler's frontier.
    pub want_callee_hints: bool,
    /// (unlace `structdefs`) This caller renders a header that already defines
    /// every type the bodies name, so the bodies must not repeat them: the
    /// WASM export, whose `.h` block
    /// comes from the same factory through the same `render_type_definitions`.
    /// Only a surface that emits such a header sets it — a document of bare
    /// per-function C (`decompile-all`, `decompile-graph`) has nowhere else to
    /// carry a definition, so it keeps the preamble.
    pub header_carries_types: bool,
    /// (unlace `protoorder`) State this target's recovered prototype for the
    /// callers decompiled after it; the driver clears it inside a call-graph
    /// cycle.
    pub park_recovered_proto: bool,
    pub single_target: bool,
    /// Capture the token source map ([`FuncResult::detail`]); implies the
    /// provenance render.
    pub want_tokens: bool,
    /// Fill each variable's [`VarInfo::storage`]; implies the provenance
    /// render, whose references bind a row to its Varnodes.
    pub want_storage: bool,
    /// Record [`FuncResult::pointerargs`] for a buffered driver. A batch that
    /// returns its results ([`decompile_targets_with`]) reconciles them itself;
    /// a pulled caller owns that step.
    pub want_pointer_arguments: bool,
    /// Export the C syntax tree of the printed text ([`FuncDetail::ctree`] in
    /// [`FuncResult::detail`]); implies the provenance render.
    ///
    /// [`FuncDetail::ctree`]: crate::inspect::FuncDetail::ctree
    pub want_ctree: bool,
}

/// Decompile each `(name, entry)` target in turn against the already-loaded
/// program, returning one [`FuncResult`] per target (success or per-function
/// `error` — a bad function never aborts the batch).  `want_proto`
/// additionally captures the function's prototype line
/// ([`print_c_prototype`]) inside the same panic guard as the C render — for
/// the WASM export's `.h` and for `decompile-graph`'s rows.
/// `want_provenance` runs the markup emitter after the plain render and
/// resolves its token references against the IR.
///
/// The eager form of [`decompile_pulled`], with `single_target` derived from the
/// target count.
pub fn decompile_targets(
    prog: &mut ConsoleProgram,
    targets: Vec<FunctionEntry>,
    no_vars: bool,
    want_proto: bool,
    want_provenance: bool,
) -> Vec<FuncResult> {
    let opts = DecompileOptions {
        no_vars,
        want_proto,
        want_provenance,
        want_callee_hints: false,
        header_carries_types: false,
        park_recovered_proto: false,
        single_target: targets.len() == 1,
        want_tokens: false,
        want_storage: false,
        want_pointer_arguments: false,
        want_ctree: false,
    };
    decompile_batch(prog, targets, &opts, &mut |_| {})
}

/// [`decompile_targets`] with every option explicit: the same batch, including
/// the synthesized-structure convergence sweep, so one target decompiled here
/// prints exactly what it prints in a whole-program batch of one.
pub fn decompile_targets_with(
    prog: &mut ConsoleProgram,
    targets: Vec<FunctionEntry>,
    opts: &DecompileOptions,
) -> Vec<FuncResult> {
    decompile_batch(prog, targets, opts, &mut |_| {})
}

/// The project-export form of [`decompile_targets`]: prototypes for the `.h`,
/// and no type-definition preamble in the bodies
/// ([`DecompileOptions::header_carries_types`]) because that same `.h` defines
/// every type they name.
///
/// Its own function so the decision lives with the surface that renders the
/// header, not with a flag that happens to travel with it.
pub fn decompile_export_targets(
    prog: &mut ConsoleProgram,
    targets: Vec<FunctionEntry>,
) -> Vec<FuncResult> {
    decompile_export_targets_watched(prog, targets, &mut |_| {})
}

/// [`decompile_export_targets`], handing `landed` each target's first result as
/// it finishes — before a convergence sweep may decide it again.
pub fn decompile_export_targets_watched(
    prog: &mut ConsoleProgram,
    targets: Vec<FunctionEntry>,
    landed: &mut dyn FnMut(&FuncResult),
) -> Vec<FuncResult> {
    let opts = export_options(targets.len() == 1);
    decompile_batch(prog, targets, &opts, landed)
}

/// The options [`decompile_export_targets`] runs with, for a driver that owns
/// the loop itself (the callee-first order) and still wants the export's answer.
pub fn export_options(single_target: bool) -> DecompileOptions {
    DecompileOptions {
        no_vars: false,
        want_proto: true,
        want_provenance: false,
        want_callee_hints: false,
        header_carries_types: true,
        park_recovered_proto: false,
        single_target,
        want_tokens: false,
        want_storage: false,
        want_pointer_arguments: true,
        want_ctree: false,
    }
}

fn decompile_batch(
    prog: &mut ConsoleProgram,
    targets: Vec<FunctionEntry>,
    opts: &DecompileOptions,
    landed: &mut dyn FnMut(&FuncResult),
) -> Vec<FuncResult> {
    let mut out = Vec::with_capacity(targets.len());
    // Only the surfaces that can decide a function again pay for the replay list.
    let storetype = prog
        .arch()
        .unlace_options
        .get::<unlace_decomp::storetype::StoreTypeMode>();
    let replay = if prog
        .arch()
        .unlace_options
        .get::<unlace_decomp::structsynth::StructSynthMode>()
        .fires()
        || prog
            .arch()
            .unlace_options
            .get::<unlace_decomp::elemptr::ElemPtr>()
            .0
        || storetype != unlace_decomp::storetype::StoreTypeMode::Off
    {
        targets.clone()
    } else {
        Vec::new()
    };
    unlace_decomp::elemptr::start(prog.arch_mut(), targets.len() <= 1);
    prog.arch_mut()
        .unlace_tables
        .get_mut::<unlace_decomp::storetype::Ledger>()
        .start(if targets.len() <= 1 {
            unlace_decomp::storetype::StoreTypeMode::Off
        } else {
            storetype
        });
    let mut pending = targets.into_iter();
    decompile_pulled(prog, opts, &mut || pending.next(), &mut |r| {
        landed(&r);
        out.push(r);
    });
    converge_synthesized_structs(prog, opts, &replay, &mut out, &mut |_| {});
    converge_element_globals(prog, opts, &replay, &mut out);
    converge_store_types(prog, opts, &replay, &mut out);
    unlace_decomp::elemptr::stop(prog.arch_mut());
    prog.arch_mut()
        .unlace_tables
        .get_mut::<unlace_decomp::storetype::Ledger>()
        .stop();
    if opts.want_pointer_arguments {
        reconcile_pointer_arguments(&mut out);
    }
    out
}

/// (unlace `elemptr`) Decide again the functions that typed a global some other
/// function of the batch disagrees about, with that global blocked for them: a
/// global is an array of `T` only where every function that says something
/// about it agrees. Two rounds at most: a redo that blocks a global can only
/// withdraw a type, so a second round is needed only where one function typed
/// two globals and the first redo moved the other. A redo that fails keeps the
/// first body.
pub fn converge_element_globals(
    prog: &mut ConsoleProgram,
    opts: &DecompileOptions,
    targets: &[FunctionEntry],
    out: &mut [FuncResult],
) {
    for _ in 0..2 {
        let redo = unlace_decomp::elemptr::disagreements(prog.arch_mut());
        if redo.is_empty() {
            return;
        }
        for (i, t) in targets.iter().enumerate() {
            if i >= out.len() || !redo.contains(&t.addr.get_offset()) {
                continue;
            }
            let again = decompile_entry(prog, t.clone(), opts);
            if redo_replaces(&out[i], &again) {
                out[i] = again;
            }
        }
    }
}

/// (unlace `storetype`) Type the globals every store of the batch agrees about
/// and decide again the functions that refer to them. Two rounds: a global
/// typed in the first can make a value stored from it typed in the second
/// (`gBS` first, then a protocol pointer read through it).
pub fn converge_store_types(
    prog: &mut ConsoleProgram,
    opts: &DecompileOptions,
    targets: &[FunctionEntry],
    out: &mut [FuncResult],
) {
    let mode = prog
        .arch()
        .unlace_options
        .get::<unlace_decomp::storetype::StoreTypeMode>();
    for _ in 0..2 {
        let decided = prog
            .arch_mut()
            .unlace_tables
            .get_mut::<unlace_decomp::storetype::Ledger>()
            .decide(mode);
        let typed: Vec<u64> = decided
            .into_iter()
            .filter(|(addr, ty)| commit_store_type(prog, *addr, ty))
            .map(|(a, _)| a)
            .collect();
        if typed.is_empty() {
            return;
        }
        let redo = prog
            .arch()
            .unlace_tables
            .get::<unlace_decomp::storetype::Ledger>()
            .readers(&typed);
        for (i, t) in targets.iter().enumerate() {
            if i >= out.len() || !redo.contains(&t.addr.get_offset()) {
                continue;
            }
            let again = decompile_entry(prog, t.clone(), opts);
            if redo_replaces(&out[i], &again) {
                out[i] = again;
            }
        }
    }
}

/// Type the global at `vma` as `ty`, keeping a real name and giving an EFI
/// service-table pointer its EDK2 name; false when a typelocked symbol already
/// holds the address.
pub fn commit_store_type(
    prog: &mut ConsoleProgram,
    vma: u64,
    ty: &std::rc::Rc<unlace_decomp::dtype::Datatype>,
) -> bool {
    use unlace_decomp::varnode::varnode_flags;
    let Some(space) = prog.arch().manage().get_default_code_space().cloned() else {
        return false;
    };
    let addr = unlace_base::address::Address::new(space, vma);
    let invalid = unlace_base::address::Address::new_invalid();
    let arch = prog.arch();
    let Some(global) = arch.symboltab.get_global_scope() else {
        return false;
    };
    let existing = arch
        .symboltab
        .find_container(global, &addr, ty.get_size(), &invalid)
        .map(|e| {
            let entry = arch.symboltab.entry(global, e);
            let sym = arch.symboltab.symbol(entry.symbol);
            (
                entry.get_addr().get_offset() == vma,
                sym.get_name().to_string(),
                sym.is_type_locked(),
                sym.is_name_locked(),
            )
        });
    let name = match &existing {
        Some((_, _, true, _)) | Some((false, ..)) => return false,
        Some((true, name, false, true)) => name.clone(),
        _ => unlace_decomp::storetype::efi_global_name(ty)
            .map(str::to_string)
            .unwrap_or_else(|| format!("dat_{vma:x}")),
    };
    let arch = prog.arch_mut();
    let Ok((sym, _)) =
        arch.symboltab
            .upsert_data_mapped(global, &name, std::rc::Rc::clone(ty), &addr, &invalid)
    else {
        return false;
    };
    arch.symboltab
        .set_attribute(sym, varnode_flags::typelock | varnode_flags::namelock);
    true
}

/// (unlace `structsynth`) Decide again the functions that named a synthesized
/// structure a later, larger one has taken over.
///
/// `structsynth` mints a `struct_N` from one function's evidence, and a function
/// decompiled later can measure MORE of the same record. The earlier name cannot
/// be widened -- the type factory refuses a second definition of a held name --
/// so the larger layout is minted beside it and the earlier one is superseded.
/// A whole-program batch would then print two names for one record, the smaller
/// one only because it was decided first.
///
/// This runs once, after the batch, over exactly the results that name a
/// superseded structure, and the ledger lookup now answers each with the
/// survivor where the survivor is in its reach. It is one sweep, not a fixed
/// point. The growth bounds are not transitive, so a survivor can be out of
/// reach, and that function keeps the superseded structure it was given, which
/// still answers for it: its record ends with two names. The sweep mints no new
/// name as long as a function measures the same layout as it did the first
/// time, because the structure it was given first still answers for it.
///
/// A redo that fails where the first pass succeeded -- a watchdog budget spent
/// the second time round -- keeps the first body. `starting` is told the index
/// of each redo before it runs.
///
/// A batch that synthesized nothing pays one ledger probe for the whole run.
pub fn converge_synthesized_structs(
    prog: &mut ConsoleProgram,
    opts: &DecompileOptions,
    targets: &[FunctionEntry],
    out: &mut [FuncResult],
    starting: &mut dyn FnMut(usize),
) {
    let stale = superseded_struct_names(prog);
    if stale.is_empty() {
        return;
    }
    let redo: Vec<usize> = out
        .iter()
        .enumerate()
        .filter(|(i, r)| *i < targets.len() && names_any_type(r, &stale))
        .map(|(i, _)| i)
        .collect();
    for i in redo {
        starting(i);
        let again = decompile_entry(prog, targets[i].clone(), opts);
        if redo_replaces(&out[i], &again) {
            out[i] = again;
        }
    }
}

/// (unlace `structsynth`) The synthesized structures a later, larger one has
/// superseded so far in this run: what the convergence sweep looks for. Empty
/// when `structsynth` is off.
pub fn superseded_struct_names(prog: &ConsoleProgram) -> Vec<String> {
    if !prog
        .arch()
        .unlace_options
        .get::<unlace_decomp::structsynth::StructSynthMode>()
        .fires()
    {
        return Vec::new();
    }
    unlace_decomp::structsynth::ledger::superseded_names(prog.arch().types())
}

/// Does the sweep's second decompile replace the first one?
pub fn redo_replaces(first: &FuncResult, again: &FuncResult) -> bool {
    again.error.is_none() || first.error.is_some()
}

/// Does this result spell any of `names` as a type name?
///
/// The C text, the `.h` prototype line and the exported variable rows are every
/// surface a type name reaches. The match is on whole identifiers, so `struct_1`
/// does not answer for `struct_10`.
pub fn names_any_type(r: &FuncResult, names: &[String]) -> bool {
    let hit = |hay: &str| names.iter().any(|n| contains_identifier(hay, n));
    r.code.as_deref().is_some_and(hit)
        || r.proto.as_deref().is_some_and(hit)
        || r.call_declarations
            .iter()
            .any(|declaration| hit(declaration))
        || r.variables.iter().any(|v| hit(&v.type_name))
        || r.types.iter().any(|t| hit(&t.name))
        || r.globals.iter().any(|g| hit(&g.declaration))
}

/// Is `needle` in `hay` as a whole C identifier?
fn contains_identifier(hay: &str, needle: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut from = 0;
    while let Some(rel) = hay[from..].find(needle) {
        let at = from + rel;
        let end = at + needle.len();
        let before_ok = hay[..at].chars().next_back().is_none_or(|c| !word(c));
        let after_ok = hay[end..].chars().next().is_none_or(|c| !word(c));
        if before_ok && after_ok {
            return true;
        }
        from = at + 1;
    }
    false
}

/// One target's decompile, for a caller holding a single [`FunctionEntry`].
pub fn decompile_entry(
    prog: &mut ConsoleProgram,
    target: FunctionEntry,
    opts: &DecompileOptions,
) -> FuncResult {
    let mut pending = Some(target);
    let mut out = None;
    decompile_pulled(prog, opts, &mut || pending.take(), &mut |r| out = Some(r));
    out.expect("decompile_pulled emits exactly one result per target")
}

/// The pull/push form of [`decompile_targets`]: take targets from `next` until
/// it returns `None`, handing each finished [`FuncResult`] to `sink` before the
/// next target is decompiled.
///
/// Exactly one result per target, in the order `next` produced them — the
/// streaming project export consumes results as they land instead of waiting for
/// the whole batch, and feeds `next` from a scheduler that the results
/// themselves steer ([`FuncResult::callee_hints`]).
///
/// The callee-hint context (the program's function-entry set and its code
/// ranges) is built once per call, on the first target, and only when
/// `opts.want_callee_hints` is set.
pub fn decompile_pulled(
    prog: &mut ConsoleProgram,
    opts: &DecompileOptions,
    next: &mut dyn FnMut() -> Option<FunctionEntry>,
    sink: &mut dyn FnMut(FuncResult),
) {
    crate::callwide::prepare(prog);
    let DecompileOptions {
        no_vars,
        want_proto,
        want_provenance,
        header_carries_types,
        single_target,
        want_tokens,
        want_storage,
        want_pointer_arguments,
        want_ctree,
        ..
    } = *opts;
    let want_provenance = want_provenance || want_storage;
    prog.arch_mut().unlace_float_scan_batch = !single_target;
    // (unlace `structdefs`) A project export's bodies do NOT carry the
    // type-definition preamble: they `#include` the generated header, and
    // `build_header` renders every one of those definitions into it from the
    // same factory through the same `render_type_definitions`. Printing them
    // again above each body would redefine them. Only a caller that renders
    // such a header says so ([`DecompileOptions::header_carries_types`]);
    // every other batch keeps the preamble, because its document has nothing
    // else that carries a definition. Restored on the way out so one program
    // can drive both surfaces.
    let previous_header = prog.arch().print().options.header_carries_types;
    prog.arch_mut().print_mut().options.header_carries_types = header_carries_types;
    let preamble = prog.arch().print().options.struct_defs();
    if header_carries_types && preamble {
        prog.arch_mut().print_mut().options.set_struct_defs(false);
    }
    let mut hints: Option<CalleeHintContext> = None;
    while let Some(FunctionEntry {
        name,
        addr: entry,
        aliases,
        size,
        object_location,
        provenance,
        ..
    }) = next()
    {
        if opts.want_callee_hints && hints.is_none() {
            hints = Some(CalleeHintContext::new(prog));
        }
        let byte_address = entry.get_offset();
        let address = prog.output_code_offset(byte_address);
        if !prog.is_body_entry(byte_address) {
            let error = crate::engine::EntryLookupError::BodylessImport {
                selector: name.clone(),
                name: name.clone(),
                address: byte_address,
            }
            .to_string();
            sink(FuncResult {
                code: None,
                name,
                address,
                byte_address,
                size: size as i64,
                error: Some(error),
                proto: None,
                emitted_c_name: None,
                call_declarations: Vec::new(),
                callwide_prototypes: Vec::new(),
                variables: Vec::new(),
                types: Vec::new(),
                stack_objects: Vec::new(),
                globals: Vec::new(),
                field_calls: Vec::new(),
                line_mappings: Vec::new(),
                aliases,
                object_location,
                callee_hints: Vec::new(),
                synth: None,
                pointerargs: None,
                warnings: Vec::new(),
                detail: None,
            });
            continue;
        }
        // (unlace) An entry with no mapped bytes is an EXTERNAL, not a decompile
        // failure: a relocatable object's undefined symbols carry an address
        // only so a call to one renders by name, and the
        // definition lives in another module. The whole-binary surfaces never
        // reach one (`function_entries_executable` drops them), but selecting one
        // by name or address — clicking its row in the browser inventory — used to
        // run the lifter against unmapped memory and report the resulting
        // "Unable to load 512 bytes at ..." as if the function had failed to
        // decompile. Say what it actually is instead. See
        // `ConsoleProgram::entry_bytes_mapped`.
        if !prog.entry_bytes_mapped(&entry) && provenance == EntryProvenance::UndefinedExternal {
            sink(FuncResult {
                code: Some(format!(
                    "// {}: external symbol -- no code at this address in this module\n",
                    comment_text(&name)
                )),
                name,
                address,
                byte_address,
                size: size as i64,
                error: None,
                proto: None,
                emitted_c_name: None,
                call_declarations: Vec::new(),
                callwide_prototypes: Vec::new(),
                variables: Vec::new(),
                types: Vec::new(),
                stack_objects: Vec::new(),
                globals: Vec::new(),
                field_calls: Vec::new(),
                line_mappings: Vec::new(),
                aliases,
                object_location,
                callee_hints: Vec::new(),
                synth: None,
                pointerargs: None,
                warnings: Vec::new(),
                detail: None,
            });
            continue;
        }
        if !prog.entry_bytes_mapped(&entry) {
            sink(FuncResult {
                name,
                address,
                byte_address,
                size: size as i64,
                code: None,
                error: Some("entry address is not mapped in this input".into()),
                proto: None,
                emitted_c_name: None,
                call_declarations: Vec::new(),
                callwide_prototypes: Vec::new(),
                variables: Vec::new(),
                types: Vec::new(),
                stack_objects: Vec::new(),
                globals: Vec::new(),
                field_calls: Vec::new(),
                line_mappings: Vec::new(),
                aliases,
                object_location,
                callee_hints: Vec::new(),
                synth: None,
                pointerargs: None,
                warnings: Vec::new(),
                detail: None,
            });
            continue;
        }
        // An import stub in a project export is the library function itself,
        // not a function to define: its body is only the jump on through the
        // GOT, so the prototype recovered from it takes no parameters, and a
        // definition under the import's name would both declare every call to
        // it as taking none and replace the library's at link time. It is left
        // undefined, and the header declares the import from its calls
        // (`callprototypes::declarations`).
        if header_carries_types && prog.is_import_stub(byte_address) {
            sink(FuncResult {
                code: Some(format!(
                    "// {0}: import stub -- jumps to the library function {0}\n",
                    comment_text(&name)
                )),
                name,
                address,
                byte_address,
                size: size as i64,
                error: None,
                proto: None,
                emitted_c_name: None,
                call_declarations: Vec::new(),
                callwide_prototypes: Vec::new(),
                variables: Vec::new(),
                types: Vec::new(),
                stack_objects: Vec::new(),
                globals: Vec::new(),
                field_calls: Vec::new(),
                line_mappings: Vec::new(),
                aliases,
                object_location,
                callee_hints: Vec::new(),
                synth: None,
                pointerargs: None,
                warnings: Vec::new(),
                detail: None,
            });
            continue;
        }
        // Mirror IfcDecompile: re-seed this function's DWARF stack locals (so a
        // `-g` binary renders DWARF names/types) and decompile.  The drive itself
        // catches un-ported-seam panics and returns Err, so a single bad function
        // degrades to an `error` record instead of aborting the binary.
        let mapped = prog.dwarf_locals_for(byte_address);
        // (unlace, Ghidra-gap) `CALL_RETURN` flow overrides for the binary's
        // `call error(nonzero,…)` sites — prune the fall-through so the flow-follower
        // stops at the no-return call (Ghidra "Subroutine does not return") instead of
        // walking into the next function and absorbing it. The whole binary's list is
        // passed; only sites this function's flow actually visits are applied. Empty
        // unless the Listing + `noreturn_error` are on (so `unlace functions`/console are
        // unaffected).
        let flow_ovr: Vec<(unlace_base::address::Address, unlace_base::types::uint4)> =
            match entry.get_space() {
                Some(space) if !prog.arch().error_noreturn_callsites.is_empty() => prog
                    .arch()
                    .error_noreturn_callsites
                    .iter()
                    .map(|&off| {
                        (
                            unlace_base::address::Address::new(std::rc::Rc::clone(space), off),
                            unlace_decomp::overrides::flow_type::CALL_RETURN,
                        )
                    })
                    .collect(),
                _ => Vec::new(),
            };
        // (unlace, DIV-66) The SHARED per-function decompile step — the same one
        // `IfcDecompile` runs. Before it existed this loop called the drive
        // directly and so skipped Ghidra's `FormatStringAnalyzer` half-B loop (and
        // its scoped read-only propagation), which meant `--option formatstring on`
        // — named by `--mode aggressive`, and therefore by `auto` under 500 KiB —
        // was a silent no-op on every whole-binary surface. `discovered` is
        // dropped: each function is decompiled exactly once here, so there is no
        // later re-decompile to persist it for.
        // A caller-declared extent (`function bounds` / `unlace --define-function`)
        // bounds this function's flow follow; 0 — the usual case — is the natural,
        // unbounded extent.
        let declared = prog.declared_extent(byte_address);
        // (unlace `--assert`) The caller-declared facts this function is decompiled
        // AGAINST: a `prototype`/`param`/`return` directive is consumed at flow
        // time, so it has to be seeded here rather than applied afterwards. Every
        // field is empty for a run that passed no directive, which is what makes
        // the plane free (`crate::assertions`).
        let seed = crate::assertions::function_seed(prog, &name, &entry, single_target);
        // (unlace `protoorder`) `entry` is consumed by the symbol-scoped second
        // decompile below; the park needs the address afterwards.
        let park_entry = entry.clone();
        // (unlace `--assert`) A caller-stated `flow` reclassification is appended
        // AFTER the derived no-return prunes, so it wins the map insert at an
        // address both name (`Override::insertFlowOverride` is a map store):
        // what the caller declared outranks what analysis inferred.
        let mut flow_ovr = flow_ovr;
        flow_ovr.extend(seed.flow_overrides.iter().cloned());
        let replay = crate::assertions::has_symbol_scoped(prog, &name, &entry, single_target);
        prog.arch_mut().unlace_record_names = replay;
        // (unlace `--assert noprop`, `split`) The stated addresses and instances ride
        // on the arch table the drive reads its prior names from
        // (`seed_prior_names`); cleared below.
        {
            let prior = prog
                .arch_mut()
                .unlace_tables
                .get_mut::<unlace_decomp::stablenames::PriorNames>();
            prior.noprop = seed.noprop.iter().cloned().collect();
            prior.splits = seed.splits.iter().cloned().collect();
        }
        let step = crate::decompile_step::decompile_one(
            prog.arch_mut(),
            &name,
            entry.clone(),
            declared,
            &crate::decompile_step::DecompileSeed {
                purpose: unlace_decomp::decompile_drive::DrivePurpose::Batch,
                mapped_symbols: &mapped,
                usepoint_symbols: &[],
                dynamic_symbols: &[],
                object_assertions: &[],
                pending_proto: seed.pending_proto.as_ref(),
                flow_overrides: &flow_ovr,
                mapped_params: &seed.mapped_params,
            },
            &seed.proto_overrides,
        );
        prog.arch_mut().unlace_record_names = false;
        {
            let prior = prog
                .arch_mut()
                .unlace_tables
                .get_mut::<unlace_decomp::stablenames::PriorNames>();
            prior.noprop.clear();
            prior.splits.clear();
        }
        // (unlace `--assert`) The symbol-scoped second pass. `name`/`type` name a
        // LOCAL, and a local does not exist until a decompile has produced it --
        // so the only order in which they can work is decompile, mutate the local
        // scope, decompile again with the mutation carried across (exactly the
        // console's `decompile` / `rename` / `decompile` sequence). Emitted only
        // when such a directive actually bound to this function, so every other
        // invocation keeps its current cost.
        let mut replayed: Vec<crate::assertions::Expected> = Vec::new();
        let result = match step.result {
            Ok(mut fd) if replay => {
                match crate::assertions::apply_symbol_scoped(prog, &mut fd, &name, single_target) {
                    Some(expected) => {
                        let carried = crate::assertions::carried_symbols(&fd);
                        let carried_usepoint = crate::assertions::carried_usepoint_symbols(&fd);
                        let carried_dynamic = crate::assertions::carried_dynamic_symbols(&fd);
                        let carried_objects =
                            unlace_decomp::stackobjectasserts::specs(&fd).to_vec();
                        let carried_params = crate::paramasserts::carried(&fd, &seed.mapped_params);
                        *prog
                            .arch_mut()
                            .unlace_tables
                            .get_mut::<unlace_decomp::stablenames::PriorNames>() =
                            unlace_decomp::stablenames::carry(&fd);
                        let second = crate::decompile_step::decompile_one(
                            prog.arch_mut(),
                            &name,
                            entry,
                            declared,
                            &crate::decompile_step::DecompileSeed {
                                purpose: unlace_decomp::decompile_drive::DrivePurpose::Batch,
                                mapped_symbols: &carried,
                                usepoint_symbols: &carried_usepoint,
                                dynamic_symbols: &carried_dynamic,
                                object_assertions: &carried_objects,
                                pending_proto: seed.pending_proto.as_ref(),
                                flow_overrides: &flow_ovr,
                                mapped_params: &carried_params,
                            },
                            &seed.proto_overrides,
                        )
                        .result;
                        *prog
                            .arch_mut()
                            .unlace_tables
                            .get_mut::<unlace_decomp::stablenames::PriorNames>() =
                            Default::default();
                        replayed = expected;
                        second
                    }
                    _ => Ok(fd),
                }
            }
            other => other,
        };
        match result {
            Ok(mut fd) => {
                // (unlace `--assert`) The flow overrides the follower REFUSED are only
                // known now: `function_seed` recorded `applied` when it seeded them.
                crate::assertions::record_rejected_flow_overrides(prog, &name, single_target, &fd);
                crate::assertions::record_rejected_callee_overrides(
                    prog,
                    &name,
                    single_target,
                    &fd,
                );
                crate::assertions::record_unbound_call_prototypes(prog, &name, single_target, &fd);
                if !seed.splits.is_empty() {
                    crate::assertions::record_split_map_outcomes(
                        prog,
                        &name,
                        single_target,
                        &mut fd,
                        false,
                    );
                }
                // Render + extract under `catch_unwind`: the decompile drive only
                // guards the pipeline (decompile_drive.rs), so a fail-fast invariant
                // in the printer / type declarator on an exotic recovered function
                // would otherwise abort the WHOLE binary and discard every function
                // already decompiled. Containing it here honors the per-function
                // isolation contract (one bad function → one `error` record).
                // (unlace `narrowargs callers`) Record what this function passes at each call.
                if prog
                    .arch()
                    .unlace_tables
                    .get::<unlace_decomp::callerargs::Ledger>()
                    .recording
                {
                    unlace_decomp::callerargs::record(prog.arch_mut(), &park_entry, &fd);
                }
                // (unlace `calleereginputs custom`) Record what this function read on
                // entry and the calls it printed, for the two-sided decision.
                if unlace_decomp::calleereginputs::custom_applies(prog.arch()) {
                    unlace_decomp::calleereginputs::record(prog.arch_mut(), &park_entry, &fd);
                }
                // (unlace `protoorder`) State what this function's recovery found for its callers.
                if opts.park_recovered_proto {
                    let mode = prog
                        .arch()
                        .unlace_options
                        .get::<unlace_decomp::protoorder::ProtoOrderMode>();
                    let outcome = unlace_decomp::protoorder::park_recovered(
                        prog.arch_mut(),
                        &park_entry,
                        &name,
                        &fd,
                        fd.get_func_proto(),
                        mode,
                    );
                    if protoorder_trace() {
                        match &outcome {
                            Ok(r) => eprintln!(
                                "[protoorder] state {name} @0x{byte_address:x} params={} trimmed={}",
                                r.pieces.intypes.len(),
                                r.trimmed
                            ),
                            Err(reason) => eprintln!(
                                "[protoorder] decline {name} @0x{byte_address:x} {}",
                                reason.as_str()
                            ),
                        }
                    }
                }
                // (unlace `callrettype`) State what this function returns for its callers.
                if opts.park_recovered_proto {
                    unlace_decomp::callrettype::record(prog.arch_mut(), &park_entry, &fd);
                    // (unlace `narrowret`) And the narrow value it returns zero-extended.
                    unlace_decomp::narrowret::record(prog.arch_mut(), &park_entry, &fd);
                    // (unlace `voidret`) And whether it returns nothing a caller reads.
                    unlace_decomp::voidret::record(prog.arch_mut(), &park_entry, &fd);
                    // (unlace `elemptr`) And which of its pointers are indexed buffers.
                    unlace_decomp::elemptr::state(prog.arch_mut(), &park_entry, &fd);
                    // (unlace `gottailcall`) And whether a tail call to it loses nothing.
                    unlace_decomp::gottailcall::record(prog.arch_mut(), &park_entry, &fd);
                }
                // (unlace `calleevote`) Record what this function passes at each call.
                if prog
                    .arch()
                    .unlace_tables
                    .get::<unlace_decomp::calleevote::Ledger>()
                    .recording
                {
                    unlace_decomp::calleevote::record(prog.arch_mut(), &park_entry, &mut fd);
                }
                // (unlace `callbacktype`) Record every constant it hands to a
                // declared callback slot.
                if prog
                    .arch()
                    .unlace_tables
                    .get::<unlace_decomp::callbacktype::Ledger>()
                    .recording
                {
                    unlace_decomp::callbacktype::record(prog.arch_mut(), &park_entry, &fd);
                }
                // (unlace `elemptr`) Record what this function said about each global.
                unlace_decomp::elemptr::record(prog.arch_mut(), &fd);
                unlace_decomp::storetype::record(
                    prog.arch_mut()
                        .unlace_tables
                        .get_mut::<unlace_decomp::storetype::Ledger>(),
                    &fd,
                );
                let original_display = fd.get_display_name().to_string();
                if header_carries_types
                    && let Some(display) = crate::projectfunctionnames::display(prog.arch(), &fd)
                {
                    fd.set_display_name(&display);
                }
                let emitted_name = fd.get_display_name().to_string();
                prog.arch_mut()
                    .print_mut()
                    .set_record_pointer_arguments(want_pointer_arguments);
                let line_size = prog.arch_mut().print_mut().suspend_line_size();
                let budget = unlace_decomp::decompile_drive::RenderBudget::enter(prog.arch(), &fd);
                let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if header_carries_types {
                        crate::projectfunctionnames::reserve(prog.arch(), &mut fd)
                            .expect("project C symbol names must remain distinct");
                    }
                    // Trim the surrounding newlines the same way `unlace decompile`
                    // does (`decompile.rs::trim_newlines`), so the per-function
                    // `code` is byte-identical to the single-shot path.
                    let mut tree_render = None;
                    let (untrimmed, provenance, raw_tokens) = if want_ctree {
                        let (text, provenance, tokens, render) =
                            unlace_decomp::decompile_drive::print_c_with_ctree(
                                prog.arch_mut(),
                                &fd,
                            );
                        tree_render = Some(render);
                        (text, provenance, tokens)
                    } else if want_tokens {
                        print_c_with_srcmap(prog.arch_mut(), &fd)
                    } else if want_provenance {
                        let (text, provenance) = print_c_with_provenance(prog.arch_mut(), &fd);
                        (text, provenance, Vec::new())
                    } else {
                        (
                            print_c(prog.arch_mut(), &fd),
                            Default::default(),
                            Vec::new(),
                        )
                    };
                    let pointerargs = prog
                        .arch_mut()
                        .print_mut()
                        .take_pointer_arguments(&untrimmed);
                    let mut warnings = prog.arch_mut().print_mut().take_warnings(&untrimmed);
                    for address in warnings.iter_mut().filter_map(|w| w.address.as_mut()) {
                        *address = prog.output_code_offset(*address);
                    }
                    if let Some(err) = budget.error() {
                        return Err(err.explain().to_string());
                    }
                    let code = untrimmed.trim_matches('\n').to_string();
                    let globals =
                        unlace_decomp::decompile_drive::extract_global_objects(prog.arch());
                    let calls = if want_proto
                        && prog.arch().print().out_lang() == unlace_decomp::lang::OutLang::C
                    {
                        unlace_decomp::callprototypes::declarations(prog.arch(), &fd)?
                    } else {
                        Default::default()
                    };
                    let mut call_declarations = calls.declarations;
                    if want_proto
                        && prog.arch().print().out_lang() == unlace_decomp::lang::OutLang::C
                    {
                        printed_library_declarations(&code, &mut call_declarations);
                    }
                    let callwide_prototypes = calls.callwide_prototypes;
                    let field_calls =
                        unlace_decomp::callprototypes::field_declarations(prog.arch(), &fd);
                    let mut variables = if no_vars {
                        Vec::new()
                    } else {
                        extract_variables(prog.arch(), &fd)
                    };
                    // (unlace `structdefs`) The layout side of the same function:
                    // the definitions the preamble just printed above the body,
                    // as records. Empty unless the option is on.
                    let mut types = extract_type_definitions(prog.arch(), &fd);
                    if want_proto {
                        types.extend(unlace_decomp::callprototypes::type_definitions(
                            prog.arch(),
                            &fd,
                        ));
                    }
                    let mut stack_objects = if no_vars {
                        Vec::new()
                    } else {
                        unlace_decomp::stackobjectinfo::extract(prog.arch(), &fd)
                    };
                    for object in &mut stack_objects {
                        for use_ in &mut object.uses {
                            use_.address = prog.output_code_offset(use_.address);
                        }
                    }
                    let var_refs =
                        provenance.apply_to_variables_with_refs(prog.arch(), &fd, &mut variables);
                    if want_storage {
                        unlace_decomp::decompile_drive::varstorage::attach(
                            prog.arch(),
                            &fd,
                            &var_refs,
                            &mut variables,
                        );
                    }
                    let detail = want_tokens.then(|| {
                        Box::new(crate::inspect::FuncDetail::resolve(
                            prog,
                            &fd,
                            &var_refs,
                            &raw_tokens,
                            &untrimmed,
                            &code,
                            &variables,
                        ))
                    });
                    let detail = match tree_render {
                        Some(render) => {
                            let mut detail = detail.unwrap_or_default();
                            detail.ctree = Some(render.tree(&raw_tokens, &untrimmed, &code).map(
                                |mut tree| {
                                    let output = |address| prog.output_code_offset(address);
                                    tree.root.map_addresses(&output);
                                    tree
                                },
                            ));
                            Some(detail)
                        }
                        None => detail,
                    };
                    for variable in &mut variables {
                        for address in &mut variable.addresses {
                            *address = prog.output_code_offset(*address);
                        }
                        for (start, end) in variable.storage.iter_mut().flat_map(|p| &mut p.ranges)
                        {
                            *start = prog.output_code_offset(*start);
                            *end = prog.output_code_end_offset(*end);
                        }
                    }
                    // The prototype must be captured HERE (fd is dropped at the
                    // end of the iteration) and inside the same guard (the
                    // declarator walk shares the printer's fail-fast invariants).
                    let proto = if want_proto {
                        Some(print_c_prototype(prog.arch_mut(), &fd))
                    } else {
                        None
                    };
                    let mut line_mappings = provenance.line_mappings;
                    for mapping in &mut line_mappings {
                        for address in &mut mapping.addresses {
                            *address = prog.output_code_offset(*address);
                        }
                    }
                    let callee_hints = hints
                        .as_ref()
                        .map(|ctx| ctx.scan(&fd, byte_address))
                        .unwrap_or_default();
                    if budget.spent_in("extracting variables") {
                        return Err(budget
                            .error()
                            .map(|e| e.explain().to_string())
                            .unwrap_or_default());
                    }
                    Ok::<_, String>((
                        code,
                        variables,
                        types,
                        (globals, field_calls, call_declarations, callwide_prototypes),
                        proto,
                        line_mappings,
                        callee_hints,
                        detail,
                        (pointerargs, warnings),
                        stack_objects,
                    ))
                }))
                .unwrap_or_else(|_| {
                    Err(budget.error().map_or_else(
                        || "panic while rendering C / extracting variables".to_string(),
                        |e| e.explain().to_string(),
                    ))
                });
                drop(budget);
                prog.arch_mut().print_mut().restore_line_size(line_size);
                fd.set_display_name(&original_display);
                match rendered {
                    Ok((
                        code,
                        variables,
                        types,
                        (globals, field_calls, call_declarations, callwide_prototypes),
                        proto,
                        line_mappings,
                        callee_hints,
                        detail,
                        (pointerargs, warnings),
                        stack_objects,
                    )) => {
                        crate::assertions::verify_printed(prog, &fd, &code, &replayed);
                        if replay {
                            crate::assertions::verify_formats(prog, &fd, &name, single_target);
                        }
                        sink(FuncResult {
                            name,
                            address,
                            byte_address,
                            size: size as i64,
                            code: Some(code),
                            error: None,
                            proto,
                            emitted_c_name: (header_carries_types
                                && prog.arch().print().out_lang()
                                    == unlace_decomp::lang::OutLang::C)
                                .then_some(emitted_name),
                            call_declarations,
                            callwide_prototypes,
                            variables,
                            stack_objects,
                            types,
                            globals,
                            field_calls,
                            line_mappings,
                            aliases,
                            object_location,
                            callee_hints,
                            synth: None,
                            pointerargs,
                            warnings,
                            detail,
                        })
                    }
                    Err(error) => sink(FuncResult {
                        name,
                        address,
                        byte_address,
                        size: size as i64,
                        code: None,
                        error: Some(error),
                        proto: None,
                        emitted_c_name: None,
                        call_declarations: Vec::new(),
                        callwide_prototypes: Vec::new(),
                        variables: Vec::new(),
                        types: Vec::new(),
                        stack_objects: Vec::new(),
                        globals: Vec::new(),
                        field_calls: Vec::new(),
                        line_mappings: Vec::new(),
                        aliases,
                        object_location,
                        callee_hints: Vec::new(),
                        synth: None,
                        pointerargs: None,
                        warnings: Vec::new(),
                        detail: None,
                    }),
                }
            }
            Err(e) => sink(FuncResult {
                name,
                address,
                byte_address,
                size: size as i64,
                code: None,
                error: Some(e.explain().to_string()),
                proto: None,
                emitted_c_name: None,
                call_declarations: Vec::new(),
                callwide_prototypes: Vec::new(),
                variables: Vec::new(),
                types: Vec::new(),
                stack_objects: Vec::new(),
                globals: Vec::new(),
                field_calls: Vec::new(),
                line_mappings: Vec::new(),
                aliases,
                object_location,
                callee_hints: Vec::new(),
                synth: None,
                pointerargs: None,
                warnings: Vec::new(),
                detail: None,
            }),
        }
    }
    prog.arch_mut().print_mut().options.header_carries_types = previous_header;
    if header_carries_types && preamble {
        prog.arch_mut().print_mut().options.set_struct_defs(true);
    }
}

/// (unlace `protoorder`) Is the park/decline trace on (`UNLACE_PROTOORDER_TRACE=1`)?
///
/// A run's accept/decline tally is the evidence an operator (or a sweep) needs
/// to judge what the option actually stated about a binary, and it is not worth
/// a JSON field on every function that does not use it.
fn protoorder_trace() -> bool {
    unlace_base::env::var("UNLACE_PROTOORDER_TRACE").is_ok_and(|v| v != "0" && !v.is_empty())
}

/// The per-batch facts [`FuncResult::callee_hints`] is filtered against: which
/// addresses are function entries, which of them live in code, and how wide a
/// code pointer is.
///
/// Owned rather than borrowed from the program, so the scan can run inside the
/// render guard while the printer holds `prog` mutably.  Built once per
/// [`decompile_pulled`] call: the entry set is the canonical inventory's address
/// set (`ConsoleProgram::find_entry_at` answers from the same set, but rebuilds
/// the whole inventory on every probe, which a per-constant test cannot afford).
struct CalleeHintContext {
    arm: bool,
    /// Every function-entry address, Thumb-bit normalized and sorted — a whole
    /// image's worth, probed once per constant varnode.
    entries: Vec<u64>,
    /// `(start, end)` of each code range, or empty when the container publishes
    /// none — in which case being a known entry is the whole test.
    code: Vec<(u64, u64)>,
    pointer_size: i32,
}

impl CalleeHintContext {
    fn new(prog: &ConsoleProgram) -> Self {
        let arm = prog.description().starts_with("ARM");
        let normalize = |vma: u64| if arm { vma & !1 } else { vma };
        let mut entries: Vec<u64> = prog.entry_offsets().into_iter().map(normalize).collect();
        entries.sort_unstable();
        entries.dedup();
        // Sections first, segments where the container publishes no section
        // table (a sectionless ELF, the XML corpus loader): the same fallback
        // order the executable-entry filter uses.
        let mut code: Vec<(u64, u64)> = code_ranges(&prog.sections());
        if code.is_empty() {
            code = code_ranges(&prog.segments());
        }
        let pointer_size = prog
            .arch()
            .manage()
            .get_default_code_space()
            .map_or(0, |space| space.get_addr_size() as i32);
        Self {
            arm,
            entries,
            code,
            pointer_size,
        }
    }

    fn normalize(&self, vma: u64) -> u64 {
        if self.arm { vma & !1 } else { vma }
    }

    /// Is `vma` a function entry that code could plausibly be reached at?
    fn is_code_entry(&self, vma: u64) -> bool {
        self.entries.binary_search(&vma).is_ok()
            && (self.code.is_empty()
                || self
                    .code
                    .iter()
                    .any(|&(start, end)| vma >= start && vma < end))
    }

    /// The hints for one decompiled function: direct-call callees, plus every
    /// constant that names a code entry (an address-taken callee).  `entry` is
    /// the function's own byte address, which is never its own hint.
    fn scan(&self, fd: &Funcdata, entry: u64) -> Vec<u64> {
        let mut out: BTreeSet<u64> = BTreeSet::new();
        for i in 0..fd.num_calls() {
            let spec = fd.get_call_specs(i);
            let Some(op) = fd.obank().get(spec.get_op()) else {
                continue;
            };
            // A CALLIND's call spec carries a spaceless, invalid entry address.
            if op.code() != OpCode::CPUI_CALL {
                continue;
            }
            let callee = spec.get_entry_address();
            if callee.get_space().is_some() {
                out.insert(self.normalize(callee.get_offset()));
            }
        }
        if self.pointer_size > 0 {
            for id in fd.vbank().iter_loc() {
                let Some(vn) = fd.vbank().get(id) else {
                    continue;
                };
                if !vn.is_constant() || vn.get_size() <= 0 || vn.get_size() > self.pointer_size {
                    continue;
                }
                let vma = self.normalize(vn.get_offset());
                if self.is_code_entry(vma) {
                    out.insert(vma);
                }
            }
        }
        out.remove(&self.normalize(entry));
        out.into_iter().collect()
    }
}

fn code_ranges(spans: &[(u64, u64, u32)]) -> Vec<(u64, u64)> {
    spans
        .iter()
        .filter(|(_, _, flags)| flags & section_flags::CODE != 0)
        .map(|&(vma, size, _)| (vma, vma.saturating_add(size)))
        .collect()
}

/// Render the functions as concatenated C with `// Function:` headers (the human
/// output, mirroring `DecompilationResult.to_c_file`).
pub fn render_c(funcs: &[FuncResult]) -> String {
    let mut out = String::new();
    for f in funcs {
        write_c_function(
            &mut out,
            &f.name,
            f.address,
            f.code.as_deref(),
            f.error.as_deref(),
        );
    }
    out
}

/// One function in the `// Function:` layout [`render_c`] prints, shared with the C a
/// project file's stored rows export as: the header and its code, or the header
/// carrying the failure (`no output` when there is neither). The name and the failure come
/// from the binary and the engine, so control characters in them are escaped and
/// cannot end the `//` comment.
pub fn write_c_function(
    out: &mut String,
    name: &str,
    address: u64,
    code: Option<&str>,
    error: Option<&str>,
) {
    let name = comment_safe(name);
    match (code, error) {
        (Some(code), _) => {
            out.push_str(&format!("// Function: {name} @ 0x{address:x}\n"));
            out.push_str(code);
            out.push_str("\n\n");
        }
        (None, error) => {
            out.push_str(&format!(
                "// Function: {name} @ 0x{address:x}  (error: {})\n\n",
                comment_safe(error.unwrap_or("no output"))
            ));
        }
    }
}

/// `s` with every control character escaped.
pub fn comment_safe(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

// --- .h ------------------------------------------------------------------

/// `name`, a symbol name (binary data), as text inside a `//` or `/* */`
/// comment: a newline or `*/` in it would end the comment and turn the rest of
/// the name into code.
fn comment_text(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .replace("*/", "* /")
}

/// The include-guard macro: the file name sanitized to `[A-Z0-9_]` + `_H`
/// (a leading digit gets a `_` prefix — a macro name can't start with one).
pub fn sanitize_guard(file_name: &str) -> String {
    let mut s: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if s.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        s.insert(0, '_');
    }
    s.push_str("_H");
    s
}

/// (unlace) Every name the type block introduces as a TYPEDEF name.
///
/// C has one ordinary-identifier namespace, so a typedef and a function cannot
/// share a spelling at file scope — and `stat`, `sigaction` and `group` are all
/// three a POSIX struct tag AND a POSIX function. [`build_header`] uses this set
/// to keep the exported header compilable; see there.
///
/// Reads the rendered block rather than the type objects because that is what
/// this composer is handed. A typedef line is `typedef <declarator>;` possibly
/// followed by a `/* … */` annotation, one per line
/// (`printc::render_type_definitions`), and the declared name is pulled out of
/// the declarator by [`declarator_name`].
fn typedef_names(types: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in types.lines() {
        let Some(rest) = line.trim_start().strip_prefix("typedef ") else {
            continue;
        };
        let Some(decl) = rest.split(';').next() else {
            continue;
        };
        let name = declarator_name(decl);
        if !name.is_empty() {
            out.insert(name);
        }
    }
    out
}

/// Add a declaration for each C library function the printed body `code`
/// spells as a call on its own (`memset` for a zero fill, `abs` for the
/// builtin) that no declaration in `declarations` already names.
fn printed_library_declarations(code: &str, declarations: &mut Vec<String>) {
    for (name, text) in unlace_decomp::callprototypes::printed_library_calls(code) {
        if !declarations
            .iter()
            .any(|d| declarator_name(d.trim().trim_end_matches(';')) == name)
        {
            declarations.push(text.to_string());
        }
    }
}

/// Is `g` a global the body reads or writes as a C `bool`?
fn is_bool(g: &GlobalInfo) -> bool {
    g.declaration.starts_with("bool ")
}

/// The prefix of the name a call target that shares its name with a type is
/// declared under.
const LABELED_CALL: &str = "unlace_fn_";

/// `declaration` (`int stat(char *,stat *);`) declaring the function under
/// [`LABELED_CALL`]`name` with the assembler label `name`, so a call through
/// the new name links to the original symbol.
fn calls_through_label(name: &str, declaration: &str) -> Option<String> {
    let call = format!("{name}(");
    let at = declaration.find(&call)?;
    let before = declaration[..at].chars().next_back();
    if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let body = declaration.trim().strip_suffix(';')?;
    let renamed = format!("{}{LABELED_CALL}{}", &body[..at], &body[at..]);
    Some(format!("{renamed} __asm__(\"{name}\");"))
}

/// The identifier a C declarator declares — `X` in `struct X X`, `mystr` in
/// `char *mystr`, but also `buf` in `char buf[8]` and `fn` in `int (*fn)(void)`,
/// which do not END in their own name. `field_decl_text` composes all four
/// shapes, so taking the trailing identifier alone would silently see no name in
/// the last two.
///
/// Walks in from the right: an identifier there IS the name. Otherwise the
/// trailing group is an array bound or a parameter list — drop it and keep
/// walking — unless it is a parenthesized declarator (`(*fn)`, `(*table[4])`),
/// recognised by the leading `*`, in which case the name is inside it. Returns
/// "" for anything it cannot resolve, which costs only the shadowing check this
/// feeds.
fn declarator_name(decl: &str) -> String {
    let mut text = decl.trim_end();
    loop {
        let name: String = text
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !name.is_empty() {
            return name;
        }
        let (open, close) = match text.chars().last() {
            Some(']') => ('[', ']'),
            Some(')') => ('(', ')'),
            _ => return String::new(),
        };
        let Some(start) = matching_open(text, open, close) else {
            return String::new();
        };
        let inner = text[start + 1..text.len() - 1].trim();
        text = if close == ')' && (inner.starts_with('*') || inner.starts_with('(')) {
            inner
        } else {
            text[..start].trim_end()
        };
    }
}

/// The byte offset of the `open` matching the `close` that ends `text`, or
/// `None` when the text is unbalanced.
fn matching_open(text: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in text.char_indices().rev() {
        if c == close {
            depth += 1;
        } else if c == open {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// A proven wide call requires one compatible declaration or selected definition.
/// External declaration text differences conservatively refuse the export.
pub fn validate_callwide_header<'a>(
    prelude: &str,
    types: &str,
    results: impl IntoIterator<Item = &'a FuncResult>,
) -> Result<(), String> {
    deferred_callwide_header(prelude, types, results, &BTreeSet::new()).map(|_| ())
}

/// Defer only a compatible raw-word conflict awaiting its selected producer.
pub fn deferred_callwide_header<'a>(
    prelude: &str,
    types: &str,
    results: impl IntoIterator<Item = &'a FuncResult>,
    selected_entries: &BTreeSet<u64>,
) -> Result<BTreeSet<u64>, String> {
    let results: Vec<_> = results.into_iter().collect();
    if !results
        .iter()
        .any(|r| r.error.is_none() && !r.callwide_prototypes.is_empty())
    {
        return Ok(BTreeSet::new());
    }
    let completed: BTreeSet<_> = results.iter().map(|r| r.byte_address).collect();
    let results: Vec<_> = results.into_iter().filter(|r| r.error.is_none()).collect();
    let same = |a: &unlace_decomp::callwide::ExportPrototype,
                b: &unlace_decomp::callwide::ExportPrototype| {
        a.name == b.name && a.entry == b.entry && a.signed == b.signed && a.inputs == b.inputs
    };
    let same_words = |a: &unlace_decomp::callwide::ExportPrototype,
                      b: &unlace_decomp::callwide::ExportPrototype| {
        a.name == b.name
            && a.entry == b.entry
            && a.signed == b.signed
            && a.inputs.len() == b.inputs.len()
    };
    let mut selected: BTreeMap<String, Vec<&FuncResult>> = BTreeMap::new();
    for result in &results {
        if let Some(proto) = result.proto.as_deref() {
            selected
                .entry(declarator_name(proto.trim().trim_end_matches(';')))
                .or_default()
                .push(result);
        }
    }
    let agrees = |a: &unlace_decomp::callwide::ExportPrototype,
                  b: &unlace_decomp::callwide::ExportPrototype| {
        same(a, b)
            || (same_words(a, b)
                && selected.get(&a.name).is_some_and(|own| {
                    own.len() == 1
                        && own[0]
                            .callwide_prototypes
                            .iter()
                            .any(|definition| definition.definition && same_words(a, definition))
                }))
    };
    let mut contracts = BTreeMap::new();
    let mut required = BTreeSet::new();
    let mut pending = BTreeSet::new();
    let can_wait = |contract: &unlace_decomp::callwide::ExportPrototype| {
        selected_entries.contains(&contract.entry)
            && !completed.contains(&contract.entry)
            && !selected.contains_key(&contract.name)
    };
    for result in &results {
        for contract in &result.callwide_prototypes {
            if let Some(previous) = contracts.insert(contract.name.as_str(), contract)
                && !agrees(previous, contract)
            {
                if same_words(previous, contract) && can_wait(contract) {
                    pending.insert(contract.entry);
                } else {
                    return Err(format!(
                        "callwide export: incompatible contracts for {}",
                        contract.name
                    ));
                }
            }
            if contract.definition {
                if contract.entry != result.byte_address
                    || !result.proto.as_deref().is_some_and(|proto| {
                        declarator_name(proto.trim().trim_end_matches(';')) == contract.name
                    })
                {
                    return Err(format!(
                        "callwide export: missing selected definition for {}",
                        contract.name
                    ));
                }
            } else {
                required.insert(contract.name.as_str());
                if !result
                    .call_declarations
                    .iter()
                    .any(|decl| declarator_name(decl.trim().trim_end_matches(';')) == contract.name)
                {
                    return Err(format!(
                        "callwide export: missing call declaration for {}",
                        contract.name
                    ));
                }
            }
        }
    }
    let shadowed: BTreeSet<_> = typedef_names(prelude)
        .into_iter()
        .chain(typedef_names(types))
        .collect();
    let globals: BTreeSet<_> = results
        .iter()
        .flat_map(|r| &r.globals)
        .map(|g| g.name.as_str())
        .collect();
    for name in contracts.keys() {
        if shadowed.contains(*name) {
            return Err(format!(
                "callwide export: {} conflicts with a type name",
                name
            ));
        }
        if globals.contains(*name) {
            return Err(format!(
                "callwide export: {} conflicts with a data name",
                name
            ));
        }
        if selected.get(*name).is_some_and(|own| own.len() != 1) {
            return Err(format!(
                "callwide export: multiple selected definitions for {name}"
            ));
        }
    }
    for name in required {
        if let Some(own) = selected.get(name) {
            if own.len() != 1
                || !own[0].callwide_prototypes.iter().any(|definition| {
                    definition.definition && same_words(contracts[name], definition)
                })
            {
                return Err(format!(
                    "callwide export: selected definition disagrees for {name}"
                ));
            }
            continue;
        }
        let declarations: BTreeSet<_> = results
            .iter()
            .flat_map(|r| &r.call_declarations)
            .filter(|decl| declarator_name(decl.trim().trim_end_matches(';')) == name)
            .map(|decl| decl.trim())
            .collect();
        if declarations.len() != 1 {
            if declarations.len() > 1 && can_wait(contracts[name]) {
                pending.insert(contracts[name].entry);
            } else {
                return Err(format!(
                    "callwide export: external declarations disagree for {name}"
                ));
            }
        }
    }
    Ok(pending)
}

/// `<name>.h`: include guard + recompile prelude + user type definitions +
/// the prototype section (successes in address order; failures as comments).
///
/// A function whose name is also one of the header's typedef names has its
/// prototype COMMENTED OUT rather than declared: `int stat(const char *, stat *)`
/// next to `typedef struct stat stat;` is `error: 'stat' redeclared as a
/// different kind of symbol`, and it takes the declarations after it down with
/// it. The type is the more valuable of the two — every other signature that
/// mentions it depends on it, while the suppressed prototype is one line, still
/// printed verbatim in the comment.
///
/// A C function name claimed by several entries, or also by a data or type
/// declaration, is listed in an address-only comment (complete records, so
/// streamed and parallel exports report the same); the export still completes.
///
/// The type block is filtered by [`prune_unreferenced_synth_types`] first, so a
/// synthesized structure the document no longer names is not declared.
pub fn build_header(
    file_name: &str,
    prelude: &str,
    types: &str,
    results: &[FuncResult],
) -> Result<String, String> {
    build_header_with_names(
        file_name,
        prelude,
        types,
        results,
        &GlobalAliasNames::from_results(results),
    )
}

/// Build a header with name evidence collected before streaming discarded the bodies.
pub fn build_header_with_names(
    file_name: &str,
    prelude: &str,
    types: &str,
    results: &[FuncResult],
    names: &GlobalAliasNames,
) -> Result<String, String> {
    let guard = sanitize_guard(file_name);
    let types = &declare_called_fields(&prune_unreferenced_synth_types(types, results), results);
    validate_callwide_header(prelude, types, results.iter())?;
    let shadowed = typedef_names(types);
    let mut out = String::new();
    out.push_str(&format!("#ifndef {guard}\n#define {guard}\n\n"));
    out.push_str(prelude);
    if !types.is_empty() {
        out.push_str("\n/* user-defined types */\n");
        out.push_str(types);
    }
    let conflicts = crate::projectfunctionnames::conflicts(results, &shadowed);
    if !conflicts.is_empty() {
        out.push_str(
            "\n/* C name conflicts: the generated C does not compile until these are renamed */\n",
        );
        for conflict in conflicts {
            let _ = writeln!(out, "/* {} */", comment_text(&conflict.to_string()));
        }
    }
    let globals = global_declarations(results, names, &[prelude, types]);
    if !globals.is_empty() {
        out.push_str("\n/* globals the code names by address */\n");
        out.push_str(&globals);
    }
    let own: BTreeSet<_> = results
        .iter()
        .filter(|r| r.error.is_none())
        .filter_map(|r| r.proto.as_deref())
        .map(|proto| declarator_name(proto.trim().trim_end_matches(';')))
        .collect();
    let mut calls: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for declaration in results.iter().flat_map(|r| &r.call_declarations) {
        let name = declarator_name(declaration.trim().trim_end_matches(';'));
        if !own.contains(&name) {
            calls.entry(name).or_default().insert(declaration.trim());
        }
    }
    // A callee one body declares with a prototype and another only by the name
    // it calls (`T name(UNLACE_ANY_ARGS);`, its parameters unknown there) takes the
    // prototype. Bodies that all lack one may still read its result at
    // different types; one declaration is kept, a non-`void` one when any
    // body reads the result.
    let unprototyped = unlace_decomp::callprototypes::is_unprototyped_declaration;
    for (name, declarations) in calls.iter_mut() {
        if declarations.iter().any(|d| !unprototyped(d, name)) {
            declarations.retain(|d| !unprototyped(d, name));
        } else if declarations.len() > 1 {
            let void = format!("void {name}({});", unlace_decomp::callprototypes::ANY_ARGS);
            if let Some(keep) = declarations.iter().copied().find(|d| *d != void) {
                declarations.retain(|d| *d == keep);
            }
        }
    }
    // A library function one body spells as a call on its own and another
    // calls through the binary's import: the import's declaration is the one
    // the binary has evidence for.
    let library = unlace_decomp::callprototypes::is_printed_library_declaration;
    for declarations in calls.values_mut() {
        if declarations.iter().any(|d| !library(d)) {
            declarations.retain(|d| !library(d));
        }
    }
    if !calls.is_empty() {
        out.push_str("\n/* declared call targets */\n");
    }
    for (name, declarations) in calls {
        let text = declarations.iter().copied().collect::<Vec<_>>().join(" ");
        let quoted = text.replace("/*", "/ *").replace("*/", "* /");
        if shadowed.contains(&name) {
            // (unlace) C keeps typedefs and functions in one namespace, so
            // `stat` cannot name both `struct stat` and the function. The call
            // is declared under another name that links to the symbol, and a
            // function-like macro, expanded only before `(`, sends the body's
            // calls to it while `stat *` stays the type.
            match calls_through_label(&name, &text) {
                Some(declaration) if declarations.len() == 1 => {
                    let _ = writeln!(out, "extern {declaration}");
                    let _ = writeln!(out, "#define {name}(...) {LABELED_CALL}{name}(__VA_ARGS__)");
                }
                _ => {
                    let _ = writeln!(
                        out,
                        "/* Call target declaration conflicts with a type: {quoted} */"
                    );
                }
            }
        } else if declarations.len() > 1 {
            let _ = writeln!(out, "/* Call target declarations disagree: {quoted} */");
        } else {
            let _ = writeln!(out, "extern {text}");
        }
    }
    out.push_str("\n/* function prototypes */\n");
    for r in results {
        match (&r.proto, &r.error) {
            (Some(proto), None)
                if shadowed.contains(r.emitted_c_name.as_deref().unwrap_or(&r.name)) =>
            {
                out.push_str(&format!(
                    "/* `{}` is a type name above; prototype omitted: {} */\n",
                    r.name,
                    proto.trim().replace("/*", "/ *").replace("*/", "* /")
                ));
            }
            (Some(proto), None) => {
                out.push_str(proto);
                if !proto.ends_with('\n') {
                    out.push('\n');
                }
            }
            (None, None) => {
                out.push_str(&format!(
                    "/* {} @ 0x{:x}: not defined in this project */\n",
                    comment_text(&r.name),
                    r.address
                ));
            }
            _ => {
                out.push_str(&format!(
                    "/* {} @ 0x{:x}: decompile failed */\n",
                    comment_text(&r.name),
                    r.address
                ));
            }
        }
    }
    out.push_str(&format!("\n#endif /* {guard} */\n"));
    Ok(out)
}

/// (unlace `globalref`) One `extern` line per global the functions name by address,
/// in address order, including direct scalar reads and writes and (unlace
/// `elemptr`) direct element pointers: a subscript `dat_5068[i]` reads the
/// element its declaration names.
///
/// Each function declares the object at the type IT uses it at, so two
/// functions can disagree, and a function that reads the same `dat_<addr>`
/// directly reads it at the type IT printed. The declaration is what every
/// direct read and write compiles against, so it must never be a scalar of
/// another type than theirs: that would silently change what they compute (a
/// signed compare turned unsigned, a store truncated), where a pointer of the
/// wrong type in an address-taking body is a diagnosed mismatch. The choice:
///
/// * a record or union some function takes the address of, the larger one
///   first: a scalar access of the name does not compile against it;
/// * (unlace `elemptr`) an array some function indexes (`T dat_4020[]`), when no
///   function reads the name directly: an indexed body does not compile
///   against a scalar, and a direct read does not compile against an array.
///   Functions that index it at two element types get nothing, and a comment:
///   a body reads `dat_4020[i]` at the declared element, so either one would
///   change what the other computes (the batch's agreement pass keeps this
///   from happening; a `--jobs` worker cannot see the other functions);
/// * otherwise the one type the direct accesses agree on, where a named
///   object a function uses only in ways any integer of its width serves
///   takes the integer type the other functions' accesses agree on;
/// * otherwise, with direct accesses at two types, nothing, and a comment says so;
/// * a name only read and written directly whose bytes another global's
///   overlap gets nothing, and a comment: two declarations would make one
///   storage two objects, so a store through one would never reach the other;
/// * with no direct access, a type over the unknown byte a `void *` use stands
///   for, then the larger object, then the declaration more functions make,
///   then the earlier function.
///
/// Every other type is listed in a comment on the line.
fn global_declarations(
    results: &[FuncResult],
    names: &GlobalAliasNames,
    header: &[&str],
) -> String {
    let string_views = if names.covers(results) {
        crate::stringoverlaps::declarations(
            results.iter().flat_map(|r| r.globals.iter()),
            names.occupied(),
            header,
        )
    } else {
        BTreeMap::new()
    };
    let mut by_addr: BTreeMap<u64, (Vec<&GlobalInfo>, Vec<&GlobalInfo>)> = BTreeMap::new();
    for g in results.iter().flat_map(|r| r.globals.iter()) {
        let e = by_addr.entry(g.address).or_default();
        if g.direct { e.1.push(g) } else { e.0.push(g) }
    }
    let quote = |d: &str| d.replace("/*", "/ *").replace("*/", "* /");
    let mut name_addresses: BTreeMap<&str, BTreeSet<u64>> = BTreeMap::new();
    for g in results.iter().flat_map(|r| r.globals.iter()) {
        name_addresses.entry(&g.name).or_default().insert(g.address);
    }
    let mut out = String::new();
    let mut reach: Option<(u64, &str)> = None;
    for (&address, (taken, direct)) in &by_addr {
        let integers =
            direct.iter().any(|g| !g.unknown) && direct.iter().all(|g| g.unknown || g.integer);
        let direct: Vec<&GlobalInfo> = direct
            .iter()
            .copied()
            .filter(|g| !(integers && g.unknown && g.integer))
            .collect();
        let name = taken
            .iter()
            .chain(direct.iter())
            .next()
            .map_or("", |g| g.name.as_str());
        let end = taken
            .iter()
            .chain(direct.iter())
            .map(|g| address.saturating_add(g.size.max(1) as u64))
            .max();
        let end = end.unwrap_or(address).max(address.saturating_add(1));
        let overlap = reach
            .filter(|&(r, _)| r > address)
            .map(|(_, n)| n)
            .or_else(|| {
                let (t, d) = by_addr.range(address.saturating_add(1)..end).next()?.1;
                t.iter().chain(d.iter()).next().map(|g| g.name.as_str())
            });
        if reach.is_none_or(|(r, _)| end > r) {
            reach = Some((end, name));
        }
        let names: BTreeSet<&str> = taken
            .iter()
            .chain(direct.iter())
            .map(|g| g.name.as_str())
            .collect();
        if names.iter().any(|name| name_addresses[name].len() > 1) {
            let _ = writeln!(
                out,
                "/* Global name denotes multiple storage addresses; declaration omitted: {} */",
                names
                    .iter()
                    .map(|name| quote(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            continue;
        }
        if names.len() > 1 {
            let _ = writeln!(
                out,
                "/* Global aliases require shared storage; declarations omitted: {} */",
                names
                    .iter()
                    .map(|name| quote(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            continue;
        }
        let mut decls: Vec<(&GlobalInfo, usize)> = Vec::new();
        for g in taken.iter().chain(direct.iter()) {
            match decls
                .iter_mut()
                .find(|(d, _)| d.declaration == g.declaration)
            {
                Some((_, n)) => *n += 1,
                None => decls.push((g, 1)),
            }
        }
        let best = |pool: &mut dyn Iterator<Item = &(&GlobalInfo, usize)>| -> Option<String> {
            pool.max_by(|(a, an), (b, bn)| {
                (!a.unknown, a.size, *an)
                    .cmp(&(!b.unknown, b.size, *bn))
                    .then(std::cmp::Ordering::Greater)
            })
            .map(|(g, _)| g.declaration.clone())
        };
        let mut direct_decls: Vec<&str> = direct.iter().map(|g| g.declaration.as_str()).collect();
        direct_decls.sort_unstable();
        direct_decls.dedup();
        let record = best(&mut decls.iter().filter(|(g, _)| !g.direct && g.aggregate));
        let array = best(
            &mut decls
                .iter()
                .filter(|(g, _)| !g.direct && g.declaration.ends_with("[]")),
        );
        let arrays: Vec<String> = decls
            .iter()
            .filter(|(g, _)| g.declaration.ends_with("[]"))
            .map(|(g, _)| quote(&g.declaration))
            .collect();
        if record.is_none() && direct_decls.is_empty() && arrays.len() > 1 {
            let _ = writeln!(
                out,
                "/* {} is indexed at two element types, so it is not declared: {} */",
                comment_text(name),
                arrays.join(", ")
            );
            continue;
        }
        let chosen = match (record, direct_decls.as_slice()) {
            (Some(r), _) => r,
            (None, []) if array.is_some() => array.unwrap_or_default(),
            (None, [one]) if array.is_none() => one.to_string(),
            (None, []) => best(&mut decls.iter()).unwrap_or_default(),
            // One integer object the body stores or reads at two signednesses of its
            // width (`dat_4014 = a1;` beside `dat_4014 = 0;`), or as a truth value
            // (`dat_1a020 = v4 == 0x6e;` beside `char dat_1a020`): C converts between
            // them, and the integer is declared.
            (None, _)
                if array.is_none()
                    && direct
                        .iter()
                        .all(|g| (g.integer || is_bool(g)) && g.size == direct[0].size) =>
            {
                best(&mut decls.iter().filter(|(g, _)| g.direct && !is_bool(g)))
                    .or_else(|| best(&mut decls.iter().filter(|(g, _)| g.direct)))
                    .unwrap_or_default()
            }
            (None, _) => {
                let all: Vec<String> = decls.iter().map(|(g, _)| quote(&g.declaration)).collect();
                let _ = writeln!(
                    out,
                    "/* {} is read at two types, so it is not declared: {} */",
                    comment_text(name),
                    all.join(", ")
                );
                continue;
            }
        };
        if let Some(other) = overlap.filter(|_| taken.is_empty() && !direct.iter().any(|g| g.elem))
        {
            if let Some(declaration) = string_views.get(&address) {
                let _ = writeln!(out, "{declaration}");
            } else {
                let _ = writeln!(
                    out,
                    "/* {} is overlapped by {}, so it is not declared: {} */",
                    comment_text(name),
                    comment_text(&other.to_string()),
                    quote(&chosen)
                );
            }
            continue;
        }
        let others: Vec<String> = decls
            .iter()
            .filter(|(g, _)| g.declaration != chosen)
            .map(|(g, _)| quote(&g.declaration))
            .collect();
        if others.is_empty() {
            let _ = writeln!(out, "extern {chosen};");
        } else {
            let _ = writeln!(
                out,
                "extern {chosen}; /* also used as: {} */",
                others.join(", ")
            );
        }
    }
    out
}

/// (unlace `calltargettype`) Declare each called field of a synthesized record
/// with the function-pointer type every call through it agrees on.
///
/// A record `structsynth` minted is shared by every function that names it, so
/// one function's calls cannot declare its fields; the export can, once every
/// function has said what it calls each field as. A field the calls disagree
/// about, or that some function's calls disagree about, keeps its type.
fn declare_called_fields(types: &str, results: &[FuncResult]) -> String {
    let mut agreed: BTreeMap<(&str, &str), Option<&str>> = BTreeMap::new();
    for call in results.iter().flat_map(|r| r.field_calls.iter()) {
        let entry = agreed
            .entry((call.record.as_str(), call.field.as_str()))
            .or_insert(call.declaration.as_deref());
        if *entry != call.declaration.as_deref() {
            *entry = None;
        }
    }
    if agreed.values().all(Option::is_none) {
        return types.to_string();
    }
    let mut out = String::with_capacity(types.len());
    let mut record: Option<&str> = None;
    for line in types.split_inclusive('\n') {
        if let Some(name) = line
            .strip_prefix("struct ")
            .and_then(|l| l.strip_suffix(" {\n"))
        {
            record = Some(name);
        } else if line.starts_with("};") {
            record = None;
        } else if let Some(rec) = record {
            let member = line.trim_end().strip_suffix(';').map(|d| {
                let start = d
                    .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .map_or(0, |i| i + 1);
                &d[start..]
            });
            if let Some(Some(declaration)) = member.and_then(|m| agreed.get(&(rec, m))) {
                out.push_str("    ");
                out.push_str(declaration);
                out.push_str(";\n");
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

/// (unlace `structsynth`) Drop the `struct_N` definitions this export does not use.
///
/// The type block is the whole factory in dependency order, and the factory
/// keeps every structure `structsynth` ever minted -- including the ones a later,
/// larger layout superseded, which the ledger never hands out again and the
/// convergence sweep has already moved every reader off. Left in, they are a
/// header that declares more records than the program has: `ls` O2 has 25
/// records and its factory holds 35 definitions.
///
/// The rule is syntactic and therefore safe on a surface where the sweep did not
/// run (the streaming export, which has written a body before a name can be
/// superseded): only `struct_<digits>` is eligible, and one is dropped only when
/// nothing left in the document names it -- no prototype, no body, no exported
/// variable row, and no field of a definition that is itself kept.
fn prune_unreferenced_synth_types(types: &str, results: &[FuncResult]) -> String {
    let minted: Vec<String> = synth_type_names(types);
    if minted.is_empty() {
        return types.to_string();
    }
    let mut keep: Vec<String> = minted
        .iter()
        .filter(|n| names_any_type_in(results, std::slice::from_ref(*n)))
        .cloned()
        .collect();
    // A kept definition's own fields can name another one.
    loop {
        let grown: Vec<String> = minted
            .iter()
            .filter(|n| !keep.contains(n))
            .filter(|n| {
                keep.iter()
                    .any(|k| body_of(types, k).is_some_and(|b| contains_identifier(b, n)))
            })
            .cloned()
            .collect();
        if grown.is_empty() {
            break;
        }
        keep.extend(grown);
    }
    if keep.len() == minted.len() {
        return types.to_string();
    }
    let dropped: Vec<&String> = minted.iter().filter(|n| !keep.contains(n)).collect();
    let mut out = String::with_capacity(types.len());
    let mut skipping = false;
    let mut just_dropped = false;
    for line in types.lines() {
        if skipping {
            skipping = line.trim() != "};";
            just_dropped = !skipping;
            continue;
        }
        // The blank line that separated the dropped body from the next one.
        if std::mem::take(&mut just_dropped) && line.trim().is_empty() {
            continue;
        }
        let head = line
            .strip_prefix("struct ")
            .and_then(|r| r.strip_suffix(" {"))
            .filter(|n| dropped.iter().any(|d| d.as_str() == *n));
        if head.is_some() {
            skipping = true;
            continue;
        }
        let fwd = line
            .strip_prefix("typedef struct ")
            .and_then(|r| r.split_whitespace().next())
            .filter(|n| dropped.iter().any(|d| d.as_str() == *n));
        if fwd.is_some() {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Every `struct_<digits>` the rendered type block defines a body for.
fn synth_type_names(types: &str) -> Vec<String> {
    types
        .lines()
        .filter_map(|l| l.strip_prefix("struct ").and_then(|r| r.strip_suffix(" {")))
        .filter(|n| is_synth_name(n))
        .map(str::to_string)
        .collect()
}

/// Is this the `struct_<digits>` spelling `structsynth` mints?
fn is_synth_name(n: &str) -> bool {
    n.strip_prefix("struct_")
        .is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()))
}

/// The member lines of one rendered definition, excluding its own header line.
fn body_of<'a>(types: &'a str, name: &str) -> Option<&'a str> {
    let head = format!("struct {name} {{\n");
    let at = types.find(&head)? + head.len();
    let end = types[at..].find("\n};")?;
    Some(&types[at..at + end])
}

/// Does any result name one of `names`?
fn names_any_type_in(results: &[FuncResult], names: &[String]) -> bool {
    results.iter().any(|r| names_any_type(r, names))
}

// --- .c ------------------------------------------------------------------

/// `<name>.c`: the header include + the exact `decompile-all` concatenated-C
/// rendering (`render_c` — `// Function: <name> @ <addr>` blocks, failures as
/// `(error: …)` comments).
pub fn build_c(file_name: &str, results: &[FuncResult]) -> String {
    format!("#include \"{file_name}.h\"\n\n{}", render_c(results))
}

// --- dat_ collection ------------------------------------------------------

/// Scan every decompiled function's C for `dat_<hex>` tokens — the names the
/// printer generates on the fly (`unlace_global_data_name`, `dat_{off:x}`,
/// lowercase hex) for data addresses no symbol covers.  Hand-rolled (no regex
/// dep): the char before `dat_` must not be an identifier char, the token is
/// `dat_` + 1+ lowercase-hex chars, and the char after the hex run must not
/// be an identifier char either (so a user symbol like `dat_foo` or
/// `dat_12x3` never false-positives — the printer's tokens are exact by
/// construction). Returns the presentation coordinates exactly as printed;
/// they are not engine byte offsets on a word-addressed target.
pub fn collect_dat_addrs(results: &[FuncResult]) -> BTreeSet<u64> {
    fn is_ident(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_'
    }
    let mut out = BTreeSet::new();
    for r in results {
        let Some(code) = &r.code else { continue };
        let b = code.as_bytes();
        let mut i = 0;
        while let Some(pos) = code[i..].find("dat_") {
            let start = i + pos;
            let hex_start = start + 4;
            let mut hex_end = hex_start;
            while hex_end < b.len() && matches!(b[hex_end], b'0'..=b'9' | b'a'..=b'f') {
                hex_end += 1;
            }
            let prev_ok = start == 0 || !is_ident(b[start - 1]);
            let next_ok = hex_end == b.len() || !is_ident(b[hex_end]);
            if prev_ok
                && next_ok
                && hex_end > hex_start
                && let Ok(vma) = u64::from_str_radix(&code[hex_start..hex_end], 16)
            {
                out.insert(vma);
            }
            i = hex_end.max(hex_start);
        }
    }
    out
}

// --- .asm ------------------------------------------------------------------

/// Reusable storage for the full-section disassembly sweep.
pub(crate) struct AssemblyScratch {
    pub(crate) mnem: String,
    pub(crate) body: String,
    pub(crate) raw: Vec<u8>,
    line: String,
    db_start: Option<u64>,
    db: Vec<u8>,
}

impl AssemblyScratch {
    pub(crate) fn new() -> Self {
        Self {
            mnem: String::with_capacity(16),
            body: String::with_capacity(64),
            raw: Vec::with_capacity(16),
            line: String::with_capacity(128),
            db_start: None,
            db: Vec::with_capacity(8),
        }
    }

    pub(crate) fn emit_instruction(&mut self, addr: u64, out: &mut String) {
        self.line.clear();
        write!(&mut self.line, "  {addr:08x}: ").unwrap();
        for (idx, &byte) in self.raw.iter().enumerate() {
            if idx != 0 {
                self.line.push(' ');
            }
            push_lower_hex_byte(&mut self.line, byte);
        }
        let raw_width = self.raw.len().saturating_mul(3).saturating_sub(1);
        for _ in raw_width..24 {
            self.line.push(' ');
        }
        self.line.push_str("  ");
        self.line.push_str(&self.mnem);
        for _ in self.mnem.chars().count()..10 {
            self.line.push(' ');
        }
        self.line.push(' ');
        self.line.push_str(&self.body);
        self.line.truncate(self.line.trim_end().len());
        self.line.push('\n');
        out.push_str(&self.line);
    }

    pub(crate) fn push_db(&mut self, addr: u64, byte: u8, out: &mut String) {
        if self.db_start.is_none() {
            self.db_start = Some(addr);
        }
        self.db.push(byte);
        if self.db.len() == 8 {
            self.flush_db(out);
        }
    }

    pub(crate) fn flush_db(&mut self, out: &mut String) {
        let Some(addr) = self.db_start.take() else {
            return;
        };
        self.line.clear();
        write!(&mut self.line, "  {addr:08x}: db ").unwrap();
        for (idx, &byte) in self.db.iter().enumerate() {
            if idx != 0 {
                self.line.push_str(", ");
            }
            self.line.push_str("0x");
            push_lower_hex_byte(&mut self.line, byte);
        }
        self.line.push('\n');
        out.push_str(&self.line);
        self.db.clear();
    }

    pub(crate) fn emit_unreadable(&mut self, addr: u64, out: &mut String) {
        self.line.clear();
        writeln!(&mut self.line, "  {addr:08x}: db ?? (unreadable)").unwrap();
        out.push_str(&self.line);
    }
}

fn push_lower_hex_byte(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(HEX[(byte >> 4) as usize] as char);
    out.push(HEX[(byte & 0xf) as usize] as char);
}

/// `<name>.asm`: linear sweep of every CODE section with function labels +
/// stack-var comment blocks, then the `; --- data ---` tail (named globals ∪
/// the `dat_<hex>` set, with raw bytes).
///
/// The one-shot form of [`crate::project_stream::AsmSweep`], run to completion
/// with an unbounded budget.
pub fn build_asm(
    prog: &ConsoleProgram,
    results: &[FuncResult],
    dat_addrs: &BTreeSet<u64>,
    file_name: &str,
) -> String {
    let labels = crate::project_stream::asm_labels_from_results(results);
    let mut sweep = crate::project_stream::AsmSweep::new(prog, file_name, labels);
    let mut buf: Vec<u8> = Vec::new();
    buf.extend_from_slice(sweep.header_lines().as_bytes());
    while !sweep
        .step(prog, u64::MAX, &mut buf)
        .expect("a Vec sink cannot fail")
    {}
    let mut out = String::from_utf8(buf).expect("the sweep emits UTF-8");
    emit_data_tail(prog, &prog.sections(), dat_addrs, &mut out);
    out
}

#[cfg(test)]
mod tests;

/// The per-function variable comment block: `; arg:` lines (ABI order), then
/// `; stack:` lines with the signed frame offset the decompiled name lives at.
/// A local outside the frame has no line. Empty when the function recovered no
/// variables.
pub(crate) fn var_header_lines(r: &FuncResult) -> String {
    let mut out = String::new();
    emit_var_header(r, &mut out);
    out
}

fn emit_var_header(r: &FuncResult, out: &mut String) {
    for v in r.variables.iter().filter(|v| v.is_param) {
        out.push_str(&format!("; arg:   {} ({})\n", v.name, v.type_name));
    }
    for v in r.variables.iter().filter(|v| !v.is_param) {
        let Some(off) = v.stack_offset else { continue };
        let sign = if off < 0 { '-' } else { '+' };
        out.push_str(&format!(
            "; stack: {} @ [stack{}0x{:x}] ({})\n",
            v.name,
            sign,
            off.unsigned_abs(),
            v.type_name
        ));
    }
}

/// One data-tail label: display name, byte size if a typed symbol supplied
/// one, and whether a `dat_<hex>` token also resolves here (the alias case:
/// the named symbol stays the label, the `dat_` spelling is appended so the
/// `.c` token remains greppable — `<name>:  ; 0x<addr> = dat_<hex>`).
struct DataLabel {
    name: String,
    type_size: Option<i64>,
    dat_alias: bool,
    address: Option<Address>,
}

/// `; --- data ---`: address-sorted deduped labels (named globals ∪ `dat_`
/// tokens), each with a raw-byte dump (16/line + printable-ASCII column) or an
/// `?? (uninitialized/unmapped)` line for image-backed-less ranges (.bss).
pub(crate) fn emit_data_tail(
    prog: &ConsoleProgram,
    sections: &[(u64, u64, u32)],
    dat_addrs: &BTreeSet<u64>,
    out: &mut String,
) {
    let mut data: BTreeMap<(u64, i32), DataLabel> = BTreeMap::new();
    for (name, address, type_size) in prog.global_data_symbol_addresses() {
        let display_vma = prog.output_address_offset(&address);
        let space_index = address
            .get_space()
            .map_or(i32::MAX, |space| space.get_index());
        // First named symbol at a displayed address wins (global_data_symbols
        // is address/name-sorted; duplicates at one address are aliases).
        data.entry((display_vma, space_index)).or_insert(DataLabel {
            name,
            type_size: Some(type_size),
            dat_alias: false,
            address: Some(address),
        });
    }
    let data_space_index = prog
        .arch()
        .manage()
        .get_default_data_space()
        .map_or(i32::MAX, |space| space.get_index());
    for &display_vma in dat_addrs {
        data.entry((display_vma, data_space_index))
            .and_modify(|l| l.dat_alias = true)
            .or_insert_with(|| DataLabel {
                name: format!("dat_{display_vma:x}"),
                type_size: None,
                dat_alias: false,
                address: None,
            });
    }
    if data.is_empty() {
        return;
    }

    out.push_str("\n; --- data ---\n");
    for (&(display_vma, _space_index), label) in &data {
        let byte_vma = label
            .address
            .as_ref()
            .map_or(display_vma, Address::get_offset);
        // Size: a typed symbol's datatype size; a bare `dat_` gets
        // min(gap to the next label / containing-section end, 32), floor 1.
        let size = match label.type_size {
            Some(s) if s > 0 => s as u64,
            _ => {
                let next_label = data
                    .range((display_vma.saturating_add(1), i32::MIN)..)
                    .next()
                    .map(|(&(addr, _), _)| addr);
                let sec_end = sections
                    .iter()
                    .find(|&&(sv, ss, _)| byte_vma >= sv && byte_vma < sv.saturating_add(ss))
                    .map(|&(sv, ss, _)| sv.saturating_add(ss))
                    .map(|byte_end| {
                        label
                            .address
                            .as_ref()
                            .and_then(Address::get_space)
                            .cloned()
                            .map_or(byte_end, |space| {
                                prog.output_address_offset(&Address::new(space, byte_end))
                            })
                    });
                let bound = [next_label, sec_end]
                    .into_iter()
                    .flatten()
                    .filter(|&b| b > display_vma)
                    .map(|b| b - display_vma)
                    .min()
                    .unwrap_or(DAT_SIZE_CAP);
                bound.clamp(1, DAT_SIZE_CAP)
            }
        };
        out.push('\n');
        if label.dat_alias {
            out.push_str(&format!(
                "{}:  ; 0x{display_vma:x} = dat_{display_vma:x}\n",
                label.name
            ));
        } else {
            out.push_str(&format!("{}:  ; 0x{display_vma:x}\n", label.name));
        }
        let bytes = match label.address.as_ref() {
            Some(address) => prog.read_bytes_at(address, size as usize),
            None => prog.read_bytes(byte_vma, size as usize),
        };
        match bytes {
            Some(bytes) => {
                for (row, chunk) in bytes.chunks(16).enumerate() {
                    let hex = chunk
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let ascii: String = chunk
                        .iter()
                        .map(|&b| {
                            if (0x20..0x7f).contains(&b) {
                                b as char
                            } else {
                                '.'
                            }
                        })
                        .collect();
                    let byte_offset = byte_vma + row as u64 * 16;
                    let display_offset = match label.address.as_ref() {
                        Some(address) => {
                            let space = address
                                .get_space()
                                .cloned()
                                .expect("mapped data label has an address space");
                            let row_address = Address::new(space, byte_offset);
                            prog.output_address_offset(&row_address)
                        }
                        None => display_vma + row as u64 * 16,
                    };
                    out.push_str(&format!("  {display_offset:08x}: {hex:<47}  |{ascii}|\n"));
                }
            }
            None => {
                out.push_str(&format!(
                    "  {display_vma:08x}: ?? (uninitialized/unmapped, {size} bytes)\n"
                ));
            }
        }
    }
}

// --- README.md ---------------------------------------------------------------

/// One row of the README's section table.
#[derive(Debug, Clone)]
pub struct ReadmeSectionRow {
    pub name: String,
    pub vma: u64,
    pub size: u64,
    pub kind: String,
}

/// Everything the README says about the binary, as plain owned data.
///
/// Snapshotted from the `ConsoleProgram` on the thread that owns it
/// ([`Self::snapshot`]), so a streamed export can keep rewriting its README from
/// a writer thread that never sees the program.
#[derive(Debug, Clone, Default)]
pub struct ReadmeFacts {
    /// The path string printed in the `| Path |` row (the CLI passes the
    /// canonicalized on-disk path; the wasm front-end a virtual name).
    pub path_label: String,
    /// The base name the artifacts are named after.
    pub file_name: String,
    /// `None` when the file could not be stat'd, which prints as `?`.
    pub file_size: Option<u64>,
    /// The loader's description line.  `None` before the program is loaded, and
    /// every program-derived row then prints `pending`.
    pub description: Option<String>,
    /// The image entry point, resolved through the inventory so an ARM entry
    /// carrying the Thumb mode bit prints at the even address the rest of the
    /// export uses.
    pub entry: Option<u64>,
    pub sections: Vec<ReadmeSectionRow>,
}

impl ReadmeFacts {
    /// The facts known before the program is loaded: the path and its size.
    pub fn pending(binary_path: &Path, path_label: &str, file_name: &str) -> Self {
        Self {
            path_label: path_label.to_string(),
            file_name: file_name.to_string(),
            file_size: std::fs::metadata(binary_path).map(|m| m.len()).ok(),
            description: None,
            entry: None,
            sections: Vec::new(),
        }
    }

    /// The facts a loaded program carries: [`Self::pending`] plus the
    /// architecture, entry point and section table.
    pub fn snapshot(
        binary_path: &Path,
        path_label: &str,
        file_name: &str,
        prog: &ConsoleProgram,
    ) -> Self {
        let metadata = prog.image_metadata();
        Self {
            description: Some(prog.description().to_string()),
            entry: metadata.and_then(|value| value.entry).map(|vma| {
                prog.find_entry_at(vma)
                    .map_or(vma, |entry| entry.addr.get_offset())
            }),
            sections: metadata
                .map(|value| {
                    value
                        .sections
                        .iter()
                        .map(|section| ReadmeSectionRow {
                            name: section.name.clone(),
                            vma: section.vma,
                            size: section.size,
                            kind: section.kind.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            ..Self::pending(binary_path, path_label, file_name)
        }
    }
}

/// The README's function tally.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadmeCounts {
    pub total: usize,
    pub ok: usize,
    pub failed: usize,
}

impl ReadmeCounts {
    pub fn of(results: &[FuncResult]) -> Self {
        let ok = results.iter().filter(|r| r.error.is_none()).count();
        Self {
            total: results.len(),
            ok,
            failed: results.len() - ok,
        }
    }
}

/// Which export the README describes: the artifacts differ, so the file
/// inventory does too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadmeLayout {
    /// A whole-binary export written in one go, `index.jsonl` included.
    Standard,
    /// The same artifacts returned as one document (the wasm `project`
    /// command), which carries no `index.jsonl`.
    Document,
    /// A `--stream` export: decompile-ordered `.c`, `.asm` variable comments in
    /// their own section, plus `index.jsonl` and `.streaming`.
    Streamed,
    /// A running `--progress` export: the [`Self::Standard`]
    /// artifacts, written when it completes, behind a live `index.jsonl` feed and
    /// `.streaming`.  A completed one writes the [`Self::Standard`] README.
    Progress,
}

/// Which phase a streamed export is in — the `phase` field of `.streaming`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamPhase {
    /// Loading and analyzing the binary; nothing but the README exists yet.
    #[default]
    Loading,
    /// Functions are being decompiled and appended.
    Decompiling,
    /// Every function is in; the type block and the `.asm` tails are being written.
    Finalizing,
    /// The run gave up; `error` says why.
    Failed,
}

impl StreamPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            StreamPhase::Loading => "loading",
            StreamPhase::Decompiling => "decompiling",
            StreamPhase::Finalizing => "finalizing",
            StreamPhase::Failed => "failed",
        }
    }
}

/// How far the `.asm` sweep has got — the `asm` field of `.streaming`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AsmPhase {
    #[default]
    Pending,
    Sweeping,
    Complete,
}

impl AsmPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            AsmPhase::Pending => "pending",
            AsmPhase::Sweeping => "sweeping",
            AsmPhase::Complete => "complete",
        }
    }
}

/// A streamed export's progress, as the in-progress README and `.streaming`
/// report it.
#[derive(Debug, Clone, Default)]
pub struct StreamProgress {
    pub phase: StreamPhase,
    /// Worker processes actually in use (1 when the run is serial); the number
    /// requested until the pool that answers opens.
    pub jobs: usize,
    /// Targets selected; `None` until the load resolves them.
    pub total: Option<usize>,
    /// Results written so far, failures included.
    pub done: usize,
    /// How many of `done` are error records.
    pub failed: usize,
    pub asm: AsmPhase,
    pub error: Option<String>,
    pub elapsed_s: u64,
    /// Have the `.c` / `.h` / `.asm` / `index.jsonl` been created yet?  A run
    /// that failed before they were has no inventory to describe: the folder
    /// holds this README and the status file, and nothing else.
    pub artifacts: bool,
}

impl StreamProgress {
    fn counts(&self) -> Option<ReadmeCounts> {
        self.total.map(|total| ReadmeCounts {
            total,
            ok: self.done.saturating_sub(self.failed),
            failed: self.failed,
        })
    }
}

/// `README.md`: binary metadata (file size, arch id, entry point + sections),
/// function counts, and the artifact inventory / labeling conventions.
///
/// `path_label` is the path string printed in the `| Path |` row (the CLI
/// passes `binary_path.display()`; the wasm front-end a virtual name);
/// `binary_path` itself is read for the file size.
pub fn build_readme(
    binary_path: &Path,
    path_label: &str,
    file_name: &str,
    prog: &ConsoleProgram,
    results: &[FuncResult],
    layout: ReadmeLayout,
) -> String {
    let facts = ReadmeFacts::snapshot(binary_path, path_label, file_name, prog);
    render_readme(&facts, Some(ReadmeCounts::of(results)), layout)
}

/// Render a README from snapshotted facts.  `counts` is `None` while the target
/// set is still unknown, which prints the function tally as `pending`.
pub fn render_readme(
    facts: &ReadmeFacts,
    counts: Option<ReadmeCounts>,
    layout: ReadmeLayout,
) -> String {
    render_readme_inner(facts, counts, layout, None)
}

/// The README of an export that is still running: [`render_readme`] with a
/// banner and a streaming-status section around it.
pub fn render_readme_streaming(
    facts: &ReadmeFacts,
    progress: &StreamProgress,
    layout: ReadmeLayout,
) -> String {
    // Nothing was created, so there is nothing to inventory: a file list naming
    // a `.c` that does not exist, and a guide to reading artifacts that were
    // never written, is worse than no README at all.
    if progress.phase == StreamPhase::Failed && !progress.artifacts {
        return render_readme_stillborn(facts, progress);
    }
    // A failed export is not still streaming: the banner would contradict the
    // `| Phase | failed |` row two lines under it.
    let banner = (progress.phase != StreamPhase::Failed).then_some(
        "**This export is still streaming** — `.streaming` exists until every artifact is \
         final; files are appended / rewritten while it does.",
    );
    let mut out = render_readme_inner(facts, progress.counts(), layout, banner);
    out.push_str(&render_streaming_status(progress));
    out.push_str(&render_streaming_caveats(facts, layout));
    out
}

/// The README of an export that failed before it created anything: what the
/// binary was, what is actually in the folder, and why the run stopped.
fn render_readme_stillborn(facts: &ReadmeFacts, progress: &StreamProgress) -> String {
    let mut out = format!("# {} — unlace project export\n\n", facts.file_name);
    out.push_str(
        "**This export failed before it wrote anything.** The folder holds this file and \
         `.streaming`, which records the error; no `.c`, `.h`, `.asm` or `index.jsonl` was \
         created. Fix the cause and re-run the export.\n\n",
    );
    out.push_str("## Binary\n\n");
    out.push_str("| Field | Value |\n|---|---|\n");
    out.push_str(&format!("| Path | `{}` |\n", facts.path_label));
    out.push_str(&format!(
        "| File size | {} bytes |\n",
        facts
            .file_size
            .map_or_else(|| "?".to_string(), |size| size.to_string())
    ));
    out.push_str(&render_streaming_status(progress));
    out
}

fn render_readme_inner(
    facts: &ReadmeFacts,
    counts: Option<ReadmeCounts>,
    layout: ReadmeLayout,
    banner: Option<&str>,
) -> String {
    let file_name = &facts.file_name;
    let file_size = facts
        .file_size
        .map_or_else(|| "?".to_string(), |size| size.to_string());

    let mut out = String::new();
    out.push_str(&format!("# {file_name} — unlace project export\n\n"));
    if let Some(banner) = banner {
        out.push_str(banner);
        out.push_str("\n\n");
    }
    match layout {
        ReadmeLayout::Standard | ReadmeLayout::Document => out.push_str("Generated by unlace.\n\n"),
        ReadmeLayout::Streamed => out.push_str("Generated by unlace (streamed).\n\n"),
        ReadmeLayout::Progress => out.push_str("Generated by unlace (progress).\n\n"),
    }
    out.push_str("## Binary\n\n");
    out.push_str("| Field | Value |\n|---|---|\n");
    out.push_str(&format!("| Path | `{}` |\n", facts.path_label));
    out.push_str(&format!("| File size | {file_size} bytes |\n"));
    match &facts.description {
        Some(description) => out.push_str(&format!("| Architecture | `{description}` |\n")),
        None => out.push_str("| Architecture | pending |\n"),
    }
    match (&facts.description, facts.entry) {
        (None, _) => out.push_str("| Entry point | pending |\n"),
        (Some(_), Some(entry)) => out.push_str(&format!("| Entry point | `0x{entry:x}` |\n")),
        (Some(_), None) => out.push_str("| Entry point | unavailable |\n"),
    }
    match counts {
        Some(counts) => out.push_str(&format!(
            "| Functions | {} total, {} decompiled, {} failed |\n",
            counts.total, counts.ok, counts.failed
        )),
        None => out.push_str("| Functions | pending |\n"),
    }

    if !facts.sections.is_empty() {
        out.push_str("\n## Sections\n\n");
        out.push_str("| Name | Address | Size | Kind |\n|---|---|---|---|\n");
        for section in &facts.sections {
            out.push_str(&format!(
                "| `{}` | `0x{:x}` | `0x{:x}` | {} |\n",
                section.name, section.vma, section.size, section.kind
            ));
        }
    }

    out.push_str("\n## Files\n\n");
    match layout {
        ReadmeLayout::Standard | ReadmeLayout::Document | ReadmeLayout::Progress => out.push_str(&format!(
            "- `{file_name}.c` — every decompiled function, address-ordered, each under a\n\
             \x20 `// Function: <name> @ <addr>` header (failures appear as\n\
             \x20 `// Function: <name> @ <addr>  (error: ...)` comments). Includes `{file_name}.h`.\n"
        )),
        ReadmeLayout::Streamed => out.push_str(&format!(
            "- `{file_name}.c` — every decompiled function, each under a\n\
             \x20 `// Function: <name> @ <addr>` header (failures appear as\n\
             \x20 `// Function: <name> @ <addr>  (error: ...)` comments). Includes `{file_name}.h`.\n\
             \x20 The blocks are in DECOMPILE order, not address order: the entry point and the\n\
             \x20 functions it reaches first, then the rest address-ordered. Under `--jobs N`\n\
             \x20 the interleaving is worker completion order and is not reproducible run to\n\
             \x20 run; `index.jsonl` is the address-to-offset index.\n"
        )),
    }
    out.push_str(&format!(
        "- `{file_name}.h` — recompilation aid: the generated core-typedef prelude (the\n\
         \x20 Ghidra/unlace `undefined` family included), the user-defined type definitions\n\
         \x20 recovered during decompilation, and one prototype per decompiled function\n\
         \x20 (token-identical to its `.c` definition line). Compile it for the target's\n\
         \x20 data model — the prelude names the pointer width — or a recovered aggregate\n\
         \x20 with a pointer member lays out differently here than in the binary.\n"
    ));
    match layout {
        ReadmeLayout::Standard | ReadmeLayout::Document | ReadmeLayout::Progress => {
            out.push_str(&format!(
                "- `{file_name}.asm` — labeled linear disassembly of every code section. Function\n\
             \x20 labels match the `.c` names exactly (`main:`, `sub_<addr>:`); under each label\n\
             \x20 a comment block maps the decompiled variables to their storage\n\
             \x20 (`; arg: <name> (<type>)`, `; stack: <name> @ [stack-0x18] (<type>)`).\n\
             \x20 Undecodable bytes appear as `db` lines. The `; --- data ---` tail labels the\n\
             \x20 named globals and every `dat_<hex>` address the `.c` references, with raw\n\
             \x20 bytes (`??` for unmapped/.bss ranges).\n"
            ))
        }
        ReadmeLayout::Streamed => out.push_str(&format!(
            "- `{file_name}.asm` — labeled linear disassembly of every code section. Function\n\
             \x20 labels match the `.c` names exactly (`main:`, `sub_<addr>:`); undecodable\n\
             \x20 bytes appear as `db` lines. The disassembly is swept before the decompile\n\
             \x20 finishes, so the variable comment blocks a non-stream export prints under\n\
             \x20 each label are appended in a `; --- variables ---` section instead\n\
             \x20 (`; arg: <name> (<type>)`, `; stack: <name> @ [stack-0x18] (<type>)`), ahead\n\
             \x20 of the `; --- data ---` tail. That tail labels the named globals and every\n\
             \x20 `dat_<hex>` address the `.c` references, with raw bytes (`??` for\n\
             \x20 unmapped/.bss ranges).\n"
        )),
    }
    if layout == ReadmeLayout::Standard {
        out.push_str(
            "- `index.jsonl` — one JSON object per function, in the `.c`'s address order:\n\
             \x20 `{\"seq\", \"name\", \"addr\", \"size\", \"c_offset\", \"c_len\", \"error\"}`.\n\
             \x20 `c_offset`/`c_len` slice the `.c` to exactly that function's block.\n",
        );
    }
    if layout == ReadmeLayout::Streamed {
        out.push_str(
            "- `index.jsonl` — one JSON object per function, appended after that function's\n\
             \x20 `.c` block is written: `{\"seq\", \"name\", \"addr\", \"size\", \"c_offset\",\n\
             \x20 \"c_len\", \"error\"}`. `c_offset`/`c_len` slice the `.c` to exactly that\n\
             \x20 block, so the line is also the proof the block is complete.\n\
             - `.streaming` — present only while the export is running: a JSON status file\n\
             \x20 (`schema`, `phase`, `pid`, timestamps, counts, `asm`, `error`), rewritten as\n\
             \x20 the run progresses and removed when it succeeds. A `failed` phase records\n\
             \x20 why the run stopped; a `.streaming` left behind with a dead `pid` and no\n\
             \x20 `failed` phase means the run was killed.\n",
        );
    }
    if layout == ReadmeLayout::Progress {
        out.push_str(
            "- `index.jsonl` — one JSON object per function: `{\"seq\", \"name\", \"addr\",\n\
             \x20 \"size\", \"c_offset\", \"c_len\", \"error\"}`. While the export runs it is a\n\
             \x20 feed, a line appended as each function's first decompile finishes, in\n\
             \x20 completion order and with `c_offset`/`c_len` null; when the export completes\n\
             \x20 it is replaced by the address-ordered index whose `c_offset`/`c_len` slice\n\
             \x20 the `.c` to exactly that function's block.\n\
             - `.streaming` — present only while the export is running: a JSON status file\n\
             \x20 (`schema`, `phase`, `pid`, timestamps, counts, `asm`, `error`), rewritten as\n\
             \x20 the run progresses and removed when it succeeds. A `failed` phase records\n\
             \x20 why the run stopped; a `.streaming` left behind with a dead `pid` and no\n\
             \x20 `failed` phase means the run was killed.\n",
        );
    }
    out.push_str(&format!(
        "- `README.md` — this file.\n\
         \n\
         ## Labeling conventions\n\n\
         - Functions without a symbol name keep the generated `sub_<addr>` /\n\
         \x20 `FUN_<addr>` name in both `{file_name}.c` and `{file_name}.asm` — the label in the\n\
         \x20 `.asm` is the anchor for the same function in the `.c`.\n\
         - Unnamed data referenced by the C appears as `dat_<hex>` (the hex is the VMA);\n\
         \x20 the same spelling labels the bytes in the `.asm` data tail. When a named\n\
         \x20 global covers that address the symbol name stays the label and the `dat_`\n\
         \x20 spelling is appended: `<name>:  ; 0x<addr> = dat_<hex>`.\n"
    ));
    out
}

fn render_streaming_status(progress: &StreamProgress) -> String {
    let mut out = String::from("\n## Streaming status\n\n| Field | Value |\n|---|---|\n");
    out.push_str(&format!("| Phase | {} |\n", progress.phase.as_str()));
    out.push_str(&format!("| Elapsed | {}s |\n", progress.elapsed_s));
    out.push_str(&format!("| Workers | {} |\n", progress.jobs));
    match progress.total {
        Some(total) => out.push_str(&format!(
            "| Functions written | {} of {total} ({} failed) |\n",
            progress.done, progress.failed
        )),
        None => out.push_str("| Functions written | pending |\n"),
    }
    out.push_str(&format!("| Disassembly | {} |\n", progress.asm.as_str()));
    if let Some(error) = &progress.error {
        out.push_str(&format!("| Error | {error} |\n"));
    }
    out
}

/// How to read artifacts that are still being written — printed only when there
/// are artifacts to read.
fn render_streaming_caveats(facts: &ReadmeFacts, layout: ReadmeLayout) -> String {
    let file_name = &facts.file_name;
    let mut out = String::new();
    if layout == ReadmeLayout::Progress {
        out.push_str(&format!(
            "\nWhile `.streaming` exists the export is incomplete:\n\n\
             - `{file_name}.c`, `{file_name}.h` and `{file_name}.asm` do not exist yet; they are\n\
             \x20 written once, when every function is in, exactly as an export without\n\
             \x20 `--progress` writes them.\n\
             - `index.jsonl` is the progress feed: one line per finished function, in the\n\
             \x20 order they finished, ignoring a last line with no newline. Its `error` is\n\
             \x20 the first decompile's; the final index, written at the end, is authoritative.\n"
        ));
        return out;
    }
    out.push_str(&format!(
        "\nWhile `.streaming` exists the export is incomplete:\n\n\
         - `{file_name}.c` and `{file_name}.asm` are append-only and may end mid-block; a\n\
         \x20 line in `index.jsonl` is what says a `.c` block is whole.\n\
         - `{file_name}.h` and `README.md` are rewritten whole every time, so they are always\n\
         \x20 readable — but the `.h` carries no type definitions until the export completes,\n\
         \x20 and until then it does not compile against the `.c`.\n\
         - Function blocks already written are never rewritten: a `.c` offset stays valid.\n"
    ));
    out
}
