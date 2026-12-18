//! The program-prep analysis-pass interface.
//!
//! Generalizes the de-facto contract already used by [`crate::loader::elf_plt`]
//! (`resolve_plt_imports(&object::File) -> Vec<PltSym>`): a focused module that
//! reads the parsed object and produces a flat, deduplicated set of *facts*,
//! never panicking and never failing -- it only ever contributes *more*
//! knowledge (names, types, entries). A driver merges the facts from all enabled
//! passes and commits them once into the engine's symbol/type tables.
//!
//! This is the boundary every new analysis (string detection, demangling, DWARF,
//! function-start discovery, library prototypes, ...) plugs into; see
//! `docs/missing-analyses.md` for the roadmap. The concrete passes will land as
//! `loader`/`analyzers/*` modules implementing [`AnalysisPass`].

use unlace_decomp::architecture::Architecture;
use unlace_decomp::symbolnamechars::{NameChars, sanitize_symbol_name};

use crate::listing::Listing;
use crate::loadimage_object::ObjectLoadImage;

/// The phase a pass feeds, mirroring the unlace phase model (`docs/phases.md`).
/// Program-prep analyses are P0/P1; a few (e.g. jump-table post-typing
/// refinement) feed back into P2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// P0 -- knowledge & configuration plane (symbol DB facts).
    P0,
    /// P1 -- image & code partition (the loader/analyzer tier).
    P1,
    /// P2 -- flow & op-graph recovery (post-typing feedback).
    P2,
}

/// What kind of symbol a [`SymFact`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymKind {
    /// A function entry point.
    Function,
    /// A typed/untyped data object.
    Data,
}

/// A recovered symbol fact: an address gets a name.
#[derive(Clone, Debug)]
pub struct SymFact {
    /// Virtual address the symbol is at.
    pub addr: u64,
    /// The recovered (already demangled, if applicable) name.
    pub name: String,
    /// Function vs data.
    pub kind: SymKind,
}

/// A named data global: a symbol-table / DWARF data object at `addr` whose
/// storage spans `size` bytes.
///
/// Distinct from a plain [`SymFact`]`{Data}`: it carries the object's **byte
/// size** so the commit can map a covering `SymbolEntry` of the right extent.
/// A `SymFact{Data}` is installed with a size-1 code type, so a 4-/8-byte
/// memory access (`mov [max_width], eax`) queries `queryContainer(addr, 4)` and
/// finds nothing — the global renders `dat_<addr>` instead of `max_width`. This
/// fact maps the symbol with an `undefined<size>` type so the container query
/// matches at the real access width. Matches how **IDA Pro / Ghidra** name data
/// globals from the symbol table (`ApplyDataArchiveAnalyzer` / the symtab import).
///
/// Produced by the DWARF pass (top-level `DW_TAG_variable` with `DW_OP_addr`),
/// which resolves the variable's `DW_AT_type` to its byte size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataObjectFact {
    /// Virtual address of the data object.
    pub addr: u64,
    /// The recovered symbol name.
    pub name: String,
    /// Byte size of the object's storage (from `DW_AT_type`), `>= 1`.
    pub size: u32,
}

/// A detected NUL-terminated string literal: a `char[len]` data object at `addr`.
///
/// `len` is the byte length **including** the terminating NUL (visible chars + 1),
/// matching what `DataUtilities.createData` / a `char[N]` array should span — the
/// length the commit boundary passes to `get_type_array` so the printer renders the
/// literal.  Produced by [`crate::strings`] (the unlace analog of Ghidra's
/// `StringsAnalyzer`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StringFact {
    /// Virtual address of the first string byte.
    pub addr: u64,
    /// Array length in bytes, including the trailing NUL (visible_len + 1).
    pub len: u32,
}

/// (unlace `blobs`) An embedded image or archive: `len` bytes at `addr` that
/// walk as one whole file of `kind`. The commit plants it as `<kind>_<addr>`,
/// an `unsigned char[len]`, wherever no symbol already covers the address.
/// Produced by [`crate::analyzers::blobs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlobFact {
    /// Virtual address of the file's first byte.
    pub addr: u64,
    /// The file's exact length in bytes.
    pub len: u64,
    /// Which container it is.
    pub kind: crate::analyzers::blobs::BlobKind,
}

/// A Mach-O Core Foundation constant string (`__cfstring` entry). The entry is a
/// `CFString` struct (isa, flags, char pointer, length); `bytes` is the UTF-8 of
/// the string its char pointer targets, already resolved through chained fixups
/// and UTF-16-decoded when the flags say so. The commit seam types the entry an
/// opaque `struct __CFString` (whose pointer is `CFStringRef`) and pre-seeds the
/// `StringManager` at `addr` with `bytes`, so a reference to the entry renders the
/// string literal instead of `dat_<addr>`.
/// Produced by [`crate::analyzers::cfstring`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CFStringFact {
    /// Virtual address of the `__cfstring` entry (the struct, not its char data).
    pub addr: u64,
    /// The UTF-8 string bytes (no trailing NUL), the entry's char pointer resolved.
    pub bytes: Vec<u8>,
    /// Byte span of the entry (four pointer words). The type the commit plants
    /// covers exactly this span: sized from the string, a long one would overrun
    /// the next entry and hide it.
    pub size: u32,
}

/// A processor-context decode-mode paint: set context variable `var` to `value`
/// starting at `addr` (up to the next change point, or — if `end` is set — over
/// the explicit `[addr, end)` range). Produced by [`crate::loader::arm_markers`]
/// (the unlace analog of ARM's `ARM_ElfExtension`/`ArmSymbolAnalyzer` `TMode`
/// painting) and applied by the console's `commit_analysis_output` via the
/// engine's `ContextDatabase` (`set_variable` / `set_variable_region`, the exact
/// analog of Ghidra's `programContext.setValue(TMode, …)`).
///
/// `var` is a `&'static str` because the only producer paints SLEIGH-defined
/// context registers known at compile time (`"TMode"`); the commit boundary swallows
/// a "variable not registered" error so painting a var the active language does
/// not define (e.g. `TMode` on x86-64) is a faithful no-op.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextPaint {
    /// Virtual address the paint starts at (already normalized — e.g. the Thumb
    /// FUNC LSB is masked off before this is emitted).
    pub addr: u64,
    /// Optional explicit end (exclusive) of the painted range. `None` paints from
    /// `addr` to the next change point (Ghidra's per-symbol `setValue(v,a,a,val)`
    /// point-set shape); `Some(end)` paints the bounded range `[addr, end)`.
    pub end: Option<u64>,
    /// The SLEIGH context variable name to paint (e.g. `"TMode"`).
    pub var: &'static str,
    /// The (unshifted) value to set.
    pub value: u32,
}

/// A function the known-no-return list matched: the engine should mark its
/// FunctionSymbol no-return. Produced by [`crate::loader::noreturn`] (the unlace
/// analog of Ghidra's `NoReturnFunctionAnalyzer`, "Known").
///
/// Carries the symbol **address** as well as the matched name. The address is the
/// stable key: demangling renames the funcsym before it is installed (a mangled
/// C++ no-return symbol like `_ZSt9terminatev` becomes `std::terminate` in scope
/// `std`), so a name-based commit (`query_global_function("_ZSt9terminatev")`)
/// misses it. The commit instead resolves the FunctionSymbol by address
/// (`Database::find_function_across_scopes(addr)`) — the same address the funcsym
/// was installed at — and only falls back to the name path when the address does
/// not resolve. Mirrors how `CallFixupAnalyzer`/`NoReturnFunctionAnalyzer` operate
/// on the already-installed function object, not on the raw symbol string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoReturnFact {
    /// Virtual address of the matched function symbol (the install address; stable
    /// across demangling).
    pub addr: u64,
    /// The matched function's original (pre-demangle) symbol name — the fallback
    /// resolution key when no function is installed at `addr` (e.g. an import that
    /// only exists as a PLT-named stub).
    pub name: String,
}

/// A named, typed function-LOCAL recovered from DWARF (`DW_TAG_variable` /
/// `DW_TAG_formal_parameter` with a `DW_OP_fbreg` stack location), to be installed
/// in the owning function's stack scope so the decompiler renders `int count`
/// instead of `local_1c`. Produced by [`crate::dwarf`] (subtask 3 — the unlace
/// analog of `DWARFFunctionImporter.processSubprogram`'s `commitLocal` loop +
/// `DWARFVariable.readLocalVariableStorage`).
///
/// `stack_offset` is already in **unlace stack-space coordinates** (the same space
/// the console `map addr s<off> ...` directive addresses): the producing pass has
/// applied the per-arch `call_frame_cfa` constant to the raw `DW_OP_fbreg` offset
/// (`stack_offset = call_frame_cfa + fbreg`, faithful to Ghidra's
/// `DWARFExpressionEvaluator` — `DW_OP_call_frame_cfa` pushes a stack varnode at
/// `getCallFrameCFA()`, then `DW_OP_fbreg` adds the LEB128 offset; see
/// `x86-64.dwarf` `<call_frame_cfa value="8"/>`). It is the raw (signed) stack
/// offset; the commit boundary wraps it to the stack space's unsigned address.
///
/// The commit parks each fact on its owning function (keyed by `func_addr`) and
/// re-seeds it into the freshly-rebuilt `Funcdata`'s `ScopeLocal` at decompile
/// time via the same `seed_mapped_symbols` path the console `map addr` directive
/// uses — a typelock|namelock stack symbol. Bound to the real-ELF DWARF path
/// (gated on the `dwarf` pass flag); the XML datatest path never produces one.
#[derive(Clone, Debug)]
pub struct LocalFact {
    /// Virtual address of the OWNING function's entry (`DW_AT_low_pc`); the key the
    /// commit uses to attach the local to the right function's stack scope.
    pub func_addr: u64,
    /// The DWARF source name of the local (e.g. `file`, `elf_header`).
    pub name: String,
    /// The recovered unlace [`Datatype`](unlace_decomp::dtype::Datatype), mapped from
    /// the variable's `DW_AT_type` DIE by the typed-signature path's mapper.
    pub type_: std::rc::Rc<unlace_decomp::dtype::Datatype>,
    /// The stack offset in unlace stack-space coordinates (`call_frame_cfa + fbreg`),
    /// signed; the commit wraps it to the unsigned stack address.
    pub stack_offset: i64,
    /// (unlace `dwarf_cfa_calib`) The owning function's `.eh_frame` `CFA = RBP + k` constant
    /// (x86-64 only); `None` when the function has no frame-pointer rule.
    pub cfa_rbp_delta: Option<i64>,
    /// (unlace `dwarf_cfa_calib`) Whether this local may be shifted: a scalar `DW_TAG_variable`
    /// (not a parameter, not an aggregate). The archived driver kept those raw.
    pub cfa_shiftable: bool,
}

/// (unlace `dwarfbreglocals`) A DWARF local whose value the location states
/// inline (`DW_OP_implicit_value`): its name, its type and the value's bytes,
/// least significant first.
#[derive(Clone, Debug)]
pub struct ConstLocalFact {
    pub func_addr: u64,
    pub name: String,
    pub type_: std::rc::Rc<unlace_decomp::dtype::Datatype>,
    pub value: Vec<u8>,
}

/// (unlace `dwarfscopes`) A DWARF local variable held in a register from `start` on.
#[derive(Clone, Debug)]
pub struct RegLocalFact {
    /// Entry of the function the variable belongs to.
    pub func_addr: u64,
    pub name: String,
    pub type_: std::rc::Rc<unlace_decomp::dtype::Datatype>,
    /// The DWARF register number.
    pub dwarf_reg: u16,
    /// The SLEIGH register name (filled by the DWARF pass for the image's ABI).
    pub reg: String,
    /// The PC from which the variable lives in the register.
    pub start: u64,
}

/// (unlace `libctypes`) A data symbol whose TYPE the analysis tier knows outright:
/// the address, the name it is installed under, and the recovered type.
///
/// The one producer today is
/// [`crate::protos::libctypes::LibcTypesPass`]'s stdio-stream step. Where
/// [`DataObjectFact`] and the loader's `.dynsym` data stream give an object a
/// NAME and leave its type to propagation, a stream slot's type is a
/// declaration: a `stdout` the dynamic linker fills is a `FILE *`, whatever the
/// one function in front of the analyst happens to do with it.
///
/// The commit (`engine.rs::commit_analysis_output`) maps each through
/// `add_symbol_mapped` with `typelock | namelock`, ahead of the loader data
/// stream so the typed claim wins the address and behind the DWARF globals and
/// the string literals so a richer source keeps it.
#[derive(Clone, Debug)]
pub struct TypedDataFact {
    /// Virtual address of the object.
    pub addr: u64,
    /// The name the symbol is installed under.
    pub name: String,
    /// The recovered unlace [`Datatype`](unlace_decomp::dtype::Datatype) for the
    /// object at that address.
    pub type_: std::rc::Rc<unlace_decomp::dtype::Datatype>,
}

/// (unlace `swifttypes`) One register-pinned parameter of the function at
/// `func_addr`: slot `index` is `name`, of `type_`, in register `reg`. The
/// commit resolves the register through the language and seeds the
/// function's decompile with it as a `map param` would, so the function is
/// decompiled with that parameter locked and the rest recovered. For a
/// convention no model describes (Swift's `self` in `x20` / `r13`).
#[derive(Clone, Debug)]
pub struct ParamLockFact {
    pub func_addr: u64,
    pub index: i32,
    pub name: String,
    pub reg: &'static str,
    pub type_: std::rc::Rc<unlace_decomp::dtype::Datatype>,
}

/// (unlace `swiftcall`) A symbol-named Swift member's declared prototype:
/// `pieces` under `model`, with the parameter at `self_slot` (the last one)
/// pinned to `self_reg`, the `swiftself` register, which the commit resolves
/// and stores as the prototype's explicit input storage.
#[derive(Clone, Debug)]
pub struct SwiftDeclaredFact {
    pub func_addr: u64,
    pub model: &'static str,
    pub self_slot: Option<i32>,
    pub self_reg: &'static str,
    /// A struct instance member's `self` by value, the form the prototype
    /// takes when the body does not read `swiftself` first (see
    /// `analyzers::swift::self_first`).
    pub exploded_self: Option<std::rc::Rc<unlace_decomp::dtype::Datatype>>,
    pub pieces: unlace_decomp::fspec::PrototypePieces,
}

/// (unlace `swifttypes`) The facts the Swift type-layout arm produces, kept
/// apart so the commit can drop them whole under `option swifttypes off`:
/// the typed metadata records, the accessor prototypes and the
/// register-pinned `self` parameters. (The layouts themselves are interned
/// in the type factory as the pass builds them; unreferenced, they change
/// nothing.)
#[derive(Default, Clone, Debug)]
pub struct SwiftTypeFacts {
    pub typed_data: Vec<TypedDataFact>,
    pub prototypes: Vec<unlace_decomp::fspec::PrototypePieces>,
    pub param_locks: Vec<ParamLockFact>,
    /// (unlace `swiftcall`) The calling convention of each method, initializer
    /// and accessor, and the name and type of its `self`.
    pub models: Vec<ModelFact>,
    pub input_hints: Vec<InputHintFact>,
    /// (unlace `swiftcall`) Declared prototypes from mangled names.
    pub declared: Vec<SwiftDeclaredFact>,
    /// Swift functions of a module, no type's members, by entry address: a
    /// call to one passes no `self` and leaves `swiftself` as it was.
    pub no_self: Vec<u64>,
    /// The `swiftself` and `swifterror` registers, once a convention is bound.
    pub regs: Option<(&'static str, &'static str, &'static str)>,
    /// (unlace `swiftcall`) The imports whose names say `async`, with whether
    /// they throw.
    pub async_imports: Vec<(String, bool)>,
    /// (unlace `swiftcall`) The runtime's `swiftasync` entry points, by name.
    pub runtime_context: Vec<crate::analyzers::swift::swiftruntime::ContextProto>,
    /// (unlace `swiftdispatch`) The implementations each typed witness-table
    /// row and vtable slot reaches.
    pub dispatch: Option<unlace_decomp::swiftslots::SwiftSlots>,
}

/// (unlace `swiftasync`) One Swift `async` function: the entry `root` and the
/// partial functions it was split into at its suspension points, which share
/// the frame the async context register points at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AsyncChainFact {
    pub root: u64,
    /// The `swiftasync` register, as the language names it.
    pub context_reg: &'static str,
    /// The context size the function's async function pointer (`…Tu`) states.
    pub context_size: Option<u32>,
    /// The partials in resume order (Swift's own index, 1-based like the
    /// demangler's `await_resume_N`).
    pub partials: Vec<AsyncPartialFact>,
    /// The frame's slots past its header, `(offset, size)`, sorted and disjoint.
    pub slots: Vec<(u32, u32)>,
    /// The slots that keep a callee's context (a `swift_task_alloc` result).
    pub context_slots: Vec<u32>,
    /// Every suspension point of the chain.
    pub sites: Vec<AsyncSiteFact>,
}

/// One resume partial of an [`AsyncChainFact`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AsyncPartialFact {
    pub addr: u64,
    pub index: u32,
    /// Entered when an awaited call returns, with the callee's context in the
    /// context register (`TQ`); else after a suspension, with the frame (`TY`).
    pub after_call: bool,
}

/// A suspension point: the tail branch at `site` in `func` leaves the task to
/// continue at `resume`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AsyncSiteFact {
    pub func: u64,
    pub site: u64,
    pub resume: u64,
    pub awaits: AsyncAwait,
}

/// What a suspension point waits for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AsyncAwait {
    /// A call to the `async` function at this address.
    Function(u64),
    /// A runtime entry point or other import, by name.
    Import(String),
    /// A call through a pointer (a witness, a closure).
    Indirect,
    /// `swift_task_switch`: the task moves to another executor.
    Executor,
}

/// (unlace `swifthelpers`) The facts the Swift helper arm produces, kept apart
/// so the commit can drop them whole under `option swifthelpers off`: the
/// helper and accessor names, the caches they fill and their prototypes.
#[derive(Default, Clone, Debug)]
pub struct SwiftHelperFacts {
    pub symbols: Vec<SymFact>,
    pub fid_names: Vec<FidMatch>,
    pub typed_data: Vec<TypedDataFact>,
    pub prototypes_at: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
}

/// (unlace `valuewitness`) The value-witness arm's facts, kept apart so the
/// commit can drop them whole under `option valuewitness off`: the witness
/// functions' names and prototypes, and the tables `swifttypes` did not
/// type through static metadata (committed only when it is on too).
#[derive(Default, Clone, Debug)]
pub struct SwiftWitnessFacts {
    pub names: Vec<SymFact>,
    pub prototypes: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
    pub typed_data: Vec<TypedDataFact>,
}

/// The function at `func_addr` follows the cspec prototype model `model`,
/// its signature otherwise unknown: its parameters, and the arguments of
/// every direct call to it, are recovered under that model.
#[derive(Clone, Debug)]
pub struct ModelFact {
    pub func_addr: u64,
    pub model: &'static str,
    /// Optional stack bound that requires a decoded leaf body before binding.
    pub leaf_stack_inputs: Option<LeafStackInputs>,
    /// The convention's implicit context register may or may not be a
    /// parameter (a Swift struct member's `self`): a call passes it only
    /// when the caller set it for that call.
    pub maybe_self: bool,
}

pub use crate::pclntab::goabi0_leaf::LeafStackInputs;

/// The input of the function at `func_addr` in register `reg` is `name`, of
/// `type_` when that is known, when the function's own analysis finds it
/// reads that register
/// (an unlocked hint, see `unlace_decomp::inputhints`).
#[derive(Clone, Debug)]
pub struct InputHintFact {
    pub func_addr: u64,
    pub reg: &'static str,
    pub name: String,
    pub type_: Option<std::rc::Rc<unlace_decomp::dtype::Datatype>>,
}

/// A source-line annotation to attach to a decompiled instruction: at `addr`,
/// the instruction came from source location `text` (e.g. `debug_symbol.c:122`).
/// The commit boundary (`engine.rs::commit_analysis_output`) installs each into the
/// architecture's `commentdb` as a `Comment::user2` (the instruction-comment
/// type the C printer emits as a `/* ... */` line at the op's address).
///
/// The unlace analog of Ghidra's `DWARFLineInfoCommentScript.addSourceLineInfo`,
/// which walks each compilation unit's `.debug_line` rows
/// (`DWARFLine.getAllSourceFileAddrInfo`) and `appendComment(addr, EOL,
/// "%s:%d".formatted(fileName, lineNum))`. Produced by the CVF `.trace` lines pass and
/// [`crate::dwarf::DwarfLinesPass`] (the `.debug_line` parse, gated on the
/// `dwarf_lines` flag, default-off); empty otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentFact {
    /// Virtual address of the OWNING function's entry; the C printer keys comments
    /// by `(funcaddr, addr)`, so a comment is placed in the right function.
    pub func_addr: u64,
    /// The instruction virtual address the comment is attached to (a `.debug_line`
    /// row's `address`).
    pub addr: u64,
    /// The comment body — the source location, `file:line` (no `/* */`; the printer
    /// adds the C delimiters).
    pub text: String,
}

/// A tracked register **value** to seed at a function entry: at `func_addr`, the
/// register named `reg` holds the constant `value`. Distinct from
/// [`ContextPaint`] (which steers SLEIGH instruction *decode* via a context BIT):
/// this seeds a register-VALUE the decompiler's constant analysis propagates (the
/// unlace analog of Ghidra's `ProgramContext.setRegisterValue` / the console
/// `set track <reg> <val> <start> <end>`). Produced by
/// [`crate::loader::mips_markers`] (the unlace analog of Ghidra's
/// `MipsAddressAnalyzer`), which seeds `t9 = func_addr` per function — the MIPS PIC
/// ABI convention (a function is reached via `jalr t9`, so on entry `t9` holds the
/// callee entry). That lets a PIC prologue's `addu gp,gp,t9` fold to the real `$gp`,
/// so `$gp`-relative GOT/`.sdata` loads resolve to concrete addresses.
///
/// The commit boundary (`engine.rs::commit_analysis_output`) resolves `reg` to its
/// register varnode and calls `create_set(func_addr, func_addr+1)` + pushes a
/// `TrackedContext{loc, val}` — the exact `IfcSettrackedrange` recipe. The
/// per-function `build_arch_handle` then snapshots the track base into the handle,
/// and `ActionConstbase` (S3) emits `COPY #val -> reg` at the entry block, feeding
/// constant propagation. `reg` is a `&'static str` because the only producer names
/// SLEIGH registers known at compile time (`"t9"`); the commit boundary swallows a
/// "register not found" error so seeding a register the active language does not
/// define is a faithful no-op (belt-and-suspenders on top of the MIPS-only gate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackedRegFact {
    /// Virtual address of the function entry the value is seeded at.
    pub func_addr: u64,
    /// The SLEIGH register name to seed (e.g. `"t9"`).
    pub reg: &'static str,
    /// The constant value the register holds at `func_addr`.
    pub value: u64,
}

/// A function whose name matched a cspec call-fixup `<target>`: the engine should
/// tag it with that fixup's inject id so the CALL is replaced by the fixup body.
/// Produced by [`crate::callfixup`] (the unlace analog of Ghidra's
/// `CallFixupAnalyzer`).
///
/// Carries the **original installed name** (not the matched fixup name), like
/// [`AnalysisOutput::noreturn`] does: the commit boundary resolves the real
/// FunctionSymbol via `query_global_function(func_name)` and re-derives the fixup
/// the same way the pass did. A name that no longer resolves (or already carries a
/// fixup) is the faithful no-op (Ghidra only sets when `getCallFixup()==null`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallFixupFact {
    /// The matched function's installed name (e.g. `mcount`, `__fentry__`).
    pub func_name: String,
    /// The function's entry when the pass knows it (a Mach-O import stub, whose
    /// FunctionSymbol keeps its `sub_` name under a display alias); `None` resolves
    /// by name.
    pub addr: Option<u64>,
}

/// (unlace `fid`) The prototype the `.fid` record matched at `addr` carries, as
/// C text. The commit parses and parks it only where the function took the
/// record's name and no other source parked a prototype
/// (`unlace_console::fidproto`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FidProtoFact {
    /// Entry of the matched function.
    pub addr: u64,
    /// The record's name; the prototype applies only to a function that has it.
    pub name: String,
    /// The prototype as one C declaration.
    pub prototype: String,
    /// The type declarations the prototype needs, definition before use,
    /// shared by every match of one record.
    pub typedefs: std::rc::Rc<[String]>,
}

/// A function the FID matcher re-identified by full-hash fingerprint: at `addr`,
/// the function's instruction-stream fingerprint matched a known-library record
/// whose name is `name` (e.g. `unlace_crc32`). Produced by [`crate::fid::FidPass`]
/// (the unlace analog of Ghidra's FID identification analyzer) — the capability that
/// renames a `FUN_<addr>`/`sub_<addr>` in a **stripped** binary back to its library
/// name purely by fingerprint.
///
/// Distinct from a [`SymFact`]: the commit SymFact path is an *idempotent add* and
/// would no-op on the already-installed (placeholder-named) function. FID instead
/// **renames** the existing function — resolved by ADDRESS — and only when it still
/// carries an engine `FUN_*`/`sub_*` placeholder (the label gate); a real
/// `.symtab`/DWARF name is never overwritten. See `engine.rs::commit_analysis_output`
/// (the FID rename arm) and `docs/history/fid-design.md` §6.2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FidMatch {
    /// Virtual address of the re-identified function's entry (the rename target).
    pub addr: u64,
    /// The library name the full-hash fingerprint matched (e.g. `unlace_crc32`).
    pub name: String,
    /// A code-signature guess (FID, FLIRT) rather than a name the binary's own
    /// metadata states (PDB, Objective-C, Swift). Signature names at one address
    /// apply only when they all agree, and never over a metadata name.
    pub by_signature: bool,
}

/// Which option decides whether a [`ConstRange`] is committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstGate {
    /// `objc`: the ObjC selector/class/super/protocol reference slots.
    ObjcRefs,
    /// `objcivars`: the ObjC ivar offset variables in `__objc_ivar`.
    ObjcIvars,
}

/// A `[first, last_open)` byte range whose contents the engine may fold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConstRange {
    pub first: u64,
    pub last_open: u64,
    pub gate: ConstGate,
}

/// The facts one analysis contributes. Every field is additive and may be empty;
/// merging two outputs is concatenation (the driver dedups by address).
#[derive(Default, Debug)]
pub struct AnalysisOutput {
    /// Validated PPC32 JMP_SLOT metadata, consumed only by caller-local flow proof.
    pub ppc32_pic_slots: Vec<unlace_decomp::ppc32piccalls::ImportSlot>,
    /// `(addr, name, kind)` -> seed `Database::add_function` / symbol map.
    pub symbols: Vec<SymFact>,
    /// Unique AMD64 Go function-table entry of the blocking status receive helper.
    pub go_chanrecv2: Option<u64>,
    /// Named, sized data globals (the symbol-table / DWARF data objects). Mapped
    /// into the global scope with an `undefined<size>` type so a memory access of
    /// the object renders its NAME (`max_width`) not `dat_<addr>`. See
    /// [`DataObjectFact`]. Produced by the DWARF pass; empty otherwise.
    pub data_objects: Vec<DataObjectFact>,
    /// (unlace `dwarfglobaltypes`) The DWARF globals with their declared type,
    /// committed in place of their untyped [`DataObjectFact`]s when the option
    /// is on.
    pub dwarf_typed_globals: Vec<TypedDataFact>,
    /// (unlace `tlsnames`) The executable's static TLS block.
    pub tls_layout: Option<unlace_decomp::tlsnames::TlsLayout>,
    /// (unlace `dwarfscopes`) DWARF locals held in a register.
    pub dwarf_reg_locals: Vec<RegLocalFact>,
    /// (unlace `dwarfscopes`) DWARF parameters whose entry location is a register.
    pub dwarf_param_regs: Vec<RegLocalFact>,
    /// (unlace `dwarfbreglocals`) DWARF stack locals named through a register- or
    /// CFA-relative location; the commit reads them only when the option is on.
    pub dwarf_breg_locals: Vec<LocalFact>,
    /// (unlace `dwarfbreglocals`) DWARF locals whose value is an inline constant;
    /// the commit reads them only when the option is on.
    pub dwarf_const_locals: Vec<ConstLocalFact>,
    /// (unlace `dwarfbreglocals`) DWARF variables whose value is a register's own
    /// content; the commit adds them to the register locals when the option is on.
    pub dwarf_stack_value_regs: Vec<RegLocalFact>,
    /// Discovered function entry points (for stripped targets).
    pub entries: Vec<u64>,
    /// (unlace) Function bodies that describe exactly one function, as `[start, end)`.
    /// The commit boundary rejects any [`Self::entries`] VMA strictly inside one of
    /// these — a discovered entry in the middle of a body is a landing pad /
    /// gap-walk artifact, not a function. Produced by
    /// [`crate::entry::fdeinterior`] (`.eh_frame` FDEs),
    /// [`crate::entry::pdatainterior`] (`.pdata` records) and
    /// [`crate::pclntab`] (a Go binary's `functab`, the linker's own extent for
    /// every function), so the list is empty whenever their gates are off and the
    /// suppression is a no-op.
    pub fde_bodies: Vec<(u64, u64)>,
    /// (unlace) Function entries strictly inside an FDE body that the image itself
    /// enters from outside it — the extra entry points of a multi-entry `.cold`
    /// fragment. Added after the [`Self::fde_bodies`] suppression. Produced only by
    /// [`crate::entry::coldentry`] (`coldentry`).
    pub fde_interior_entries: Vec<u64>,
    /// (unlace) FDE bodies that are another function's exception-cleanup cold
    /// part; every entry inside one is dropped at the commit. Produced only by
    /// [`crate::entry::ehcold`] (`ehcold`).
    pub eh_cold: Vec<(u64, u64)>,
    /// (unlace `functails`) The `(owner, tail)` FDE bodies where the tail starts exactly
    /// where its owner's FDE ends, so flow can fall from the owner into it. The commit
    /// extends the owner's `fdeflowbound` extent over the tail. Produced only by
    /// [`crate::entry::ehcold`] (`functails`).
    pub owned_tails: Vec<((u64, u64), (u64, u64))>,
    /// (unlace) The direct call sites of each PLT import, by stub address.
    /// Produced only by [`crate::protos::importvote`] (`importvote`).
    pub import_call_sites: Vec<(u64, Vec<u64>)>,
    /// (unlace) PDB procedure extents that describe exactly one function, as
    /// `[start, end)`, sorted and disjoint. Applied after [`Self::fde_bodies`],
    /// only where a function is committed at `start` (a `static` function has an
    /// `S_LPROC32` but no public, and nothing may leave its code with no function),
    /// and only to the entries that function's own decode reaches. Produced only by
    /// [`crate::pdb::pdbinterior`] (`pdbinterior`), so the list is empty
    /// whenever that gate or `pdb` is off.
    pub pdb_bodies: Vec<(u64, u64)>,
    /// Optional Ghidra-faithful names for a *subset* of [`Self::entries`], keyed by
    /// VMA. An overlay the commit boundary consults: when a discovered entry VMA appears
    /// here, the commit names the function with the supplied name (e.g. `_INIT_0`,
    /// `_FINI_0`, `_DT_INIT`) instead of the generic `name_function` `sub_<addr>`;
    /// an entry absent from the overlay is named generically, exactly as before.
    ///
    /// This is the unlace analog of `ElfProgramBuilder.createDynamicEntryPoints`, which
    /// names each `DT_INIT`/`DT_FINI` array element `_INIT_<i>` / `_FINI_<i>` /
    /// `_PREINIT_<i>` (i = the element's index in the array) and the single
    /// `DT_INIT`/`DT_FINI` entries `_DT_INIT` / `_DT_FINI`. Produced ONLY by
    /// [`crate::entry`]'s dynamic oracle (oracle 2); the other oracles leave the
    /// overlay empty so their entries keep the generic `sub_<addr>` name. Kept as a
    /// parallel overlay (NOT folded into [`Self::entries`]) so the *discovery* set —
    /// WHICH VMAs are found — is byte-identical to before this overlay existed.
    ///
    /// The commit keeps its idempotent `find_function` no-op, so a non-stripped
    /// binary's real `.symtab`/`.dynsym` name still wins — only a genuinely new
    /// (never-symboled) array-element start receives the `_INIT_<i>` name.
    pub entry_names: Vec<(u64, String)>,
    /// Functions that do not return (`exit`, `abort`, ...), by `(addr, name)`.
    /// The commit resolves each by ADDRESS (stable across demangling), falling
    /// back to the name path. See [`NoReturnFact`].
    pub noreturn: Vec<NoReturnFact>,
    /// (unlace, Ghidra-gap) Addresses of `call error(nonzero,…)` / `error_at_line`
    /// sites whose fall-through must be PRUNED — glibc `error()` with a nonzero
    /// constant status calls `exit()` and never returns, so the CALL must not fall
    /// through (Ghidra flags it "Subroutine does not return"). Committed as
    /// `CALL_RETURN` flow overrides at the decompile boundary; without this the
    /// flow-follower walks past the call into the NEXT function and absorbs it
    /// (the boundary-overrun class, ~50% of unlace's Ghidra GED gap).
    pub no_fallthru_calls: Vec<u64>,
    /// (unlace `itaniumeh`) The `.gcc_except_table` call-site records that have a
    /// landing pad, with each pad's clauses. Committed only under `itaniumeh`.
    pub eh_call_sites: Vec<unlace_decomp::itaniumeh::EhCallSite>,
    /// (unlace `msvceh`) MSVC x64 try regions as call-site records whose pads are
    /// catch funclets. Produced only by [`crate::entry::msvcfuncinfo`].
    pub msvc_eh_sites: Vec<unlace_decomp::itaniumeh::EhCallSite>,
    /// (unlace `msvceh`) The catch funclets those records enter.
    pub msvc_funclets: Vec<unlace_decomp::itaniumeh::MsvcFunclet>,
    /// (unlace `callerreads`) Every direct call of the Listing walk as `(callee
    /// entry, return address)`; the decompile step decodes a `void` function's
    /// callers from there.
    pub call_returns: Vec<(u64, u64)>,
    /// (unlace `kernelbug`) A Linux kernel image's `__bug_table` entries, one per
    /// `WARN`/`BUG` trap. Parked on the architecture for the flow
    /// (`unlace_decomp::kernelbug`); empty on every other image.
    pub kernel_bugs: Vec<unlace_decomp::kernelbug::KernelBugSite>,
    /// (unlace `poolextents`) The ARM32 literal pools the Listing's trusted
    /// instructions prove, as sorted, disjoint `[lo, hi)` word runs; the flow
    /// walk's `funcboundflow` bound ends a call's fall-through at one. Empty
    /// without the Listing and on every other target.
    pub arm_pool_extents: Vec<(u64, u64)>,
    /// Extra read-only address ranges (e.g. `.got` after relocation).
    pub readonly: Vec<(u64, u64)>,
    /// (unlace) Ranges whose loaded contents are constant by construction, each
    /// behind the option its [`ConstGate`] names. Committed like the `dynrelocs`
    /// RELRO slots: painted read-only *and* foldable without the program-wide
    /// `option readonly`. Produced only by the `objc` pass; empty otherwise.
    pub const_ranges: Vec<ConstRange>,
    /// (unlace `objcivars`) `(method label, Class *)`: the typed `self` of an
    /// Objective-C method whose class got an instance struct. Applied to the
    /// matching entry of [`Self::prototypes`] at the commit when the gate is on.
    pub objc_self_types: Vec<(String, std::rc::Rc<unlace_decomp::dtype::Datatype>)>,
    /// (unlace `objcrettype`/`objcresolve`) The image's Objective-C class table —
    /// each class's own methods by selector, its superclass, its `class_t`
    /// address, every selector string's address — for the engine to type and
    /// resolve message sends by receiver. Produced only by the `objc` pass.
    pub objc_classes: Option<unlace_decomp::objcrettype::ObjcClassTable>,
    /// (unlace `xnutables`) `(view address, what it allocates)` for every
    /// `kalloc_type_view` / `kalloc_type_var_view`; the engine types a typed
    /// allocator's result by the view it is passed.
    pub kalloc_types: Vec<(u64, unlace_decomp::kalloctype::KallocView)>,
    /// (unlace `com`) `(interface-id address, interface struct)` for every interface
    /// id the image holds; the engine types a COM request's out-parameter by the
    /// id it passes. Produced only by the `com` pass.
    pub com_interfaces: Vec<(u64, std::rc::Rc<unlace_decomp::dtype::Datatype>)>,
    /// The `self` of each Objective-C method only a symbol names (a direct
    /// method): an unlocked hint on its first argument register, typed
    /// `Class *` under `objcivars`.
    pub objc_self_hints: Vec<InputHintFact>,
    /// (unlace `dextrpc`) The `this` of each DriverKit instance method a dext's
    /// symbols name (`init`, `free`, `M_Impl`): an unlocked hint on `x0`,
    /// typed `C *`.
    pub dext_this_hints: Vec<InputHintFact>,
    /// (unlace) Address ranges holding an **external reference** — an import slot
    /// whose contents the dynamic loader fills in with the address of a function
    /// living in another image (a PE IAT entry or a typed Mach-O lazy/non-lazy
    /// symbol-pointer indirect entry). Committed as
    /// `Varnode::externref` in the symbol-table property map, which is the one
    /// flag `ActionDeindirect` requires before it will resolve a `CALLIND` through
    /// a global to the FunctionSymbol registered at that address. Produced by the
    /// `peimportcall` pass; empty for formats without such typed slots. See
    /// [`crate::loader::peimportcall`].
    pub externref: Vec<(u64, u64)>,
    /// (unlace `elfgotimports`) The import each loader import slot holds, as
    /// `(slot VMA, import name)`. Committed as a `FunctionSymbol` in the symbol
    /// table, so `query_function` resolves a read or a call through the slot to
    /// the import, but never registered in the function inventory: the slot is a
    /// pointer word, not a function.
    pub import_slot_names: Vec<(u64, String)>,
    /// (unlace `arm64evcall`) arm64e virtual call sites and the methods their
    /// vtable slot can hold. See [`crate::rtti::arm64evcall`].
    pub vcall_sites: Vec<crate::rtti::arm64evcall::VcallSite>,
    /// (unlace `vtabletypes`) The recovered C++ vtables to type. See
    /// [`crate::rtti::vtabletypes`].
    pub cpp_vtables: crate::rtti::vtabletypes::VtableFacts,
    /// (unlace `iokitclasses on`) The IOKit classes to type like `cpp_vtables`, and
    /// the class each member's `this` points to. See [`crate::iokit`].
    pub iokit_cxx: crate::iokit::IokitCxxFacts,
    /// (unlace `machodataslots`) The [`Self::import_slot_names`] slots whose import
    /// is a data object, so the slot's own value is the object's address.
    pub data_import_slots: Vec<u64>,
    /// Detected NUL-terminated string literals (a typed `char[N]` per address).
    pub strings: Vec<StringFact>,
    /// (unlace `fatstr`) Length-BOUNDED string literals recovered from static
    /// `(ptr, len)` records (`strings::strrecords`): `len` is the exact
    /// byte count, there is NO terminator, and the commit arm plants these
    /// BEFORE [`Self::strings`] so a glued NUL-run row at the same address is
    /// retired by the occupied-address guard.
    pub bounded_strings: Vec<StringFact>,
    /// (unlace `widestrings`) Detected NUL-terminated UTF-16LE string literals — the
    /// `StringsAnalyzer` `allCharWidths` width unlace did not carry. Kept apart from
    /// [`Self::strings`] because the commit boundary types them differently (a
    /// `wchar2[N]`, whose element count is `len / 2`) and gates them separately.
    /// Produced by [`crate::strings::widestrings`].
    pub wide_strings: Vec<StringFact>,
    /// (unlace `widestrings32`) Detected NUL-terminated 4-byte (`wchar_t` on ELF,
    /// `char32_t`) string literals, each committed as a `wchar4[N]` (element
    /// count `len / 4`). Produced by [`crate::strings::widestrings32`] at the
    /// deferred scalar-operand commit, where the operand targets it weighs are known.
    pub wide_strings32: Vec<StringFact>,
    /// (unlace `cfstrings`) Mach-O Core Foundation constant strings (`__cfstring`):
    /// one per entry whose char pointer resolved to a string. The commit seam
    /// types each entry an opaque `struct __CFString` and pre-seeds the
    /// `StringManager`, so a reference renders the literal. Produced by [`crate::analyzers::cfstring`].
    pub cfstrings: Vec<CFStringFact>,
    /// (unlace `blobs`) Embedded images and archives, each a whole file with an
    /// exact length. Produced by [`crate::analyzers::blobs`].
    pub blobs: Vec<BlobFact>,
    /// Library-function prototypes to seed onto matching FunctionSymbols (the unlace
    /// analog of Ghidra's `ApplyDataArchiveAnalyzer` / `.gdt` archives). Each is
    /// parked on its named callee via `set_function_prototype_pieces`, so a caller
    /// copies the callee signature and the argument constants get typed (e.g.
    /// `puts(char*)` types `0x400915` as `char*`, rendering the string literal).
    pub prototypes: Vec<unlace_decomp::fspec::PrototypePieces>,
    /// Library-function prototypes keyed by ENTRY ADDRESS instead of by name,
    /// parked with `set_function_prototype_pieces_at`.
    ///
    /// The by-name park above resolves through the global scope, and on a PE
    /// import that is the wrong symbol: `pe_iat` registers both the size-0 IAT
    /// slot the engine constant-folds through and the `FF 25` thunk veneer a
    /// direct `call` targets, the by-name query answers with the slot, and
    /// `ActionDefaultParams` asks `callee_proto_pieces(entry)` at the thunk — so
    /// the signature is silently dropped. A pass that already knows the addresses
    /// emits them here instead. The libc and Win32 signature passes all use this
    /// stream for concrete resolver entries. See [`crate::protos`].
    pub prototypes_at: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
    /// (unlace `dwarfdecls`) Prototypes from DWARF declaration-only subprograms, at
    /// the PLT entries of the import each names. With the option on, the commit
    /// adds the ones no other prototype fact covers.
    pub dwarf_decl_prototypes: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
    /// (unlace `dwarfnocall`) DWARF subprograms marked `DW_CC_nocall`, as
    /// `(entry, name, parameter indices with no location)`: the compiler changed
    /// their calling convention and those parameters are no longer passed.
    pub dwarf_nocall: Vec<(u64, String, Vec<usize>)>,
    /// Library prototypes declaring a `float` or `double` that an ARM image
    /// holds back, by name (`None`) or by entry address: whether the image
    /// returns a `double` whole depends on `armfloatreturn`, which is set after
    /// load. The commit stashes them on the architecture
    /// (`Architecture::arm_float_library_prototypes`).
    pub arm_float_prototypes: Vec<(Option<u64>, unlace_decomp::fspec::PrototypePieces)>,
    /// (unlace `honestgaps`) Prototypes the load withheld, by entry address
    /// (`None`: by name), with why. The commit records them in the
    /// architecture's `honestgaps::WithheldPrototypes` table.
    pub withheld_prototypes: Vec<(
        Option<u64>,
        String,
        unlace_decomp::honestgaps::WithheldCause,
    )>,
    /// The C runtime declaration `elfmain` has for an executable's own
    /// symbol-named `main`, keyed by entry address (an ARM Thumb symbol's mode
    /// bit cleared). The commit keeps it OFF the symbol; the drive applies it
    /// inside `main`'s own analysis, naming and typing only the parameters that
    /// analysis recovers (`unlace_decomp::elfmaindecl`). The full
    /// three-parameter pieces, named argc/argv/envp.
    pub main_decl_at: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
    /// The names a PE imports from a C runtime DLL, whose functions are `__cdecl`
    /// whatever the image's default convention is. The commit boundary declares
    /// the prototypes parked under these names with that model.
    pub c_runtime_imports: Vec<String>,
    /// The Control Flow Guard dispatch pointer slots a PE load configuration
    /// names (`__guard_dispatch_icall_fptr` and its XFG variants), as VMAs. A
    /// call through one is the call through the target register it guards.
    pub guard_dispatch_slots: Vec<u64>,
    /// Processor-context decode-mode paints (the unlace analog of ARM's
    /// `ARM_ElfExtension`/`ArmSymbolAnalyzer` `programContext.setValue(TMode,…)`).
    /// Each sets a SLEIGH context variable over an address range; the commit boundary
    /// applies them to the engine's `ContextDatabase` BEFORE any instruction is
    /// decoded, steering ARM/Thumb instruction decode. Produced only on the ARM
    /// path (see [`crate::loader::arm_markers`]); empty otherwise.
    pub context_paints: Vec<ContextPaint>,
    /// Successfully decoded recovery spans used to initialize inventory-seeded xrefs.
    pub inventory_context_paints: Vec<ContextPaint>,
    /// Tracked register-values to seed at function entries (the unlace analog of
    /// Ghidra's `MipsAddressAnalyzer` `ProgramContext.setRegisterValue` / the
    /// console `set track <reg> <val> <start> <end>`). The commit boundary resolves
    /// each register and seeds the value over `[func_addr, func_addr+1)`; the
    /// per-function `build_arch_handle` snapshots it and `ActionConstbase` emits
    /// `COPY #val -> reg` at the entry, which constant propagation consumes (so a
    /// MIPS PIC `$gp`-relative load resolves). Produced only on the MIPS path (see
    /// [`crate::loader::mips_markers`]); empty otherwise.
    pub tracked_regs: Vec<TrackedRegFact>,
    /// Register values seeded at one function entry through the architecture's
    /// per-entry loader seeds, as the ELFv1 TOC is, rather than as a context-database
    /// range: every function's snapshot of that database would otherwise grow with
    /// their number. Produced by [`crate::loader::ppc64r12`]; empty otherwise.
    pub entry_tracks: Vec<TrackedRegFact>,
    /// Functions whose names matched a cspec call-fixup `<target>` (e.g. the `-pg`
    /// `mcount`/`__fentry__` profiling stubs). The commit boundary tags each with the
    /// matched fixup's inject id so the engine replaces the CALL with the fixup
    /// body. The unlace analog of Ghidra's `CallFixupAnalyzer` install loop.
    pub call_fixups: Vec<CallFixupFact>,
    /// Functions bound to a named prototype model without a signature (see
    /// [`ModelFact`]).
    pub models: Vec<ModelFact>,
    /// Named, typed stack LOCALS recovered from DWARF (`DW_OP_fbreg` variables /
    /// parameters), each to be installed in its owning function's stack scope so the
    /// decompiler renders the source name+type instead of `local_*`/`iVar*`. The
    /// commit parks each by `func_addr` and re-seeds it into the rebuilt `Funcdata`'s
    /// `ScopeLocal` at decompile time (the `map addr` / `seed_mapped_symbols` path).
    /// Produced only by the DWARF pass (subtask 3); empty otherwise. See
    /// [`LocalFact`].
    pub locals: Vec<LocalFact>,
    /// Source-line annotations recovered from debug metadata, each to be
    /// installed as a `Comment::user2` so the decompiled output carries the
    /// `file:line` of the instruction. The commit boundary writes each into the
    /// architecture's `commentdb`. Produced by the DWARF lines pass, the CVF
    /// trace lines pass and the Go pclntab passes (`dwarf_lines on`,
    /// `cvftrace lines`, `gopcln`); empty otherwise. See
    /// [`CommentFact`].
    pub comments: Vec<CommentFact>,
    /// (unlace) Function header (plate) comments, keyed by `func_addr`. Produced
    /// by [`crate::entry::itaniumeh::EhNotePass`] (`ehnote`) and the Go
    /// source-position pass (`gopcln`).
    pub header_comments: Vec<CommentFact>,
    /// Functions the FID matcher re-identified by full-hash fingerprint, by
    /// `(addr, name)`. The commit boundary **renames** each (resolved by ADDRESS) only
    /// when it still carries an engine `FUN_*`/`sub_*` placeholder (the label gate)
    /// — the stripped-binary re-identification the FID pass exists for. Produced
    /// only by [`crate::fid::FidPass`] (`--option fid on`, default-off, real-ELF
    /// path only, and only when a `.fid` database is configured); empty otherwise.
    /// See [`FidMatch`].
    pub fid_names: Vec<FidMatch>,
    /// (unlace `funcchunks`) Each function's flow body size in bytes (the sum of
    /// its chunks, shared tails included), by `(entry, bytes)`.
    pub function_bodies: Vec<(u64, u64)>,
    /// (unlace `globalwidth`) The one width each sized data object is read and
    /// written with, by `(addr, width)`.
    pub global_widths: Vec<(u64, u32)>,
    /// (unlace `aifdataveto`) Discovered (not symbol) entries the code reads or
    /// writes as data; the commit drops them from the entry stream.
    pub data_vetoed: Vec<u64>,
    /// Signature names a recogniser holds but does not apply (`fid strict` when
    /// the specific hash disagrees). They take part in the agreement check of
    /// [`FidMatch::by_signature`] guesses at the same address and are never
    /// committed on their own.
    pub signature_vetoes: Vec<FidMatch>,
    /// (unlace `calltable`) Discovered (not symbol) entries that sit on a switch
    /// case no call reaches; the commit drops them from the entry stream.
    pub case_entries: Vec<u64>,
    /// The prototypes of the `.fid` records matched. See [`FidProtoFact`].
    pub fid_prototypes: Vec<FidProtoFact>,
    /// What became of each `.fid` database the FID pass was configured with
    /// (loaded, missing, unreadable, invalid, incompatible). Produced only by
    /// [`crate::fid::FidPass`] when `unlace_fid_db` names a database.
    pub fid_databases: Vec<crate::fid::fidapply::FidDbReport>,
    /// Lowest-priority function names, committed after every other name stream:
    /// only an existing `sub_`/`FUN_` placeholder function takes the name, and
    /// only when no function, data symbol or alias anywhere already uses it. No
    /// function is created. Produced only by [`crate::cvftrace::CvfTracePass`].
    pub fallback_names: Vec<FidMatch>,
    /// (unlace `cppproto`) The DWARF recoveries that only the C++ arm of the DWARF
    /// pass produces, held APART from the streams above so the commit boundary
    /// merges them in its own order. See [`CppDwarfFacts`].
    pub cpp_dwarf: CppDwarfFacts,
    /// Go DWARF signatures, with type interning deferred until the commit gate.
    pub go_dwarf: Vec<crate::dwarf::godwarfsig::Facts>,
    /// Exact linked pointer method statements, intersected with Go DWARF at commit.
    pub go_pointer_methods:
        std::collections::BTreeMap<u64, crate::gotypes::pointermethods::LinkedMethod>,
    /// (unlace `cppsig`) The prototypes recovered from the MANGLED SYMBOL, split by
    /// how certain the pass is that argument 0 is an implicit `this`. Held apart
    /// for the same reason as [`Self::cpp_dwarf`] — the producing pass runs at
    /// load, upstream of the `option` commands — and additionally because the
    /// gate is three-valued (`off|proven|inferred`), so the commit boundary picks
    /// which tiers to apply. See [`CppSigFacts`].
    pub cpp_sig: CppSigFacts,
    /// (unlace `libctypes`) Data symbols the analysis tier types outright — the
    /// stdio stream slots. See [`TypedDataFact`].
    pub typed_data: Vec<TypedDataFact>,
    /// (unlace `cortexmscs`) The System Control Space layout of a Cortex-M image.
    /// The commit builds its types and globals, so a run with the option off
    /// creates neither.
    pub cortexm_scs: Option<&'static [crate::cortexmscs::Block]>,
    /// (unlace `gotypeglobals`) A Go image's `_type` descriptors as named, typed
    /// data globals (`type:main.Point` of shell `go.typedesc`). Held APART from
    /// [`Self::typed_data`] because the producing pass runs at load, upstream of
    /// the `option` commands: the commit boundary folds them into the typed-data
    /// stream only when the `gotypeglobals` gate is on, and drops them whole
    /// otherwise. Produced by [`crate::gotypes::GoTypesPass`]; empty elsewhere.
    pub go_type_globals: Vec<TypedDataFact>,
    /// (unlace `gotypeglobals`) Name-only `go:itab.<concrete>,<interface>` data
    /// symbols for the located interface-dispatch tables; committed into the
    /// symbol table under the same gate. Name-only (not typed) so an itab
    /// address used polymorphically keeps rendering the symbol.
    pub go_itabs: Vec<SymFact>,
    /// (unlace `goitabcalls`) Interface parameters of a stripped Go binary: each
    /// callee register a static itab is passed in, typed as a pointer to the
    /// interface's itab record. Produced by the Listing consumer
    /// [`crate::gotypes::itabargs::GoItabArgsPass`], which runs only under
    /// the option; committed as input hints.
    pub go_itab_inputs: Vec<InputHintFact>,
    /// (unlace `swifttypes`) The Swift type-layout facts. See [`SwiftTypeFacts`].
    pub swift_types: SwiftTypeFacts,
    /// (unlace `swiftobjcthunk`) Each function the Swift metadata pass named
    /// after an `@objc` member, `(addr, member name, positional name)`: the
    /// commit boundary renames it back to the positional
    /// `Class.vtable#N.kind` when the gate is off.
    pub swift_positional_names: Vec<(u64, String, String)>,
    /// (unlace `swifthelpers`) The Swift helper facts. See [`SwiftHelperFacts`].
    pub swift_helpers: SwiftHelperFacts,
    /// (unlace `valuewitness`) The value-witness facts. See [`SwiftWitnessFacts`].
    pub swift_witnesses: SwiftWitnessFacts,
    /// (unlace `swiftmetadata`) Each local Swift enum's metadata accessor and
    /// the enum's case count from its descriptor: the exact bound of a
    /// `swift_getEnumCaseMultiPayload` result, which indexes the enum's
    /// `switch` table with no range check (`p2_lift/switchextent.rs`).
    pub swift_enum_cases: Vec<(u64, u32)>,
    /// (unlace `swiftasync`) Each Swift `async` function split into its
    /// partial functions, with where control leaves for each and the frame
    /// slots the pieces share. See [`AsyncChainFact`].
    pub swift_async: Vec<AsyncChainFact>,
    /// (unlace `formatstring static`) Per-call-site prototype overrides the
    /// LOAD-TIME format-string resolver recovered — a printf/scanf-family call
    /// whose format constant the image itself answers for. Committed onto
    /// `Architecture::format_call_overrides`, which the per-function decompile
    /// step reads before the FIRST drive, so the varargs are typed without the
    /// second decompile Ghidra's `FormatStringAnalyzer` needs. Produced only by
    /// [`crate::formatstring::fmtstatic::FormatStringStaticPass`], which
    /// requires the Listing; empty otherwise. See [`FormatSiteFact`].
    pub format_sites: Vec<FormatSiteFact>,
    /// (unlace) The prototype of one call instruction, by the instruction's
    /// address: what a pass that read the call's arguments knows beyond its
    /// callee's prototype (`unlace_decomp::callsiteproto`).
    pub call_prototypes: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
    /// (unlace `uefi`) The protocol and PPI interface instances an EFI module
    /// installs.
    pub uefi_installs: Vec<unlace_decomp::uefiprotocols::InstalledInterface>,
    /// (unlace `libctypes glibc`) The published glibc x86-64 field layouts went
    /// into THIS image's named aggregates.
    ///
    /// Set by [`crate::protos::libctypes::LibcTypesPass`] when, and only
    /// when, its own target gate (`glibc::target_is_glibc_x86_64`) accepted the
    /// object it was handed. It is the load-time decision carried forward, for
    /// the one consumer that runs after the object file is out of reach: a
    /// `--define-function 0x..=fopen` directive mints the named aggregate on
    /// demand, and whether that mint may carry field names is exactly this
    /// question. Nothing else may answer it — an image's own DWARF is not
    /// evidence about its libc, because `st_dev` sits at offset 0 of a MIPS32
    /// `stat` too.
    pub libctypes_glibc: bool,
    /// (unlace `libctypes`) The same pass REFUSED this object: its ABI is not the
    /// one the named aggregates' widths were measured on (x86-64 ELF against
    /// glibc, `glibc::target_takes_the_widths`), so no prototype slot was named.
    /// Carried for the same late consumer as [`Self::libctypes_glibc`], which
    /// must then answer from the width-stable `void *` tables too.
    pub libctypes_refused: bool,
    /// (unlace `libctypes`) The same pass installed only the stdio stream layout
    /// (`streams`): FILE with its published fields and the stream globals, and no
    /// other named aggregate. The console answers a declared `FILE *` from this,
    /// not from the opaque tables.
    pub libctypes_streams: bool,
    /// (unlace `typelib`) The library target of this image and its imports, for
    /// the commit to consult the prebuilt type library with.
    pub typelib: Option<TypeLibFacts>,
    /// (unlace `armframes`) What whole-image frame recovery decided, for a
    /// `--jobs` worker to replay.
    pub arm_frames: Option<crate::aif::framereplay::ArmFrameReplay>,
}

impl AnalysisOutput {
    /// (unlace `symbolnamechars`, GH-340) Apply the symbol-name character
    /// sanitizer to every NAME this output carries, at the mint.
    ///
    /// The loader's own `.symtab`/`.dynsym`/PLT walks sanitize inside
    /// [`crate::loadimage_object`]; this is the same treatment for the second
    /// channel a name arrives through — a DWARF `DW_AT_name`, a Go `pclntab`
    /// entry, a PDB public symbol, an RTTI class label — all of which are
    /// equally binary-supplied and reach emitted C through the same printer.
    ///
    /// Only names are touched. A `CommentFact`'s text is not a name and is left
    /// alone deliberately: it is emitted inside a `/* … */` by the printer, and
    /// escaping THAT belongs with the printer's comment emission, not with a
    /// symbol-name gate.
    /// (unlace `dwarfnocall`) Drop the parameters a `DW_CC_nocall` subprogram no
    /// longer receives from its DWARF prototype, by name and by entry address.
    pub fn apply_dwarf_nocall(&mut self) {
        fn drop_params(p: &mut unlace_decomp::fspec::PrototypePieces, dropped: &[usize]) {
            if dropped.iter().any(|&i| i >= p.intypes.len()) {
                return;
            }
            for &i in dropped.iter().rev() {
                p.intypes.remove(i);
                if i < p.innames.len() {
                    p.innames.remove(i);
                }
            }
            if p.first_var_arg_slot >= 0 {
                p.first_var_arg_slot -= dropped
                    .iter()
                    .filter(|&&i| (i as i32) < p.first_var_arg_slot)
                    .count() as i32;
            }
        }
        let unique: std::collections::BTreeSet<_> = self.dwarf_nocall.iter().collect();
        for (addr, name, dropped) in unique {
            self.prototypes
                .iter_mut()
                .filter(|p| &p.name == name)
                .for_each(|p| drop_params(p, dropped));
            self.cpp_dwarf
                .prototypes
                .iter_mut()
                .filter(|(a, _)| a == addr)
                .for_each(|(_, p)| drop_params(p, dropped));
        }
    }

    pub fn sanitize_names(&mut self, mode: NameChars) {
        self.go_dwarf
            .iter_mut()
            .for_each(|facts| facts.sanitize_names(mode));
        if mode == NameChars::Off {
            return;
        }
        let fix = |s: &mut String| {
            if let std::borrow::Cow::Owned(v) = sanitize_symbol_name(s, mode) {
                *s = v;
            }
        };
        let fix_proto = |p: &mut unlace_decomp::fspec::PrototypePieces| {
            fix(&mut p.name);
            p.innames.iter_mut().for_each(fix);
        };
        // Data identifiers are allocated together at commit, before folding can
        // collapse distinct spellings such as counter.3 and counter_3.
        let data_mode = if mode == NameChars::Ident {
            NameChars::Safe
        } else {
            mode
        };
        let fix_data = |s: &mut String| {
            if let std::borrow::Cow::Owned(v) = sanitize_symbol_name(s, data_mode) {
                *s = v;
            }
        };
        self.symbols.iter_mut().for_each(|s| {
            if s.kind == SymKind::Data {
                fix_data(&mut s.name);
            } else {
                fix(&mut s.name);
            }
        });
        self.data_objects
            .iter_mut()
            .for_each(|d| fix_data(&mut d.name));
        self.typed_data
            .iter_mut()
            .for_each(|d| fix_data(&mut d.name));
        self.go_type_globals
            .iter_mut()
            .for_each(|d| fix_data(&mut d.name));
        self.go_itabs.iter_mut().for_each(|s| fix_data(&mut s.name));
        self.entry_names.iter_mut().for_each(|(_, n)| fix(n));
        self.locals.iter_mut().for_each(|l| fix(&mut l.name));
        self.fid_names.iter_mut().for_each(|f| fix(&mut f.name));
        self.signature_vetoes
            .iter_mut()
            .for_each(|f| fix(&mut f.name));
        self.fid_prototypes
            .iter_mut()
            .for_each(|f| fix(&mut f.name));
        self.fallback_names
            .iter_mut()
            .for_each(|f| fix(&mut f.name));
        self.prototypes.iter_mut().for_each(fix_proto);
        self.prototypes_at
            .iter_mut()
            .for_each(|(_, p)| fix_proto(p));
        self.dwarf_decl_prototypes
            .iter_mut()
            .for_each(|(_, p)| fix_proto(p));
        self.dwarf_nocall.iter_mut().for_each(|(_, n, _)| fix(n));
        self.arm_float_prototypes
            .iter_mut()
            .for_each(|(_, p)| fix_proto(p));
        self.withheld_prototypes
            .iter_mut()
            .for_each(|(_, n, _)| fix(n));
        self.main_decl_at.iter_mut().for_each(|(_, p)| fix_proto(p));
        self.cpp_dwarf
            .symbols
            .iter_mut()
            .for_each(|s| fix(&mut s.name));
        self.cpp_dwarf
            .locals
            .iter_mut()
            .for_each(|l| fix(&mut l.name));
        self.cpp_dwarf
            .prototypes
            .iter_mut()
            .for_each(|(_, p)| fix_proto(p));
        self.cpp_sig
            .proven
            .iter_mut()
            .for_each(|(_, p)| fix_proto(p));
        self.cpp_sig
            .inferred
            .iter_mut()
            .for_each(|(_, p)| fix_proto(p));
        self.cpp_sig
            .msvc
            .iter_mut()
            .for_each(|(_, p, _)| fix_proto(p));
        self.cpp_sig
            .msvc_byval
            .iter_mut()
            .for_each(|(_, d)| fix_proto(&mut d.pieces));
        self.format_sites
            .iter_mut()
            .for_each(|f| fix_proto(&mut f.pieces));
        self.call_prototypes
            .iter_mut()
            .for_each(|(_, p)| fix_proto(p));
        self.swift_types
            .declared
            .iter_mut()
            .for_each(|d| fix_proto(&mut d.pieces));
        let helpers = &mut self.swift_helpers;
        helpers.symbols.iter_mut().for_each(|s| {
            if s.kind == SymKind::Data {
                fix_data(&mut s.name);
            } else {
                fix(&mut s.name);
            }
        });
        helpers.fid_names.iter_mut().for_each(|f| fix(&mut f.name));
        helpers
            .typed_data
            .iter_mut()
            .for_each(|d| fix_data(&mut d.name));
        helpers
            .prototypes_at
            .iter_mut()
            .for_each(|(_, p)| fix_proto(p));
    }
}

/// (unlace `cppsig`) Prototypes read off a C++ mangled symbol, in two certainty
/// tiers.
///
/// Itanium mangling does not distinguish a static member function from a
/// non-static one, and adding a `this` that is not there shifts EVERY parameter
/// by one position — strictly worse than leaving the function untouched. So the
/// pass computes both tiers at load and the commit boundary selects with
/// `--option cppsig`: `proven` applies only the first, `inferred` applies both.
/// Both are keyed by ENTRY ADDRESS, like [`CppDwarfFacts::prototypes`] and for
/// the same reason.
#[derive(Default, Debug)]
pub struct CppSigFacts {
    /// The mangling ENTAILS the answer: a constructor, a destructor, a
    /// cv-/ref-qualified member (all three take `this`), an unqualified global
    /// name or an explicit MSVC `__cdecl` (none of which can).
    pub proven: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
    /// A nested name whose `this`-ness was decided from class evidence mined out
    /// of the binary's own symbols (a scope owning a ctor/dtor/cv-member or a
    /// `_ZTV`/`_ZTI`/`_ZTS` symbol is a class; one with no such witness is a
    /// namespace).
    pub inferred: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
    /// (unlace `msvcsig`) The MSVC-mangled declarations read with their calling
    /// convention, return type and hidden return pointer, from defined symbols and
    /// from PE imports. The third field names the prototype model the pieces were
    /// laid out for (`__thiscall`, `__cdecl`, ...) on a 32-bit x86 image, where the
    /// convention decides the storage; `None` elsewhere.
    pub msvc: Vec<(
        u64,
        unlace_decomp::fspec::PrototypePieces,
        Option<&'static str>,
    )>,
    /// (unlace `msvcbyval`) The MSVC `__cdecl` imports in [`Self::msvc`] left open
    /// at a by-value class, as whole declarations the call sites size.
    pub msvc_byval: Vec<(u64, unlace_decomp::msvcbyval::ByvalDecl)>,
    /// (unlace `msvcbyval`) The entries an MSVC name declares as building the
    /// object at an address they are handed: a `__thiscall` constructor, or a
    /// function returning a class through its hidden pointer.
    pub msvc_builders: Vec<(u64, unlace_decomp::msvcbyval::Builder)>,
}

/// (unlace `cppproto`) The DWARF facts recovered by resolving a subprogram DIE
/// through its `DW_AT_specification`/`DW_AT_abstract_origin` link and qualifying
/// it by its namespace/class ancestry — the C++ shapes the name-only walk drops.
///
/// Fields mirror the same-named [`AnalysisOutput`] streams; when the gate is on
/// the commit folds `symbols`/`locals` into those streams and applies
/// `prototypes` through the address-keyed binding below.
#[derive(Default, Debug)]
pub struct CppDwarfFacts {
    /// Function symbols for definition DIEs whose name lives on the linked
    /// declaration (an out-of-line member/namespace definition), carrying the
    /// namespace-qualified name (`Account::deposit`).
    pub symbols: Vec<SymFact>,
    /// Named, typed `DW_OP_fbreg` stack locals of those same definitions.
    pub locals: Vec<LocalFact>,
    /// Prototypes keyed by the subprogram's ENTRY ADDRESS (`DW_AT_low_pc`) rather
    /// than by name. Address is what the parked-prototype store is keyed by on the
    /// read side, and it is the only key that survives C++: a demangled template
    /// name (`maxof<int>`) is normalized to `maxof` in unlace's symbol table, and a
    /// qualified name (`Account::deposit`) lives in a nested scope the global
    /// by-name query never reaches.
    pub prototypes: Vec<(u64, unlace_decomp::fspec::PrototypePieces)>,
}

impl AnalysisOutput {
    /// Fold another output into this one (concatenation; dedup is the driver's job).
    pub fn merge(&mut self, other: AnalysisOutput) {
        self.symbols.extend(other.symbols);
        self.go_chanrecv2 = self.go_chanrecv2.or(other.go_chanrecv2);
        self.data_objects.extend(other.data_objects);
        self.dwarf_typed_globals.extend(other.dwarf_typed_globals);
        self.tls_layout = self.tls_layout.take().or(other.tls_layout);
        self.dwarf_reg_locals.extend(other.dwarf_reg_locals);
        self.dwarf_param_regs.extend(other.dwarf_param_regs);
        self.dwarf_breg_locals.extend(other.dwarf_breg_locals);
        self.dwarf_const_locals.extend(other.dwarf_const_locals);
        self.dwarf_stack_value_regs
            .extend(other.dwarf_stack_value_regs);
        self.typed_data.extend(other.typed_data);
        self.cortexm_scs = self.cortexm_scs.or(other.cortexm_scs);
        self.go_type_globals.extend(other.go_type_globals);
        self.go_itabs.extend(other.go_itabs);
        self.go_itab_inputs.extend(other.go_itab_inputs);
        self.swift_enum_cases.extend(other.swift_enum_cases);
        self.swift_async.extend(other.swift_async);
        self.swift_types
            .typed_data
            .extend(other.swift_types.typed_data);
        self.swift_types
            .prototypes
            .extend(other.swift_types.prototypes);
        self.swift_types
            .param_locks
            .extend(other.swift_types.param_locks);
        self.swift_types.models.extend(other.swift_types.models);
        self.swift_types
            .input_hints
            .extend(other.swift_types.input_hints);
        self.swift_types.declared.extend(other.swift_types.declared);
        self.swift_types.no_self.extend(other.swift_types.no_self);
        self.swift_types
            .runtime_context
            .extend(other.swift_types.runtime_context);
        self.swift_types
            .async_imports
            .extend(other.swift_types.async_imports);
        self.swift_types.regs = self.swift_types.regs.or(other.swift_types.regs);
        self.swift_types.dispatch = self
            .swift_types
            .dispatch
            .take()
            .or(other.swift_types.dispatch);
        self.swift_positional_names
            .extend(other.swift_positional_names);
        self.swift_helpers
            .symbols
            .extend(other.swift_helpers.symbols);
        self.swift_helpers
            .fid_names
            .extend(other.swift_helpers.fid_names);
        self.swift_helpers
            .typed_data
            .extend(other.swift_helpers.typed_data);
        self.swift_helpers
            .prototypes_at
            .extend(other.swift_helpers.prototypes_at);
        self.swift_witnesses
            .names
            .extend(other.swift_witnesses.names);
        self.swift_witnesses
            .prototypes
            .extend(other.swift_witnesses.prototypes);
        self.swift_witnesses
            .typed_data
            .extend(other.swift_witnesses.typed_data);
        self.entries.extend(other.entries);
        self.fde_bodies.extend(other.fde_bodies);
        self.fde_interior_entries.extend(other.fde_interior_entries);
        self.eh_cold.extend(other.eh_cold);
        self.owned_tails.extend(other.owned_tails);
        self.import_call_sites.extend(other.import_call_sites);
        self.pdb_bodies.extend(other.pdb_bodies);
        self.entry_names.extend(other.entry_names);
        self.ppc32_pic_slots.extend(other.ppc32_pic_slots);
        self.noreturn.extend(other.noreturn);
        self.no_fallthru_calls.extend(other.no_fallthru_calls);
        self.eh_call_sites.extend(other.eh_call_sites);
        self.msvc_eh_sites.extend(other.msvc_eh_sites);
        self.msvc_funclets.extend(other.msvc_funclets);
        self.call_returns.extend(other.call_returns);
        self.kernel_bugs.extend(other.kernel_bugs);
        self.arm_pool_extents.extend(other.arm_pool_extents);
        self.readonly.extend(other.readonly);
        self.const_ranges.extend(other.const_ranges);
        self.objc_self_types.extend(other.objc_self_types);
        if other.objc_classes.is_some() {
            self.objc_classes = other.objc_classes;
        }
        self.kalloc_types.extend(other.kalloc_types);
        self.com_interfaces.extend(other.com_interfaces);
        self.objc_self_hints.extend(other.objc_self_hints);
        self.dext_this_hints.extend(other.dext_this_hints);
        self.externref.extend(other.externref);
        self.import_slot_names.extend(other.import_slot_names);
        self.vcall_sites.extend(other.vcall_sites);
        self.cpp_vtables.classes.extend(other.cpp_vtables.classes);
        self.cpp_vtables
            .slot_ranges
            .extend(other.cpp_vtables.slot_ranges);
        self.cpp_vtables
            .this_types
            .extend(other.cpp_vtables.this_types);
        self.cpp_vtables.tables.extend(other.cpp_vtables.tables);
        self.iokit_cxx
            .vtables
            .classes
            .extend(other.iokit_cxx.vtables.classes);
        self.iokit_cxx
            .vtables
            .slot_ranges
            .extend(other.iokit_cxx.vtables.slot_ranges);
        self.iokit_cxx.this_types.extend(other.iokit_cxx.this_types);
        self.iokit_cxx
            .vtable_points
            .extend(other.iokit_cxx.vtable_points);
        self.iokit_cxx.meta_slots.extend(other.iokit_cxx.meta_slots);
        self.iokit_cxx.allocs.extend(other.iokit_cxx.allocs);
        self.data_import_slots.extend(other.data_import_slots);
        self.strings.extend(other.strings);
        self.bounded_strings.extend(other.bounded_strings);
        self.wide_strings.extend(other.wide_strings);
        self.wide_strings32.extend(other.wide_strings32);
        self.cfstrings.extend(other.cfstrings);
        self.blobs.extend(other.blobs);
        self.prototypes.extend(other.prototypes);
        self.prototypes_at.extend(other.prototypes_at);
        self.dwarf_decl_prototypes
            .extend(other.dwarf_decl_prototypes);
        self.dwarf_nocall.extend(other.dwarf_nocall);
        self.arm_float_prototypes.extend(other.arm_float_prototypes);
        self.withheld_prototypes.extend(other.withheld_prototypes);
        self.main_decl_at.extend(other.main_decl_at);
        self.c_runtime_imports.extend(other.c_runtime_imports);
        self.guard_dispatch_slots.extend(other.guard_dispatch_slots);
        self.context_paints.extend(other.context_paints);
        self.inventory_context_paints
            .extend(other.inventory_context_paints);
        self.tracked_regs.extend(other.tracked_regs);
        self.entry_tracks.extend(other.entry_tracks);
        self.call_fixups.extend(other.call_fixups);
        self.models.extend(other.models);
        self.locals.extend(other.locals);
        self.comments.extend(other.comments);
        self.header_comments.extend(other.header_comments);
        self.fid_names.extend(other.fid_names);
        self.function_bodies.extend(other.function_bodies);
        self.global_widths.extend(other.global_widths);
        self.data_vetoed.extend(other.data_vetoed);
        self.signature_vetoes.extend(other.signature_vetoes);
        self.case_entries.extend(other.case_entries);
        self.fid_prototypes.extend(other.fid_prototypes);
        self.fid_databases.extend(other.fid_databases);
        self.fallback_names.extend(other.fallback_names);
        self.cpp_dwarf.symbols.extend(other.cpp_dwarf.symbols);
        self.cpp_dwarf.locals.extend(other.cpp_dwarf.locals);
        self.cpp_dwarf.prototypes.extend(other.cpp_dwarf.prototypes);
        self.go_dwarf.extend(other.go_dwarf);
        self.go_pointer_methods.extend(other.go_pointer_methods);
        self.cpp_sig.proven.extend(other.cpp_sig.proven);
        self.cpp_sig.inferred.extend(other.cpp_sig.inferred);
        self.cpp_sig.msvc.extend(other.cpp_sig.msvc);
        self.cpp_sig.msvc_byval.extend(other.cpp_sig.msvc_byval);
        self.cpp_sig
            .msvc_builders
            .extend(other.cpp_sig.msvc_builders);
        self.format_sites.extend(other.format_sites);
        self.call_prototypes.extend(other.call_prototypes);
        self.uefi_installs.extend(other.uefi_installs);
        self.libctypes_glibc |= other.libctypes_glibc;
        self.libctypes_refused |= other.libctypes_refused;
        self.libctypes_streams |= other.libctypes_streams;
        if other.typelib.is_some() {
            self.typelib = other.typelib;
        }
        if other.arm_frames.is_some() {
            self.arm_frames = other.arm_frames;
        }
    }
}

/// (unlace `typelib`) What [`crate::protos::typelib::TypeLibPass`] read off
/// the object file for the prebuilt type library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeLibFacts {
    /// The library target the image is (`linux x86_64`).
    pub target: &'static str,
    /// The image links against glibc rather than the C library the library was
    /// built from.
    pub glibc: bool,
    /// Every imported function with each address it is reached at.
    pub imports: Vec<(String, u64)>,
    /// The imported names no function the image defines shares, sorted.
    pub named: Vec<String>,
    /// The PE optional-header `Subsystem` (1 native, 2/3 Windows GUI/CUI,
    /// 10..=13 EFI), which picks the IDA Windows type libraries; `None` for an
    /// image that is not a PE.
    pub subsystem: Option<u16>,
    /// (unlace `typelib auto`) The IDA type libraries IDA would load for an ELF
    /// or Mach-O image: per slot, candidate paths relative to an IDA `til`
    /// directory, the first that exists being read
    /// (`analyzers::protos::typelib::til_slots`).
    pub til_slots: Vec<Vec<String>>,
    /// (unlace `flirttil`) The type libraries the applicable FLIRT signatures
    /// autoload, each with the `.sig` that names it. Read only when `flirt` and
    /// `flirttil` are on (`analyzers::flirt::autoloaded_tils`).
    pub flirt_tils: Vec<(std::path::PathBuf, String)>,
}

/// (unlace `formatstring static`) One printf/scanf-family call site whose format
/// string the load-time resolver read out of the image.
///
/// `pieces` is the same per-call-site override the decompile-time loop builds —
/// the callee's fixed parameters followed by the format-derived argument types,
/// with the varargs closed — so the decompiler side does not know which half
/// produced it.
#[derive(Clone, Debug)]
pub struct FormatSiteFact {
    /// Entry VMA of the function CONTAINING the call site (the park key).
    pub func: u64,
    /// VMA of the call instruction the override applies at.
    pub callpoint: u64,
    /// The per-call-site prototype override.
    pub pieces: unlace_decomp::fspec::PrototypePieces,
    /// Which parameter of `pieces` is the format.
    pub format_slot: usize,
    /// The format string's VMA (for a `gettext` hop, the msgid's).
    pub format_vma: u64,
}

/// Read-only inputs an analysis sees: the parsed object, the loaded image
/// (vma -> bytes), and the resolved architecture (endianness/pointer size).
pub struct AnalysisCtx<'a> {
    /// The parsed object file (read-only `object` crate view).
    pub file: &'a object::File<'a>,
    /// The raw image bytes `file` was parsed from. Threaded to the import boundary
    /// (`format::resolve_imports`), which some formats (PE/Mach-O) re-parse with a
    /// typed parser; the ELF impl ignores it.
    pub bytes: &'a [u8],
    /// The loaded image backing byte reads at a vma.
    pub image: Option<&'a ObjectLoadImage>,
    /// The engine architecture (read access to types/spaces/options).
    pub arch: &'a Architecture,
    /// The optional Listing/xref disassembly model (`--option listing on`,
    /// default-off). `None` unless the Listing tier is enabled and built at load
    /// (real-ELF path only). PR1 always leaves this `None`; PR2 builds it.
    pub listing: Option<&'a Listing>,
    /// Where the image lives **on disk**, when it does.
    ///
    /// Everything else in this context is the image's *content*; this is the one
    /// field that says where the content came from, which is what a pass needs to
    /// reach a companion file the image itself only names — a `.pdb` sidecar, a
    /// `.dSYM` bundle, a `.gnu_debuglink` target. Derived once, at the context
    /// build, from the load image's own filename
    /// ([`crate::passes::image_on_disk_path`]) and `None` unless that names an
    /// existing file, so a pass may treat `Some(p)` as "the image is this file"
    /// and resolve companions relative to `p.parent()`.
    pub image_path: Option<&'a std::path::Path>,
}

/// One program-prep analysis. Implementors mirror the `elf_plt` contract: pure
/// over the context, additive, never failing.
pub trait AnalysisPass {
    /// The phase this pass feeds (for ordering + `phase map` registry parity).
    fn phase(&self) -> Phase;
    /// Stable id used to gate the pass on/off as a settable assertion
    /// (registered in `phases.toml`, flippable via `--option <id> on|off`).
    fn id(&self) -> &'static str;
    /// Gather facts. Pure over `ctx`; produces output, performs no engine mutation.
    fn run(&self, ctx: &AnalysisCtx) -> AnalysisOutput;
}

/// Run every enabled pass over the same context and merge their outputs.
///
/// The merged [`AnalysisOutput`] is then committed into the engine in one place
/// (the bootstrap, `unlace-console`'s `engine::bootstrap_from_object`). Committing is
/// added alongside the first pass that seeds the symbol/type tables; today the
/// PLT/GOT path still commits inline in [`crate::loadimage_object`].
pub fn run_analyses(ctx: &AnalysisCtx, passes: &[Box<dyn AnalysisPass>]) -> AnalysisOutput {
    let mut out = AnalysisOutput::default();
    for pass in passes {
        out.merge(pass.run(ctx));
    }
    out
}

#[cfg(test)]
mod tests;
