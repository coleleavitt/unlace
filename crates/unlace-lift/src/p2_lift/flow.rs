//! Port of `decompiler/cpp/flow.{hh,cc}` (W3, item `w3-ir-flow`) — [`FlowInfo`],
//! the class that generates the control-flow structure for a single function by
//! following machine-instruction p-code, instruction-by-instruction, from the
//! entry address.
//!
//! ## Two-phase model (verbatim from `flow.hh`)
//!
//! Control-flow is generated in two phases.  [`FlowInfo::generate_ops`] produces
//! every raw p-code op (into the [`PcodeOpBank`](crate::op::PcodeOpBank) \e dead
//! list) for every machine instruction reachable from the entry point, following
//! all flow and trimming at RETURN; CALL/CALLIND are fall-through.
//! [`FlowInfo::generate_blocks`] then organizes the raw ops into
//! `PcodeBlockBasic`s and wires the directed control-flow edges.
//!
//! ## What this wave ports (self-contained at the W3 IR level)
//!
//! The **pure control-flow analysis** over the op graph + the visited-instruction
//! map + the address stack is fully transcribed, statement-for-statement, because
//! it touches only the W3 IR surface (`Funcdata`'s op/varnode/block banks, the
//! `op*` mutators, `Address`/`SeqNum`):
//!
//!   - the [`VisitStat`] map and `target`/`branch_target`/`find_rel_target`/
//!     `fallthru_op`/`new_address`/`update_target` lookups — **THE op-creation
//!     and SeqNum-allocation order of the decompiler** (the `addrlist` stack walk
//!     in `fallthru`/`set_fallthru_bound`, the `xref_control_flow` classification,
//!     and the `maxtime`/`delete_remaining_ops` relative-branch trimming) is
//!     transcribed exactly;
//!   - `artificial_halt`, `reinterpreted`, `handle_out_of_bounds`,
//!     `find_unprocessed`, `dedup_unprocessed`, `fillin_branch_stubs`;
//!   - the block-building trio `collect_edges`/`split_basic`/`connect_basic` and
//!     the `generate_blocks` shell.
//!
//! ## Cross-wave boundary: the [`FlowEnvironment`] trait (W2 wired, W4/W6 deferred)
//!
//! `FlowInfo` in C++ reaches its owning `Architecture` (`glb`) for several
//! subsystems that are **not** part of the W3 IR: the SLEIGH `Translate`
//! (`glb->translate->oneInstruction`, W2 — *available* as the unlace-sleigh
//! [`Translate`](unlace_sleigh::translate::Translate) trait), the W6 op-code →
//! `TypeOp` table (`glb->inst[opc]`, needed so `opSetOpcode(op, OpCode)` resolves
//! the behavioral-class flags `is_branch()`/`is_code_ref()`/`code()` read), the
//! user-op table (`glb->userops`, the CALLOTHER-injected check), the p-code
//! injection library (`glb->pcodeinjectlib`), and the per-function `Override`
//! hooks (`data.getOverride()`).  None of those live on the W3 `Architecture`
//! skeleton ([`crate::context::ArchContext`]).
//!
//! Rather than half-wire them, this module declares a **local boundary trait**
//! [`FlowEnvironment`] carrying exactly the slice `FlowInfo` needs: the
//! `Translate` for `oneInstruction`, an op-code→`TypeOp` resolver (the W6 table),
//! the flow-override lookup (W4 `Override`), the CALLOTHER-injected predicate
//! (W4 user-ops), and the V850/SPARC unlace anchor predicates.  The W3-portable
//! algorithms drive `FlowInfo` against this trait, so they compile and are
//! testable against a real [`Translate`] instance now; W4 supplies the concrete
//! `Architecture`-backed impl by wiring the trait, without touching the ported
//! algorithm bodies.
//!
//! ## Deferred surfaces (`// STUB(W4)` / `// STUB(W6)`) — losses
//!
//! The op-building emitter (C++ `PcodeEmitFd::dump`) needs `newVarnodeOut`
//! (→ `opSetOutput` → the `(vbank,obank)` split-borrow accessor that only the
//! `funcdata` owner can add) and `newCodeRef` (a `funcdata_varnode` factory not
//! yet ported); both are boundary-noted.  The call-site machinery (`FuncCallSpecs`,
//! `setupCallSpecs`/`setupCallindSpecs`/`checkForFlowModification`/`queryCall`),
//! jump-table recovery (`JumpTable`, `recoverJumpTables`/`truncateIndirectJump`/
//! `checkMultistageJumptables`), p-code injection (`injectPcode`/`doInjection`/
//! `injectUserOp`/`inlineSubFunction`/the inline-clone family), `Override` hooks,
//! and the `warning`/`warningHeader`/`removeUnreachableBlocks` reporting are all
//! W4 subsystems — their methods are present as faithful skeletons that drive the
//! W3-portable parts and return a precise [`UnlaceError`] / `// STUB(W4)` note at
//! the subsystem boundary.  Recorded in the structured `losses`.
//!
//! ## GH-8817 V850 anchor (`flow.cc:278`)
//!
//! The unlace `xref_control_flow` anchor edit (reclassify a V850 `jmp [reg]` CALLIND
//! to BRANCHIND for switch recovery) is transcribed; the `option
//! v850indirectbranch` read is the `// STUB(W4): ArchOption v850indirectbranch`
//! default-false predicate on [`FlowEnvironment`] (and the SPARC struct-return
//! `// STUB` anchor of `flow.cc:326` likewise).

#[doc(hidden)]
pub use crate::fspec::next_fspec_handle;
pub use crate::funcdata_block::JtPipelineFn;
pub use crate::funcdata_block::VisitStat;
pub use crate::funcdata_block::VisitedMap;
use crate::ppc32piccalls::FuncdataPpc32piccallsExt;
use std::collections::BTreeMap;
use unlace_base::address::{Address, SeqNum};
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::types::{int4, uint4, uintb, uintm};
use unlace_num::opcodes::OpCode;
use unlace_sleigh::translate::{PcodeEmit, Translate};

use crate::context::{BlockId, OpId, TypeOp};
use crate::funcdata::Funcdata;
use crate::jumptable::RecoveryMode;
use crate::op::pcodeop_flags;

pub use crate::flow_flags;

/// The unlace flow-override modes (C++ `Override::NONE`/... , `override.hh`).
///
/// STUB(W4): the per-function `Override` subsystem (`override.{hh,cc}`) is W4;
/// only the `NONE` sentinel is reached by `process_instruction`'s override branch,
/// so the W3-portable shell carries the `NONE` discriminant and the
/// [`FlowEnvironment::flow_override`] hook reports it.
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowOverride {
    /// No override (C++ `Override::NONE`).
    NONE,
}

/// (unlace `evmcalls`) A classified EVM `JUMP`.
enum EvmJump {
    /// A call to the function at this entry, and the return label when it is
    /// not the next instruction.
    /// `true` when the callee never returns.
    Call(Address, Option<Address>, bool),
    /// A call whose return label starts a terminal tail several calls share:
    /// the call, then a call to the tail, which does not return.
    CallThenTail(Address, Address),
    /// A return through the label the caller pushed.
    Return,
    /// A jump to a constant label.
    Branch(Address),
}

/// Which kind of injection [`FlowInfo::do_injection`] is weaving in (C++
/// `doInjection` resolves the payload differently for the two callers, but the
/// weave-in tail is shared).
#[derive(Debug, Clone, Copy)]
enum InjectSource {
    /// A CALLOTHER user-op injection — payload resolved via the user-op table
    /// (C++ `FlowInfo::injectUserOp`, `fc == 0`).  Carries the user-op index.
    UserOp(uintb),
    /// A CALL/CALLIND call-fixup injection — payload resolved by the call spec's
    /// parked inject id (C++ `FlowInfo::injectSubFunction`, `fc != 0`).  Carries
    /// the inject id.
    CallFixup(int4),
}

/// (unlace) Second stagings one flow spends on re-entered dispatch tables. Each
/// finds one more target with a partial decompile of the function so far, so
/// a longer chain keeps what it has and says so.
const UNLACE_MAX_REENTRY_STAGES: usize = 128;

/// The W4/W6 subsystem slice [`FlowInfo`] reaches through its owning
/// `Architecture` (C++ `glb`) and per-function `Override`.
///
/// This is a **local boundary** (the serial-chain porter's right): it abstracts
/// exactly the non-W3-IR surface the flow algorithms touch, so they compile and
/// are testable against a real [`Translate`] now.  W4 supplies the concrete
/// `Architecture`/`Override`-backed implementor; the algorithm bodies in this
/// module never change.
pub trait FlowEnvironment {
    /// A flow-lifetime snapshot of the live map, available only for eligible images.
    fn mapped_flow_image(&self) -> Option<&dyn unlace_sleigh::loadimage::ImageBytes> {
        None
    }
    /// The SLEIGH translator (C++ `glb->translate`).  W2 — *available*.
    ///
    /// `one_instruction(emit, baseaddr)` lifts one machine instruction's raw
    /// p-code, returning the instruction length in bytes.
    fn translate(&self) -> &dyn Translate;

    fn arm_decode_mode(&self, _addr: &Address) -> Option<super::armflowcontext::ArmDecodeMode> {
        None
    }

    fn preserve_arm_decode_mode(
        &self,
        _addr: &Address,
        _mode: super::armflowcontext::ArmDecodeMode,
        _entry: bool,
    ) {
    }

    /// Resolve an [`OpCode`] to its behavioral-class [`TypeOp`]
    /// (C++ `glb->inst[opc]`).  // STUB(W6)
    ///
    /// The returned `TypeOp` must carry the op-code's property-flag word
    /// (`pcodeop_flags::branch`/`call`/`coderef`/`marker`/…) so that, after
    /// `opSetOpcode`, the op's `is_branch()`/`is_call()`/`is_code_ref()`/`code()`
    /// queries the flow classifier reads return the C++ values.  The W3 test impl
    /// builds these from a static table; W6 returns the interned singleton.
    fn resolve_typeop(&self, opc: OpCode) -> TypeOp;

    /// Get the flow-override mode registered for `addr` (C++
    /// `data.getOverride().getFlowOverride(addr)`).  // STUB(W4)
    ///
    /// The W3 shell always reports [`FlowOverride::NONE`].
    fn flow_override(&self, _addr: &Address) -> FlowOverride {
        FlowOverride::NONE
    }

    /// Does the function have any registered flow-override instructions (C++
    /// `data.getOverride().hasFlowOverride()`).  // STUB(W4)
    fn has_flow_override(&self) -> bool {
        false
    }

    /// (unlace) Does `addr` have at least one byte backed by the load image?
    ///
    /// Consulted by [`FlowInfo::new_address`] before a branch target is queued
    /// for decode: an address the image cannot supply bytes for is a dead end,
    /// not an instruction.  The default reports `true`, so an environment with
    /// no load image (the W3 test shells) keeps the unconditional queueing the
    /// walk has always done.
    fn code_bytes_mapped(&self, _addr: &Address) -> bool {
        true
    }

    /// Is the CALLOTHER `op` a user-op marked as \e injected (C++
    /// `glb->userops.getOp(in0)->getType() == UserPcodeOp::injected`).
    ///
    /// The default reports `false` (the W3 shell has no user-op table); the
    /// engine-backed [`ArchFlowEnv`](crate::decompile_drive) queries
    /// `glb->userops.getOp(index)->getType()`.  When true, the CALLOTHER is
    /// queued onto `injectlist` and replaced by its callother-fixup p-code in
    /// `inject_pcode` (e.g. the MIPS `setISAMode` no-op that, once injected as a
    /// dead COPY, is dead-code-eliminated).
    /// (unlace `antidebug`) The name of user-op `userop_index`, when the
    /// environment has a user-op table. The W3 shell has none.
    fn userop_name(&self, _userop_index: uintb) -> Option<String> {
        None
    }

    fn is_injected_userop(&self, _userop_index: uintb) -> bool {
        false
    }

    /// The ISA-mode marker does not change general-register values.
    fn is_isa_mode_switch(&self, _userop_index: uintb) -> bool {
        false
    }

    /// Emit the callother-fixup p-code for the \e injected user-op `userop_index`
    /// into `emit`, resolving its parameters against `context` (C++
    /// `FlowInfo::injectUserOp` → `payload->inject(icontext,emitter)` via the
    /// SLEIGH inject engine).
    ///
    /// The default errs (the W3 shell has no inject library / compiled template);
    /// the engine-backed env looks up the user-op's `InjectedUserOp` payload, its
    /// compiled `ConstructTpl`, and drives `SleighInjectEngine::emit_payload`.
    fn inject_userop(
        &self,
        _userop_index: uintb,
        _context: &mut crate::pcodeinject::InjectContext,
        _emit: &mut dyn unlace_sleigh::translate::PcodeEmit,
    ) -> UnlaceResult<()> {
        Err(UnlaceError::lowlevel(
            "inject_userop: no inject engine in this FlowEnvironment",
        ))
    }

    /// Is the \e injected user-op `userop_index`'s callother-fixup payload marked
    /// \e incidental-copy (C++ `payload->isIncidentalCopy()`)?  When true,
    /// `doInjection` marks the injected COPYs incidental so deadcode/expression
    /// folding can dissolve them (the MIPS `setISAMode` fixup sets it).  The W3
    /// shell reports `false`.
    fn is_incidental_copy_userop(&self, _userop_index: uintb) -> bool {
        false
    }

    /// Emit a \e call-fixup injection payload (resolved by raw inject id) into
    /// `emit` (C++ `FlowInfo::injectSubFunction` → `payload->inject(icontext,
    /// emitter)` via the SLEIGH inject engine).  Unlike [`inject_userop`] the
    /// payload is named by `inject_id` directly (`fc->getInjectId()`, parked by
    /// `IfcFixupApply`), not via the user-op table.  The default errs (no inject
    /// engine in the W3 shell); the engine-backed env drives
    /// `SleighInjectEngine::emit_payload` over the library payload + compiled tpl.
    fn inject_call_fixup_payload(
        &self,
        _inject_id: int4,
        _context: &mut crate::pcodeinject::InjectContext,
        _emit: &mut dyn unlace_sleigh::translate::PcodeEmit,
    ) -> UnlaceResult<()> {
        Err(UnlaceError::lowlevel(
            "inject_call_fixup_payload: no inject engine in this FlowEnvironment",
        ))
    }

    /// Is the call-fixup payload `inject_id`'s body marked \e incidental-copy
    /// (C++ `payload->isIncidentalCopy()`)?  The W3 shell reports `false`.
    fn is_incidental_copy_payload(&self, _inject_id: int4) -> bool {
        false
    }

    /// The \e param-shift of the call-fixup payload `inject_id` (C++
    /// `payload->getParamShift()`): the number of parameters shifted in the
    /// original call, propagated to the injected call's callspec.  The W3 shell
    /// reports `0`.
    fn call_fixup_param_shift(&self, _inject_id: int4) -> int4 {
        0
    }

    /// The display name of the call-fixup `inject_id` (C++
    /// `glb->pcodeinjectlib->getCallFixupName(injectid)`), used in the
    /// `warningHeader` after a sub-function injection.  The W3 shell reports an
    /// empty name.
    fn call_fixup_name(&self, _inject_id: int4) -> String {
        String::new()
    }

    /// Build a locked override [`FuncProto`](crate::fspec::FuncProto) from the
    /// parsed [`PrototypePieces`](crate::fspec::PrototypePieces) of an `override
    /// prototype <addr> <decl>` (C++ `IfcProtooverride`'s `new FuncProto;
    /// setInternal(pieces.model, void); setPieces(pieces)`).  Used by
    /// `build_call_specs` to apply the override onto the matching call spec
    /// (`Override::applyPrototype` → `fspecs.copy(*proto)`).  The W3 shell has no
    /// type factory / model registry and reports `None`.
    fn build_override_proto(
        &self,
        _pieces: &crate::fspec::PrototypePieces,
    ) -> UnlaceResult<Option<crate::fspec::FuncProto>> {
        Ok(None)
    }

    /// (unlace) The prototype the loader parked for the call instruction at `site`
    /// ([`crate::p2_lift::callsiteproto`]).
    fn call_site_prototype(&self, _site: &Address) -> Option<crate::fspec::PrototypePieces> {
        None
    }

    /// A PC-capture transfer to an interior the loader assigned to this function.
    fn is_ppc_pc_capture(&self, _fd: &Funcdata, _op: OpId) -> bool {
        false
    }

    /// (unlace) GH-8817: is `op` a V850 `jmp [reg]` CALLIND to reclassify as
    /// BRANCHIND? (C++ `unlaceIsV850IndirectJmp`).
    ///
    /// // STUB(W4): ArchOption v850indirectbranch — gated on `option
    /// v850indirectbranch on|off`, default \b false (upstream byte-identical).
    fn is_v850_indirect_jmp(&self, _fd: &Funcdata, _op: OpId) -> bool {
        false
    }

    /// Return the trap producer for a SPARC struct-return marker branch when enabled.
    fn sparc_struct_ret_trap_producer(&self, _fd: &Funcdata, _op: OpId) -> Option<OpId> {
        None
    }

    /// (unlace `fastfailnoreturn`) Is `op` the CALLIND half of a Windows `int 0x29`
    /// (`__fastfail`), which never returns?  See
    /// [`unlace_fastfailnoreturn`](crate::fastfailnoreturn).  The default shell
    /// reports `false` (upstream behavior: the interrupt is an ordinary modelled
    /// call, so the cspec's `extrapop` raises the stack pointer by 8 at every site).
    fn is_fastfail_callind(&self, _fd: &Funcdata, _op: OpId) -> bool {
        false
    }

    /// (unlace #1288) Is `op` the CALLIND half of an interrupt that ends an MS-DOS
    /// program (`INT 20h`, `INT 27h`, `INT 21h` with AH 00h/31h/4Ch)?  Flow ends
    /// there as after a call to a no-return function.  The default shell reports
    /// `false`.
    fn is_dos_exit_callind(&self, _fd: &Funcdata, _op: OpId) -> bool {
        false
    }

    /// (unlace `msvcsig`) The import slot the CALLIND `op` calls through, when that
    /// slot carries a locked MSVC prototype, so the call is direct from the flow
    /// on. See [`unlace_msvcimportcall`](crate::msvcimportcall). The default
    /// shell reports `None` (upstream behavior: `ActionDeindirect` resolves it
    /// later and the function restarts).
    fn msvc_import_slot(&self, _fd: &Funcdata, _op: OpId) -> Option<Address> {
        None
    }

    /// (unlace) The function the CALLIND `op` reaches through a relocated read-only
    /// slot (a RELRO `.got` word the loader filled), when that function never
    /// returns, so the call is direct and halts from the flow on. The default
    /// shell reports `None` (upstream behavior: `ActionDeindirect` resolves the
    /// folded slot later and the function restarts to plant the halt).
    fn relro_noreturn_call(&self, _fd: &Funcdata, _op: OpId) -> Option<Address> {
        None
    }

    /// (unlace `arm64evcall`) The direct callee of the arm64e virtual call at
    /// `site` when its vtable slot holds one method in this image, or a note
    /// naming the candidates when it holds several. The default shell knows
    /// none.
    fn vcall_resolution(&self, _site: &Address) -> (Option<Address>, Option<String>) {
        (None, None)
    }

    /// (unlace `guarddispatch`) The register holding the real target, when the
    /// CALLIND `op` calls through a Control Flow Guard dispatch slot. See
    /// [`unlace_guarddispatch`](crate::guarddispatch). The default shell
    /// reports `None`.
    fn guard_dispatch_target(
        &self,
        _fd: &Funcdata,
        _op: OpId,
    ) -> Option<unlace_num::pcoderaw::VarnodeData> {
        None
    }

    /// (unlace `--assert callee`) Did the caller state where the indirect jump at
    /// `site` goes? See [`unlace_calleeoverride`](crate::calleeoverride).
    fn stated_callee_site(&self, _fd: &Funcdata, _site: &Address) -> bool {
        false
    }

    /// (unlace `msvcsig`) Does `entry` carry a locked MSVC prototype? Such a callee's
    /// copied prototype gets the stack adjustment its parameter list implies, as
    /// `ActionDefaultParams` gives a declared callee it seeds itself
    /// (`calleeprotostack`). The default shell reports `false`.
    fn msvc_locked_entry(&self, _entry: &Address) -> bool {
        false
    }

    /// (unlace `int3pad`) Is `op` the CALLIND half of a decoded `int3`, and if so
    /// how long is the pad and does the flow end there?  See
    /// [`unlace_int3pad`](crate::int3pad).  The default shell reports `None`
    /// (upstream behavior: the pad prints as an indirect call through the `swi`
    /// userop and nothing says control ran into it).
    fn int3_pad_site(&self, _fd: &Funcdata, _op: OpId) -> Option<crate::int3pad::Int3PadSite> {
        None
    }

    /// (unlace) Is `op` the BRANCHIND half of an AArch64 `brk` whose immediate a
    /// compiler emits for a trap that does not return?  Matched, it becomes a
    /// no-return halt.  See [`unlace_brktrap`](crate::brktrap).
    fn brk_trap(&self, _fd: &Funcdata, _op: OpId) -> Option<crate::brktrap::BrkTrap> {
        None
    }

    /// (unlace) Is `op` the BRANCHIND half of a trap a Linux kernel `__bug_table`
    /// entry names? Matched, the trap's CALLOTHER and the entry are returned and
    /// the site prints as `BUG()` or `__WARN(file,line)`. See
    /// [`unlace_kernelbug`](crate::kernelbug).
    fn kernel_bug_site(
        &self,
        _fd: &Funcdata,
        _op: OpId,
    ) -> Option<(OpId, crate::kernelbug::KernelBugSite)> {
        None
    }

    /// (unlace) Does a Linux kernel `__bug_table` entry name the trap at `addr`?
    /// Such a `ud2` is a `WARN`/`BUG` statement of its own, not evidence about
    /// the call before it (`trapaftercall`).
    fn kernel_bug_trap_at(&self, _addr: u64) -> bool {
        false
    }

    /// (unlace) Is the direct BRANCH or bounded CBRANCH `op`, whose target is
    /// `dest`, an `-O2` tail call to another known function's entry (and so should
    /// be recovered as a `CALL` + `RETURN` rather than flow-followed into the
    /// callee)?  See [`unlace_tailcalljump`](crate::tailcalljump).
    ///
    /// // STUB(W4): ArchOption tailcalljump — gated on `option tailcalljump
    /// on|off`, default \b false (default-pipeline byte-identical).
    fn is_tail_call_branch(&self, _fd: &Funcdata, _op: OpId, _dest: &Address) -> bool {
        false
    }

    /// (unlace `tailcalljump`) Same question as
    /// [`is_tail_call_branch`](FlowEnvironment::is_tail_call_branch) for a
    /// `CPUI_BRANCHIND` whose recovered jump table has the single destination
    /// `dest`, which may lie outside the declared extent.  See
    /// [`unlace_is_tail_call_table`](crate::tailcalljump::unlace_is_tail_call_table).
    fn is_tail_call_table(
        &self,
        _fd: &Funcdata,
        _op: OpId,
        _dest: &Address,
        _dest_outside_extent: bool,
    ) -> bool {
        false
    }

    /// (unlace `tailcallframe`) Same question as
    /// [`is_tail_call_branch`](FlowEnvironment::is_tail_call_branch) for a `dest`
    /// the symbol table does NOT know: does the run of instructions ending at
    /// `op` tear down exactly the frame the entry block built, so the jump is a
    /// tail call into a callee no discovery oracle reached?  See
    /// [`unlace_tailcallframe`](crate::tailcallframe).  The default shell
    /// reports `false`.
    fn is_frame_teardown_tail_call(&self, _fd: &Funcdata, _op: OpId, _dest: &Address) -> bool {
        false
    }

    /// (unlace `tailcallframe`) The computed-jump form of
    /// [`is_frame_teardown_tail_call`](FlowEnvironment::is_frame_teardown_tail_call):
    /// the `CPUI_BRANCHIND` `op` has the single recovered destination `dest`, which
    /// the symbol table does not know. See
    /// [`unlace_is_frame_teardown_tail_table`](crate::tailcallframe::unlace_is_frame_teardown_tail_table).
    fn is_frame_teardown_tail_table(&self, _fd: &Funcdata, _op: OpId, _dest: &Address) -> bool {
        false
    }

    /// (unlace `evmcalls`) The image's classified EVM internal calls and
    /// returns. See [`unlace_evmcalls`](crate::evmcalls). The default
    /// shell has none.
    fn evm_calls(&self) -> Option<std::rc::Rc<crate::evmcalls::EvmCallMap>> {
        None
    }

    /// Resolve a direct-call entry address to its callee symbol (C++
    /// `FlowInfo::queryCall` → `Scope::queryFunction(entryaddr)`,
    /// `flow.cc:674`): return the callee's display name (so the call renders
    /// `name(args)` not the address) when the symbol table knows a function at
    /// that address.  `None` for an unknown callee (the generic `func_<addr>` /
    /// `sub_<addr>` name applies at print time).
    ///
    /// The W4 `Scope::queryFunction` returns a `Funcdata *` carrying the callee's
    /// own `FuncProto`; the proto is filled in at `ActionDefaultParams` time
    /// (`queryCall`'s `copyFlowEffects` postpone), so only the name is needed
    /// here.  The default returns no name (no symbol table in the W3 shell).
    fn query_call(&self, _entry: &Address) -> Option<String> {
        None
    }

    /// (unlace `objcresolve`) The method a message send at `callsite` was resolved
    /// to by an earlier decompile: the CALL goes there instead.
    fn query_call_retarget(&self, _callsite: &Address) -> Option<Address> {
        None
    }

    /// (unlace `objcresolve`) The prototype a retargeted stub site keeps.
    fn query_call_site_pieces(&self, _callsite: &Address) -> Option<crate::fspec::PrototypePieces> {
        None
    }

    /// The name a direct call to `entry` prints when no function is known there
    /// but a processor-spec `<default_symbols>` label outside the default code
    /// space is (eBPF's helper ids in the `syscall` space): the label names the
    /// callee, as a Ghidra function created at a labelled address does. Only a
    /// name: the label makes `entry` no function boundary, so `query_call` stays
    /// `None` for it.
    fn query_call_label(&self, _entry: &Address) -> Option<String> {
        None
    }

    /// (unlace `pltlocal`) The function the PLT stub at a direct-call `entry` is
    /// bound to by the image's own relocations, which the call spec is built at.
    /// The default shell has no loader and reports `None`. See
    /// [`crate::p4_calls::pltlocal`].
    fn query_call_definition(&self, _entry: &Address) -> Option<Address> {
        None
    }

    /// (unlace `spsolve`) What the returns of the function at the direct-call
    /// `entry` do to the stack pointer. See `p4_calls/spsolve.rs`.
    fn query_call_returns(&self, _entry: &Address) -> Option<crate::calleefacts::CalleeReturns> {
        None
    }

    /// The model the register inputs of the function at the direct-call `entry`
    /// select. See [`crate::p4_calls::calleereginputs`].
    fn query_call_register_model(
        &self,
        _entry: &Address,
    ) -> Option<std::rc::Rc<crate::fspec::ProtoModel>> {
        None
    }

    /// How many of EAX, ECX and EDX the function at the direct-call `entry`
    /// reads before writing them. See [`crate::p4_calls::calleereginputs`].
    fn query_call_arg_registers(&self, _entry: &Address) -> u8 {
        0
    }

    /// The extrapop the returns of the function at the direct-call `entry`
    /// state. See `p4_calls/calleepurge.rs`.
    fn query_call_extra_pop(&self, _entry: &Address) -> Option<int4> {
        None
    }

    /// The stack bytes the caller removes right after the indirect call at
    /// `call_at`. See [`crate::p4_calls::calleereginputs`].
    fn query_callind_cleanup(&self, _call_at: &Address) -> u32 {
        0
    }

    /// The stack-argument bytes the function at the direct-call `entry` can
    /// take at the call at `call_at`. See [`crate::p4_calls::calleestackargs`].
    fn query_call_stack_arg_bytes(
        &self,
        _entry: &Address,
        _call_at: &Address,
    ) -> Option<crate::calleefacts::StackArgs> {
        None
    }

    /// The stack bytes the function at the direct-call `entry` pops, or the
    /// caller removes after the call at `call_at`, when it states no stack
    /// extent. See [`crate::p4_calls::calleestackargs`].
    fn query_call_stack_window(&self, _entry: &Address, _call_at: &Address) -> Option<u32> {
        None
    }

    /// The stack bytes the reached returns of the function at the direct-call
    /// `entry` pop above the return address, when it states no stack extent.
    /// See [`crate::p4_calls::calleestackargs`].
    fn query_call_return_pop(&self, _entry: &Address) -> Option<u32> {
        None
    }

    /// Does the function at the direct-call `entry` move its caller's stack
    /// pointer (`_chkstk`, `__SEH_prolog4`)? See
    /// [`crate::p4_calls::calleestackargs`].
    fn query_call_moves_stack(&self, _entry: &Address) -> bool {
        false
    }

    /// Does the function at the direct-call `entry` address have its prototype
    /// marked \e noreturn? (C++ `FlowInfo::queryCall` →
    /// `fspecs.copyFlowEffects(otherfunc->getFuncProto())` →
    /// `FuncCallSpecs::isNoReturn()`).
    ///
    /// `option noreturn <name>` (`OptionNoReturn`) sets this flag on the named
    /// FunctionSymbol's prototype; `checkForFlowModification` plants an
    /// `artificialHalt(noreturn)` after the call op when it is true, so flow does
    /// not run off the end of the function into unmapped bytes.  The W3 shell has
    /// no symbol table and reports `false`.
    fn query_call_no_return(&self, _entry: &Address) -> bool {
        false
    }

    /// (unlace `noreturn_known`) Is this one direct call to `entry`, the instruction
    /// at `call` falling through to `fallthrough`, no-return although the callee
    /// is not? See
    /// [`is_proxy_no_return_at`](crate::p4_calls::calleenoreturn::is_proxy_no_return_at).
    /// The default shell reports `false`.
    fn query_call_no_return_at(
        &self,
        _entry: &Address,
        _call: &Address,
        _fallthrough: &Address,
    ) -> bool {
        false
    }

    /// (unlace `funcboundflow`) Is the fall-through bound at a known function entry
    /// enabled (`option funcboundflow`, the registered option `FuncboundFlow`)?  When on,
    /// `process_instruction` truncates a fall-through that reaches the entry of
    /// another known function (via [`query_call`](FlowEnvironment::query_call))
    /// instead of decoding the next function's body into this one.  The default
    /// shell reports `false` (no bounding, upstream behavior).  See
    /// [`unlace_funcboundflow`](crate::funcboundflow).
    fn funcbound_flow_enabled(&self) -> bool {
        false
    }

    /// (unlace `funcboundflow`) Does the complete instruction at a distinct known
    /// function entry describe an unconditional `CPUI_RETURN`?
    ///
    /// A true answer lets the current flow admit exactly that instruction as a
    /// shared epilogue.  No broader "terminal" class is accepted here: a direct
    /// or computed branch and a conditional return can lead into more code,
    /// while an unconditional `RETURN` has no successor for this flow to
    /// consume.  Environments without a safe raw one-instruction probe
    /// conservatively report false and retain the bound.
    fn funcbound_entry_is_unconditional_return(&self, _entry: &Address) -> bool {
        false
    }

    /// (unlace `funcboundflow`) How far past the fall-through `next` the
    /// function's literal pool starts, from the extents the analysis tier
    /// proved ([`unlace_pool_pad`](crate::funcboundflow::unlace_pool_pad));
    /// `None` when none starts within the padding allowance. The default shell
    /// reports `None`, so no call's fall-through is bounded at a pool.
    fn funcbound_pool_pad(&self, _next: &Address) -> Option<u64> {
        None
    }

    /// (unlace `funcboundflow`) Do the `len` bytes at `addr` decode as instructions
    /// that do nothing — the alignment padding a compiler can leave between a
    /// call and the literal pool after it
    /// ([`unlace_is_padding_run`](crate::funcboundflow::unlace_is_padding_run))?
    /// The default shell reports `false`, keeping the fall-through.
    fn funcbound_padding_run(&self, _addr: &Address, _len: int4) -> bool {
        false
    }

    /// (unlace `overlapbranch`) Is the overlapping-branch truncation enabled
    /// (`option overlapbranch`, the registered option `OverlapBranch`)?  When on,
    /// `process_instruction` truncates a conditional branch's fall-through
    /// instruction when the branch's own target lies strictly inside that
    /// instruction's encoding (the anti-disassembly junk-byte idiom), instead of
    /// letting the fall-through decode swallow the target and desynchronise the
    /// stream.  The default shell reports `false` (upstream behavior).  See
    /// [`unlace_overlapbranch`](crate::overlapbranch).
    fn overlap_branch_enabled(&self) -> bool {
        false
    }

    /// (unlace `decodehalt`) Does an artificial halt planted because the decode
    /// failed report itself?  When on, `handle_decode_error` buffers upstream's
    /// truncation warning and header warning at the failure, which the P9
    /// printer renders beside the `halt_baddata()` / `halt_unimplemented()`
    /// statement.  The live environment always reports; the default shell
    /// reports `false` (the silent `return;`).  See
    /// [`unlace_decodehalt`](crate::decodehalt).
    fn decode_halt_reports(&self) -> bool {
        false
    }

    /// (unlace `honestgaps`) Does an instruction stepped over under the
    /// `ignoreunimplemented` policy get a warning at its address naming it?
    /// The default shell reports `false`.  See
    /// [`unlace_honestgaps`](crate::honestgaps).
    fn honest_gaps(&self) -> bool {
        false
    }

    /// Optional target-specific advice after a bad-instruction decode.
    fn decode_failure_hint(&self, _addr: &Address) -> Option<String> {
        None
    }

    /// (unlace `calltrampoline`) Is the direct-call target `dest` a fragment that
    /// discards the pushed return address and jumps back into the instruction
    /// stream, so the `CALL` should be flowed through as a branch rather than
    /// decoding a fall-through at the return address?  See
    /// [`unlace_calltrampoline`](crate::calltrampoline).  The default shell
    /// reports `false` (upstream behavior: every `CALL` falls through).
    fn is_return_discarding_trampoline(&self, _dest: &Address) -> bool {
        false
    }

    /// (unlace `callpopret`) Is the direct-call target `dest` a fragment that pops
    /// the pushed return address off the stack and `ret`s through the word above
    /// it — returning to the caller's own caller, so control never reaches the
    /// return address?  See [`unlace_callpopret`](crate::callpopret).  The
    /// default shell reports `false` (upstream behavior: every `CALL` falls
    /// through).
    fn pops_return_address(&self, _dest: &Address) -> bool {
        false
    }

    /// Is the function at the direct-call `entry` address marked \e inline? (C++
    /// `FlowInfo::queryCall` → `fspecs.copyFlowEffects(otherfunc->getFuncProto())`
    /// → `FuncProto::isInline()`).
    ///
    /// `option inline <name>` (`OptionInline`) sets this flag on the named
    /// FunctionSymbol's prototype; `checkForFlowModification` pushes the CALL op
    /// onto `injectlist` when it is true, so `injectPcode` clones the callee's
    /// body into this flow at the call site.  The W3 shell reports `false`.
    fn query_call_inline(&self, _entry: &Address) -> bool {
        false
    }

    /// The \e injection id registered for the function at the direct-call `entry`
    /// address, or `-1` for none (C++ `FuncProto::getInjectId()` after
    /// `copyFlowEffects`).
    ///
    /// `IfcFixupApply` parks an inject id on the symbol; a non-negative id routes
    /// `injectPcode` through `injectSubFunction` (payload injection) rather than
    /// `inlineSubFunction` (whole-body clone).  The W3 shell reports `-1`.
    fn query_call_inject_id(&self, _entry: &Address) -> int4 {
        -1
    }

    /// Build a fresh [`Funcdata`] for the inline-callee at `entry`, ready for a
    /// nested flow follow (C++ `Funcdata::inlineFlow` constructs
    /// `FlowInfo inlineflow(*inlinefd,...)` over the queried callee `Funcdata`
    /// after `clearAnalysis(inlinefd)`).
    ///
    /// Returns `Ok(None)` when there is no callee symbol at `entry` (the C++
    /// `fc->getFuncdata() == 0` short-circuit in `inlineSubFunction`).  The W3
    /// shell has no symbol table / architecture and reports `None`.
    fn build_inline_funcdata(&self, _entry: &Address) -> UnlaceResult<Option<Funcdata>> {
        Ok(None)
    }
}

/// \brief A class for generating the control-flow structure for a single
/// function (C++ `class FlowInfo`, `flow.hh:58`).
///
/// The C++ holds `Funcdata &data` plus references to its internal containers
/// (`obank`/`bblocks`/`qlst`) and an owned `PcodeEmitFd emitter`.  Here the
/// single owned [`Funcdata`] *is* those containers (ADR 0001), and the emitter is
/// the local [`FlowEmit`] built per-instruction; the architecture/override slice
/// is the borrowed [`FlowEnvironment`] (`E`).
///
/// The C++ `qlst` (the discovered `FuncCallSpecs` list) is W4; here it is carried
/// as a placeholder count so the `hasInject`/call-site cadence is preserved
/// without the W4 type.
pub struct FlowInfo<'a, E: FlowEnvironment> {
    /// The function being flow-followed (C++ `Funcdata &data`; owns `obank`,
    /// `bblocks`, `qlst`).
    pub data: Funcdata,
    /// The architecture/override boundary slice (C++ `glb` + `data.getOverride()`).
    env: &'a E,
    /// Addresses which are permanently unprocessed (C++ `unprocessed`).
    unprocessed: Vec<Address>,
    /// (unlace) The subset of [`Self::unprocessed`] that flow reached by leaving the
    /// declared extent, i.e. every address [`Self::handle_out_of_bounds`] warned
    /// about.  [`Self::fillin_branch_stubs`] registers these in [`Self::visited`]
    /// so a branch to one resolves to its stub instead of aborting the function.
    outofbounds: std::collections::BTreeSet<Address>,
    /// (unlace `funcboundflow`) Foreign function entries that stopped a
    /// fall-through walk. An unprocessed target at or beyond one of these
    /// same-space cutoffs was deliberately clipped just like an out-of-range
    /// target; an address before the cutoff remains a genuine missing-op error.
    funcbound_cutoffs: std::collections::BTreeSet<Address>,
    /// (unlace `funcboundflow`) Is the literal-pool bound live: the gate is on and
    /// the code space is byte-addressed (a pool word's address is a byte
    /// address, as the fall-through's is).
    pool_bound: bool,
    /// Addresses to which there is flow — the work stack (C++ `addrlist`).
    addrlist: Vec<Address>,
    arm_context: bool,
    /// List of BRANCHIND ops (preparing for jump table recovery) (C++ `tablelist`).
    tablelist: Vec<OpId>,
    /// List of p-code ops that need injection (C++ `injectlist`).
    injectlist: Vec<OpId>,
    /// Map of machine instructions visited so far (C++ `visited`).
    visited: BTreeMap<Address, VisitStat>,
    /// Source p-code op of basic-block edges (C++ `block_edge1`).
    block_edge1: Vec<OpId>,
    /// Destination p-code op of basic-block edges (C++ `block_edge2`).
    block_edge2: Vec<OpId>,
    /// Number of instructions flowed through (C++ `insn_count`).
    insn_count: uint4,
    /// Maximum number of instructions (C++ `insn_max`).
    insn_max: uint4,
    /// (unlace `jumptablework`) Instructions flowed at each jump-table recovery,
    /// summed.
    unlace_jt_work: u64,
    /// (unlace `jumptablework`) The bound was reached and warned about.
    unlace_jt_work_spent: bool,
    /// Start of range in which we are allowed to flow (C++ `baddr`).
    baddr: Address,
    /// End of range in which we are allowed to flow (C++ `eaddr`).
    eaddr: Address,
    /// Start of actual function range (C++ `minaddr`).
    minaddr: Address,
    /// End of actual function range (C++ `maxaddr`).
    maxaddr: Address,
    /// Does the function have registered flow override instructions
    /// (C++ `flowoverride_present`).
    flowoverride_present: bool,
    /// Whether loader-proven stub transfers (`unlace_stubtailcall`) apply to this run.
    loader_transfers_present: bool,
    /// Exact instruction addresses where a `BRANCH` override applied during
    /// this flow follow.
    applied_branch_overrides: std::collections::BTreeSet<Address>,
    /// Boolean options for flow following (C++ `flags`).
    flags: uint4,
    /// Number of discovered call sites (C++ `qlst.size()`).
    ///
    /// STUB(W4): the `FuncCallSpecs` objects themselves are W4; the count tracks
    /// the call-site cadence so the injection/`paramshift` bookkeeping order is
    /// preserved.
    qlst_count: usize,
    /// Entry address of the first function in the in-lining chain (C++
    /// `Funcdata *inline_head`, `flow.hh:102`).
    ///
    /// The C++ stores the head `Funcdata *`; here only its entry address is needed
    /// (the head is reached solely to emit `warning`/`warningHeader`, which the
    /// merged tree buffers on the per-function `Funcdata`).  `None` until the top
    /// level of inlining sets it.
    inline_head: Option<Address>,
    /// Active set of entry addresses for functions currently being in-lined (C++
    /// `set<Address> *inline_recursion`, pointing at `inline_base`; `flow.hh:103`).
    ///
    /// The C++ uses a pointer into `inline_base` (or a parent flow's set, copied
    /// by `forwardRecursion`); the merged tree owns the set inline.  An address in
    /// the set means that function is on the current in-lining stack — a CALL to it
    /// cannot be inlined again (the cycle break that prints "Could not inline
    /// here").
    inline_recursion: std::collections::BTreeSet<Address>,
    /// (unlace `overlapbranch`) The `(fall-through address, branch target)` pair
    /// recorded when the instruction just processed was a conditional branch with
    /// a forward target.  Consumed by the very next
    /// [`process_instruction`](FlowInfo::process_instruction), which truncates the
    /// fall-through when the branch target turns out to lie strictly inside it.
    /// See [`unlace_overlapbranch`](crate::overlapbranch).
    overlap_watch: Option<(Address, Address)>,
    /// (unlace `overlapbranch`) Direct target of the CBRANCH seen while
    /// xref-classifying the current instruction, staged for `overlap_watch`.
    overlap_cbranch_target: Option<Address>,
    /// Entry address of the call-fixup whose body is currently being woven in
    /// (C++ `setupCallSpecs(op, fc)`'s non-NULL `fc` argument — the call site
    /// being injected).  While a [`do_injection`](Self::do_injection) for a
    /// call-fixup is xref-classifying its emitted ops, a nested CALL/CALLIND to
    /// the SAME entry must `cancel_inject_id` so the injection does not recurse.
    /// `None` outside a call-fixup injection (the user-op path passes NULL `fc`).
    injecting_entry: Option<Address>,
    /// (unlace `itaniumeh`) Instructions of a landing-pad stub: the pad and its
    /// fall-through successors, up to the stub's first branch.
    eh_pad_stub: std::collections::BTreeSet<Address>,
    /// (unlace `itaniumeh`) Landing pads that already have their edge.
    eh_records_seen: std::collections::BTreeSet<u64>,
    /// (unlace `javatry`) The DEX model of a method decoded with the option on,
    /// and its try items.
    java_try: Option<(
        crate::javatry::JavaTryPlan,
        std::rc::Rc<crate::dex::DexModel>,
    )>,
}

/// Apply explicit-flow and declared-extent precedence before consulting either
/// inferred tail-call rule. The closures keep both classifiers lazy: an applied
/// `BRANCH` fact or an in-extent target prevents them from running at all.
#[doc(hidden)]
pub fn select_inferred_tail_call<J, F>(
    branch_override_applied: bool,
    dest_inside_declared_extent: bool,
    tailcalljump: J,
    tailcallframe: F,
) -> Option<&'static str>
where
    J: FnOnce() -> bool,
    F: FnOnce() -> bool,
{
    if branch_override_applied || dest_inside_declared_extent {
        return None;
    }
    if tailcalljump() {
        return Some("tailcalljump");
    }
    if tailcallframe() {
        return Some("tailcallframe");
    }
    None
}

impl<'a, E: FlowEnvironment> FlowInfo<'a, E> {
    /// Prepare for tracing flow for a new function (C++ `FlowInfo::FlowInfo`,
    /// `flow.cc:28`).
    ///
    /// The C++ initializes `baddr`/`eaddr` to the full range of the entry-point
    /// space, `minaddr`/`maxaddr` to the entry address, `insn_max` to `~0`, and
    /// reads `flowoverride_present` from the override.
    pub fn new(data: Funcdata, env: &'a E) -> FlowInfo<'a, E> {
        let entry = data.get_address().clone();
        let space = entry
            .get_space()
            .expect("FlowInfo: entry has no space")
            .clone();
        let baddr = Address::new(space.clone(), 0);
        let byte_addressed = space.get_word_size() == 1;
        let eaddr = Address::new(space, !0u64);
        // The per-function Override lives on the Funcdata (`localoverride`); the
        // env-routed `has_flow_override` is the W2-era boundary default (always false)
        // and is OR'd in only for back-compat with envs that still carry it.
        let flowoverride_present =
            data.get_override().has_flow_override() || env.has_flow_override();
        let java_try = data
            .get_arch()
            .dex
            .as_ref()
            .filter(|_| {
                data.get_arch()
                    .unlace_options
                    .get::<crate::coreoptions::JavaTry>()
                    .0
            })
            .map(|model| {
                (
                    crate::javatry::JavaTryPlan::new(model, entry.get_offset()),
                    std::rc::Rc::clone(model),
                )
            });
        let loader_transfers_present = crate::stubtailcall::active(data.get_arch());
        FlowInfo {
            data,
            env,
            unprocessed: Vec::new(),
            outofbounds: std::collections::BTreeSet::new(),
            funcbound_cutoffs: std::collections::BTreeSet::new(),
            pool_bound: env.funcbound_flow_enabled() && byte_addressed,
            addrlist: Vec::new(),
            arm_context: env.arm_decode_mode(&entry).is_some(),
            tablelist: Vec::new(),
            injectlist: Vec::new(),
            visited: BTreeMap::new(),
            block_edge1: Vec::new(),
            block_edge2: Vec::new(),
            insn_count: 0,
            insn_max: !0u32,
            unlace_jt_work: 0,
            unlace_jt_work_spent: false,
            baddr,
            eaddr,
            minaddr: entry.clone(),
            maxaddr: entry,
            flowoverride_present,
            loader_transfers_present,
            applied_branch_overrides: std::collections::BTreeSet::new(),
            flags: 0,
            qlst_count: 0,
            inline_head: None,
            inline_recursion: std::collections::BTreeSet::new(),
            overlap_watch: None,
            overlap_cbranch_target: None,
            injecting_entry: None,
            eh_pad_stub: std::collections::BTreeSet::new(),
            eh_records_seen: std::collections::BTreeSet::new(),
            java_try,
        }
    }

    /// Pull in-lining recursion information from a parent flow (C++
    /// `FlowInfo::forwardRecursion`, `flow.cc:1045`): when preparing p-code for an
    /// in-lined function, the nested generation needs to know which functions are
    /// already on the in-lining stack so it does not re-inline a cycle.
    fn forward_recursion(&mut self, op2: &FlowInfo<'a, E>) {
        self.inline_recursion = op2.inline_recursion.clone();
        self.inline_head = op2.inline_head.clone();
    }

    // -----------------------------------------------------------------------
    // option setters (C++ inline)
    // -----------------------------------------------------------------------

    /// Construct a FlowInfo over a partial-clone Funcdata, seeding the cloned
    /// flow's `visited` map (C++ `FlowInfo::FlowInfo(...,const FlowInfo *op2)`,
    /// `flow.cc:54`): the partial reuses the source flow's `visited` so its
    /// `generateBlocks` (fillinBranchStubs / fallthru-edge resolution) sees the
    /// same instruction boundaries.
    #[allow(clippy::mutable_key_type)]
    pub fn new_seeded(data: Funcdata, env: &'a E, visited: VisitedMap) -> FlowInfo<'a, E> {
        let mut flow = FlowInfo::new(data, env);
        flow.visited = visited;
        flow
    }

    /// Establish the flow bounds (C++ `setRange`, `flow.hh:144`).
    pub fn set_range(&mut self, b: Address, e: Address) {
        self.baddr = b;
        self.eaddr = e;
    }
    /// Set the maximum number of instructions (C++ `setMaximumInstructions`).
    pub fn set_maximum_instructions(&mut self, max: uint4) {
        self.insn_max = max;
    }
    /// Enable a specific option (C++ `setFlags`).
    pub fn set_flags(&mut self, val: uint4) {
        self.flags |= val;
    }
    /// Disable a specific option (C++ `clearFlags`).
    pub fn clear_flags(&mut self, val: uint4) {
        self.flags &= !val;
    }

    // -----------------------------------------------------------------------
    // flag queries (C++ inline)
    // -----------------------------------------------------------------------

    /// Are there possible unreachable ops (C++ `hasPossibleUnreachable`).
    fn has_possible_unreachable(&self) -> bool {
        (self.flags & flow_flags::possible_unreachable) != 0
    }
    /// Mark that there may be unreachable ops (C++ `setPossibleUnreachable`).
    ///
    /// STUB(W4): the sole W3-portable caller is [`inline_sub_function`](Self::inline_sub_function),
    /// itself a W4 skeleton (no W3 caller yet); kept as the faithful private helper
    /// the W4 inline wave drives.
    #[allow(dead_code)]
    fn set_possible_unreachable(&mut self) {
        self.flags |= flow_flags::possible_unreachable;
    }
    /// Has the given instruction (address) been seen in flow (C++ `seenInstruction`).
    fn seen_instruction(&self, addr: &Address) -> bool {
        self.visited.contains_key(addr)
    }
    /// Does \b this flow have injections (C++ `hasInject`).
    pub fn has_inject(&self) -> bool {
        !self.injectlist.is_empty()
    }
    /// Does \b this flow have unimplemented instructions (C++ `hasUnimplemented`).
    pub fn has_unimplemented(&self) -> bool {
        (self.flags & flow_flags::unimplemented_present) != 0
    }
    /// Does \b this flow reach inaccessible data (C++ `hasBadData`).
    pub fn has_bad_data(&self) -> bool {
        (self.flags & flow_flags::baddata_present) != 0
    }
    /// Does \b this flow out of bound (C++ `hasOutOfBounds`).
    pub fn has_out_of_bounds(&self) -> bool {
        (self.flags & flow_flags::outofbounds_present) != 0
    }
    /// Does \b this flow reinterpret bytes (C++ `hasReinterpreted`).
    pub fn has_reinterpreted(&self) -> bool {
        (self.flags & flow_flags::reinterpreted_present) != 0
    }
    /// (unlace) Did \b this flow reach a branch target with no mapped bytes.
    pub fn has_unmapped_target(&self) -> bool {
        (self.flags & flow_flags::unmappedtarget_present) != 0
    }
    /// Does \b this flow have too many instructions (C++ `hasTooManyInstructions`).
    pub fn has_too_many_instructions(&self) -> bool {
        (self.flags & flow_flags::toomanyinstructions_present) != 0
    }
    /// Is \b this flow to be in-lined (C++ `isFlowForInline`).
    pub fn is_flow_for_inline(&self) -> bool {
        (self.flags & flow_flags::flow_forinline) != 0
    }
    /// Should jump table structure be recorded (C++ `doesJumpRecord`).
    pub fn does_jump_record(&self) -> bool {
        (self.flags & flow_flags::record_jumploads) != 0
    }
    /// Get the number of bytes covered by the flow (C++ `getSize`).
    pub fn get_size(&self) -> int4 {
        // (int4)(maxaddr.getOffset() - minaddr.getOffset())
        self.maxaddr
            .get_offset()
            .wrapping_sub(self.minaddr.get_offset()) as int4
    }

    /// Clear any discovered flow properties (C++ `clearProperties`, `flow.cc:80`).
    fn clear_properties(&mut self) {
        self.flags &= !(flow_flags::unimplemented_present
            | flow_flags::baddata_present
            | flow_flags::outofbounds_present);
        self.insn_count = 0;
    }

    // -----------------------------------------------------------------------
    // target / branch-target lookups (pure W3-IR; THE flow walk)
    // -----------------------------------------------------------------------

    /// Find the fall-thru p-code op for the given op (C++ `fallthruOp`,
    /// `flow.cc:90`).
    ///
    /// For efficiency this assumes `op` can actually fall-thru.  Returns `None`
    /// if there is no possible p-code op.
    fn fallthru_op(&self, op: OpId) -> Option<OpId> {
        if let Some(retop) = self.dead_next(op) {
            // same instruction
            if !self
                .data
                .obank()
                .get(retop)
                .expect("fallthru_op: stale op")
                .is_instruction_start()
            {
                return Some(retop);
            }
        }
        // Find address of instruction containing this op.
        let opaddr = self
            .data
            .obank()
            .get(op)
            .expect("fallthru_op: stale op")
            .get_addr()
            .clone();
        let (first, size) = self.visited_last_le_owned(&opaddr)?;
        let endaddr = &first + size as i64;
        if endaddr <= opaddr {
            return None;
        }
        self.target(&endaddr).ok()
    }

    /// Return the first p-code op for the instruction at the given address (C++
    /// `target`, `flow.cc:117`).
    ///
    /// If the instruction generated no p-code, fall-thru to the next instruction.
    /// If no op is ultimately found, returns an error (the C++ `LowlevelError`).
    pub fn target(&self, addr: &Address) -> UnlaceResult<OpId> {
        let mut cur = addr.clone();
        while let Some(stat) = self.visited.get(&cur) {
            if !stat.seqnum.get_addr().is_invalid() {
                if let Some(retop) = self.data.obank().find_op(&stat.seqnum) {
                    return Ok(retop);
                }
                break;
            }
            // Visit fall thru address in case of no-op:
            cur = &cur + stat.size as i64;
        }
        Err(UnlaceError::lowlevel(Self::target_error_message(addr)))
    }

    /// Snapshot the `visited` map for a post-FlowInfo `target` lookup
    /// (`switchOverJumpTables` runs after the FlowInfo's `data` is moved out).
    #[allow(clippy::mutable_key_type)]
    pub fn target_index_snapshot(&self) -> VisitedMap {
        self.visited.clone()
    }

    fn target_error_message(addr: &Address) -> String {
        let mut msg = String::from("Could not find op at target address: (");
        if let Some(sp) = addr.get_space() {
            msg.push_str(sp.get_name());
        }
        msg.push(',');
        let mut raw = String::new();
        let _ = addr.print_raw(&mut raw);
        msg.push_str(&raw);
        msg.push(')');
        msg
    }

    /// Generate the target PcodeOp for a relative branch (C++ `findRelTarget`,
    /// `flow.cc:151`).
    ///
    /// Returns `Ok(Some(op))` for a properly-internal branch, `Ok(None)` with the
    /// fall-thru address passed back in `res` when the relative branch is really to
    /// the next instruction, and `Err` otherwise (C++ `LowlevelError`).
    fn find_rel_target(&self, op: OpId, res: &mut Address) -> UnlaceResult<Option<OpId>> {
        let o = self
            .data
            .obank()
            .get(op)
            .expect("find_rel_target: stale op");
        let in0 = o
            .get_in(0)
            .expect("findRelTarget: BRANCH null in0 (C++ UB)");
        let addr = self
            .data
            .vbank()
            .get(in0)
            .expect("find_rel_target: stale vn")
            .get_addr()
            .clone();
        let id: uintm = o.get_time().wrapping_add(addr.get_offset() as uintm);
        let opaddr = o.get_addr().clone();
        let seqnum = SeqNum::new(opaddr.clone(), id);
        // internal branch
        if let Some(retop) = self.data.obank().find_op(&seqnum) {
            return Ok(Some(retop));
        }
        let seqnum1 = SeqNum::new(opaddr.clone(), id.wrapping_sub(1));
        if let Some(retop) = self.data.obank().find_op(&seqnum1) {
            // branch was indeed to next instruction
            let retaddr = self
                .data
                .obank()
                .get(retop)
                .expect("find_rel_target: stale retop")
                .get_addr()
                .clone();
            if let Some((first, size)) = self.visited_last_le_owned(&retaddr) {
                *res = &first + size as i64;
                // res has the fallthru addr
                if &opaddr < res {
                    return Ok(None);
                }
            }
        }
        let mut msg = String::from("Bad relative branch at instruction : (");
        if let Some(sp) = opaddr.get_space() {
            msg.push_str(sp.get_name());
        }
        msg.push(',');
        let mut raw = String::new();
        let _ = opaddr.print_raw(&mut raw);
        msg.push_str(&raw);
        msg.push(')');
        Err(UnlaceError::lowlevel(msg))
    }

    /// Return the p-code op a BRANCH/CBRANCH refers to (C++ `branchTarget`,
    /// `flow.cc:189`).
    pub fn branch_target(&self, op: OpId) -> UnlaceResult<OpId> {
        let in0 = self
            .data
            .obank()
            .get(op)
            .expect("branch_target: stale op")
            .get_in(0)
            .expect("branchTarget: null in0 (C++ UB)");
        let addr = self
            .data
            .vbank()
            .get(in0)
            .expect("branch_target: stale vn")
            .get_addr()
            .clone();
        if addr.is_constant() {
            // relative sequence number.  `Address res;` — default/invalid; the C++
            // only reads it back on the `Ok(None)` path, which always writes it
            // first (inside the `op->getAddr() < res` guard).
            let mut res = Address::default();
            if let Some(retop) = self.find_rel_target(op, &mut res)? {
                return Ok(retop);
            }
            return self.target(&res);
        }
        self.target(&addr) // normal address target
    }

    /// Replace any reference to the op being inlined with the first op of the
    /// inlined sequence (C++ `updateTarget`, `flow.cc:206`).
    ///
    /// Public in C++ (`flow.hh:150`): used by `doInjection` (W4) to repoint the
    /// target map after an inlined op replaces a call.
    pub fn update_target(&mut self, old_op: OpId, new_op: OpId) {
        let oldaddr = self
            .data
            .obank()
            .get(old_op)
            .expect("update_target: stale old")
            .get_addr()
            .clone();
        let oldseq = self
            .data
            .obank()
            .get(old_op)
            .expect("update_target")
            .get_seq_num()
            .clone();
        let newseq = self
            .data
            .obank()
            .get(new_op)
            .expect("update_target: stale new")
            .get_seq_num()
            .clone();
        if let Some(stat) = self.visited.get_mut(&oldaddr)
            && stat.seqnum == oldseq
        {
            stat.seqnum = newseq;
        }
    }

    /// Register a new (non fall-thru) flow target (C++ `newAddress`, `flow.cc:221`).
    fn new_address(&mut self, from: OpId, to: &Address) -> UnlaceResult<()> {
        if to < &self.baddr || &self.eaddr < to {
            let fromaddr = self
                .data
                .obank()
                .get(from)
                .expect("new_address: stale from")
                .get_addr()
                .clone();
            self.handle_out_of_bounds(&fromaddr, to)?;
            self.unprocessed.push(to.clone());
            self.outofbounds.insert(to.clone());
            return Ok(());
        }
        if self.seen_instruction(to) {
            let op = self.target(to)?;
            self.op_mark_start_basic(op);
            return Ok(());
        }
        // (unlace, RE-need `discovered-mapped-function-mislabeled`) The target has
        // no bytes in the image, so queueing it decodes nothing: the walk pops it
        // and `load_fill` raises out of the whole flow follow, losing a function
        // whose own bytes disassemble cleanly.  End the path instead, exactly as a
        // target outside a declared extent ends it.
        let mapped = self.env.mapped_flow_image().map_or_else(
            || self.env.code_bytes_mapped(to),
            |image| crate::mappedflowboundary::mapped_start(image, to),
        );
        if !mapped {
            let fromaddr = self
                .data
                .obank()
                .get(from)
                .expect("new_address: stale from")
                .get_addr()
                .clone();
            self.handle_unmapped_target(&fromaddr, to);
            self.unprocessed.push(to.clone());
            self.outofbounds.insert(to.clone());
            return Ok(());
        }
        self.addrlist.push(to.clone());
        Ok(())
    }

    // -----------------------------------------------------------------------
    // op flag marks (C++ Funcdata::opMarkStart* — trivial setFlag, ported here)
    // -----------------------------------------------------------------------

    /// Mark the given op as the start of a basic block (C++
    /// `Funcdata::opMarkStartBasic` → `op->setFlag(PcodeOp::startbasic)`).
    fn op_mark_start_basic(&mut self, op: OpId) {
        self.data
            .obank_mut()
            .get_mut(op)
            .expect("op_mark_start_basic: stale op")
            .set_flag(pcodeop_flags::startbasic);
    }

    /// Mark the given op as the first op of its instruction (C++
    /// `Funcdata::opMarkStartInstruction` → `op->setFlag(PcodeOp::startmark)`).
    fn op_mark_start_instruction(&mut self, op: OpId) {
        self.data
            .obank_mut()
            .get_mut(op)
            .expect("op_mark_start_instruction: stale op")
            .set_flag(pcodeop_flags::startmark);
    }

    // -----------------------------------------------------------------------
    // visited-map helpers (the std::map<Address,VisitStat> idioms)
    // -----------------------------------------------------------------------

    /// `visited.upper_bound(addr); if (!=begin) --iter; return *iter` — the last
    /// visited entry with key `<= addr`.  Returns an owned `(key, size)` to avoid
    /// holding a borrow across the surrounding `&self` reads.
    fn visited_last_le_owned(&self, addr: &Address) -> Option<(Address, int4)> {
        self.visited
            .range(..=addr.clone())
            .next_back()
            .map(|(k, v)| (k.clone(), v.size))
    }

    /// The successor of `op` in the global \e dead list (C++ `++op->getInsertIter()`
    /// while the op is dead), or `None` at the end.
    fn dead_next(&self, op: OpId) -> Option<OpId> {
        self.data.obank().dead_next(op)
    }

    // -----------------------------------------------------------------------
    // out-of-bounds / reinterpreted reporting
    // -----------------------------------------------------------------------

    /// Generate warning or throw for out-of-bounds flow (C++ `handleOutOfBounds`,
    /// `flow.cc:537`).
    ///
    /// STUB(W4): the `data.warning`/`warningHeader` reporting is the W4 comment
    /// store; the W3 shell sets the discovery flag and returns the error in the
    /// `error_outofbounds` case (faithful), suppressing only the warning text.
    fn handle_out_of_bounds(&mut self, fromaddr: &Address, toaddr: &Address) -> UnlaceResult<()> {
        if (self.flags & flow_flags::ignore_outofbounds) == 0 {
            let msg = Self::out_of_bounds_message(fromaddr, toaddr);
            if (self.flags & flow_flags::error_outofbounds) == 0 {
                // (unlace) The C++ `data.warning`/`data.warningHeader` calls, no
                // longer stubbed: the range is the whole entry-point space unless
                // a caller declares a function extent, so this fires only under a
                // declared boundary — and a declared end that cuts real flow must
                // say so rather than silently truncating the body.
                self.data.warning(&msg, toaddr);
                if !self.has_out_of_bounds() {
                    self.flags |= flow_flags::outofbounds_present;
                    self.data.warning_header("Function flows out of bounds");
                }
            } else {
                return Err(UnlaceError::lowlevel(msg));
            }
        }
        Ok(())
    }

    /// (unlace) Report flow into an address the load image cannot supply bytes for.
    ///
    /// Unlike [`Self::handle_out_of_bounds`] this has no error/ignore mode: an
    /// unmapped address is a fact about the image, not a declared-range policy,
    /// and there is nothing to decode there under any setting.
    fn handle_unmapped_target(&mut self, fromaddr: &Address, toaddr: &Address) {
        let mut msg = String::from("Function flow reaches unmapped memory: ");
        msg.push(fromaddr.get_shortcut());
        let mut raw = String::new();
        let _ = fromaddr.print_raw(&mut raw);
        msg.push_str(&raw);
        msg.push_str(" flows to ");
        msg.push(toaddr.get_shortcut());
        let mut raw2 = String::new();
        let _ = toaddr.print_raw(&mut raw2);
        msg.push_str(&raw2);
        self.note_unmapped_flow(&msg, toaddr);
    }

    /// (unlace) Warn at `addr`, and once per function in the header, that flow reached unmapped memory.
    fn note_unmapped_flow(&mut self, msg: &str, addr: &Address) {
        self.data.warning(msg, addr);
        if !self.has_unmapped_target() {
            self.flags |= flow_flags::unmappedtarget_present;
            self.data
                .warning_header("Function flows into unmapped memory");
        }
    }

    /// (unlace `mappedflowboundary`) Did this checked decode fail on an instruction that flow
    /// reached on a mapped byte but whose encoding runs past the mapped run? That is proved
    /// from the image, whatever error the decode raised first. The flow's own entry has no
    /// decoded path to retain, and an in-lined callee's missing halt would be cloned into a
    /// normal return, so both keep the error.
    fn unlace_truncated_mapped_instruction(&self, curaddr: &Address) -> bool {
        !self.is_flow_for_inline()
            && curaddr != self.data.get_address()
            && self.env.mapped_flow_image().is_some_and(|image| {
                crate::mappedflowboundary::truncated_instruction(
                    image,
                    self.env.translate(),
                    curaddr,
                )
            })
    }

    /// Build the C++ out-of-bounds error/warning string (`flow.cc:541-547`).
    fn out_of_bounds_message(fromaddr: &Address, toaddr: &Address) -> String {
        let mut msg = String::from("Function flow out of bounds: ");
        msg.push(fromaddr.get_shortcut());
        let mut raw = String::new();
        let _ = fromaddr.print_raw(&mut raw);
        msg.push_str(&raw);
        msg.push_str(" flows to ");
        msg.push(toaddr.get_shortcut());
        let mut raw2 = String::new();
        let _ = toaddr.print_raw(&mut raw2);
        msg.push_str(&raw2);
        msg
    }

    /// Generate warning/exception for a \e reinterpreted address (C++
    /// `reinterpreted`, `flow.cc:624`).
    ///
    /// STUB(W4): warning store; the `error_reinterpreted` exception is faithful.
    fn reinterpreted(&mut self, addr: &Address) -> UnlaceResult<()> {
        let addr2 = match self.visited_last_le_owned(addr) {
            Some((k, _)) => k,
            None => return Ok(()), // Should never happen
        };
        let mut s = String::from("Instruction at (");
        if let Some(sp) = addr.get_space() {
            s.push_str(sp.get_name());
        }
        s.push(',');
        let mut raw = String::new();
        let _ = addr.print_raw(&mut raw);
        s.push_str(&raw);
        s.push_str(") overlaps instruction at (");
        if let Some(sp) = addr2.get_space() {
            s.push_str(sp.get_name());
        }
        s.push(',');
        let mut raw2 = String::new();
        let _ = addr2.print_raw(&mut raw2);
        s.push_str(&raw2);
        s.push(')');
        s.push('\n');
        if (self.flags & flow_flags::error_reinterpreted) != 0 {
            return Err(UnlaceError::lowlevel(s));
        }
        if (self.flags & flow_flags::reinterpreted_present) == 0 {
            self.flags |= flow_flags::reinterpreted_present;
            // data.warningHeader(s);  -- STUB(W4)
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // artificial halt
    // -----------------------------------------------------------------------

    /// Create an artificial halt p-code op (C++ `artificialHalt`, `flow.cc:610`).
    ///
    /// A special form of RETURN op annotated with the desired \e type.
    fn artificial_halt(&mut self, addr: &Address, flag: uint4) -> UnlaceResult<OpId> {
        let haltop = self.data.new_op(1, addr.clone());
        let retop = self.env.resolve_typeop(OpCode::CPUI_RETURN);
        self.data.op_set_opcode(haltop, retop);
        let c = self.data.new_constant(4, 1);
        self.data.op_set_input(haltop, c, 0)?;
        if flag != 0 {
            self.data.op_mark_halt(haltop, flag)?;
        }
        Ok(haltop)
    }

    // -----------------------------------------------------------------------
    // per-instruction processing (THE op-creation order)
    // -----------------------------------------------------------------------

    /// Delete any remaining ops at the end of the instruction (because they have
    /// been predetermined to be dead) (C++ `deleteRemainingOps`, `flow.cc:242`).
    ///
    /// The C++ walks the raw dead list from `oiter` to the end, `opDestroyRaw`-ing
    /// each.  `start` here is the first op (in dead-list order) to delete; the
    /// dead-list slice from `start` to the end is the C++ `[oiter, endDead())`.
    ///
    /// STUB(W3-funcdata): `opDestroyRaw` needs `destroyVarnode` (funcdata_varnode);
    /// the `funcdata_op` wave's `op_destroy_raw` returns the boundary error.  The set
    /// of ops to delete is computed faithfully; the destruction is deferred and
    /// recorded as a loss.  Returns the list of ops the C++ would have destroyed.
    fn delete_remaining_ops(&mut self, start: Option<OpId>) -> UnlaceResult<()> {
        let start = match start {
            Some(s) => s,
            None => return Ok(()), // oiter == endDead(): nothing to delete
        };
        // Collect [start .. endDead()) by walking the dead list forward from
        // `start`.  A `start` that is no longer on the list deletes nothing (the
        // bank's dead-list navigation reports non-membership as `None`).
        let mut victims: Vec<OpId> = Vec::new();
        let mut cur = if self.data.obank().on_dead_list(start) {
            Some(start)
        } else {
            None
        };
        while let Some(op) = cur {
            victims.push(op);
            cur = self.data.obank().dead_next(op);
        }
        for op in victims {
            //   -- STUB(W3-funcdata): op_destroy_raw needs destroyVarnode; the
            //      funcdata_op wave defers it.  Propagate the boundary error so the
            //      missing surface is explicit (faithful: the C++ destroys here).
            self.data.op_destroy_raw(op)?;
        }
        Ok(())
    }

    /// Follow a CALL whose return continuation is not code as a BRANCH to `dest`.
    fn follow_call_as_branch(
        &mut self,
        curop: OpId,
        dest: &Address,
        maxtime: uintm,
        cursor: &mut Option<OpId>,
        startbasic: &mut bool,
    ) -> UnlaceResult<()> {
        self.data.op_set_opcode_code(curop, OpCode::CPUI_BRANCH);
        self.new_address(curop, dest)?;
        if self
            .data
            .obank()
            .get(curop)
            .expect("call-transfer: stale call op")
            .get_time()
            >= maxtime
        {
            self.delete_remaining_ops(*cursor)?;
            *cursor = None;
        }
        *startbasic = true;
        Ok(())
    }

    /// Analyze control-flow within p-code for a single instruction (C++
    /// `xrefControlFlow`, `flow.cc:266`).
    ///
    /// Walks the raw p-code from `oiter` (the first op of the instruction, given by
    /// `start`) to the end of the dead list, looking for control-flow ops and
    /// adding annotations (startbasic, new addresses, table/inject lists).
    /// `startbasic` persists across calls; `isfallthru` is passed back.  Returns
    /// the last processed op (or `None` if there were no ops).
    ///
    /// The op-creation/classification order here is **observable** (it drives the
    /// SeqNum allocation and the basic-block start marks); transcribed exactly.
    ///
    /// STUB(W4): `setupCallSpecs`/`setupCallindSpecs` (the CALL/CALLIND cases) need
    /// `FuncCallSpecs` (W4); those branches call the W4 skeletons, which return the
    /// boundary note.  The CALLOTHER-injected check uses the [`FlowEnvironment`]
    /// predicate.  The `fc` injection-context parameter is the W4 `FuncCallSpecs *`.
    fn xref_control_flow(
        &mut self,
        start: Option<OpId>,
        startbasic: &mut bool,
        isfallthru: &mut bool,
    ) -> UnlaceResult<Option<OpId>> {
        let mut op: Option<OpId> = None;
        *isfallthru = false;
        let mut maxtime: uintm = 0; // Deepest internal relative branch
        // Build the op walk: the dead-list slice [start, endDead()).  The C++
        // mutates the list (deleteRemainingOps splices the tail) while iterating;
        // we re-derive the live cursor by tracking which ops are still dead.
        let mut cursor = start;
        while let Some(curop) = cursor {
            op = Some(curop);
            // Advance the cursor before the body may delete the tail.
            cursor = self.dead_next(curop);
            if *startbasic {
                self.op_mark_start_basic(curop);
                *startbasic = false;
            }
            // (unlace) GH-8817: reclassify V850 jmp [reg] CALLIND -> BRANCHIND.
            if self.env.is_v850_indirect_jmp(&self.data, curop) {
                let branchind = self.env.resolve_typeop(OpCode::CPUI_BRANCHIND);
                self.data.op_set_opcode(curop, branchind);
            }
            if crate::returnbranch::computed_target(&self.data, curop, &self.visited, |index| {
                self.env.is_isa_mode_switch(index)
            }) {
                let branchind = self.env.resolve_typeop(OpCode::CPUI_BRANCHIND);
                self.data.op_set_opcode(curop, branchind);
            }
            match self
                .data
                .obank()
                .get(curop)
                .expect("xref_control_flow: stale op")
                .code()
            {
                OpCode::CPUI_CBRANCH => {
                    let destaddr = self.branch_in0_addr(curop);
                    if destaddr.is_constant() {
                        let mut fall_thru = Address::default(); // unused in CBRANCH/BRANCH
                        if let Some(destop) = self.find_rel_target(curop, &mut fall_thru)? {
                            self.op_mark_start_basic(destop); // target starts a block
                            let newtime = self
                                .data
                                .obank()
                                .get(destop)
                                .expect("xref: stale destop")
                                .get_time();
                            if newtime > maxtime {
                                maxtime = newtime;
                            }
                        } else {
                            *isfallthru = true; // relative branch is to end of instruction
                        }
                    } else if cursor.is_none()
                        && self.data.get_size() > 0
                        && self.tail_call_kind(curop, &destaddr) == Some("tailcalljump")
                    {
                        self.recover_conditional_tail_call(curop, &destaddr)?;
                        *isfallthru = true;
                        break;
                    } else {
                        // (unlace overlapbranch) stage the machine-level conditional
                        // target for the fall-through overlap check.
                        self.overlap_cbranch_target = Some(destaddr.clone());
                        self.new_address(curop, &destaddr)?; // generate branch address
                    }
                    *startbasic = true;
                }
                OpCode::CPUI_BRANCH => {
                    let destaddr = self.branch_in0_addr(curop);
                    if destaddr.is_constant() {
                        let mut fall_thru = Address::default(); // unused in CBRANCH/BRANCH
                        if let Some(destop) = self.find_rel_target(curop, &mut fall_thru)? {
                            self.op_mark_start_basic(destop);
                            let newtime = self
                                .data
                                .obank()
                                .get(destop)
                                .expect("xref: stale destop")
                                .get_time();
                            if newtime > maxtime {
                                maxtime = newtime;
                            }
                        } else {
                            *isfallthru = true;
                        }
                        if self.data.obank().get(curop).expect("xref").get_time() >= maxtime {
                            self.delete_remaining_ops(cursor)?;
                            cursor = None;
                        }
                        *startbasic = true;
                    } else if let Some(tailkind) = self
                        .ends_instruction(curop, maxtime)
                        .then(|| self.tail_call_kind(curop, &destaddr))
                        .flatten()
                    {
                        // (unlace) tee-O2 tail-jump: a direct `jmp` to another known
                        // function's entry is a tail call, instead of
                        // new_address()-following the jump INTO the callee (which
                        // would inline a PLT thunk and mis-render it as a
                        // `(*dat_...)(...)` indirect call).
                        self.recover_tail_call(curop, &destaddr, tailkind)?;
                        // Re-derive the successor AFTER the halt insertion so the
                        // next iteration picks up the planted RETURN (the CPUI_CALL
                        // arm's `cursor = dead_next(curop)` idiom).
                        cursor = self.dead_next(curop);
                        *startbasic = true;
                    } else {
                        self.new_address(curop, &destaddr)?;
                        if self.data.obank().get(curop).expect("xref").get_time() >= maxtime {
                            self.delete_remaining_ops(cursor)?;
                            cursor = None;
                        }
                        *startbasic = true;
                    }
                }
                OpCode::CPUI_BRANCHIND => {
                    if let Some(kind) = self.evm_jump(curop) {
                        match kind {
                            EvmJump::Return => {
                                let ret = self.env.resolve_typeop(OpCode::CPUI_RETURN);
                                self.data.op_set_opcode(curop, ret);
                                if self.ends_instruction(curop, maxtime) {
                                    self.delete_remaining_ops(cursor)?;
                                    cursor = None;
                                }
                                *startbasic = true;
                            }
                            EvmJump::Branch(dest) => {
                                let target = self.data.new_code_ref(&dest);
                                self.data.op_set_input(curop, target, 0)?;
                                let branch = self.env.resolve_typeop(OpCode::CPUI_BRANCH);
                                self.data.op_set_opcode(curop, branch);
                                self.new_address(curop, &dest)?;
                                if self.ends_instruction(curop, maxtime) {
                                    self.delete_remaining_ops(cursor)?;
                                    cursor = None;
                                }
                                *startbasic = true;
                            }
                            EvmJump::CallThenTail(dest, tail) => {
                                let callee = self.data.new_code_ref(&dest);
                                self.data.op_set_input(curop, callee, 0)?;
                                let call = self.env.resolve_typeop(OpCode::CPUI_CALL);
                                self.data.op_set_opcode(curop, call);
                                if self.setup_call_specs(curop)? {
                                    cursor = self.dead_next(curop);
                                } else {
                                    let at = self
                                        .data
                                        .obank()
                                        .get(curop)
                                        .expect("evmcalls: stale call")
                                        .get_addr()
                                        .clone();
                                    let second = self.data.new_op(1, at.clone());
                                    let call = self.env.resolve_typeop(OpCode::CPUI_CALL);
                                    self.data.op_set_opcode(second, call);
                                    let label = self.data.new_code_ref(&tail);
                                    self.data.op_set_input(second, label, 0)?;
                                    self.data.op_dead_insert_after(second, curop);
                                    if !self.setup_call_specs(second)? {
                                        let halt =
                                            self.artificial_halt(&at, pcodeop_flags::noreturn)?;
                                        self.data.op_dead_insert_after(halt, second);
                                    }
                                    cursor = self.dead_next(second);
                                }
                            }
                            EvmJump::Call(dest, ret, noreturn) => {
                                let callee = self.data.new_code_ref(&dest);
                                self.data.op_set_input(curop, callee, 0)?;
                                let call = self.env.resolve_typeop(OpCode::CPUI_CALL);
                                self.data.op_set_opcode(curop, call);
                                if self.setup_call_specs(curop)? {
                                    cursor = self.dead_next(curop);
                                } else if noreturn {
                                    let at = self
                                        .data
                                        .obank()
                                        .get(curop)
                                        .expect("evmcalls: stale call")
                                        .get_addr()
                                        .clone();
                                    let halt =
                                        self.artificial_halt(&at, pcodeop_flags::noreturn)?;
                                    self.data.op_dead_insert_after(halt, curop);
                                    cursor = Some(halt);
                                } else if let Some(ret) = ret {
                                    let at = self
                                        .data
                                        .obank()
                                        .get(curop)
                                        .expect("evmcalls: stale call")
                                        .get_addr()
                                        .clone();
                                    let br = self.data.new_op(1, at);
                                    let branch = self.env.resolve_typeop(OpCode::CPUI_BRANCH);
                                    self.data.op_set_opcode(br, branch);
                                    let label = self.data.new_code_ref(&ret);
                                    self.data.op_set_input(br, label, 0)?;
                                    self.data.op_dead_insert_after(br, curop);
                                    self.new_address(br, &ret)?;
                                    op = Some(br);
                                    cursor = None;
                                    *startbasic = true;
                                }
                            }
                        }
                        continue;
                    }
                    // (unlace) GH-6882: SPARC struct-return `unimp` after a call.
                    if let Some(producer) =
                        self.env.sparc_struct_ret_trap_producer(&self.data, curop)
                    {
                        crate::sparcstructret::neutralize_trap_producer(&mut self.data, producer)?;
                        self.data.op_destroy_raw(curop)?;
                        op = None;
                        *isfallthru = true;
                        break;
                    }
                    if let Some((callother, site)) = self.env.kernel_bug_site(&self.data, curop) {
                        let addr = self
                            .data
                            .obank()
                            .get(curop)
                            .expect("kernelbug: stale op")
                            .get_addr()
                            .clone();
                        crate::kernelbug::rewrite(&mut self.data, curop, callother, &site)?;
                        self.data.op_destroy_raw(curop)?;
                        if site.warning {
                            op = Some(callother);
                            continue;
                        }
                        let halt = self.artificial_halt(&addr, pcodeop_flags::noreturn)?;
                        self.data.op_dead_insert_after(halt, callother);
                        cursor = Some(halt);
                        continue;
                    }
                    if let Some(trap) = self.env.brk_trap(&self.data, curop) {
                        if let Some(code) = &trap.code {
                            crate::brktrap::read_code(&mut self.data, trap.callother, code)?;
                        }
                        let addr = self
                            .data
                            .obank()
                            .get(curop)
                            .expect("brktrap: stale op")
                            .get_addr()
                            .clone();
                        let halt = self.artificial_halt(&addr, pcodeop_flags::noreturn)?;
                        self.data.op_dead_insert_after(halt, curop);
                        self.data.op_destroy_raw(curop)?;
                        cursor = Some(halt);
                        continue;
                    }
                    self.tablelist.push(curop); // Put off trying to recover the table
                    if self.data.obank().get(curop).expect("xref").get_time() >= maxtime {
                        self.delete_remaining_ops(cursor)?;
                        cursor = None;
                    }
                    *startbasic = true;
                }
                OpCode::CPUI_RETURN => {
                    if self.data.obank().get(curop).expect("xref").get_time() >= maxtime {
                        self.delete_remaining_ops(cursor)?;
                        cursor = None;
                    }
                    *startbasic = true;
                }
                OpCode::CPUI_CALL => {
                    let destaddr = self.branch_in0_addr(curop);
                    let popret = !destaddr.is_constant() && self.env.pops_return_address(&destaddr);
                    if self.env.is_ppc_pc_capture(&self.data, curop) {
                        self.follow_call_as_branch(
                            curop,
                            &destaddr,
                            maxtime,
                            &mut cursor,
                            startbasic,
                        )?;
                    } else if !destaddr.is_constant()
                        && (popret || self.env.is_return_discarding_trampoline(&destaddr))
                    {
                        // (unlace calltrampoline / callpopret) The callee throws
                        // the return address away -- jumping back into the
                        // stream, or `ret`ing through the word above it -- so
                        // control never reaches the return address and the
                        // fall-through decode there is junk.  Rewrite CALL ->
                        // BRANCH and follow the target, the same rewrite
                        // `override_flow(BRANCH)` applies by hand -- but here,
                        // and not via the CPUI_BRANCH arm, because that arm
                        // would hand the branch straight to `tail_call_kind`,
                        // which claims it (the fragment is a known function
                        // entry precisely because it is a CALL target) and ends
                        // the caller at a synthetic tail call.
                        let site = self
                            .data
                            .obank()
                            .get(curop)
                            .expect("call-transfer: stale call op")
                            .get_addr()
                            .clone();
                        let mut destbuf = String::new();
                        let _ = destaddr.print_raw(&mut destbuf);
                        let kind = if popret {
                            "callpopret"
                        } else {
                            "calltrampoline"
                        };
                        self.data.warning(
                            &format!(
                                "{kind}: {destbuf} discards the return address -- \
following this call as a branch"
                            ),
                            &site,
                        );
                        self.follow_call_as_branch(
                            curop,
                            &destaddr,
                            maxtime,
                            &mut cursor,
                            startbasic,
                        )?;
                    } else if self.setup_call_specs(curop)? {
                        // The C++ `--oiter` backs up to the op *after* the call —
                        // the noreturn halt `checkForFlowModification` just inserted
                        // via `opDeadInsertAfter` — so the next iteration picks up
                        // the halt (NOT re-reads the call).  Re-derive the successor
                        // of `curop` AFTER the insertion.
                        cursor = self.dead_next(curop);
                    }
                }
                OpCode::CPUI_CALLIND => {
                    if self.setup_callind_specs(curop)? {
                        cursor = self.dead_next(curop);
                    }
                }
                OpCode::CPUI_CALLOTHER => {
                    let in0 = self
                        .data
                        .obank()
                        .get(curop)
                        .expect("xref")
                        .get_in(0)
                        .expect("CALLOTHER null in0 (C++ UB)");
                    let index = self
                        .data
                        .vbank()
                        .get(in0)
                        .expect("xref: stale vn")
                        .get_offset();
                    if self.env.is_injected_userop(index) {
                        self.injectlist.push(curop);
                    }
                    let uname = self.env.userop_name(index);
                    crate::antidebug::warn_userop_probe(&mut self.data, curop, uname.as_deref());
                }
                _ => {}
            }
        }
        if *isfallthru {
            // Explicit relative branch to end of instruction: next starts a block.
            *startbasic = true;
        } else {
            // Calculate fallthru by looking at the last op.
            match op {
                None => *isfallthru = true, // No ops at all means a fallthru
                Some(lastop) => {
                    match self
                        .data
                        .obank()
                        .get(lastop)
                        .expect("xref: stale lastop")
                        .code()
                    {
                        OpCode::CPUI_BRANCH | OpCode::CPUI_BRANCHIND | OpCode::CPUI_RETURN => {} // branch: no fallthru
                        _ => *isfallthru = true, // otherwise a fallthru
                    }
                }
            }
        }
        Ok(op)
    }

    /// (unlace `evmcalls`) What the EVM `JUMP` holding `op` is, when the image
    /// classification says it calls a function whose return label is the next
    /// instruction, or returns.
    fn evm_jump(&self, op: OpId) -> Option<EvmJump> {
        let map = self.env.evm_calls()?;
        let at = self.data.obank().get(op)?.get_addr().clone();
        let site = at.get_offset();
        if map.returns.contains(&site) {
            return Some(EvmJump::Return);
        }
        let space = std::rc::Rc::clone(at.get_space()?);
        if let Some(target) = map.jumps.get(&site) {
            return Some(EvmJump::Branch(Address::new(space, *target)));
        }
        if let Some(target) = map.tails.get(&site) {
            return Some(EvmJump::Call(Address::new(space, *target), None, true));
        }
        let call = map.call_at(site)?;
        if map.ret_tails.contains(&call.ret) && !map.noreturn.contains(&call.target) {
            return Some(EvmJump::CallThenTail(
                Address::new(std::rc::Rc::clone(&space), call.target),
                Address::new(space, call.ret),
            ));
        }
        let ret =
            (call.ret != site + 1).then(|| Address::new(std::rc::Rc::clone(&space), call.ret));
        let noreturn = map.noreturn.contains(&call.target);
        Some(EvmJump::Call(
            Address::new(space, call.target),
            ret,
            noreturn,
        ))
    }

    /// (unlace) Is `op` past every op an earlier relative branch of its instruction
    /// targets?  A BRANCH that an internal branch skips does not end the
    /// instruction, so it is never a tail call: the tail-call rewrite plants a
    /// RETURN whose fresh time would delete the ops that branch reaches (#686).
    fn ends_instruction(&self, op: OpId, maxtime: uintm) -> bool {
        self.data
            .obank()
            .get(op)
            .is_some_and(|o| o.get_time() >= maxtime)
    }

    /// The Address held by a branch op's first input (its code reference).
    fn branch_in0_addr(&self, op: OpId) -> Address {
        let in0 = self
            .data
            .obank()
            .get(op)
            .expect("branch_in0_addr: stale op")
            .get_in(0)
            .expect("branch in0 is null (C++ UB)");
        self.data
            .vbank()
            .get(in0)
            .expect("branch_in0_addr: stale vn")
            .get_addr()
            .clone()
    }

    /// (unlace) Rewrite the jump `op` to `destaddr` as a tail call: a CALL with a
    /// full call spec (so the callee resolves by name and its return value flows
    /// out) followed by an artificial RETURN, unless the callee is no-return and
    /// its halt is already planted.  The mirror of the CPUI_CALL arm and
    /// `truncate_indirect_jump`.  The `{tailkind}: recovered tail call` warning at
    /// the site makes the introduced call attributable.
    fn recover_tail_call(
        &mut self,
        op: OpId,
        destaddr: &Address,
        tailkind: &str,
    ) -> UnlaceResult<()> {
        self.data.op_set_opcode_code(op, OpCode::CPUI_CALL);
        let site = self
            .data
            .obank()
            .get(op)
            .expect("tail-call: stale call op")
            .get_addr()
            .clone();
        let mut destbuf = String::new();
        let _ = destaddr.print_raw(&mut destbuf);
        self.data.warning(
            &format!("{tailkind}: recovered tail call -> introduced call to {destbuf}"),
            &site,
        );
        if !self.setup_call_specs(op)? {
            let truncop = self.artificial_halt(&site, 0)?;
            self.data.op_dead_insert_after(truncop, op);
        }
        Ok(())
    }

    /// Keep the false edge at the next instruction and call only on the taken
    /// edge. Relative targets keep both synthetic blocks at the branch site.
    fn recover_conditional_tail_call(&mut self, branch: OpId, dest: &Address) -> UnlaceResult<()> {
        let (skip, taken, call) =
            crate::tailcalljump::conditional_tail_branches(&mut self.data, branch, dest)?;
        self.recover_tail_call(call, dest, "tailcalljump")?;
        let halt = self
            .dead_next(call)
            .expect("conditional tail: missing return");
        let end = self
            .data
            .obank()
            .get(halt)
            .expect("conditional tail: stale return")
            .get_time();
        let from = self
            .data
            .obank()
            .get(skip)
            .expect("conditional tail: stale skip")
            .get_time();
        let target = self
            .data
            .new_constant(4, end.wrapping_add(1).wrapping_sub(from) as u64);
        self.data.op_set_input(skip, target, 0)?;
        self.op_mark_start_basic(skip);
        self.op_mark_start_basic(taken);
        Ok(())
    }

    /// (unlace `tailcalljump`) The destination of the computed jump `op` when its
    /// recovered table `jt_idx` names exactly one address and the environment
    /// accepts that address as a tail-call target.
    fn tail_call_table_dest(&self, op: OpId, jt_idx: usize) -> Option<(Address, &'static str)> {
        let dest = crate::tailcalljump::unlace_sole_table_destination(
            self.data.get_jump_table(jt_idx as int4),
        )?;
        if self.is_inside_declared_extent(&dest) {
            return None;
        }
        let outside = dest < self.baddr || self.eaddr < dest;
        if self.env.is_tail_call_table(&self.data, op, &dest, outside) {
            return Some((dest, "tailcalljump"));
        }
        // (unlace `tailcallframe`) A destination no discovery oracle knows: the
        // frame the jump tears down first is the evidence, as for a direct jump.
        // An applied `flow ... branch` override at the site vetoes the inference.
        let site = self.data.obank().get(op)?.get_addr();
        if self.applied_branch_overrides.contains(site) || self.eh_pad_stub.contains(site) {
            return None;
        }
        self.env
            .is_frame_teardown_tail_table(&self.data, op, &dest)
            .then_some((dest, "tailcallframe"))
    }

    /// (unlace `tailcalljump`) Turn the computed jump `op` into a tail call to its
    /// sole table destination `dest`: the input becomes a code reference to
    /// `dest`, exactly as upstream `RuleSwitchSingle` rewrites a one-destination
    /// switch, and the resulting direct jump takes the direct tail-call rewrite.
    /// The register that carried the address is recorded on the call spec so it
    /// is not recovered as an argument.
    fn recover_table_tail_call(
        &mut self,
        op: OpId,
        dest: &Address,
        tailkind: &str,
    ) -> UnlaceResult<()> {
        let oldin = self.data.obank().get(op).and_then(|o| o.get_in(0));
        let carrier = self.jump_target_carrier(op);
        let coderef = self.data.new_code_ref(dest);
        self.data.op_set_input(op, coderef, 0)?;
        if let Some(vn) = oldin {
            let free = self
                .data
                .vbank()
                .get(vn)
                .is_some_and(|v| !v.is_written() && v.has_no_descend());
            if free {
                self.data.delete_varnode(vn)?;
            }
        }
        self.recover_tail_call(op, dest, tailkind)?;
        if let (Some(storage), Some(idx)) = (carrier, self.data.get_call_specs_index(op)) {
            self.data
                .get_call_specs_mut(idx)
                .set_jump_target_storage(storage);
        }
        Ok(())
    }

    /// (unlace `tailcalljump`) The register a computed jump `op` reads its target
    /// from (`bx r1`, `mov pc,ip`), traced back through the COPY and mask ops of
    /// the jump's own instruction to a register that instruction does not write;
    /// `None` when the target is computed from no single register
    /// (`ldr pc,[pc,#-4]`).
    fn jump_target_carrier(&self, op: OpId) -> Option<(Address, int4)> {
        let (obank, vbank) = (self.data.obank(), self.data.vbank());
        let seq = obank.get(op)?.get_seq_num().clone();
        let earlier: Vec<OpId> = obank
            .iter_at(seq.get_addr())
            .filter(|(s, _)| **s < seq)
            .map(|(_, id)| id)
            .collect();
        let mut want = vbank.get(obank.get(op)?.get_in(0)?)?;
        let mut limit = earlier.len();
        loop {
            let pos = earlier[..limit].iter().rposition(|&id| {
                obank
                    .get(id)
                    .and_then(|o| o.get_out())
                    .and_then(|out| vbank.get(out))
                    .is_some_and(|out| out.get_addr() == want.get_addr())
            });
            let Some(pos) = pos else {
                return crate::calleefacts::is_register(want.get_addr())
                    .then(|| (want.get_addr().clone(), want.get_size()));
            };
            let def = obank.get(earlier[pos])?;
            if !matches!(def.code(), OpCode::CPUI_COPY | OpCode::CPUI_INT_AND) {
                return None;
            }
            let mut inputs = (0..def.num_input())
                .filter_map(|i| def.get_in(i))
                .filter_map(|vn| vbank.get(vn))
                .filter(|v| !v.is_constant());
            want = inputs.next()?;
            if inputs.next().is_some() {
                return None;
            }
            limit = pos;
        }
    }

    /// Which tail-jump rule, if either, claims this direct machine branch?
    ///
    /// A target inside the current function's declared extent is
    /// intraprocedural, so neither inference rule is consulted there. Else,
    /// [`unlace_tailcalljump`](crate::tailcalljump) is asked first, so a
    /// branch to a known function entry keeps the existing decision and the
    /// existing `tailcalljump:` warning text; [`unlace_tailcallframe`](
    /// crate::tailcallframe) then gets the targets the symbol table does not
    /// know.  The returned name is the option that fired, so the introduced call
    /// is attributable to the rule that introduced it.
    fn tail_call_kind(&self, op: OpId, dest: &Address) -> Option<&'static str> {
        let site = self
            .data
            .obank()
            .get(op)
            .expect("tail_call_kind: stale op")
            .get_addr();
        // (unlace itaniumeh) A jump out of a landing-pad stub enters the pad's
        // `.cold` code, which belongs to this function.
        if self.eh_pad_stub.contains(site) {
            return None;
        }
        select_inferred_tail_call(
            self.applied_branch_overrides.contains(site),
            self.is_inside_declared_extent(dest),
            || self.env.is_tail_call_branch(&self.data, op, dest),
            || self.env.is_frame_teardown_tail_call(&self.data, op, dest),
        )
    }

    /// Is `addr` part of this function's caller-declared extent?  `get_size()`
    /// is nonzero only when `function bounds` / `--define-function START-END`
    /// supplied an explicit size; the `baddr`/`eaddr` pair is the same range the
    /// flow follower enforces (inclusive at the end).
    /// (unlace `fdeflowbound`) Does fall-through to `next` leave the unwind-table
    /// extent (`.eh_frame` FDE, `.pdata`, Go `functab`) that starts at this
    /// function's entry? The extent is the compiler's own statement of where the
    /// function ends, so walking past it decodes the next function's bytes.
    fn leaves_own_fde(&self, next: &Address) -> bool {
        let arch = self.data.get_arch();
        if !arch.unlace_options.get::<crate::flow::FdeFlowBound>().0
            || self.is_inside_declared_extent(next)
        {
            return false;
        }
        let entry = self.data.get_address().get_offset();
        let extents = &arch.unlace_fde_extents;
        let i = extents.partition_point(|&(start, _)| start < entry);
        extents
            .get(i)
            .is_some_and(|&(start, end)| start == entry && next.get_offset() >= end)
    }

    fn is_inside_declared_extent(&self, addr: &Address) -> bool {
        self.data.get_size() > 0 && self.baddr <= *addr && *addr <= self.eaddr
    }

    /// Generate p-code for a single machine instruction and process discovered
    /// flow information (C++ `processInstruction`, `flow.cc:401`).
    ///
    /// Returns `true` if the processed instruction has a fall-thru flow.
    ///
    /// STUB(W4)/STUB(W3-funcdata): the actual op-building emitter
    /// ([`FlowEmit`]) defers `newVarnodeOut`/`newCodeRef`; when a decoded
    /// instruction needs either, this method surfaces the precise missing-surface
    /// error (the op shells are still created).  The `oneInstruction` decode, the
    /// `visited`/`minaddr`/`maxaddr` bookkeeping, the `opMarkStartInstruction`
    /// mark, and the `xrefControlFlow` classification are faithful.  The decode
    /// error policies (unimplemented/baddata/too-many) are transcribed.
    pub fn process_instruction(
        &mut self,
        curaddr: &Address,
        startbasic: &mut bool,
    ) -> UnlaceResult<bool> {
        let mut isfallthru = true;
        let mut step: int4;
        // (unlace overlapbranch) the pair staged by the previous instruction; valid
        // for exactly this call and cleared whether or not it fires.
        let overlap_watch = self.overlap_watch.take();

        if self.insn_count >= self.insn_max {
            if (self.flags & flow_flags::error_toomanyinstructions) != 0 {
                return Err(UnlaceError::lowlevel(
                    "Flow exceeded maximum allowable instructions",
                ));
            }
            // (unlace) Truncate and STOP.  The C++ plants the halt and then decodes
            // `curaddr` anyway, so the next address is queued and the next call
            // truncates again: the "truncation" still walks every reachable
            // instruction, which on an obfuscated function of millions of them is
            // an out-of-memory abort rather than a truncated body.  Halting here
            // caps the decode at `insn_max` instructions plus one halt per address
            // still queued.  The halt is registered in `visited` as the
            // instruction at `curaddr` so a branch arriving here later resolves to
            // it (`target`) instead of raising "Could not find op at target
            // address", and starts a basic block so an incoming edge has one to
            // land on (the `funcboundflow` truncation learned the same lesson).
            let halt = self.artificial_halt(curaddr, pcodeop_flags::badinstruction)?;
            self.op_mark_start_basic(halt);
            self.op_mark_start_instruction(halt);
            let seq = self
                .data
                .obank()
                .get(halt)
                .expect("truncate: stale halt")
                .get_seq_num()
                .clone();
            self.visited.insert(
                curaddr.clone(),
                VisitStat {
                    seqnum: seq,
                    size: 1,
                },
            );
            // Once per function, not once per cut: every address still queued
            // truncates here too, and on a function this size that is thousands of
            // them.  The header names the knob, because an agent reading a
            // truncated body has to be able to ask for more of it without going
            // looking for the option.
            if !self.has_too_many_instructions() {
                self.flags |= flow_flags::toomanyinstructions_present;
                self.data.warning_header(&format!(
                    "Exceeded the {} instruction budget: some flow is truncated \
(raise it with `--option maxinstruction N`, or make the overrun fatal again with \
`--option errortoomanyinstructions on`)",
                    self.insn_max
                ));
                self.data
                    .warning("Too many instructions -- truncating flow here", curaddr);
            }
            return Ok(false);
        }
        self.insn_count += 1;

        // Track whether the dead list was empty, and the marker op before decode
        // (the C++ caches `--endDead()` so it can find the first new op afterward).
        let emptyflag = self.data.obank().empty();
        let marker: Option<OpId> = if emptyflag { None } else { self.dead_tail() };

        // (the per-function Override lives on the Funcdata; `localoverride`).
        let explicit: uint4 = if self.flowoverride_present {
            self.data.get_override().get_flow_override(curaddr)
        } else {
            crate::overrides::flow_type::NONE
        };
        let flowoverride = if self.loader_transfers_present {
            crate::stubtailcall::flow_override(self.data.get_arch(), curaddr, explicit)
        } else {
            explicit
        };

        let eh_table = crate::itaniumeh::eh_table(self.data.get_arch());
        if let Some(table) = eh_table.as_deref() {
            let own_funclet = table.funclet(curaddr.get_offset()).is_some()
                && curaddr.get_offset() == self.data.get_address().get_offset();
            if table.is_pad(curaddr.get_offset()) && !self.is_flow_for_inline() && !own_funclet {
                crate::itaniumeh::define_pad_registers(&mut self.data, table, curaddr)?;
                self.eh_pad_stub.insert(curaddr.clone());
            }
        }

        if let Some((plan, model)) = self
            .java_try
            .as_ref()
            .filter(|_| !self.is_flow_for_inline())
            && let Some(first) =
                crate::javatry::before_instruction(&mut self.data, plan, model, curaddr)?
        {
            self.op_mark_start_basic(first);
        }

        let mode = self
            .arm_context
            .then(|| self.env.arm_decode_mode(curaddr))
            .flatten();
        if curaddr == self.data.get_address()
            && let Some(mode) = mode
        {
            self.env.preserve_arm_decode_mode(curaddr, mode, true);
        }
        let mut emit = FlowEmit::new(&mut self.data, self.env);
        let decoded = match self.env.mapped_flow_image() {
            Some(image) => self
                .env
                .translate()
                .one_instruction_checked(&mut emit, curaddr, image),
            None => self.env.translate().one_instruction(&mut emit, curaddr),
        };
        match decoded {
            Ok(s) => {
                let emit_err = emit.error;
                step = s;
                if let Some(err) = emit_err {
                    // A `new*` factory threw mid-`dump` (the C++ exception unwinds
                    // out of `oneInstruction`).  The `PcodeEmit::dump` trait method
                    // is infallible, so the error was captured; re-raise it here, at
                    // the same point the C++ exception would propagate.
                    return Err(err);
                }
                if let Some(mode) = mode {
                    self.env.preserve_arm_decode_mode(curaddr, mode, false);
                }
            }
            Err(err) => {
                let overlap_step = if matches!(err, UnlaceError::DataUnavail { .. }) {
                    self.env.mapped_flow_image().and_then(|image| {
                        crate::mappedflowboundary::unmapped_overlap_step(
                            image,
                            self.env.translate(),
                            self.env.overlap_branch_enabled(),
                            curaddr,
                            &overlap_watch,
                        )
                    })
                } else {
                    None
                };
                step = match overlap_step {
                    Some(step) => step,
                    None if self.unlace_truncated_mapped_instruction(curaddr) => {
                        self.artificial_halt(curaddr, pcodeop_flags::missing)?;
                        let msg = crate::mappedflowboundary::truncated_warning(curaddr);
                        self.note_unmapped_flow(&msg, curaddr);
                        1
                    }
                    None => self.handle_decode_error(curaddr, err)?,
                };
            }
        }

        // (unlace overlapbranch) The previous instruction was a conditional branch
        // whose own target lands strictly inside the instruction just decoded --
        // the fall-through decode has swallowed the branch target (the x86
        // anti-disassembly junk-lead-byte idiom).  The explicitly encoded target
        // wins: drop the ops this decode emitted and end the fall-through edge
        // with a halt at its own address, so the target is decoded on its own
        // boundary by the pending addrlist entry.  Nothing already committed to
        // is moved -- the loser is the instruction currently being decoded.
        let overlap_offsets = overlap_watch.as_ref().and_then(|(fallthru, target)| {
            let same_space = target.get_space().map(|sp| sp.get_index())
                == curaddr.get_space().map(|sp| sp.get_index());
            if fallthru == curaddr && same_space {
                Some((fallthru.get_offset(), target.get_offset()))
            } else {
                None
            }
        });
        if crate::overlapbranch::unlace_overlaps_pending_branch(
            self.env.overlap_branch_enabled(),
            curaddr.get_offset(),
            step,
            overlap_offsets,
        ) && !self.unlace_overlap_reconverges(curaddr, step, &overlap_watch)
        {
            let bogus = if emptyflag {
                self.dead_head()
            } else {
                marker.and_then(|m| self.dead_next(m))
            };
            self.delete_remaining_ops(bogus)?;
            self.artificial_halt(curaddr, pcodeop_flags::badinstruction)?;
            let mut target = String::new();
            if let Some((_, t)) = overlap_watch.as_ref() {
                let _ = t.print_raw(&mut target);
            }
            self.data.warning(
                &format!(
                    "overlapbranch: this instruction overlaps the branch target at {target}; \
truncating the fall-through here"
                ),
                curaddr,
            );
            step = 1;
        }

        // (unlace javatry) Dalvik `throw` ends its path: its RETURN is a halt, so
        // return recovery gives it no value.
        if let Some((_, model)) = self.java_try.as_ref()
            && model.bytes_at(curaddr.get_offset(), 1) == Some(&[0x27])
        {
            let mut cur = if emptyflag {
                self.dead_head()
            } else {
                marker.and_then(|m| self.dead_next(m))
            };
            while let Some(op) = cur {
                cur = self.dead_next(op);
                if self
                    .data
                    .obank()
                    .get(op)
                    .is_some_and(|o| o.code() == OpCode::CPUI_RETURN)
                {
                    self.data.op_mark_halt(op, pcodeop_flags::noreturn)?;
                }
            }
        }

        // (Insert with an INVALID seqnum; the first-op seqnum is filled in below.)
        self.visited.insert(
            curaddr.clone(),
            VisitStat {
                seqnum: invalid_seqnum(),
                size: step,
            },
        );

        // Update min/max address.
        if curaddr < &self.minaddr {
            self.minaddr = curaddr.clone();
        }
        let endaddr = curaddr + step as i64;
        if self.maxaddr < endaddr {
            self.maxaddr = endaddr.clone();
        }

        if !crate::nullable_reloc::relocations(&self.data.get_arch().unlace_states).is_empty() {
            let first = if emptyflag {
                self.dead_head()
            } else {
                marker.and_then(|op| self.dead_next(op))
            };
            let mut ops = Vec::new();
            let mut cursor = first;
            while let Some(op) = cursor {
                ops.push(op);
                cursor = self.dead_next(op);
            }
            crate::nullable_reloc::materialize(&mut self.data, curaddr, step, &ops);
        }

        // oiter points at first new op: beginDead() if was empty, else ++marker.
        let first_new: Option<OpId> = if emptyflag {
            self.dead_head()
        } else {
            marker.and_then(|m| self.dead_next(m))
        };

        self.overlap_cbranch_target = None; // (unlace overlapbranch) per-instruction
        let mut ends_in_call = false;
        let mut call_before_pad = false;
        if let Some(mut firstop) = first_new {
            // (unlace retpushedhalf) The push/pop stack-maintenance shape is only
            // visible here: copy propagation later collapses the store and the
            // load into a bare register-to-register COPY.
            let mut insn_ops = vec![firstop];
            while let Some(next) = self.dead_next(*insn_ops.last().expect("non-empty")) {
                insn_ops.push(next);
            }
            if flowoverride == crate::overrides::flow_type::NONE
                && let Some(first) = super::atomics::rewrite(&mut self.data, &insn_ops)
                && first != firstop
            {
                firstop = first;
                insn_ops.insert(0, first);
            }
            (self.data.hooks().retpushedhalf_observe_instruction)(&mut self.data, &insn_ops);
            if flowoverride == crate::overrides::flow_type::NONE {
                super::riscvcsr::rewrite(&mut self.data, &insn_ops);
            }
            if flowoverride == crate::overrides::flow_type::NONE {
                super::atomicxadd::observe(&mut self.data, &insn_ops);
            }
            ends_in_call = self.pool_bound && self.ends_in_unconditional_call(&insn_ops);
            call_before_pad = !self.is_flow_for_inline()
                && eh_table
                    .as_deref()
                    .is_some_and(|t| t.is_pad((curaddr + step as i64).get_offset()))
                && self.ends_in_unconditional_call(&insn_ops);
            let seq = self
                .data
                .obank()
                .get(firstop)
                .expect("process: stale firstop")
                .get_seq_num()
                .clone();
            if let Some(stat) = self.visited.get_mut(curaddr) {
                stat.seqnum = seq;
            }
            self.op_mark_start_instruction(firstop);
            if self
                .data
                .get_arch()
                .unlace_options
                .get::<crate::coreoptions::LaneFuse>()
                .on
            {
                let mut ops = Vec::new();
                let mut cursor = Some(firstop);
                while let Some(op) = cursor {
                    ops.push(op);
                    cursor = self.dead_next(op);
                }
                let mut head = [0u8; 4];
                let has_lanes = ops.iter().any(|&op| {
                    self.data.obank().get(op).is_some_and(|o| {
                        matches!(
                            o.code(),
                            OpCode::CPUI_FLOAT_ADD
                                | OpCode::CPUI_FLOAT_SUB
                                | OpCode::CPUI_FLOAT_MULT
                                | OpCode::CPUI_FLOAT_DIV
                                | OpCode::CPUI_INT_ADD
                                | OpCode::CPUI_INT_SUB
                                | OpCode::CPUI_INT_MULT
                                | OpCode::CPUI_CALLOTHER
                        )
                    })
                });
                let fetched =
                    has_lanes && self.data.get_arch().loader_fill(&mut head, curaddr).is_ok();
                if has_lanes {
                    let vex = fetched && matches!(head[0], 0xc4 | 0xc5 | 0x62)
                        || self
                            .data
                            .get_arch()
                            .unlace_options
                            .get::<crate::coreoptions::LaneFuse>()
                            .all;
                    if !self.data.unlace_vector_code
                        && crate::lanefuse::has_vector_run(&self.data, &ops)
                    {
                        self.data.unlace_vector_code = true;
                    }
                    crate::lanefuse::fuse(&mut self.data, &ops, vex, &|id| {
                        self.env.userop_name(id)
                    })?;
                    if !self.data.unlace_vector_code {
                        let vector = &self.data.get_arch().vector_userops;
                        self.data.unlace_vector_code = ops.iter().any(|&op| {
                            self.data.obank().get(op).is_some_and(|o| {
                                o.code() == OpCode::CPUI_CALLOTHER
                                    && o.get_in(0)
                                        .and_then(|v| self.data.vbank().get(v))
                                        .is_some_and(|v| {
                                            u32::try_from(v.get_offset()).is_ok_and(|id| {
                                                vector
                                                    .binary_search_by_key(&id, |(i, _)| *i)
                                                    .is_ok()
                                            })
                                        })
                            })
                        });
                    }
                    let evex_z = fetched && head[0] == 0x62 && head[3] & 0x80 != 0;
                    crate::lanefuse::fold_mask(&mut self.data, &ops, evex_z)?;
                }
            }
            if self
                .data
                .get_arch()
                .unlace_options
                .get::<crate::neonintrin::NeonIntrin>()
                .fuse
            {
                let mut ops = Vec::new();
                let mut cursor = Some(firstop);
                while let Some(op) = cursor {
                    ops.push(op);
                    cursor = self.dead_next(op);
                }
                crate::lanefuse::fuse_neon(&mut self.data, &ops)?;
            }
            if self
                .data
                .get_arch()
                .unlace_options
                .get::<crate::coreoptions::VexZeroUpper>()
                .0
            {
                let mut insn = Vec::new();
                let mut cursor = Some(firstop);
                while let Some(op) = cursor {
                    insn.push(op);
                    cursor = self.dead_next(op);
                }
                for &op in &insn {
                    crate::vexzeroupper::split(&mut self.data, op, &insn)?;
                }
            }
            if let Some(site) = eh_table
                .as_deref()
                .and_then(|t| t.site_at(curaddr.get_offset()))
            {
                // One edge per landing pad: the first covered call reaches the
                // pad, and later calls that unwind to it print inside the same
                // `try` without their own edge. `itaniumeh catch` keeps only the
                // pads with a catch clause.
                let call = (!self.is_flow_for_inline()
                    && (!self
                        .data
                        .get_arch()
                        .unlace_options
                        .get::<crate::itaniumeh::ItaniumEh>()
                        .catch_only
                        || site
                            .clauses
                            .iter()
                            .any(|c| *c != crate::itaniumeh::EhClause::Cleanup)))
                .then(|| {
                    let mut cursor = Some(firstop);
                    while let Some(op) = cursor {
                        cursor = self.dead_next(op);
                        let code = self.data.obank().get(op).map(|o| o.code());
                        if matches!(code, Some(OpCode::CPUI_CALL | OpCode::CPUI_CALLIND)) {
                            return Some(op);
                        }
                    }
                    None
                })
                .flatten();
                if let Some(op) = call.filter(|_| self.eh_records_seen.insert(site.pad)) {
                    let pad = Address::new(
                        curaddr.get_space().expect("eh: code space").clone(),
                        site.pad,
                    );
                    crate::itaniumeh::insert_unwind_edge(&mut self.data, op, &pad)?;
                }
            }
            // (unlace `msvceh`) An MSVC try region: the first call in it gets one
            // edge per catch funclet, the first handler's test first; a catch
            // funclet's `ret` decoded inside a parent continues in the parent.
            if let Some(table) = eh_table.as_deref().filter(|_| !self.is_flow_for_inline()) {
                let off = curaddr.get_offset();
                let sites = table.msvc_sites_at(off);
                let in_funclet = table
                    .funclet(self.data.get_address().get_offset())
                    .is_some();
                let cont = table.funclet_return(off).filter(|_| !in_funclet);
                let cleanup_ret = !in_funclet && table.in_cleanup_funclet(off);
                let catch_only = self
                    .data
                    .get_arch()
                    .unlace_options
                    .get::<crate::itaniumeh::ItaniumEh>()
                    .catch_only;
                let sites: Vec<_> = sites
                    .into_iter()
                    .filter(|s| {
                        !catch_only
                            || s.clauses
                                .iter()
                                .any(|c| *c != crate::itaniumeh::EhClause::Cleanup)
                    })
                    .collect();
                if !sites.is_empty() || cont.is_some() || cleanup_ret {
                    let mut insn = Vec::new();
                    let mut cursor = Some(firstop);
                    while let Some(op) = cursor {
                        insn.push(op);
                        cursor = self.dead_next(op);
                    }
                    let space = curaddr.get_space().expect("eh: code space").clone();
                    let call = insn.iter().copied().find(|&op| {
                        matches!(
                            self.data.obank().get(op).map(|o| o.code()),
                            Some(OpCode::CPUI_CALL | OpCode::CPUI_CALLIND)
                        )
                    });
                    if let Some(call) = call {
                        for site in sites.iter().rev() {
                            if self.eh_records_seen.insert(site.pad) {
                                let pad = Address::new(space.clone(), site.pad);
                                crate::itaniumeh::insert_unwind_edge(&mut self.data, call, &pad)?;
                            }
                        }
                    }
                    if let Some(cont) = cont {
                        let to = Address::new(space, cont);
                        crate::itaniumeh::return_to_continuation(&mut self.data, &insn, &to)?;
                    } else if cleanup_ret {
                        crate::itaniumeh::return_to_halt(&mut self.data, &insn)?;
                    }
                }
            }
            if flowoverride != crate::overrides::flow_type::NONE {
                // (unlace) A refused override is a rejected caller assertion, not a
                // dead function.  `override_flow` refuses before it mutates
                // anything, so what follows is the IR this run would have produced
                // with no override at all -- decompile it, and let the front-end
                // report the refusal (`Funcdata::note_rejected_flow_override`).
                // Aborting instead deleted the whole body and, on the text CLI,
                // reported success for it.
                match self.data.override_flow(curaddr, flowoverride) {
                    Ok(()) if flowoverride == crate::overrides::flow_type::BRANCH => {
                        self.applied_branch_overrides.insert(curaddr.clone());
                    }
                    Ok(()) => {}
                    Err(e) => {
                        let reason = e.explain().to_string();
                        self.data.note_rejected_flow_override(
                            curaddr.clone(),
                            flowoverride,
                            &reason,
                        );
                    }
                }
            }
            self.xref_control_flow(Some(firstop), startbasic, &mut isfallthru)?;
        }

        if isfallthru {
            let next = curaddr + step as i64;
            // (unlace overlapbranch) arm the overlap check for the fall-through this
            // instruction is about to push: only a forward conditional target can
            // be swallowed by the fall-through's own encoding.
            self.overlap_watch = match self.overlap_cbranch_target.take() {
                Some(t) if t > next => Some((next.clone(), t)),
                _ => None,
            };
            if self.is_funcbound_fallthru(&next) {
                // (unlace funcboundflow) Fall-through has reached the entry of the
                // next function -- the callee just executed (an unnamed static
                // `exit`/`abort`/`die()` wrapper unlace could not prove no-return)
                // must be no-return.  Plant a no-return artificial RETURN and
                // stop, instead of decoding the next function's body into this
                // one (the cross-function merge bug).  Mirrors the noreturn-call
                // halt in `check_for_flow_modification`; the halt is appended
                // after the current instruction's ops by `artificial_halt`.
                // It starts a basic block because `collect_edges` emits a
                // fall-through edge for a CBRANCH regardless, and without a
                // boundary that edge is a self-loop on the branch's own block.  It
                // is NOT marked an instruction start: `fallthru_op` can only reach
                // it as a same-instruction op, the next address being undecoded.
                // The boundary address still maps to that halt. This gives a
                // processed p-code-free chain a valid endpoint when it walks to
                // `next`, without claiming the foreign entry was decoded or
                // weakening errors for any address before the proven cutoff.
                let halt = self.artificial_halt(curaddr, pcodeop_flags::noreturn)?;
                self.op_mark_start_basic(halt);
                let seq = self
                    .data
                    .obank()
                    .get(halt)
                    .expect("funcboundflow: stale halt")
                    .get_seq_num()
                    .clone();
                // Discovery can have visited the boundary through another path
                // and recorded a p-code-free instruction there. Replace only
                // that invalid sentinel (or a vacant entry); never hide a real
                // decoded op at the foreign entry.
                let needs_halt = self
                    .visited
                    .get(&next)
                    .map(|stat| stat.seqnum.get_addr().is_invalid())
                    .unwrap_or(true);
                if needs_halt {
                    self.visited.insert(
                        next.clone(),
                        VisitStat {
                            seqnum: seq,
                            size: 1,
                        },
                    );
                }
                let text = if self.leaves_own_fde(&next) {
                    "fdeflowbound: fall-through left the function's unwind extent; truncating flow here"
                } else {
                    "funcboundflow: fall-through reached the next function entry; truncating flow here"
                };
                self.funcbound_cutoffs.insert(next);
                self.data.warning(text, curaddr);
                isfallthru = false;
            } else if ends_in_call && self.is_pool_fallthru(&next) {
                // (unlace funcboundflow) The call's fall-through is the function's
                // own literal pool, so the call does not return. The halt stays
                // in the call's block, as a known no-return callee's does, and
                // `next` out of `visited`: only this fall-through reaches a pool
                // word.
                self.artificial_halt(curaddr, pcodeop_flags::noreturn)?;
                self.data.warning(
                    "funcboundflow: the call's fall-through is this function's literal pool; truncating flow here",
                    curaddr,
                );
                isfallthru = false;
            } else if call_before_pad {
                // (unlace itaniumeh) Only the unwinder enters a landing pad, so a
                // call whose fall-through is one does not return.
                self.artificial_halt(curaddr, pcodeop_flags::noreturn)?;
                self.data.warning(
                    "itaniumeh: the call's fall-through is an exception landing pad; truncating flow here",
                    curaddr,
                );
                isfallthru = false;
            } else if self.baddr <= next
                && next <= self.eaddr
                && !self.is_flow_for_inline()
                && self
                    .env
                    .mapped_flow_image()
                    .is_some_and(|image| !crate::mappedflowboundary::mapped_start(image, &next))
            {
                self.handle_unmapped_target(curaddr, &next);
                self.register_missing_halt(&next)?;
                self.outofbounds.insert(next);
                isfallthru = false;
            } else {
                if self.eh_pad_stub.contains(curaddr) {
                    self.eh_pad_stub.insert(next.clone());
                }
                self.addrlist.push(next);
            }
        }
        Ok(isfallthru)
    }

    /// (unlace `overlapbranch`) Do the fall-through decode at `curaddr` and the
    /// branch target's own decode end at the same address?  True means they are
    /// the same instruction with leading bytes skipped — glibc's conditional-`LOCK`
    /// idiom, where both streams are real — and the truncation must not fire.
    /// See [`overlapbranch::unlace_streams_reconverge`](crate::overlapbranch).
    ///
    /// Runs only once the cheap strict-interior test has already matched, which it
    /// never does in ordinary code, so the extra decode costs nothing in practice.
    fn unlace_overlap_reconverges(
        &self,
        curaddr: &Address,
        step: int4,
        watch: &Option<(Address, Address)>,
    ) -> bool {
        let target = match watch {
            Some((_, t)) => t,
            None => return true,
        };
        let len = self.env.translate().instruction_length(target).ok();
        crate::overlapbranch::unlace_streams_reconverge(
            curaddr.get_offset(),
            step,
            target.get_offset(),
            len,
        )
    }

    /// (unlace `funcboundflow`) Is the last op of one instruction's `ops` a
    /// `CALL`/`CALLIND` that no `CBRANCH` makes conditional?
    fn ends_in_unconditional_call(&self, ops: &[OpId]) -> bool {
        let mut last = None;
        let mut conditional = false;
        for &op in ops {
            let Some(o) = self.data.obank().get(op) else {
                continue;
            };
            last = Some(o.code());
            conditional |= o.code() == OpCode::CPUI_CBRANCH;
        }
        !conditional && matches!(last, Some(OpCode::CPUI_CALL | OpCode::CPUI_CALLIND))
    }

    /// (unlace `funcboundflow`) Is the fall-through to `next` the start of this
    /// function's literal pool, allowing for the compiler's alignment padding?
    /// See
    /// [`unlace_should_bound_at_pool`](crate::funcboundflow::unlace_should_bound_at_pool).
    fn is_pool_fallthru(&self, next: &Address) -> bool {
        let pad = self.env.funcbound_pool_pad(next);
        crate::funcboundflow::unlace_should_bound_at_pool(
            pad,
            pad.is_some_and(|pad| pad == 0 || self.env.funcbound_padding_run(next, pad as int4)),
        )
    }

    /// (unlace `funcboundflow`) Should a fall-through to `next` be truncated because
    /// it is the entry of another known function (so the walk has run off the end
    /// of the current function)?  Gated by `option funcboundflow`
    /// (`funcbound_flow_enabled`); when on, resolves `next` against the symbol
    /// table via [`query_call`](FlowEnvironment::query_call), excludes the
    /// current function's own entry, and keeps entries inside an explicit
    /// function extent in the same flow. A foreign entry whose instruction is a
    /// real `RETURN` is admitted; processing that one instruction terminates the
    /// walk naturally and cannot consume anything beyond it. See
    /// [`unlace_funcboundflow`].
    fn is_funcbound_fallthru(&self, next: &Address) -> bool {
        if self.leaves_own_fde(next) {
            return true;
        }
        // Fast-path the default-off gate: no symbol-table lookup per instruction.
        if !self.env.funcbound_flow_enabled() {
            return false;
        }
        // A caller-declared extent is authoritative and this common in-range
        // case needs no symbol-table lookup or one-instruction probe.
        if self.is_inside_declared_extent(next) {
            return false;
        }
        let next_is_known_function = self.env.query_call(next).is_some();
        let next_is_self = next == self.data.get_address();
        // Probe only the rare candidate that the old rule would have bounded.
        // A decode failure (or an environment without the probe) returns false
        // and therefore preserves the conservative boundary.
        let next_is_unconditional_return = next_is_known_function
            && !next_is_self
            && self.env.funcbound_entry_is_unconditional_return(next);
        crate::funcboundflow::unlace_should_bound_at_entry(
            true,
            next_is_known_function,
            next_is_self,
            next_is_unconditional_return,
        )
    }

    /// Apply the decode-error policy for an `oneInstruction` failure (C++
    /// `processInstruction`'s `catch` ladder, `flow.cc:441-475`).
    ///
    /// Returns the instruction `step` to record.  The unimplemented/baddata
    /// branches and the ignore/error/truncate policy bits are transcribed.
    fn handle_decode_error(&mut self, curaddr: &Address, err: UnlaceError) -> UnlaceResult<int4> {
        match &err {
            UnlaceError::Unimpl {
                instruction_length,
                explain,
            } => {
                let reports = self.env.decode_halt_reports();
                if (self.flags & flow_flags::ignore_unimplemented) != 0 {
                    let step = *instruction_length;
                    if self.env.honest_gaps() {
                        let text = crate::honestgaps::not_modelled_text(explain);
                        self.data.warning(&text, curaddr);
                    }
                    if !self.has_unimplemented() {
                        self.flags |= flow_flags::unimplemented_present;
                        if reports {
                            self.data
                                .warning_header(crate::decodehalt::UNIMPLEMENTED_IGNORED_HEADER);
                        }
                    }
                    Ok(step)
                } else if (self.flags & flow_flags::error_unimplemented) != 0 {
                    Err(err) // rethrow
                } else {
                    // Add infinite loop instruction (pretend size 1).
                    self.artificial_halt(curaddr, pcodeop_flags::unimplemented)?;
                    if reports {
                        self.data
                            .warning(crate::decodehalt::UNIMPLEMENTED_WARNING, curaddr);
                    }
                    if !self.has_unimplemented() {
                        self.flags |= flow_flags::unimplemented_present;
                        if reports {
                            self.data
                                .warning_header(crate::decodehalt::UNIMPLEMENTED_HEADER);
                        }
                    }
                    Ok(1)
                }
            }
            UnlaceError::BadData { .. } => {
                if (self.flags & flow_flags::error_unimplemented) != 0 {
                    Err(err) // rethrow
                } else {
                    self.artificial_halt(curaddr, pcodeop_flags::badinstruction)?;
                    let reports = self.env.decode_halt_reports();
                    if reports {
                        self.data
                            .warning(crate::decodehalt::BAD_INSTRUCTION_WARNING, curaddr);
                        if let Some(hint) = self.env.decode_failure_hint(curaddr) {
                            self.data.warning(&hint, curaddr);
                        }
                    }
                    if !self.has_bad_data() {
                        self.flags |= flow_flags::baddata_present;
                        if reports {
                            self.data
                                .warning_header(crate::decodehalt::BAD_INSTRUCTION_HEADER);
                        }
                    }
                    Ok(1)
                }
            }
            // The C++ only catches UnimplError/BadDataError here; any other error
            // (LowlevelError, ...) propagates out of processInstruction.
            _ => Err(err),
        }
    }

    /// First / last op of the global dead list (helpers for the marker idiom).
    fn dead_head(&self) -> Option<OpId> {
        self.data.obank().dead_front()
    }
    fn dead_tail(&self) -> Option<OpId> {
        self.data.obank().dead_back()
    }

    // -----------------------------------------------------------------------
    // fall-thru walk (the addrlist stack discipline)
    // -----------------------------------------------------------------------

    /// Figure out how far we can follow fall-thru instructions from the top of the
    /// `addrlist` stack before hitting something already seen (C++
    /// `setFallthruBound`, `flow.cc:507`).
    ///
    /// Passes back the first already-seen address in `bound`; returns `false` if
    /// the top address has already been visited (it is popped).
    fn set_fallthru_bound(&mut self, bound: &mut Address) -> UnlaceResult<bool> {
        let addr = self
            .addrlist
            .last()
            .expect("set_fallthru_bound: empty addrlist")
            .clone();
        // We compute the predecessor (last <= addr) and its successor.
        let le = self.visited_last_le_owned(&addr);
        if let Some((first, size)) = le {
            if addr == first {
                // Already visited this address: make sure it starts a basic block.
                let op = self.target(&addr)?;
                self.op_mark_start_basic(op);
                self.addrlist.pop();
                return Ok(false);
            }
            if addr < &first + size as i64 {
                self.reinterpreted(&addr)?;
            }
        }
        // ++iter: the first visited key strictly greater than addr.
        let next_key = self
            .visited
            .range((
                std::ops::Bound::Excluded(addr.clone()),
                std::ops::Bound::Unbounded,
            ))
            .next()
            .map(|(k, _)| k.clone());
        match next_key {
            Some(k) => *bound = k,
            None => *bound = self.eaddr.clone(),
        }
        Ok(true)
    }

    /// Process the next sequence of instructions in fall-thru order (C++
    /// `fallthru`, `flow.cc:563`).
    fn fallthru(&mut self) -> UnlaceResult<()> {
        let mut bound = self.eaddr.clone();
        if !self.set_fallthru_bound(&mut bound)? {
            return Ok(());
        }
        let mut startbasic = true;
        loop {
            let curaddr = self.addrlist.pop().expect("fallthru: empty addrlist");
            let fallthruflag = self.process_instruction(&curaddr, &mut startbasic)?;
            if !fallthruflag {
                break;
            }
            if self.addrlist.is_empty() {
                break;
            }
            let backaddr = self
                .addrlist
                .last()
                .expect("fallthru: addrlist back")
                .clone();
            if bound <= backaddr {
                if bound == backaddr && (bound != self.eaddr || self.seen_instruction(&backaddr)) {
                    if startbasic {
                        let op = self.target(&backaddr)?;
                        self.op_mark_start_basic(op);
                    }
                    self.addrlist.pop();
                    break;
                }
                if bound == self.eaddr {
                    if backaddr <= self.eaddr {
                        // (unlace) `eaddr` is the last IN-BODY byte, so an
                        // instruction that STARTS on it is inside the range --
                        // `new_address` admits a branch to the very same address
                        // (`eaddr < to`).  Upstream can compare equal here only at
                        // the top of memory, because its `eaddr` is the space's
                        // highest address; under a declared extent it is every
                        // function's last instruction, and calling that one out of
                        // bounds dropped the closing `ret` of a CORRECTLY declared
                        // body.  Decode it — the fall-through past it is caught on
                        // the next lap, where `backaddr` really is above `eaddr`.
                        continue;
                    }
                    self.handle_out_of_bounds(&self.eaddr.clone(), &backaddr)?;
                    self.outofbounds.insert(backaddr.clone());
                    self.unprocessed.push(backaddr);
                    self.addrlist.pop();
                    return Ok(());
                }
                if !self.set_fallthru_bound(&mut bound)? {
                    return Ok(()); // Reset bound
                }
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // unprocessed-address cleanup (branch stubs)
    // -----------------------------------------------------------------------

    /// Add any remaining un-followed addresses to the `unprocessed` list (C++
    /// `findUnprocessed`, `flow.cc:852`).
    fn find_unprocessed(&mut self) -> UnlaceResult<()> {
        let addrs: Vec<Address> = self.addrlist.clone();
        for addr in addrs {
            if self.seen_instruction(&addr) {
                let op = self.target(&addr)?;
                self.op_mark_start_basic(op);
            } else {
                self.unprocessed.push(addr);
            }
        }
        Ok(())
    }

    /// Sort and deduplicate the `unprocessed` list (C++ `dedupUnprocessed`,
    /// `flow.cc:868`).
    fn dedup_unprocessed(&mut self) {
        if self.unprocessed.is_empty() {
            return;
        }
        self.unprocessed.sort();
        self.unprocessed.dedup();
    }

    /// Was `addr` deliberately excluded by a `funcboundflow` cutoff in the same
    /// address space?
    fn funcbound_clips(&self, addr: &Address) -> bool {
        let Some(space) = addr.get_space() else {
            return false;
        };
        self.funcbound_cutoffs.iter().any(|cutoff| {
            cutoff
                .get_space()
                .map(|candidate| candidate.get_index() == space.get_index())
                .unwrap_or(false)
                && cutoff.get_offset() <= addr.get_offset()
        })
    }

    /// Register a resolvable cutoff before queued paths can reach it through NOPs.
    /// Only an existing missing halt is shared; any other op at `addr` (a
    /// `funcboundflow` no-return halt, say) belongs to another edge and is replaced
    /// in `visited`, as upstream stub filling does.
    fn register_missing_halt(&mut self, addr: &Address) -> UnlaceResult<()> {
        if let Some(op) = self.visited.get(addr).and_then(|stat| {
            if stat.seqnum.get_addr().is_invalid() {
                None
            } else {
                self.data.obank().find_op(&stat.seqnum).filter(|&op| {
                    self.data
                        .obank()
                        .get(op)
                        .is_some_and(|op| op.get_halt_type() & pcodeop_flags::missing != 0)
                })
            }
        }) {
            self.op_mark_start_basic(op);
            return Ok(());
        }
        let op = self.artificial_halt(addr, pcodeop_flags::missing)?;
        self.op_mark_start_basic(op);
        self.op_mark_start_instruction(op);
        let seq = self
            .data
            .obank()
            .get(op)
            .expect("missing halt: stale op")
            .get_seq_num()
            .clone();
        self.visited.insert(
            addr.clone(),
            VisitStat {
                seqnum: seq,
                size: 1,
            },
        );
        Ok(())
    }

    /// (unlace) Plant the RETURN a dispatch reaches when its target is the
    /// caller's return address, at an address no instruction is decoded from.
    /// `false` when an instruction is already decoded there: the caller-return
    /// destination cannot be represented and must be dropped.
    fn unlace_return_stub(&mut self, addr: &Address) -> UnlaceResult<bool> {
        if let Some(stat) = self.visited.get(addr) {
            let planted = self
                .data
                .obank()
                .find_op(&stat.seqnum)
                .and_then(|op| self.data.obank().get(op))
                .is_some_and(|op| {
                    op.code() == OpCode::CPUI_RETURN
                        && op
                            .get_in(0)
                            .and_then(|v| self.data.vbank().get(v))
                            .is_some_and(|v| v.is_constant() && v.get_offset() == 0)
                        && stat.size == 1
                });
            return Ok(planted);
        }
        let op = self.data.new_op(1, addr.clone());
        let retop = self.env.resolve_typeop(OpCode::CPUI_RETURN);
        self.data.op_set_opcode(op, retop);
        let zero = self.data.new_constant(1, 0);
        self.data.op_set_input(op, zero, 0)?;
        self.op_mark_start_basic(op);
        self.op_mark_start_instruction(op);
        let seqnum = self
            .data
            .obank()
            .get(op)
            .expect("return stub")
            .get_seq_num()
            .clone();
        self.visited
            .insert(addr.clone(), VisitStat { seqnum, size: 1 });
        Ok(true)
    }

    /// Fill-in artificial HALT p-code for `unprocessed` addresses (C++
    /// `fillinBranchStubs`, `flow.cc:891`).
    fn fillin_branch_stubs(&mut self) -> UnlaceResult<()> {
        self.find_unprocessed()?;
        self.dedup_unprocessed();
        let addrs: Vec<Address> = self.unprocessed.clone();
        for addr in addrs {
            // (unlace) A caller-declared extent (`--define-function START-END`) is the
            // only thing that narrows the flow range, and a branch that leaves it
            // leaves an address the walk deliberately never decoded.  `collect_edges`
            // then asks `target` for the edge head and upstream throws "Could not
            // find op at target address", so declaring an extent that cuts any real
            // edge produced no C at all.  Register the stub as the instruction at
            // that address and the edge lands on it -- the clipped body plus the
            // `Function flows out of bounds` header the warning path already emits.
            // Restricted to a proven declared or discovered cutoff on purpose:
            // an unprocessed address before every cutoff means an op that should
            // exist does not, and resolving it to a halt would truncate a function
            // instead of reporting the defect.
            if self.outofbounds.contains(&addr) || self.funcbound_clips(&addr) {
                self.register_missing_halt(&addr)?;
            } else {
                let op = self.artificial_halt(&addr, pcodeop_flags::missing)?;
                self.op_mark_start_basic(op);
                self.op_mark_start_instruction(op);
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // block building (collectEdges / splitBasic / connectBasic)
    // -----------------------------------------------------------------------

    /// Collect edges between basic blocks as PcodeOp→PcodeOp pairs (C++
    /// `collectEdges`, `flow.cc:908`).
    ///
    /// Edges are generated for fall-thru to a block-start op or for an explicit
    /// branch.  The `mark` discipline for de-duplicating BRANCHIND table edges is
    /// transcribed (the C++ `setMark`/`clearMark` over `block_edge` tails).
    ///
    /// STUB(W4): `data.findJumpTable(op)` (the BRANCHIND case) needs the W4
    /// `JumpTable`; the W3 shell treats every BRANCHIND as having no table (the
    /// "partial flow analysis: assume no branches out" C++ path), which is exactly
    /// the C++ behavior when `findJumpTable` returns null.
    fn collect_edges(&mut self) -> UnlaceResult<()> {
        if self.data.bblocks_get_size() != 0 {
            return Err(UnlaceError::lowlevel("Basic blocks already calculated\n"));
        }
        let order: Vec<OpId> = self.data.obank().iter_dead().collect();
        for (idx, &op) in order.iter().enumerate() {
            let nextstart = match order.get(idx + 1) {
                None => true,
                Some(&next) => self
                    .data
                    .obank()
                    .get(next)
                    .expect("collect_edges: stale next")
                    .is_block_start(),
            };
            match self
                .data
                .obank()
                .get(op)
                .expect("collect_edges: stale op")
                .code()
            {
                OpCode::CPUI_BRANCH => {
                    let targ = self.branch_target(op)?;
                    self.block_edge1.push(op);
                    self.block_edge2.push(targ);
                }
                OpCode::CPUI_BRANCHIND => {
                    //   no JumpTable -> assume no out-branches (partial flow).
                    if let Some(jt_idx) = self.data.find_jump_table_index(op) {
                        let num = self.data.get_jump_table(jt_idx as int4).num_entries();
                        // (unlace, angr `test_decompiling_optimized_memcpy`,
                        // `option unrolledguard`) Inside a jump-table-recovery
                        // partial clone, a case target may belong to an
                        // already-recovered SIBLING table whose case body was
                        // never decoded into this partial's `visited` (it is
                        // decoded into the parent flow only after the recovery
                        // pass returns).  Upstream never reaches this because it
                        // builds one shared partial and runs collectEdges once
                        // while sibling tables are still empty; unlace rebuilds a
                        // fresh partial per table, re-cloning recovered siblings.
                        // When the gate is on, skip an unresolvable case-target
                        // edge instead of throwing -- the same "assume no branches
                        // out" shape the `findJumpTable==0` partial path uses.
                        let tolerate_missing = self
                            .data
                            .get_arch()
                            .unlace_options
                            .get::<crate::flow::UnrolledGuard>()
                            .0
                            && (self.data.flags()
                                & crate::funcdata::funcdata_flags::jumptablerecovery_on)
                                != 0;
                        // Edge per recovered case target, deduped by the C++
                        // `setMark`/`clearMark` discipline over the target ops.
                        let edge_start = self.block_edge1.len();
                        let mut skipped = 0u32;
                        for i in 0..num {
                            let addr = self
                                .data
                                .get_jump_table(jt_idx as int4)
                                .get_address_by_index(i);
                            let targ = if tolerate_missing {
                                match self.target(&addr) {
                                    Ok(t) => t,
                                    Err(_) => {
                                        // (unlace) Sibling table body not decoded in
                                        // this partial -- skip the edge.
                                        skipped += 1;
                                        continue;
                                    }
                                }
                            } else {
                                self.target(&addr)?
                            };
                            if self
                                .data
                                .obank()
                                .get(targ)
                                .expect("collect_edges: targ")
                                .is_mark()
                            {
                                continue; // Already a link between these blocks
                            }
                            self.data.obank_mut().get_mut(targ).unwrap().set_mark();
                            self.block_edge1.push(op);
                            self.block_edge2.push(targ);
                        }
                        // Clean up our marks (C++ walks back over the edges just
                        // pushed for this op).
                        for k in edge_start..self.block_edge2.len() {
                            let targ = self.block_edge2[k];
                            self.data.obank_mut().get_mut(targ).unwrap().clear_mark();
                        }
                        if skipped != 0 {
                            // (unlace, `option unrolledguard`) Log the recovery
                            // (standing requirement: "log when it recovers the
                            // table").  Only reached with the gate on, so it never
                            // pollutes the default datatest run.
                            let oaddr = self
                                .data
                                .obank()
                                .get(op)
                                .map(|o| o.get_addr().get_offset())
                                .unwrap_or(0);
                            eprintln!(
                                "[unlace unrolledguard] interleaved jump table at 0x{:x}: \
                                 skipped {} undecoded sibling-table case-target edge(s) in \
                                 the partial-flow rebuild (table recovers instead of \
                                 truncating to a computed call)",
                                oaddr, skipped,
                            );
                        }
                    }
                }
                OpCode::CPUI_RETURN => {}
                OpCode::CPUI_CBRANCH => {
                    // fallthru edge then branch-target edge.
                    if let Some(targ) = self.fallthru_op(op) {
                        self.block_edge1.push(op);
                        self.block_edge2.push(targ);
                    } else {
                        // The C++ pushes whatever fallthruOp returns (it asserts
                        // non-null for a CBRANCH that can fall thru); a missing
                        // fallthru is a malformed graph — surface it.
                        return Err(UnlaceError::lowlevel(
                            "collectEdges: CBRANCH has no fall-thru op",
                        ));
                    }
                    let targ = self.branch_target(op)?;
                    self.block_edge1.push(op);
                    self.block_edge2.push(targ);
                }
                _ => {
                    if nextstart {
                        // Put in fallthru edge if new basic block.
                        if let Some(targ) = self.fallthru_op(op) {
                            self.block_edge1.push(op);
                            self.block_edge2.push(targ);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Split raw p-code ops up into basic blocks (C++ `splitBasic`, `flow.cc:985`).
    ///
    /// PcodeOps are moved out of the dead list into their assigned
    /// `PcodeBlockBasic` (created at each `startbasic`-marked op), and the
    /// instruction address ranges are recorded.
    fn split_basic(&mut self) -> UnlaceResult<()> {
        let order: Vec<OpId> = self.data.obank().iter_dead().collect();
        let mut it = order.into_iter();
        let first = match it.next() {
            Some(o) => o,
            None => return Ok(()),
        };
        if !self
            .data
            .obank()
            .get(first)
            .expect("split_basic: stale first")
            .is_block_start()
        {
            return Err(UnlaceError::lowlevel("First op not marked as entry point"));
        }
        let root = self.bblocks_root();
        let mut cur = self.data.bblocks_mut().new_block_basic(root);
        self.data.op_insert(first, cur, None); // insert at end of cur
        self.data.bblocks_mut().set_start_block(root, cur);
        let mut start = self
            .data
            .obank()
            .get(first)
            .expect("split_basic")
            .get_addr()
            .clone();
        let mut stop = start.clone();
        for op in it {
            if self
                .data
                .obank()
                .get(op)
                .expect("split_basic: stale op")
                .is_block_start()
            {
                self.data.set_basic_block_range(cur, &start, &stop);
                cur = self.data.bblocks_mut().new_block_basic(root); // next block
                start = self
                    .data
                    .obank()
                    .get(op)
                    .expect("split_basic")
                    .get_seq_num()
                    .get_addr()
                    .clone();
                stop = start.clone();
            } else {
                let next_addr = self
                    .data
                    .obank()
                    .get(op)
                    .expect("split_basic")
                    .get_addr()
                    .clone();
                if stop < next_addr {
                    stop = next_addr;
                }
            }
            self.data.op_insert(op, cur, None);
        }
        self.data.set_basic_block_range(cur, &start, &stop);
        Ok(())
    }

    /// Generate edges between basic blocks (C++ `connectBasic`, `flow.cc:1023`).
    fn connect_basic(&mut self) {
        let n = self.block_edge1.len();
        for i in 0..n {
            let op = self.block_edge1[i];
            let targ_op = self.block_edge2[i];
            let bs = self
                .data
                .obank()
                .get(op)
                .expect("connect_basic: stale op")
                .get_parent()
                .expect("connect_basic: op has no parent");
            let targ_bs = self
                .data
                .obank()
                .get(targ_op)
                .expect("connect_basic: stale targ")
                .get_parent()
                .expect("connect_basic: targ has no parent");
            self.data.bblocks_mut().add_edge(bs, targ_bs);
        }
    }

    /// The root graph node of `bblocks`.
    fn bblocks_root(&self) -> BlockId {
        self.data
            .bblocks_ref()
            .root
            .expect("FlowInfo: bblocks root not constructed")
    }

    // -----------------------------------------------------------------------
    // top-level driving (generateOps / generateBlocks)
    // -----------------------------------------------------------------------

    /// Generate raw control-flow from the function's base address (C++
    /// `generateOps`, `flow.cc:789`).
    ///
    /// The fall-thru-recovery loop runs fully; the jump-table recovery loop
    /// (`recoverJumpTables` + `newAddress` re-fill) is driven via
    /// [`generate_ops_with_jumptables`](Self::generate_ops_with_jumptables) when a
    /// jump-table pipeline runner is available (the `build_and_follow_flow`
    /// caller, which owns `&mut Architecture` for the "jumptable" action set).
    /// `injectPcode`/`checkContainedCall`/`checkMultistageJumptables` remain
    /// `// STUB(W4)`.
    pub fn generate_ops(&mut self) -> UnlaceResult<()> {
        self.clear_properties();
        self.addrlist.push(self.data.get_address().clone());
        while !self.addrlist.is_empty() {
            // Recovering as much as possible except jumptables.
            self.fallthru()?;
        }
        if self.has_inject() {
            self.inject_pcode()?;
        }
        // The jump-table recovery loop is driven from
        // `generate_ops_with_jumptables` (needs the action-pipeline runner).  Any
        // BRANCHIND left in `tablelist` is handled there; without a runner the
        // BRANCHIND has no out-branches (faithful partial flow), matching the C++
        // `findJumpTable==0` path in `collectEdges`.
        Ok(())
    }

    /// Drive the jump-table recovery loop after the fall-thru phase (C++
    /// `generateOps`'s `do { while(!tablelist.empty()) recoverJumpTables ... }`
    /// loop, `flow.cc:799-823`).
    ///
    /// `run_pipeline` runs the "jumptable" action set on a partial Funcdata (the
    /// caller binds it to the real [`Architecture`]'s action root).  For each
    /// recovered table, `newAddress` re-fills as much flow as possible.
    ///
    /// STUB(W4): `checkContainedCall` (the PIC outer loop) needs FuncCallSpecs;
    /// `checkMultistageJumptables` re-queues a table a multistage hint marks.
    ///
    /// The outer `do/while` drains `injectlist` on every round (`flow.cc:819`), so a
    /// registered `<callotherfixup>` is applied to table-discovered flow exactly as it
    /// is to fall-thru flow; a round that injects may itself queue new indirect
    /// branches, hence the loop.
    pub fn generate_ops_with_jumptables(
        &mut self,
        run_pipeline: &mut JtPipelineFn<'_>,
    ) -> UnlaceResult<()> {
        self.generate_ops()?;
        let reentry = self
            .data
            .get_arch()
            .unlace_options
            .get::<crate::constselectjump::ConstSelectMode>()
            .admits_reentry();
        let mut provisional = std::collections::BTreeSet::new();
        let mut followed = std::collections::HashSet::new();
        let mut stages = 0usize;
        let mut pending_retry = std::collections::BTreeSet::new();
        let mut exhausted = std::collections::BTreeSet::new();
        loop {
            while !self.tablelist.is_empty() {
                let new_tables = self.recover_jump_tables(run_pipeline)?;
                self.tablelist.clear();
                let mark = self.data.obank().get_uniq_id();
                let mut new_edges = Vec::new();
                for jt_idx in new_tables {
                    let indop = match self.data.get_jump_table(jt_idx as int4).get_indirect_op() {
                        Some(op) => op,
                        None => continue,
                    };
                    if let Some(stub) = self
                        .data
                        .get_jump_table(jt_idx as int4)
                        .unlace_return_default()
                        .cloned()
                        && !self.unlace_return_stub(&stub)?
                    {
                        self.data
                            .get_jump_table_mut(jt_idx as int4)
                            .unlace_drop_return_default();
                        let address = self
                            .data
                            .obank()
                            .get(indop)
                            .expect("dispatch op")
                            .get_addr()
                            .clone();
                        self.data.warning(
                            "Indirect jump caller return overlaps decoded code",
                            &address,
                        );
                    }
                    let num = self.data.get_jump_table(jt_idx as int4).num_entries();
                    for i in 0..num {
                        let addr = self
                            .data
                            .get_jump_table(jt_idx as int4)
                            .get_address_by_index(i);
                        if !self
                            .data
                            .get_jump_table(jt_idx as int4)
                            .unlace_is_reentered()
                            || followed.insert((
                                indop,
                                addr.get_space().map(|s| s.get_index()),
                                addr.get_offset(),
                            ))
                        {
                            if reentry
                                && self.seen_instruction(&addr)
                                && self
                                    .data
                                    .get_jump_table(jt_idx as int4)
                                    .unlace_return_default()
                                    != Some(&addr)
                                && let Ok(to) = self.target(&addr)
                            {
                                new_edges.push((indop, to));
                            }
                            self.new_address(indop, &addr)?;
                        }
                    }
                    while !self.addrlist.is_empty() {
                        self.fallthru()?;
                    }
                    if reentry
                        && num == 1
                        && !self.data.get_jump_table(jt_idx as int4).is_override()
                        && !self.outofbounds.contains(
                            &self
                                .data
                                .get_jump_table(jt_idx as int4)
                                .get_address_by_index(0),
                        )
                    {
                        provisional.insert(indop);
                    }
                }
                if reentry {
                    new_edges.extend(crate::indirectreturn::reentry_edges(
                        &self.data,
                        mark,
                        |to| self.target(to).ok(),
                        |op| self.fallthru_op(op),
                    ));
                }
                let dispatches: std::collections::BTreeSet<OpId> = provisional
                    .iter()
                    .copied()
                    .filter(|&op| {
                        self.data
                            .obank()
                            .get(op)
                            .is_some_and(|o| o.code() == OpCode::CPUI_BRANCHIND)
                            && self.data.find_jump_table_index(op).is_some()
                    })
                    .collect();
                let relevant = if new_edges.is_empty() || dispatches.is_empty() {
                    Default::default()
                } else {
                    crate::indirectreturn::reaching_edges(
                        &self.data,
                        &dispatches,
                        &new_edges,
                        |to| self.target(to).ok(),
                        |op| self.fallthru_op(op),
                    )
                };
                for (op, edges) in relevant {
                    let Some(idx) = self.data.find_jump_table_index(op) else {
                        continue;
                    };
                    let address = self.data.obank().get(op).unwrap().get_addr().clone();
                    let mut exact = true;
                    let mut added = false;
                    for (from, to) in edges {
                        if self.data.obank().get(to).unwrap().get_addr() != &address {
                            exact = false;
                            continue;
                        }
                        let value =
                            crate::returnbranch::target_on_edge(&self.data, from, op, |index| {
                                self.env.is_isa_mode_switch(index)
                            });
                        let result = value.and_then(|value| {
                            let target = Address::new(address.get_space()?.clone(), value);
                            if self.outofbounds.contains(&target)
                                || self
                                    .data
                                    .get_arch()
                                    .get_load_image_value(&target, 1)
                                    .is_err()
                            {
                                return None;
                            }
                            let limit = self.data.get_arch().max_jumptable_size as usize;
                            self.data
                                .get_jump_table_mut(idx as int4)
                                .unlace_extend_flow_target(target, limit)
                        });
                        match result {
                            Some(new) => added |= new,
                            None => exact = false,
                        }
                    }
                    if !exact {
                        pending_retry.insert(op);
                    }
                    if added {
                        self.tablelist.push(op);
                    }
                }
                if self.tablelist.is_empty() {
                    for op in std::mem::take(&mut pending_retry) {
                        let Some(idx) = self.data.find_jump_table_index(op) else {
                            continue;
                        };
                        if stages < UNLACE_MAX_REENTRY_STAGES {
                            stages += 1;
                            self.data
                                .get_jump_table_mut(idx as int4)
                                .unlace_retry_flow();
                            self.tablelist.push(op);
                        } else if exhausted.insert(op) {
                            let address = self.data.obank().get(op).unwrap().get_addr().clone();
                            self.data.warning(
                                "Re-entered indirect jump may have more targets",
                                &address,
                            );
                        }
                    }
                }
            }
            // STUB(W4): checkContainedCall (PIC constructions) is not ported.
            self.check_multistage_jumptables()?;
            if self.has_inject() {
                self.inject_pcode()?;
            }
            if self.tablelist.is_empty() {
                break;
            }
        }
        Ok(())
    }

    /// Queue each jump-table that a multistage hint asks to recover again,
    /// now that flow has filled in more of the function (C++
    /// `FlowInfo::checkMultistageJumptables`, `flow.cc:1393`).
    fn check_multistage_jumptables(&mut self) -> UnlaceResult<()> {
        for i in 0..self.data.num_jump_tables() {
            let mut jt = std::mem::replace(
                self.data.get_jump_table_mut(i),
                crate::jumptable::JumpTable::new(Address::default()),
            );
            let res = jt.check_for_multistage(&self.data);
            let indop = jt.get_indirect_op();
            *self.data.get_jump_table_mut(i) = jt;
            if res? && let Some(op) = indop {
                self.tablelist.push(op);
            }
        }
        Ok(())
    }

    /// Generate basic blocks from the raw control-flow (C++ `generateBlocks`,
    /// `flow.cc:826`).
    ///
    /// STUB(W4): `removeUnreachableBlocks` is the W4 structuring sweep; the new
    /// entry-block insertion when the start block has incoming edges, and the
    /// fillin/collect/split/connect pipeline, are faithful.
    pub fn generate_blocks(&mut self) -> UnlaceResult<()> {
        self.fillin_branch_stubs()?;
        self.collect_edges()?;
        self.split_basic()?; // Split ops up into basic blocks
        self.connect_basic(); // Generate edges between basic blocks
        if self.data.bblocks_get_size() != 0 {
            let startblock = self.data.bblocks_get_block(0);
            if self.data.bblocks_ref().block(startblock).size_in() != 0 {
                let root = self.bblocks_root();
                let newfront = self.data.bblocks_mut().new_block_basic(root);
                self.data.bblocks_mut().add_edge(newfront, startblock);
                self.data.bblocks_mut().set_start_block(root, newfront);
                let entry = self.data.get_address().clone();
                self.data.set_basic_block_range(newfront, &entry, &entry);
            }
        }
        if self.has_possible_unreachable() {
            // data.removeUnreachableBlocks(false, true);  -- STUB(W4): structuring.
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // W4 subsystem skeletons (FuncCallSpecs / JumpTable / injection)
    //
    // Each is a faithful skeleton: it carries the W3-portable bookkeeping and
    // returns a precise stub error / no-op at the W4 boundary.  Recorded as
    // losses.  The exact C++ bodies live in flow.cc and are reproduced in the
    // method docs so the W4 wave can fill them in against this surface.
    // -----------------------------------------------------------------------

    /// Set up the FuncCallSpecs for a new CALL site (C++ `setupCallSpecs`,
    /// `flow.cc:698`).  Returns `true` if the sub-function never returns.
    ///
    /// Builds a [`FuncCallSpecs`](crate::fspec::FuncCallSpecs) bound to the CALL op
    /// and its resolved entry address, pushes it onto the function's `qlst`,
    /// replaces the call op's in0 with an \e fspec annotation Varnode (so the
    /// printer recovers the callee name and the body machinery treats the rest of
    /// the inputs as parameters), and resolves the callee symbol via
    /// [`queryCall`](Self::query_call).
    ///
    /// STUB(W4): `Override::applyPrototype` and the no-return /
    /// `checkForFlowModification` flow-modification family are W4; the proto query
    /// returns only the callee name (the full proto copy lands at
    /// `ActionDefaultParams` time, exactly as the C++ `queryCall` postpone notes).
    fn setup_call_specs(&mut self, op: OpId) -> UnlaceResult<bool> {
        // C++ FuncCallSpecs(op) reads the entry address off op->getIn(0) for a
        // direct CALL (fspec.cc:4938-4945).
        let mut entry = self
            .data
            .obank()
            .get(op)
            .and_then(|o| o.get_in(0))
            .and_then(|vn| self.data.vbank().get(vn))
            .map(|v| v.get_addr().clone())
            .unwrap_or_default();
        // op->getIn(0) was already converted to an fspec pointer.  This happens
        // when we are cloning an op for inlining (inlineClone -> xrefInlinedBranch
        // -> setupCallSpecs): the cloned CALL still carries the *callee's* fspec
        // annotation in slot 0, not a raw code-ref.  C++ recovers the original
        // entry via `getFspecFromConst(entryaddress)->entryaddress`; here the fspec
        // offset is a process-unique handle into the side table, so unwrap it the
        // same way (fspec.cc:4940-4945).
        if entry
            .get_space()
            .map(|sp| sp.get_type() == unlace_base::space::spacetype::IPTR_FSPEC)
            .unwrap_or(false)
            && let Some(info) = unlace_base::space::fspec_lookup(entry.get_offset())
        {
            entry = info.entry;
        }
        // (unlace `objcresolve`) A send whose method a first decompile resolved
        // goes to the IMP.
        if let Some(target) = self
            .data
            .obank()
            .get(op)
            .map(|o| o.get_addr().clone())
            .and_then(|at| self.env.query_call_retarget(&at))
        {
            entry = target;
        }
        let numeric = self
            .data
            .obank()
            .get(op)
            .and_then(|o| o.get_in(0))
            .and_then(|vn| self.data.vbank().get(vn))
            .is_some_and(|v| v.is_synthetic_literal());
        if numeric {
            let target = self
                .data
                .new_constant(entry.get_addr_size(), entry.get_offset());
            self.data.op_set_input(op, target, 0)?;
            self.data.op_set_opcode_code(op, OpCode::CPUI_CALLIND);
            return self.setup_callind_specs(op);
        }
        self.build_call_specs(op, entry.clone(), false)?;
        crate::antidebug::warn_probe(&mut self.data, op);
        self.qlst_count += 1;
        // While weaving a call-fixup body, a nested direct CALL to the SAME
        // fixup entry must NOT re-inject (cycle break; C++ cancelInjectId).
        if self.injecting_entry.as_ref() == Some(&entry)
            && let Some(idx) = self.data.get_call_specs_index(op)
        {
            self.data
                .get_call_specs_mut(idx)
                .proto_mut()
                .cancel_inject_id();
        }
        self.check_for_flow_modification(op, &entry)
    }

    /// Examine and apply the call site's prototype/control-flow modifications
    /// (C++ `FlowInfo::checkForFlowModification`, `flow.cc:654`).
    ///
    /// If the call spec is marked \e inline, the CALL op is queued on `injectlist`
    /// (so `injectPcode` clones the callee body at the site).  If it is \e
    /// noreturn, an artificial halt (`PcodeOp::noreturn`) is planted in the dead
    /// list immediately after the call op — the per-instruction processor backs up
    /// one op and picks up the halt instead of following flow off the end — and (if
    /// not inline) a `"Subroutine does not return"` warning is buffered.  Returns
    /// `true` when the call never returns (the caller backs up one op).
    ///
    /// `op` is the CALL/CALLIND op and `entry` its resolved direct entry address
    /// (invalid for an indirect call); the inline/noreturn flow effects were
    /// already copied onto the fspec by [`build_call_specs`].
    fn check_for_flow_modification(&mut self, op: OpId, entry: &Address) -> UnlaceResult<bool> {
        // The flow effects live on the just-built fspec; recover its flags.
        let (is_inline, is_no_return) = match self.data.get_call_specs_index(op) {
            Some(idx) => {
                let fc = self.data.get_call_specs(idx);
                (fc.proto().is_inline(), fc.proto().is_no_return())
            }
            None => (false, false),
        };
        if is_inline {
            self.injectlist.push(op);
        }
        // The noreturn flag is also reported straight from the symbol table for
        // envs that carry it only there (the W4-era `query_call_no_return` hook).
        let mut no_return = is_no_return
            || (!entry.is_invalid()
                && (self.env.query_call_no_return(entry) || self.call_site_no_return(op, entry)))
            || self
                .data
                .obank()
                .get(op)
                .is_some_and(|o| self.data.get_override().is_no_return_call(o.get_addr()));
        if !no_return && self.trap_follows_call(op) {
            if !entry.is_invalid()
                && let Some(idx) = self.data.get_call_specs_index(op)
            {
                self.data
                    .get_call_specs_mut(idx)
                    .proto_mut()
                    .set_no_return(true);
            }
            no_return = true;
        }
        if no_return {
            let addr = self
                .data
                .obank()
                .get(op)
                .expect("checkForFlowModification: stale call op")
                .get_addr()
                .clone();
            let haltop = self.artificial_halt(&addr, pcodeop_flags::noreturn)?;
            let anchor = self.unwind_edge_end(op);
            self.data.op_dead_insert_after(haltop, anchor);
            if !is_inline {
                let text = if self.data.ppc32_pic_calls().contains_key(&addr.get_offset()) {
                    crate::ppc32piccalls::WARNING
                } else {
                    "Subroutine does not return"
                };
                self.data.warning(text, &addr);
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// (unlace `trapaftercall`) Is `op`'s instruction a machine `call` followed by
    /// the `ud2` clang emits after a no-return call (trap-unreachable, the
    /// Darwin and rustc default)? Execution never reaches it after a call that
    /// returns. A tail `jmp` the flow turned into a call is not evidence, and
    /// neither is `int3`: anti-debug code returns into an `int3` pad on purpose.
    /// A `CALLIND` gets the halt but not the no-return mark on its call spec:
    /// `ActionDeindirect` would see the mark disagree with the resolved
    /// callee's prototype and restart the function.
    fn trap_follows_call(&self, op: OpId) -> bool {
        if !self
            .data
            .get_arch()
            .unlace_options
            .get::<crate::coreoptions::TrapAfterCall>()
            .0
        {
            return false;
        }
        let Some(addr) = self.data.obank().get(op).map(|o| o.get_addr().clone()) else {
            return false;
        };
        let Some(size) = self.visited.get(&addr).map(|v| v.size) else {
            return false;
        };
        let next = &addr + i64::from(size);
        let byte =
            |at: &Address, k: i64| self.data.get_arch().get_load_image_value(&(at + k), 1).ok();
        let mut first = 0;
        while matches!(
            byte(&addr, first),
            Some(0x40..=0x4f | 0x66 | 0x2e | 0x3e | 0xf2)
        ) && first < 4
        {
            first += 1;
        }
        let is_call = match byte(&addr, first) {
            Some(0xe8) => true,
            Some(0xff) => byte(&addr, first + 1).is_some_and(|m| (m >> 3) & 7 == 2),
            _ => false,
        };
        is_call
            && byte(&next, 0) == Some(0x0f)
            && byte(&next, 1) == Some(0x0b)
            && !self.env.kernel_bug_trap_at(next.get_offset())
    }

    /// [`FlowEnvironment::query_call_no_return_at`] for the decoded instruction
    /// holding the call `op`.
    fn call_site_no_return(&self, op: OpId, entry: &Address) -> bool {
        let Some(call) = self.data.obank().get(op).map(|o| o.get_addr().clone()) else {
            return false;
        };
        let Some(stat) = self.visited.get(&call) else {
            return false;
        };
        let fallthrough = &call + i64::from(stat.size);
        self.env.query_call_no_return_at(entry, &call, &fallthrough)
    }

    /// Set up the FuncCallSpecs for a new CALLIND site (C++ `setupCallindSpecs`,
    /// `flow.cc:722`).  Returns `true` if the sub-function never returns.
    ///
    /// An indirect call leaves the entry address invalid (no direct callee); the
    /// fspec annotation is NOT installed (the C++ only swaps in the fspec input
    /// when an override turns the indirect call into a direct one).  The call op's
    /// in0 stays the indirect target Varnode, which the printer renders as the
    /// `(*funcptr)(...)` callee.
    /// The op a no-return halt planted after the call `op` must follow: the
    /// CBRANCH of its `itaniumeh` unwind edge when it has one, else `op` itself.
    fn unwind_edge_end(&self, op: OpId) -> OpId {
        let Some(test) = self.dead_next(op) else {
            return op;
        };
        let is_edge = self.data.obank().get(test).is_some_and(|o| {
            o.code() == OpCode::CPUI_CALLOTHER
                && o.get_in(0)
                    .and_then(|v| self.data.vbank().get(v))
                    .is_some_and(|v| {
                        v.is_constant()
                            && v.get_offset() == crate::userop::BUILTIN_EH_UNWINDING as u64
                    })
        });
        match self.dead_next(test) {
            Some(branch) if is_edge => branch,
            _ => op,
        }
    }

    fn setup_callind_specs(&mut self, op: OpId) -> UnlaceResult<bool> {
        // C++ `data.getOverride().applyIndirect(data,*res)` (flow.cc:729): an
        // indirect-call destination override (planted by `FuncCallSpecs::deindirect`
        // on the previous decompilation pass) redirects this CALLIND to a known
        // direct target.  Look it up by the op's address.
        let op_addr = self
            .data
            .obank()
            .get(op)
            .map(|o| o.get_addr().clone())
            .unwrap_or_default();
        let mut direct = self
            .data
            .get_override()
            .find_indirect_override(&op_addr)
            .cloned();
        let carrier = direct
            .as_ref()
            .filter(|_| self.data.get_arch().vtable_types)
            .and_then(|_| self.jump_target_carrier(op));
        if direct.is_none() {
            direct = self.env.msvc_import_slot(&self.data, op);
        }
        if direct.is_none() {
            direct = self.env.relro_noreturn_call(&self.data, op);
        }
        if direct.is_none() {
            let (vcall, note) = self.env.vcall_resolution(&op_addr);
            direct = vcall;
            if let Some(note) = note {
                self.data.warning(&note, &op_addr);
            }
        }

        // C++ flow.cc:730-731: `if (fc != 0 && fc->getEntryAddress() ==
        // res->getEntryAddress()) res->setAddress(Address());` — while weaving a
        // call-fixup body, cancel an indirect override that would redirect this
        // CALLIND back to the SAME fixup entry (cycle break).
        if direct.is_some() && direct.as_ref() == self.injecting_entry.as_ref() {
            direct = None;
        }

        if direct.is_none() {
            crate::antidebug::warn_indirect_probe(&mut self.data, op);
        }
        if let Some(entry) = direct {
            // res->getEntryAddress() is now valid -> change the indirect pcode call
            // into a normal pcode call and run the full direct call-spec build
            // (queryCall name + callee-proto copy + fspec annotation + CPUI_CALL),
            // exactly as flow.cc:735-739 does after `applyIndirect`/`applyPrototype`.
            self.data.op_set_opcode_code(op, OpCode::CPUI_CALL);
            self.build_call_specs(op, entry.clone(), false)?;
            crate::antidebug::warn_probe(&mut self.data, op);
            if let (Some(storage), Some(idx)) = (carrier, self.data.get_call_specs_index(op)) {
                self.data
                    .get_call_specs_mut(idx)
                    .set_jump_target_storage(storage);
            }
            self.qlst_count += 1;
            return self.check_for_flow_modification(op, &entry);
        }

        if let Some(reg) = self.env.guard_dispatch_target(&self.data, op) {
            let addr = Address::new(
                reg.space.expect("guarddispatch: register without a space"),
                reg.offset,
            );
            let target = self.data.new_varnode(reg.size as int4, &addr, None);
            self.data.op_set_input(op, target, 0)?;
        }
        self.build_call_specs(op, Address::default(), true)?;
        self.qlst_count += 1;
        // (unlace `fastfailnoreturn`) A Windows `int 0x29` lifts to `intloc =
        // swi(0x29); call [intloc]` — a call with no matching push, which the
        // cspec's `extrapop` then hands 8 bytes back for.  `__fastfail` never
        // returns, so mark the spec and plant the halt here; downstream that is
        // indistinguishable from a named no-return callee.  The warning the
        // no-return path buffers is deliberately not emitted: the divergence is
        // definitional, not a surprise, and a function can hold a dozen sites.
        if self.env.is_fastfail_callind(&self.data, op) {
            if let Some(idx) = self.data.get_call_specs_index(op) {
                self.data
                    .get_call_specs_mut(idx)
                    .proto_mut()
                    .set_no_return(true);
            }
            let addr = self
                .data
                .obank()
                .get(op)
                .expect("fastfailnoreturn: stale call op")
                .get_addr()
                .clone();
            let haltop = self.artificial_halt(&addr, pcodeop_flags::noreturn)?;
            self.data.op_dead_insert_after(haltop, op);
            return Ok(true);
        }
        // (unlace #1288) An interrupt that ends an MS-DOS program is a no-return
        // call. The warning is kept: which service an `INT 21h` asks for is in
        // AH, which the C does not show.
        if self.env.is_dos_exit_callind(&self.data, op) {
            if let Some(idx) = self.data.get_call_specs_index(op) {
                self.data
                    .get_call_specs_mut(idx)
                    .proto_mut()
                    .set_no_return(true);
            }
            return self.check_for_flow_modification(op, &Address::default());
        }
        // (unlace `int3pad`) The same lowering over vector 3 is a decoded `int3`:
        // control ran into a breakpoint byte, which the printer otherwise renders
        // as an ordinary call through a pointer.  Name it, and under `int3pad
        // halt` end the flow there as well.
        if let Some(site) = self.env.int3_pad_site(&self.data, op) {
            let addr = self
                .data
                .obank()
                .get(op)
                .expect("int3pad: stale call op")
                .get_addr()
                .clone();
            self.data
                .warning(&crate::int3pad::warning_text(site.run), &addr);
            if site.halt {
                if let Some(idx) = self.data.get_call_specs_index(op) {
                    self.data
                        .get_call_specs_mut(idx)
                        .proto_mut()
                        .set_no_return(true);
                }
                let haltop = self.artificial_halt(&addr, pcodeop_flags::noreturn)?;
                self.data.op_dead_insert_after(haltop, op);
                return Ok(true);
            }
        }
        // C++ `return checkForFlowModification(*res)` (flow.cc:740).  An indirect
        // call has an invalid entry, so the inline/noreturn flow effects are only
        // present if an override turned it direct (handled above).
        self.check_for_flow_modification(op, &Address::default())
    }

    /// Shared body of [`setup_call_specs`]/[`setup_callind_specs`]: create the
    /// `FuncCallSpecs`, push it onto `qlst`, and (for a direct CALL) install the
    /// \e fspec annotation in0 + register the printed name.
    fn build_call_specs(&mut self, op: OpId, entry: Address, indirect: bool) -> UnlaceResult<()> {
        use crate::fspec::FuncCallSpecs;
        if crate::ppc32piccalls::bind(&mut self.data, op, &entry, indirect)? {
            return Ok(());
        }
        let callee = (!indirect && !entry.is_invalid())
            .then(|| self.env.query_call_definition(&entry))
            .flatten()
            .unwrap_or_else(|| entry.clone());
        let mut fc = FuncCallSpecs::new(op, callee.clone());
        if callee != entry {
            fc.set_plt_stub(entry.clone());
        }
        if !indirect && !callee.is_invalid() {
            fc.set_callee_reg_model(self.env.query_call_register_model(&callee));
            fc.set_callee_arg_registers(self.env.query_call_arg_registers(&callee));
            fc.set_callee_purge(self.env.query_call_extra_pop(&callee));
            fc.set_callee_returns(self.env.query_call_returns(&callee));
            let call_at = self.data.obank().get(op).map(|o| o.get_addr().clone());
            if let Some(call_at) = call_at {
                let args = self.env.query_call_stack_arg_bytes(&callee, &call_at);
                fc.set_callee_stack_arg_bytes(args);
                if args.is_none() {
                    fc.set_callee_stack_window(self.env.query_call_stack_window(&callee, &call_at));
                    fc.set_callee_return_pop(self.env.query_call_return_pop(&callee));
                }
            }
            fc.set_callee_moves_stack(self.env.query_call_moves_stack(&callee));
        }
        if indirect && let Some(call_at) = self.data.obank().get(op).map(|o| o.get_addr().clone()) {
            fc.set_callind_cleanup(self.env.query_callind_cleanup(&call_at));
        }
        // C++ `data.getOverride().applyPrototype(data, *res)` (flow.cc:706 direct /
        // flow.cc:732 indirect, BEFORE `queryCall`): an `override prototype <addr>
        // <decl>` keyed by the call op's address copies its parsed prototype onto
        // this call spec (`fspecs.copy(*proto)`).  Applies to BOTH direct and
        // indirect calls.  Runs BEFORE the inject-id query so the queryCall-equiv
        // `copyFlowEffects` (inline/inject id, below) is NOT clobbered by the copy —
        // matching the C++ `applyPrototype` → `queryCall` order, which is what lets
        // an injected CALLIND carry BOTH the override args and the fixup injection.
        {
            let op_addr = self
                .data
                .obank()
                .get(op)
                .map(|o| o.get_addr().clone())
                .unwrap_or_default();
            if self
                .data
                .get_override()
                .find_proto_override(&op_addr)
                .is_none()
                && let Some(pieces) = self.env.call_site_prototype(&op_addr)
            {
                let parked = Box::new(crate::overrides::PiecesProtoOverride { pieces });
                self.data
                    .get_override_mut()
                    .insert_proto_override(op_addr.clone(), parked);
            }
            let ov = self.data.get_override().find_proto_override(&op_addr);
            if let Some(proto) = ov.and_then(|ov| ov.prototype()) {
                fc.proto_mut().copy(proto);
            } else {
                if let Some(pieces) = ov
                    .and_then(|ov| ov.pieces())
                    .cloned()
                    .or_else(|| self.env.query_call_site_pieces(&op_addr))
                    && let Some(proto) = self.env.build_override_proto(&pieces)?
                {
                    fc.proto_mut().copy(&proto);
                    if self.data.get_override().is_format_call(&op_addr) {
                        fc.set_format_arity(Some(pieces.intypes.len() as int4));
                    }
                }
            }
        }
        // queryCall: resolve the direct callee symbol's name (W4 proto copy
        // postponed to ActionDefaultParams).
        if !indirect && !entry.is_invalid() {
            if let Some(name) = self
                .env
                .query_call(&entry)
                .or_else(|| self.env.query_call_label(&entry))
            {
                let _ = fc.set_funcdata(callee.clone(), &name);
            }
            // C++ queryCall: fspecs.copyFlowEffects(otherfunc->getFuncProto()) —
            // copies the IS_INLINE / NO_RETURN flow effects from the callee proto.
            // Carry the inline flag and inject id so `checkForFlowModification`
            // (`fspecs.isInline()`) pushes the op to `injectlist` and `injectPcode`
            // can route to inject- vs inline-subfunction.  `option inline <name>`
            // (no inject id) sets is_inline only; `IfcFixupApply` sets the inject
            // id (which also implies inline, fspec.cc `setInjectId`).
            let inject_id = self.env.query_call_inject_id(&entry);
            let mut is_inline_call = false;
            if inject_id >= 0 {
                fc.proto_mut().set_inject_id(inject_id);
                is_inline_call = true;
            } else if self.env.query_call_inline(&entry) {
                fc.proto_mut().set_inline(true);
                is_inline_call = true;
            }
            // C++ `ActionDefaultParams::apply` (coreaction.cc:2379-2391) performs
            // the full callee-proto copy (only when `fc` has no model).
            // RELOCATION STUB(W4 callee-Funcdata copy): the C++ does this copy at
            // ActionDefaultParams time; flow.cc:683-686 deliberately POSTPONES the
            // full copy from queryCall to ActionDefaultParams "so last-second
            // prototype changes can come in".  unlace performs the copy HERE instead
            // — `coreaction_protos.rs` (which hosts `ActionDefaultParams::apply`)
            // is a reserved file, and a new schedule node would break the B0
            // byte-identical `list action` listing.  On the unlace analysis path the
            // declared callee signature is locked by `parse line extern` BEFORE
            // flow runs, so no last-second change occurs and the observable result
            // (the call spec carrying the callee's recovered FuncProto) is
            // identical to the postponed C++ copy.  When `query_callee_proto`
            // returns None (an unknown callee — the common datatest case),
            // ActionDefaultParams still applies its default-model internal proto
            // (the pristine `set_internal(evalfp, void)` arm, unchanged): we only
            // pre-seat the model when a declared callee proto exists, which is the
            // `fc->copy(otherfunc->getFuncProto())` arm.
            //
            // INLINE EXCLUSION (faithful to the postpone): an \e inline call is
            // injected DURING flow (`checkForFlowModification` queues it on
            // `injectlist`; `injectPcode` clones the callee body and removes the
            // call op), so by C++ ActionDefaultParams time its FuncCallSpecs is
            // already gone — the copy arm never runs for it.  Pre-seating a model
            // here would instead corrupt the inline injection path (the inline
            // datatest renders the cloned body, not a modeled call).  So we
            // restrict the pre-seat to NON-inline calls, exactly mirroring which
            // calls the C++ ActionDefaultParams copy arm actually reaches.
            // (unlace `armfloatreturn`) A declared AEABI helper is laid out under
            // the core-register model by ActionDefaultParams instead.
            let helper = (self.data.hooks().armfloatreturn_declared_helper_model)(
                self.data.get_arch(),
                fc.get_name(),
            )
            .is_some();
            if !is_inline_call && !fc.proto().has_model() && !helper {
                let callee_proto = if entry.is_invalid() {
                    None
                } else {
                    let arch = self.data.get_arch();
                    arch.query_callee_proto(&entry).or_else(|| {
                        (callee != entry)
                            .then(|| arch.query_callee_proto(&callee))
                            .flatten()
                    })
                };
                if let Some(callee_proto) = callee_proto {
                    fc.proto_mut().copy(&callee_proto);
                    let evalfp = self
                        .data
                        .get_arch()
                        .eval_fp_called()
                        .or_else(|| self.data.get_arch().default_fp())
                        .cloned();
                    if let Some(evalfp) = evalfp
                        && !fc.proto().is_model_locked()
                        && !fc.proto().has_matching_model(&evalfp)
                    {
                        fc.proto_mut().set_model(Some(evalfp));
                    }
                    if self.env.msvc_locked_entry(&entry) {
                        (self
                            .data
                            .hooks()
                            .calleeprotostack_resolve_declared_extra_pop)(
                            fc.proto_mut()
                        );
                    }
                }
            }
        }
        // The index is the call spec's identity (looked up by
        // op at use sites — see Funcdata::get_call_specs_index).
        let _idx = self.data.push_call_specs(fc);

        if !indirect {
            // Replace the
            // call-target Varnode with the fspec annotation.  The handle is a
            // process-unique counter; the printed name + entry are registered in
            // the fspec-space side table (the C++ pointer-cast equivalent).
            let handle = next_fspec_handle();
            let angr = self.data.get_arch().unlace_name_style();
            // Register the call spec's printed name under the handle.
            self.data
                .get_call_specs(self.data.num_calls() - 1)
                .register_in_fspec_space(handle, angr);
            let fspecvn = self.data.new_varnode_call_specs(handle);
            self.data.op_set_input(op, fspecvn, 0)?;
        }
        Ok(())
    }

    /// In-line the sub-function at the given call site (C++ `inlineSubFunction`,
    /// `flow.cc:1244`).  Returns `true` if the in-lining is successful.
    ///
    /// `op` is the CALL op carrying the inline-marked fspec; `entry` is the
    /// callee's resolved entry address (the fspec's `getEntryAddress()`).  P-code
    /// is generated for the sub-function ([`inline_flow`](Self::inline_flow)) and
    /// then woven into \b this flow at the call site.  The `inline_recursion`
    /// cycle tracking prevents a function from being inlined into itself.
    fn inline_sub_function(&mut self, op: OpId, entry: &Address) -> UnlaceResult<bool> {
        // The callee Funcdata is built fresh from the entry address (queryCall
        // associated the symbol; here we build it on demand).
        let mut inlinefd = match self.env.build_inline_funcdata(entry)? {
            Some(fd) => fd,
            None => return Ok(false),
        };

        if self.inline_head.is_none() {
            self.inline_head = Some(self.data.get_address().clone());
        }
        // Insert current function
        self.inline_recursion
            .insert(self.data.get_address().clone());
        if self.inline_recursion.contains(inlinefd.get_address()) {
            // This function has already been included with current inlining.
            let opaddr = self
                .data
                .obank()
                .get(op)
                .expect("inlineSubFunction: stale call op")
                .get_addr()
                .clone();
            self.data.warning("Could not inline here", &opaddr);
            return Ok(false);
        }

        let res = self.inline_flow(&mut inlinefd, op)?;
        if res < 0 {
            return Ok(false);
        } else if res == 0 {
            // easy model: remove inlined function from list so it can be inlined
            // again, even if it also inlines.
            self.inline_recursion.remove(inlinefd.get_address());
        } else {
            // hard model: add inlined function to recursion list (even if it
            // contains no inlined calls) to prevent parent from inlining it twice.
            self.inline_recursion.insert(inlinefd.get_address().clone());
        }

        // Changing CALL to JUMP may make some original code unreachable.
        self.set_possible_unreachable();
        Ok(true)
    }

    /// In-line the p-code from another function into \b this function (C++
    /// `Funcdata::inlineFlow`, `funcdata_op.cc:853`).
    ///
    /// Raw PcodeOps for the in-line function are generated into `inlinefd`
    /// (a nested [`FlowInfo`] over the same [`FlowEnvironment`], with
    /// `flow_forinline` set and the recursion state forwarded) and then cloned
    /// into \b this function via [`inline_ez_clone`](Self::inline_ez_clone) (a
    /// straight-line leaf, the \e easy model) or
    /// [`inline_clone`](Self::inline_clone) (the \e hard model, preserving
    /// addresses and replacing RETURN with a BRANCH). The callee's fspec
    /// handles pass to \b this function, whose cloned varnodes still name them
    /// once `inlinefd` is dropped.
    ///
    /// Returns 0 for the easy model, 1 for the hard model, -1 if inlining was not
    /// successful (`callop` is the site of the injection).
    fn inline_flow(&mut self, inlinefd: &mut Funcdata, callop: OpId) -> UnlaceResult<int4> {
        // inlinefd->getArch()->clearAnalysis(inlinefd): the callee Funcdata is
        // built fresh (no prior analysis to clear).
        inlinefd
            .obank_mut()
            .set_uniq_id(self.data.obank().get_uniq_id());

        // Build a nested FlowInfo over the callee Funcdata using a placeholder
        // swap (the same move-out / move-back idiom as `build_partial_blocks`).
        let placeholder = Funcdata::new_placeholder_like(inlinefd)?;
        let inline_data = std::mem::replace(inlinefd, placeholder);
        let mut inlineflow = FlowInfo::new(inline_data, self.env);

        let space = self
            .data
            .get_address()
            .get_space()
            .expect("inlineFlow: caller entry has no space")
            .clone();
        let baddr = Address::new(space.clone(), 0);
        let eaddr = Address::new(space, !0u64);
        inlineflow.set_range(baddr, eaddr);
        inlineflow.set_flags(
            flow_flags::error_outofbounds
                | flow_flags::error_unimplemented
                | flow_flags::error_reinterpreted
                | flow_flags::flow_forinline,
        );
        inlineflow.forward_recursion(self);
        inlineflow.generate_ops()?;
        // Carry any warnings the nested flow buffered back to the top-level
        // function's comment store (the C++ `inline_head`/`data` reach the same
        // `glb->commentdb`).  This includes nested "Could not inline here".
        // (unlace `outlinedinline`) A fragment whose flow leaves the image (a
        // dyld-cache extract tail-calling into another library) stays a call.
        if inlineflow.has_unmapped_target()
            && self
                .data
                .get_arch()
                .unlace_options
                .get::<crate::flow::OutlinedInline>()
                .0
            && crate::outlinedinline::is_outlined_name(inlineflow.data.get_name())
        {
            *inlinefd = inlineflow.data;
            return Ok(-1);
        }
        let nested_comments = inlineflow.data.drain_pending_comments();
        for (tp, ad, txt) in nested_comments {
            self.data.push_raw_comment(tp, ad, txt);
        }

        let res: int4;
        if inlineflow.check_ez_model() {
            res = 0;
            // With an EZ clone there are no jumptables to clone.
            let marker = self.dead_tail(); // last op before the clone (there is at least one)
            let calladdr = self
                .data
                .obank()
                .get(callop)
                .expect("inlineFlow: stale callop")
                .get_addr()
                .clone();
            self.inline_ez_clone(&inlineflow, &calladdr)?;
            let firstop = match marker {
                Some(m) => self.dead_next(m),
                None => self.dead_head(),
            };
            if let Some(firstop) = firstop {
                let lastop = self
                    .dead_tail()
                    .expect("inlineFlow EZ: dead list non-empty");
                self.data
                    .obank_mut()
                    .move_sequence_dead(firstop, lastop, callop);
                let callop_block_start = self
                    .data
                    .obank()
                    .get(callop)
                    .expect("inlineFlow: stale callop")
                    .is_block_start();
                if callop_block_start {
                    self.data
                        .obank_mut()
                        .get_mut(firstop)
                        .expect("inlineFlow: stale firstop")
                        .set_flag(pcodeop_flags::startbasic);
                    self.update_target(callop, firstop);
                } else {
                    self.data
                        .obank_mut()
                        .get_mut(firstop)
                        .expect("inlineFlow: stale firstop")
                        .clear_flag(pcodeop_flags::startbasic);
                }
            }
            self.data.op_destroy_raw(callop)?;
        } else {
            // Hard model.
            let mut retaddr = Address::default();
            if !self.test_hard_inline_restrictions(&inlineflow, callop, &mut retaddr)? {
                // Restore the callee data before bailing.
                *inlinefd = inlineflow.data;
                return Ok(-1);
            }
            res = 1;
            // Clone any jumptables from the inline piece.
            //   -- STUB(W4): inlinefd->jumpvec is the recovered-table list; an
            //      inline callee with a jumptable (none in the corpus) would clone
            //      them here.  No jumptable in the inline corpus, so this is empty.
            self.inline_clone(&inlineflow, &retaddr)?;

            // Convert the CALL op to a jump.
            loop {
                let n = self
                    .data
                    .obank()
                    .get(callop)
                    .expect("inlineFlow: stale callop")
                    .num_input();
                if n <= 1 {
                    break;
                }
                self.data.op_remove_input(callop, n - 1);
            }
            self.data.op_set_opcode_code(callop, OpCode::CPUI_BRANCH);
            let inline_entry = inlineflow.data.get_address().clone();
            let inlineaddr = self.data.new_code_ref(&inline_entry);
            self.data.op_set_input(callop, inlineaddr, 0)?;
        }

        let inline_uniq = inlineflow.data.obank().get_uniq_id();
        self.data.obank_mut().set_uniq_id(inline_uniq);
        // Move the (now spent) callee data back out.
        *inlinefd = inlineflow.data;
        self.data
            .unlace_fspec_handles
            .append(&mut inlinefd.unlace_fspec_handles);
        Ok(res)
    }

    /// A function is in the EZ model if it is a straight-line leaf function (C++
    /// `FlowInfo::checkEZModel`, `flow.cc:1159`): \b true if this flow contains no
    /// CALL or BRANCH ops.
    fn check_ez_model(&self) -> bool {
        for op in self.data.obank().iter_dead() {
            if self
                .data
                .obank()
                .get(op)
                .expect("checkEZModel: stale op")
                .is_call_or_branch()
            {
                return false;
            }
        }
        true
    }

    /// For in-lining using the \e hard model, make sure some restrictions are met
    /// (C++ `FlowInfo::testHardInlineRestrictions`, `flow.cc:1135`):
    ///
    ///   - Can only in-line the function once.
    ///   - There must be a p-code op to return to.
    ///   - There must be a distinct return address (so RETURN -> BRANCH).
    ///
    /// `inlineflow` is the (already-generated) callee flow; `op` is the CALL at
    /// the in-line site; `retaddr` is passed back with the distinct return address
    /// (unless the in-lined function doesn't return).  Returns `true` when all the
    /// hard-model restrictions are met.
    fn test_hard_inline_restrictions(
        &mut self,
        inlineflow: &FlowInfo<'a, E>,
        op: OpId,
        retaddr: &mut Address,
    ) -> UnlaceResult<bool> {
        if !inlineflow.data.get_func_proto().is_no_return() {
            if self.ends_without_return_site(inlineflow, op) {
                return Ok(true);
            }
            let nextop = match self.dead_next(op) {
                Some(n) => n,
                None => {
                    let opaddr = self
                        .data
                        .obank()
                        .get(op)
                        .expect("testHardInline: stale op")
                        .get_addr()
                        .clone();
                    self.data
                        .warning("No fallthrough prevents inlining here", &opaddr);
                    return Ok(false);
                }
            };
            *retaddr = self
                .data
                .obank()
                .get(nextop)
                .expect("testHardInline: stale nextop")
                .get_addr()
                .clone();
            let opaddr = self
                .data
                .obank()
                .get(op)
                .expect("testHardInline: stale op")
                .get_addr()
                .clone();
            if &opaddr == retaddr {
                self.data
                    .warning("Return address prevents inlining here", &opaddr);
                return Ok(false);
            }
            // If the inlining "jumps back" this starts a new basic block.
            self.op_mark_start_basic(nextop);
        }
        Ok(true)
    }

    /// (unlace `outlinedinline`) Does the call `op` to a MachineOutliner fragment
    /// end its function, so the fragment's own RETURN is the caller's? That is
    /// the case for a tail call (`b OUTLINED_FUNCTION_n`, a CALL with a RETURN at
    /// its own address) and for a call nothing follows (the fragment ends the
    /// caller by tail-calling a no-return routine). Upstream refuses both; the
    /// clone then keeps the fragment's RETURN as is.
    fn ends_without_return_site(&self, inlineflow: &FlowInfo<'a, E>, op: OpId) -> bool {
        if !self
            .data
            .get_arch()
            .unlace_options
            .get::<crate::flow::OutlinedInline>()
            .0
            || !crate::outlinedinline::is_outlined_name(inlineflow.data.get_name())
        {
            return false;
        }
        let Some(next) = self.dead_next(op) else {
            return true;
        };
        let (Some(call), Some(next)) = (self.data.obank().get(op), self.data.obank().get(next))
        else {
            return false;
        };
        next.code() == OpCode::CPUI_RETURN && next.get_addr() == call.get_addr()
    }

    /// If the given injected op is a CALL, CALLIND, or BRANCHIND, add references to
    /// it in other flow tables (C++ `FlowInfo::xrefInlinedBranch`, `flow.cc:1055`).
    fn xref_inlined_branch(&mut self, op: OpId) -> UnlaceResult<()> {
        match self
            .data
            .obank()
            .get(op)
            .expect("xrefInlinedBranch: stale op")
            .code()
        {
            OpCode::CPUI_CALL => {
                self.setup_call_specs(op)?;
            }
            OpCode::CPUI_CALLIND => {
                self.setup_callind_specs(op)?;
            }
            OpCode::CPUI_BRANCHIND => {
                let recovered = match self.data.link_jump_table(op) {
                    Some(jt_idx) => self.data.get_jump_table(jt_idx as int4).num_entries() != 0,
                    None => false,
                };
                if !recovered {
                    self.tablelist.push(op);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Clone the given in-line flow into \b this flow using the \e hard model (C++
    /// `FlowInfo::inlineClone`, `flow.cc:1076`).
    ///
    /// Individual PcodeOps from the in-lined Funcdata are cloned into \b this flow,
    /// preserving their original address.  Any RETURN op is replaced with a jump to
    /// the first address following the call site (`retaddr`).
    fn inline_clone(
        &mut self,
        inlineflow: &FlowInfo<'a, E>,
        retaddr: &Address,
    ) -> UnlaceResult<()> {
        let src = &inlineflow.data;
        let src_ops: Vec<OpId> = src.obank().iter_dead().collect();
        for op in src_ops {
            let opc = src
                .obank()
                .get(op)
                .expect("inlineClone: stale src op")
                .code();
            let seq = src
                .obank()
                .get(op)
                .expect("inlineClone: stale src op")
                .get_seq_num()
                .clone();
            let cloneop = if opc == OpCode::CPUI_RETURN && !retaddr.is_invalid() {
                let cloneop = self.data.new_op_seq(1, seq);
                self.data.op_set_opcode_code(cloneop, OpCode::CPUI_BRANCH);
                let vn = self.data.new_code_ref(retaddr);
                self.data.op_set_input(cloneop, vn, 0)?;
                cloneop
            } else {
                self.data.clone_op_from(src, op, seq)?
            };
            if self
                .data
                .obank()
                .get(cloneop)
                .expect("inlineClone: stale clone")
                .is_call_or_branch()
            {
                self.xref_inlined_branch(cloneop)?;
            }
        }
        // Copy in the cross-referencing.
        self.unprocessed
            .extend(inlineflow.unprocessed.iter().cloned());
        self.outofbounds
            .extend(inlineflow.outofbounds.iter().cloned());
        self.funcbound_cutoffs
            .extend(inlineflow.funcbound_cutoffs.iter().cloned());
        self.addrlist.extend(inlineflow.addrlist.iter().cloned());
        for (addr, stat) in inlineflow.visited.iter() {
            // std::map::insert does NOT overwrite an existing key — match it.
            self.visited
                .entry(addr.clone())
                .or_insert_with(|| stat.clone());
        }
        // We don't copy inline_recursion or inline_head here.
        Ok(())
    }

    /// Clone the given in-line flow into \b this flow using the EZ model (C++
    /// `FlowInfo::inlineEZClone`, `flow.cc:1110`).
    ///
    /// Individual PcodeOps from the in-lined Funcdata are cloned into \b this flow
    /// but reassigned a new fixed address (`calladdr`), and the RETURN op is
    /// eliminated.
    fn inline_ez_clone(
        &mut self,
        inlineflow: &FlowInfo<'a, E>,
        calladdr: &Address,
    ) -> UnlaceResult<()> {
        let src = &inlineflow.data;
        let src_ops: Vec<OpId> = src.obank().iter_dead().collect();
        for op in src_ops {
            if src
                .obank()
                .get(op)
                .expect("inlineEZClone: stale src op")
                .code()
                == OpCode::CPUI_RETURN
            {
                break;
            }
            let time = src
                .obank()
                .get(op)
                .expect("inlineEZClone: stale src op")
                .get_seq_num()
                .get_time();
            let myseq = SeqNum::new(calladdr.clone(), time);
            self.data.clone_op_from(src, op, myseq)?;
        }
        // We don't touch unprocessed, addrlist, or visited (straight-line, one addr).
        Ok(())
    }

    /// Perform substitution on any op that requires injection (C++
    /// `FlowInfo::injectPcode`, `flow.cc:1329`).
    ///
    /// Types of substitution: sub-function in-lining (the whole-body clone),
    /// sub-function injection (a registered payload), and user-defined op
    /// injection (CALLOTHER).  Recursion is truncated so a sub-function is not
    /// in-lined more than once.
    ///
    /// STUB(W4): the payload-injection arms (`injectUserOp` / `injectSubFunction`,
    /// which need the `PcodeInjectLibrary` payload + `doInjection`) are deferred to
    /// the injection wave; the in-lining arm (`inlineSubFunction`) — the load-
    /// bearing path for `inline.xml` — is fully wired.
    fn inject_pcode(&mut self) -> UnlaceResult<()> {
        // Index walk: inlineSubFunction
        // (via inline_clone -> xref_inlined_branch -> setup_call_specs) can push
        // MORE ops onto injectlist (nested inlines), so re-read the length.
        let mut i = 0usize;
        while i < self.injectlist.len() {
            let op = self.injectlist[i];
            i += 1;
            // Nullify so we don't
            // inject more than once.  A destroyed op id is filtered by liveness.
            let code = match self.data.obank().get(op) {
                Some(o) => o.code(),
                None => continue, // op was destroyed by a prior inline (nullified)
            };
            if code == OpCode::CPUI_CALLOTHER {
                // injectUserOp(op): a CALLOTHER user-op marked \e injected.  Weave
                // its callother-fixup p-code in and destroy the original CALLOTHER
                // (e.g. the MIPS `setISAMode` no-op COPY, which deadcode then
                // removes — eliminating the spurious ISA-mode-switch CALLOTHER).
                self.inject_user_op(op)?;
                continue;
            }
            // CPUI_CALL or CPUI_CALLIND.
            let idx = match self.data.get_call_specs_index(op) {
                Some(idx) => idx,
                None => continue,
            };
            let fc = self.data.get_call_specs(idx);
            if !fc.proto().is_inline() {
                continue;
            }
            let inject_id = fc.proto().get_inject_id();
            let entry = fc.get_entry_address().clone();
            let name = fc.get_name().to_string();
            if inject_id >= 0 {
                // injectSubFunction(fc): weave a registered call-fixup payload in
                // at the call site, replacing the original CALL/CALLIND.
                if self.inject_sub_function(idx, op)? {
                    let fixup = self.env.call_fixup_name(inject_id);
                    // (unlace `objcarc`) Hidden ARC bookkeeping is not worth a
                    // header line per call; the option says what happened.
                    if !fixup.starts_with(crate::objcarc::FIXUP_PREFIX) {
                        self.data.warning_header(&format!(
                            "Function: {name} replaced with injection: {fixup}"
                        ));
                    }
                    // Remove the now-injected call from qlst.
                    self.data.delete_call_spec(idx);
                }
            } else if self.inline_sub_function(op, &entry)? {
                self.data
                    .warning_header(&format!("Inlined function: {name}"));
                // Remove the now-inlined call from qlst.
                self.data.delete_call_spec(idx);
            }
        }
        self.injectlist.clear();
        Ok(())
    }

    /// Replace an \e injected user-op (CALLOTHER) with its callother-fixup p-code
    /// (C++ `FlowInfo::injectUserOp`, `flow.cc:1214`).
    ///
    /// Builds the [`InjectContext`](crate::pcodeinject::InjectContext) from the
    /// CALLOTHER's operands (skipping in0, the inject-id annotation) and output,
    /// then drives [`do_injection`](Self::do_injection) to weave the fixup body in
    /// and destroy the original op.
    fn inject_user_op(&mut self, op: OpId) -> UnlaceResult<()> {
        let in0 = self
            .data
            .obank()
            .get(op)
            .expect("injectUserOp: stale op")
            .get_in(0)
            .expect("injectUserOp: CALLOTHER has no in0 (C++ UB)");
        let userop_index = self
            .data
            .vbank()
            .get(in0)
            .expect("injectUserOp: stale in0")
            .get_offset() as uintb;

        // Build the InjectContext from the op's operands (C++ icontext setup).
        let mut icontext = crate::pcodeinject::InjectContext::default();
        let baseaddr = self
            .data
            .obank()
            .get(op)
            .expect("injectUserOp: stale op")
            .get_addr()
            .clone();
        icontext.nextaddr = Some(baseaddr.clone());
        icontext.baseaddr = Some(baseaddr);

        // Skip the inject-id annotation in slot 0.
        let n = self
            .data
            .obank()
            .get(op)
            .expect("injectUserOp: stale op")
            .num_input();
        for i in 1..n {
            let vn = match self
                .data
                .obank()
                .get(op)
                .expect("injectUserOp: stale op")
                .get_in(i)
            {
                Some(v) => v,
                None => continue,
            };
            let v = self
                .data
                .vbank()
                .get(vn)
                .expect("injectUserOp: stale input vn");
            let addr = v.get_addr();
            icontext.inputlist.push(unlace_num::pcoderaw::VarnodeData {
                space: addr.get_space().cloned(),
                offset: addr.get_offset(),
                size: v.get_size() as u32,
            });
        }
        // output (rare for a CALLOTHER fixup; setISAMode has none).
        if let Some(outvn) = self
            .data
            .obank()
            .get(op)
            .expect("injectUserOp: stale op")
            .get_out()
        {
            let v = self
                .data
                .vbank()
                .get(outvn)
                .expect("injectUserOp: stale out vn");
            let addr = v.get_addr();
            icontext.output.push(unlace_num::pcoderaw::VarnodeData {
                space: addr.get_space().cloned(),
                offset: addr.get_offset(),
                size: v.get_size() as u32,
            });
        }

        self.do_injection(InjectSource::UserOp(userop_index), &mut icontext, op)
    }

    /// Inject a registered \e call-fixup payload at a call site and weave it into
    /// the flow, replacing the original CALL/CALLIND (C++
    /// `FlowInfo::injectSubFunction`, `flow.cc:1286`).
    ///
    /// Unlike [`inject_user_op`], the payload is named by the call spec's parked
    /// inject id (`fc->getInjectId()`, set by `IfcFixupApply`); the injection
    /// context carries the call's `baseaddr`/`nextaddr` plus the resolved callee
    /// `calladdr` (so address-relative templates resolve against the fixup
    /// target), but NO operand inputs.  After the weave, the payload's
    /// param-shift is propagated to the injected call's call spec (the last one
    /// pushed onto `qlst` during the woven body's xref).  Returns `true` (the
    /// injection happened; the caller deletes the original call spec).
    fn inject_sub_function(&mut self, idx: int4, op: OpId) -> UnlaceResult<bool> {
        let fc = self.data.get_call_specs(idx);
        let inject_id = fc.proto().get_inject_id();
        let entry = fc.get_entry_address().clone();
        let baseaddr = self
            .data
            .obank()
            .get(op)
            .expect("injectSubFunction: stale op")
            .get_addr()
            .clone();

        // No inputlist/output (unlike the user-op path).
        let mut icontext = crate::pcodeinject::InjectContext {
            baseaddr: Some(baseaddr.clone()),
            nextaddr: Some(baseaddr),
            calladdr: Some(entry.clone()),
            ..Default::default()
        };

        // While the body's emitted ops are xref-classified, a nested CALL/CALLIND
        // to the SAME fixup entry must not re-inject (C++ passes `fc` to
        // `xrefControlFlow` -> `setupCallSpecs(op, fc)`).
        let saved_injecting = self.injecting_entry.take();
        self.injecting_entry = Some(entry);
        let result = self.do_injection(InjectSource::CallFixup(inject_id), &mut icontext, op);
        self.injecting_entry = saved_injecting;
        result?;

        // The injected call's spec is the last one appended to qlst during the
        // woven body's xref (flow.cc:1299-1302).
        let param_shift = self.env.call_fixup_param_shift(inject_id);
        if param_shift != 0 {
            let n = self.data.num_calls();
            if n > 0 {
                self.data
                    .get_call_specs_mut(n - 1)
                    .set_paramshift(param_shift);
            }
        }
        Ok(true)
    }

    /// Weave an injection into the flow and destroy the original op (C++
    /// `FlowInfo::doInjection`, `flow.cc:1179`).
    ///
    /// Emits the payload's p-code onto the tail of the dead list, cross-references
    /// its control flow, marks it \e incidental (per the payload), moves it to sit
    /// right after `op`, repoints the target map, and `opDestroyRaw`s `op`.  Only
    /// the user-op path is wired here (the `fc` call-fixup variant is a separate
    /// hook); the no-fallthru / incidental-copy handling is transcribed.
    fn do_injection(
        &mut self,
        source: InjectSource,
        icontext: &mut crate::pcodeinject::InjectContext,
        op: OpId,
    ) -> UnlaceResult<()> {
        // (the marker op just before the injection lands).
        let marker = self.dead_tail(); // there must be at least one op (`op` itself)

        // Emit the fixup p-code.  The C++
        // resolves the payload differently for a user-op (CALLOTHER) vs a
        // call-fixup (CALL/CALLIND), but the weave-in tail is identical.
        {
            let mut emit = FlowEmit::new(&mut self.data, self.env);
            match source {
                InjectSource::UserOp(userop_index) => {
                    self.env.inject_userop(userop_index, icontext, &mut emit)?;
                }
                InjectSource::CallFixup(inject_id) => {
                    self.env
                        .inject_call_fixup_payload(inject_id, icontext, &mut emit)?;
                }
            }
            if let Some(err) = emit.error.take() {
                return Err(err);
            }
        }

        let mut startbasic = self
            .data
            .obank()
            .get(op)
            .expect("doInjection: stale op")
            .is_block_start();
        // First op in the injection.
        let firstop = match marker {
            Some(m) => self.dead_next(m),
            None => self.dead_head(),
        };
        let firstop = match firstop {
            Some(f) => f,
            None => {
                // Empty injection: C++ throws LowlevelError("Empty injection: ...").
                // The setISAMode fixup is a non-empty `v0 = v0;` body, so an empty
                // emit means the payload mis-compiled.
                return Err(UnlaceError::lowlevel("Empty injection"));
            }
        };
        let mut isfallthru = true;
        let lastop = self.xref_control_flow(Some(firstop), &mut startbasic, &mut isfallthru)?;
        let lastop = lastop.unwrap_or(firstop);
        let _ = isfallthru; // (the injection's fallthru is implied by the next op)

        if startbasic && let Some(nextop) = self.dead_next(op) {
            self.op_mark_start_basic(nextop);
        }

        let incidental = match source {
            InjectSource::UserOp(userop_index) => self.env.is_incidental_copy_userop(userop_index),
            InjectSource::CallFixup(inject_id) => self.env.is_incidental_copy_payload(inject_id),
        };
        if incidental {
            self.data.obank_mut().mark_incidental_copy(firstop, lastop);
        }
        // Move the injection after op.
        self.data
            .obank_mut()
            .move_sequence_dead(firstop, lastop, op);
        // Repoint the target map.
        self.update_target(op, firstop);
        // Drop the original CALLOTHER.
        self.data.op_destroy_raw(op)?;
        Ok(())
    }

    /// Recover jump-tables for the current `tablelist` (C++
    /// `FlowInfo::recoverJumpTables`, `flow.cc:1429`).
    ///
    /// Returns the indices (into `data.jumpvec`) of the recovered tables.  A
    /// BRANCHIND that cannot be recovered is truncated to a call/return via
    /// [`truncate_indirect_jump`](Self::truncate_indirect_jump) (unless this flow
    /// is being inlined).  `run_pipeline` runs the "jumptable" action set on the
    /// partial Funcdata.
    ///
    /// STUB(W4): the `notreached` re-queue (a BRANCHIND not yet reachable through
    /// partial flow) needs the multistage outer loop; here every BRANCHIND in the
    /// list is attempted once (the corpus switches are reachable in one pass).
    #[allow(clippy::mutable_key_type)]
    fn recover_jump_tables(
        &mut self,
        run_pipeline: &mut JtPipelineFn<'_>,
    ) -> UnlaceResult<Vec<usize>> {
        let mut new_tables: Vec<usize> = Vec::new();
        let table_ops: Vec<OpId> = self.tablelist.clone();
        let record = self.does_jump_record();
        let for_inline = self.is_flow_for_inline();
        // Snapshot the original flow's `visited` for the partial clone.
        let visited_snapshot = self.visited.clone();
        // The partial sub-decompilation shared by every table in this batch (C++
        // builds one `partial` per `recoverJumpTables` call and `stageJumpTable`
        // guards the clone behind `if (!partial.isJumptableRecoveryOn())`).  Left
        // `None` and rebuilt per table when `option jtsharepartial` is off.
        let mut shared_partial: Option<Funcdata> = None;
        for op in table_ops {
            let at = self
                .data
                .obank()
                .get(op)
                .map_or(0, |o| o.get_addr().get_offset());
            let _scope = crate::budget::JumpTableScope::enter(at);
            if !for_inline && self.is_stated_tail_call(op) {
                self.stated_tail_call(op)?;
                continue;
            }
            let retried = self.data.find_jump_table_index(op).filter(|&idx| {
                self.data
                    .get_jump_table(idx as int4)
                    .unlace_keeps_recovered_targets()
            });
            let mut mode = if crate::budget::deadline_passed_in("jump-table recovery")
                || self.jt_work_exhausted(op)
            {
                Ok(None)
            } else {
                let mode = self.data.recover_jump_table_flow(
                    op,
                    record,
                    &visited_snapshot,
                    run_pipeline,
                    &mut shared_partial,
                );
                crate::budget::deadline_passed_in("jump-table recovery");
                if unlace_base::env::var_os("UNLACE_JUMPTABLE_TRACE").is_some() {
                    eprintln!(
                        "jumptable: recovery at {at:#x}: {}",
                        match &mode {
                            Ok(Some(_)) => "recovered".to_string(),
                            Ok(None) => "no table".to_string(),
                            Err(m) => format!("failed ({m:?})"),
                        }
                    );
                }
                mode
            };
            // (unlace `switchextent`) A table nothing bounded: decode the
            // function's extent once, name its jump tables, and when it has
            // another table to end this one at, try again with that bound
            // (`switchextent.rs`).
            // A table that is its function's last and whose rows run on asked
            // for the next functions' tables too, on either attempt.
            let mut wanted = self.data.unlace_later_wanted.take();
            let mut rounds = 0;
            while rounds < 2
                && matches!(mode, Ok(None) | Err(RecoveryMode::FailNormal))
                && retried.is_none()
                && (self.data.unlace_extent_tables().is_none() || wanted.is_some())
                && self
                    .data
                    .get_arch()
                    .unlace_options
                    .get::<crate::jumptable::SwitchExtent>()
                    .0
                && !crate::budget::deadline_passed_in("jump-table recovery")
            {
                rounds += 1;
                let entry = self.data.get_address().clone();
                let end = self.data.get_arch().function_entry_after(&entry);
                let mut bounded = false;
                if self.data.unlace_extent_tables().is_none() {
                    let arch = self.data.get_arch();
                    let tables = std::rc::Rc::new(super::switchextent::function_tables(
                        self.env.translate(),
                        self.env.mapped_flow_image(),
                        &entry,
                        end,
                        super::switchextent::enum_calls(arch, self.env.translate(), &entry)
                            .as_ref(),
                    ));
                    if let Some(partial) = shared_partial.as_mut() {
                        *partial.unlace_extent_tables_mut() = Some(std::rc::Rc::clone(&tables));
                    }
                    bounded = tables.tables.len() >= 2 || !tables.cases.is_empty();
                    *self.data.unlace_extent_tables_mut() = Some(tables);
                }
                if let Some(table) = wanted {
                    let arch = self.data.get_arch();
                    let space = entry.get_space().cloned();
                    let next_entry = |at: u64| {
                        let s = space.as_ref()?;
                        arch.function_entry_after(&Address::new(std::rc::Rc::clone(s), at))
                    };
                    let later = std::rc::Rc::new(end.map_or_else(Vec::new, |end| {
                        super::switchextent::later_tables(
                            self.env.translate(),
                            self.env.mapped_flow_image(),
                            &entry,
                            end,
                            table,
                            next_entry,
                        )
                    }));
                    if let Some(partial) = shared_partial.as_mut() {
                        partial.unlace_later_tables = Some(std::rc::Rc::clone(&later));
                    }
                    self.data.unlace_later_tables = Some(later);
                    bounded = true;
                }
                if bounded {
                    mode = self.data.recover_jump_table_flow(
                        op,
                        record,
                        &visited_snapshot,
                        run_pipeline,
                        &mut shared_partial,
                    );
                }
                wanted = self.data.unlace_later_wanted.take();
            }
            let mode = match (mode, retried) {
                (Ok(Some(idx)), _) => Ok(Some(idx)),
                (_, Some(idx)) => {
                    self.data.get_jump_table_mut(idx as int4).mark_complete();
                    let addr = self
                        .data
                        .obank()
                        .get(op)
                        .expect("dispatch op")
                        .get_addr()
                        .clone();
                    self.data
                        .warning("Re-entered indirect jump may have more targets", &addr);
                    continue;
                }
                (failed, None) => failed,
            };
            match mode {
                Ok(Some(jt_idx)) => {
                    let tail = (!for_inline).then(|| self.tail_call_table_dest(op, jt_idx));
                    if let Some((dest, tailkind)) = tail.flatten() {
                        self.data.remove_jump_table(jt_idx);
                        for idx in new_tables.iter_mut().filter(|idx| **idx > jt_idx) {
                            *idx -= 1;
                        }
                        self.recover_table_tail_call(op, &dest, tailkind)?;
                        continue;
                    }
                    // jt->isPartial(): if incomplete and there is more flow, the
                    // C++ re-queues into `notreached`.  Single-pass: mark complete.
                    if self.data.get_jump_table(jt_idx as int4).is_partial() {
                        self.data.get_jump_table_mut(jt_idx as int4).mark_complete();
                    }
                    new_tables.push(jt_idx);
                }
                Ok(None) => {
                    // Could not recover the jumptable.
                    if !for_inline {
                        self.drop_truncated_table(op, &mut new_tables);
                        self.truncate_indirect_jump(op, RecoveryMode::FailNormal)?;
                    }
                }
                Err(mode) => {
                    // A specific failure mode (thunk / return / callother).
                    if !for_inline {
                        self.drop_truncated_table(op, &mut new_tables);
                        self.truncate_indirect_jump(op, mode)?;
                    }
                }
            }
        }
        Ok(new_tables)
    }

    /// (unlace `jumptablework`) Charge one recovery of the dispatch `op` the
    /// instructions flowed so far; `true` (with a warning the first time) once
    /// the function's recoveries have passed the bound.
    fn jt_work_exhausted(&mut self, op: OpId) -> bool {
        if !self.unlace_jt_work_spent {
            self.unlace_jt_work = self
                .unlace_jt_work
                .saturating_add(self.visited.len() as u64);
            let limit = self
                .data
                .get_arch()
                .unlace_options
                .get::<crate::jumptablework::JumpTableWork>()
                .0;
            if !crate::jumptablework::exhausted(limit, self.unlace_jt_work) {
                return false;
            }
            self.unlace_jt_work_spent = true;
            if let Some(addr) = self.data.obank().get(op).map(|o| o.get_addr().clone()) {
                self.data.warning(
                    "Jump-table recovery work bound reached (option jumptablework): later indirect jumps are not recovered",
                    &addr,
                );
            }
        }
        true
    }

    /// (unlace `--assert callee`) Is the BRANCHIND `op` a jump the caller stated
    /// the destination function of? It is a tail call, not a switch.
    fn is_stated_tail_call(&self, op: OpId) -> bool {
        self.data
            .obank()
            .get(op)
            .is_some_and(|o| self.env.stated_callee_site(&self.data, o.get_addr()))
    }

    /// (unlace `--assert callee`) Turn the stated BRANCHIND `op` into a call to the
    /// stated callee followed by a return, or by nothing when the callee never
    /// returns, as a direct tail call to it is built.
    fn stated_tail_call(&mut self, op: OpId) -> UnlaceResult<()> {
        self.data.op_set_opcode_code(op, OpCode::CPUI_CALLIND);
        if self.setup_callind_specs(op)? {
            return Ok(());
        }
        let addr = self
            .data
            .obank()
            .get(op)
            .expect("stated tail call: stale op")
            .get_addr()
            .clone();
        let truncop = self.artificial_halt(&addr, 0)?;
        self.data.op_dead_insert_after(truncop, op);
        Ok(())
    }

    /// Drop the jump table an indirect jump keeps from its earlier recovery stages
    /// before the jump is truncated to a call: once the op is a CALLIND its
    /// recovered targets have no block edges, so switch-over would fail on them
    /// (a re-entered table cut short by the work bound, `jumptablework`). The
    /// table's index leaves `new_tables` with it.
    fn drop_truncated_table(&mut self, op: OpId, new_tables: &mut Vec<usize>) {
        let Some(idx) = self.data.find_jump_table_index(op) else {
            return;
        };
        self.data.remove_jump_table(idx);
        new_tables.retain(|&t| t != idx);
        for t in new_tables.iter_mut().filter(|t| **t > idx) {
            *t -= 1;
        }
    }

    /// Convert a BRANCHIND that could not be recovered into a call or return
    /// (C++ `FlowInfo::truncateIndirectJump`, `flow.cc:745`). When the call
    /// resolves to a no-return callee, `setup_callind_specs` has already planted
    /// the halt after it, so no artificial return follows (upstream adds one
    /// anyway, which prints a dead `return;` after the no-return tail call).
    fn truncate_indirect_jump(&mut self, op: OpId, mode: RecoveryMode) -> UnlaceResult<()> {
        if mode == RecoveryMode::FailReturn {
            self.data.op_set_opcode_code(op, OpCode::CPUI_RETURN);
            let addr = self.data.obank().get(op).unwrap().get_addr().clone();
            self.data.warning("Treating indirect jump as return", &addr);
            return Ok(());
        }
        self.data.op_set_opcode_code(op, OpCode::CPUI_CALLIND);
        let halted = self.setup_callind_specs(op)?;
        // The no-return / thunk fc bookkeeping (fc->setBadJumpTable / setNoReturn /
        // setInternal) is the W4 FuncCallSpecs surface -- STUB(W4); the op-code
        // change to CALLIND is the load-bearing CFG effect.
        // Create an artificial return after the call.
        let return_type = if mode == RecoveryMode::FailCallother {
            pcodeop_flags::noreturn
        } else {
            0
        };
        let addr = self.data.obank().get(op).unwrap().get_addr().clone();
        // C++ flow.cc:766/773 emits a warning in the callother/normal failure modes.
        match mode {
            RecoveryMode::FailCallother => {
                // fc->setNoReturn(true) is the STUB(W4) FuncCallSpecs surface.
                self.data.warning("Does not return", &addr);
            }
            RecoveryMode::FailThunk => {}
            _ => {
                // fc->setBadJumpTable(true) is the STUB(W4) FuncCallSpecs surface.
                self.data.warning("Treating indirect jump as call", &addr);
            }
        }
        if halted {
            return Ok(());
        }
        let truncop = self.artificial_halt(&addr, return_type)?;
        self.data.op_dead_insert_after(truncop, op);
        Ok(())
    }

    // -----------------------------------------------------------------------
    // verification / W4-driver support surface
    //
    // The C++ block-build trio (collectEdges/splitBasic/connectBasic) and the
    // per-op classifier (xrefControlFlow) are private members the W4 jump-table
    // and inline waves drive; the inline-clone family copies `visited`/`addrlist`
    // wholesale.  Exposed here as a thin `pub` surface (named after the C++) so
    // the independent verifier can exercise the W3-portable algorithms over
    // hand-built op graphs and the W4 driver can call them without a boundary edit.
    // -----------------------------------------------------------------------

    /// Seed a `visited` entry (C++ `visited[addr] = {seqnum,size}`; the inline
    /// clone family copies the whole map).  Verification / W4-driver support.
    pub fn seed_visited(&mut self, addr: &Address, seqnum: SeqNum, size: int4) {
        self.visited
            .insert(addr.clone(), VisitStat { seqnum, size });
    }

    /// Has the given instruction address been visited (C++ `seenInstruction`).
    pub fn visited_contains(&self, addr: &Address) -> bool {
        self.seen_instruction(addr)
    }

    /// The recorded instruction byte-length (`VisitStat::size`) for a visited
    /// address (the `Translate::oneInstruction` fall-through step
    /// `process_instruction` stored), or `None` if `addr` was not visited.
    /// Verification / W4-driver support.
    pub fn visited_size(&self, addr: &Address) -> Option<int4> {
        self.visited.get(addr).map(|s| s.size)
    }

    /// Find the fall-thru op for `op` (C++ `fallthruOp`).  Verification support.
    pub fn fallthru_op_for_test(&self, op: OpId) -> Option<OpId> {
        self.fallthru_op(op)
    }

    /// Run the per-op control-flow classifier over the instruction starting at
    /// `start` (C++ `xrefControlFlow`).  Verification / W4-driver support.
    pub fn xref_for_test(
        &mut self,
        start: OpId,
        startbasic: &mut bool,
        isfallthru: &mut bool,
    ) -> UnlaceResult<Option<OpId>> {
        self.xref_control_flow(Some(start), startbasic, isfallthru)
    }

    /// Build an artificial halt (C++ `artificialHalt`).  Verification support.
    pub fn artificial_halt_for_test(&mut self, addr: &Address, flag: uint4) -> UnlaceResult<OpId> {
        self.artificial_halt(addr, flag)
    }

    /// Collect basic-block edges (C++ `collectEdges`).  W4-driver / verification.
    pub fn collect_edges_for_test(&mut self) -> UnlaceResult<()> {
        self.collect_edges()
    }

    /// Split the dead-list ops into basic blocks (C++ `splitBasic`).
    pub fn split_basic_for_test(&mut self) -> UnlaceResult<()> {
        self.split_basic()
    }

    /// Connect basic blocks by the collected edges (C++ `connectBasic`).
    pub fn connect_basic_for_test(&mut self) {
        self.connect_basic()
    }

    /// Sort + dedup the unprocessed list (C++ `dedupUnprocessed`).
    pub fn dedup_unprocessed_for_test(&mut self) {
        self.dedup_unprocessed()
    }

    /// Plant the artificial halts for every unprocessed address (C++
    /// `fillinBranchStubs`).  Verification support: the out-of-extent subset is
    /// also registered in `visited`, which is what a caller-declared boundary
    /// depends on and what an in-extent gap must NOT get.
    pub fn fillin_branch_stubs_for_test(&mut self) -> UnlaceResult<()> {
        self.fillin_branch_stubs()
    }

    /// Does the work-stack (`addrlist`) hold an address at the given offset?
    pub fn addrlist_contains(&self, off: u64) -> bool {
        self.addrlist.iter().any(|a| a.get_offset() == off)
    }

    /// Push an address onto the unprocessed list (verification support).
    pub fn push_unprocessed(&mut self, addr: Address) {
        self.unprocessed.push(addr);
    }

    /// Record a `funcboundflow` cutoff (verification support).
    pub fn push_funcbound_cutoff_for_test(&mut self, addr: Address) {
        self.funcbound_cutoffs.insert(addr);
    }

    /// The offsets currently in the unprocessed list, in order.
    pub fn unprocessed_offsets(&self) -> Vec<u64> {
        self.unprocessed.iter().map(|a| a.get_offset()).collect()
    }
}

/// An \e invalid `SeqNum` — the C++ default-constructed `SeqNum` whose address is
/// the null `Address` (`SeqNum::getAddr().isInvalid()` is true).  `visited[addr]`
/// seeds its `seqnum` with this until the first op's real SeqNum is recorded.
fn invalid_seqnum() -> SeqNum {
    SeqNum::new(Address::default(), 0)
}

/// A p-code emitter for building PcodeOp objects into a [`Funcdata`] (C++
/// `class PcodeEmitFd`, `funcdata.hh:636`).
///
/// Built per-instruction (the C++ `emitter` member is reused; here a fresh
/// [`FlowEmit`] borrowing `&mut Funcdata` + the [`FlowEnvironment`] is handed to
/// `Translate::one_instruction`).  Each `dump` converts template `VarnodeData`
/// into a real op + its varnodes in the dead list.
///
/// This is now the **real** op-building emitter — output creation
/// (`newVarnodeOut` → `opSetOutput` via the [`Funcdata::banks_mut`] split-borrow),
/// code-reference inputs (`newCodeRef`), and ordinary inputs (`newVarnode`) all
/// build real Varnodes through the ported `funcdata_op`/`funcdata_varnode`
/// factories.  The `PcodeEmit::dump` trait method cannot return a `Result` (it
/// mirrors the C++ `void dump(...)` that throws), so the first factory error is
/// captured in [`FlowEmit::error`] and surfaced by
/// [`process_instruction`](FlowInfo::process_instruction) after the decode call,
/// exactly where the C++ exception would unwind out of `oneInstruction`.
pub struct FlowEmit<'f, 'e, E: FlowEnvironment> {
    /// The Funcdata container to emit into (C++ `PcodeEmitFd::fd`).
    fd: &'f mut Funcdata,
    /// The op-code → TypeOp resolver + anchor predicates (C++ `glb`).
    env: &'e E,
    /// Ops emitted by this instruction, in dump order (the C++ ops land on the
    /// dead list; tracked here so `process_instruction` can find the first).
    emitted: Vec<OpId>,
    /// The first factory error a `dump` hit (the C++ exception out of a `new*`
    /// factory), captured because the `PcodeEmit::dump` signature is infallible.
    error: Option<UnlaceError>,
}

impl<'f, 'e, E: FlowEnvironment> FlowEmit<'f, 'e, E> {
    fn new(fd: &'f mut Funcdata, env: &'e E) -> FlowEmit<'f, 'e, E> {
        FlowEmit {
            fd,
            env,
            emitted: Vec::new(),
            error: None,
        }
    }
}

impl<E: FlowEnvironment> PcodeEmit for FlowEmit<'_, '_, E> {
    fn dump(
        &mut self,
        addr: &Address,
        opc: OpCode,
        outvar: Option<&unlace_num::pcoderaw::VarnodeData>,
        vars: &[unlace_num::pcoderaw::VarnodeData],
    ) {
        // Once a factory has errored, stop building (the C++ exception would have
        // unwound; subsequent dumps for the same instruction never run).
        if self.error.is_some() {
            return;
        }
        // A proved PIC tail transfer is a call only in this entry's second flow.
        let opc = if opc == OpCode::CPUI_BRANCHIND
            && self
                .fd
                .ppc32_pic_calls()
                .get(&addr.get_offset())
                .is_some_and(|b| b.tail)
        {
            OpCode::CPUI_CALLIND
        } else {
            opc
        };
        // Convert template data into a real PcodeOp (C++ PcodeEmitFd::dump).
        let isize = vars.len() as int4;
        let op = if let Some(out) = outvar {
            let op = self.fd.new_op(isize, addr.clone());
            let ospace = out
                .space
                .as_ref()
                .expect("FlowEmit::dump: output varnode has no space")
                .clone();
            let oaddr = Address::new(ospace, out.offset);
            if let Err(e) = self.fd.new_varnode_out(out.size as int4, &oaddr, op) {
                self.error = Some(e);
                self.emitted.push(op);
                return;
            }
            op
        } else {
            self.fd.new_op(isize, addr.clone())
        };
        let t_op = self.env.resolve_typeop(opc);
        self.fd.op_set_opcode(op, t_op);
        let mut i = 0usize;
        let is_code_ref = self
            .fd
            .obank()
            .get(op)
            .expect("FlowEmit::dump: stale op")
            .is_code_ref();
        if is_code_ref {
            let cspace = vars[0]
                .space
                .as_ref()
                .expect("FlowEmit::dump: code-ref varnode has no space")
                .clone();
            let addrcode = Address::new(cspace, vars[0].offset);
            let cref = self.fd.new_code_ref(&addrcode);
            // opSetInput is fallible only on the constant-share guard; an
            // annotation code-ref is not a constant, so it never errors.
            if let Err(e) = self.fd.op_set_input(op, cref, 0) {
                self.error = Some(e);
                self.emitted.push(op);
                return;
            }
            i += 1;
        }
        // The C++ uses the (size, AddrSpace*, offset) `newVarnode` overload, which
        // builds a free Varnode at that storage.  For a LOAD/STORE the slot-0
        // operand is a spaceid constant in the \e constant space whose offset is
        // the encoded AddrSpace (the Rust runtime stores the space INDEX rather
        // than the heap pointer — LOSS-015); `dump` does not special-case it (the
        // C++ does not either) — it is just a constant-space Varnode at that
        // offset, built through the same factory.
        while i < vars.len() {
            let vd = &vars[i];
            let space = vd
                .space
                .as_ref()
                .expect("FlowEmit::dump: varnode has no space")
                .clone();
            let vn = self
                .fd
                .new_varnode_space_off(vd.size as int4, space, vd.offset);
            // opSetInput is fallible only on the constant-share guard (single
            // descendant); a freshly created varnode has none, so it never errors.
            if let Err(e) = self.fd.op_set_input(op, vn, i as int4) {
                self.error = Some(e);
                self.emitted.push(op);
                return;
            }
            i += 1;
        }
        (self.fd.hooks().localstackviews_record_native)(self.fd, op);
        self.emitted.push(op);
    }
}

/// Free-function `FlowInfo::target` over an explicit `(Funcdata, visited)` pair
/// (C++ `FlowInfo::target`, `flow.cc:117`): map a flow address to the op
/// starting its instruction's basic block, following no-p-code fall-thru.  Used
/// by `switchOverJumpTables` after the FlowInfo's `data` has been moved out.
#[allow(clippy::mutable_key_type)]
pub fn target_in(fd: &Funcdata, visited: &VisitedMap, addr: &Address) -> UnlaceResult<OpId> {
    let mut cur = addr.clone();
    while let Some(stat) = visited.get(&cur) {
        if !stat.seqnum.get_addr().is_invalid() {
            if let Some(retop) = fd.obank().find_op(&stat.seqnum) {
                return Ok(retop);
            }
            break;
        }
        cur = &cur + stat.size as i64;
    }
    Err(UnlaceError::lowlevel(format!(
        "Could not find op at target address: {addr:?}"
    )))
}

/// Build the basic blocks of a jump-table-recovery partial clone (the
/// `partialflow.generateBlocks()` half of C++ `Funcdata::truncatedFlow`).
///
/// The partial's ops were cloned by `Funcdata::truncated_flow_clone`; this builds
/// a [`FlowInfo`] over it seeded with the source flow's `visited` and runs
/// `generate_blocks` (fillinBranchStubs / collectEdges / splitBasic /
/// connectBasic).  `env` is the same [`FlowEnvironment`] the source flow used
/// (only the `translate`/`resolve_typeop` surface is touched, never to lift —
/// `generate_blocks` reads no env method).
#[allow(clippy::mutable_key_type)]
pub fn build_partial_blocks<E: FlowEnvironment>(
    partial: &mut Funcdata,
    env: &E,
    visited: &VisitedMap,
) -> UnlaceResult<()> {
    // Move the partial's data into a FlowInfo, build blocks, move it back.
    let placeholder = Funcdata::new_placeholder_like(partial)?;
    let data = std::mem::replace(partial, placeholder);
    let mut flow = FlowInfo::new_seeded(data, env, visited.clone());
    // partialflow.clearFlags(~possible_unreachable) — only possible_unreachable
    // survives; the partial flow has no error flags to clear here.
    let res = flow.generate_blocks();
    *partial = flow.data;
    res?;
    partial.set_flag_raw(crate::funcdata::funcdata_flags::blocks_generated);
    Ok(())
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.flow_next_fspec_handle = Some(next_fspec_handle);
}

crate::unlace_flag!(
    /// (unlace) `option outlinedinline`: inline the MachineOutliner's
    /// `OUTLINED_FUNCTION_<n>` fragments.  Default on.
    OutlinedInline,
    "outlinedinline",
    "MachineOutliner fragment inlining",
    unset: false,
    shipped: true
);

crate::unlace_flag!(
    /// (unlace) Stop fall-through at the end of the function's own unwind-table
    /// extent (option `fdeflowbound`).
    FdeFlowBound,
    "fdeflowbound",
    "Unwind-extent fall-through bound",
    unset: false,
    shipped: true
);

crate::unlace_flag!(
    /// (unlace, angr `test_decompiling_optimized_memcpy`) Recover the interleaved
    /// jump tables of an MSVC optimized memcpy/memmove (Duff's device).  When a
    /// function holds several jump tables whose case bodies are reachable only as
    /// one another's case targets, unlace recovers them one at a time, each in its
    /// own fresh partial-flow clone; a later table's clone re-clones an
    /// already-recovered sibling table into its jumpvec, and that partial's
    /// `collect_edges` then calls `target()` on a sibling case body that was
    /// never decoded into this partial's `visited` (it is only decoded into the
    /// PARENT flow after the recovery pass returns), throwing
    /// "Could not find op at target address" and degrading the dispatch to a
    /// computed call.  Upstream avoids this by building one shared partial and
    /// running `collectEdges` once while the sibling tables are still empty; this
    /// gate makes the partial-clone `collect_edges` SKIP an unresolvable
    /// recovered-table case-target edge (the same "assume no branches out" shape
    /// the `findJumpTable==0` partial path already uses) instead of throwing
    /// (C++ `unrolled_guard`).
    UnrolledGuard,
    "unrolledguard",
    "Interleaved unrolled-guard jump-table partial-flow recovery",
    unset: false,
    shipped: false
);
