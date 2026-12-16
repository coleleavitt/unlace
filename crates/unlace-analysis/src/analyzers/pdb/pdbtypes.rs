//! (unlace `pdbtypes`) Types, prototypes, locals, globals and vftables from a
//! fingerprint-matched `.pdb` (P1 external refinement).
//!
//! The `pdb` pass names functions; this one gives them what a `/Zi` build
//! records beside the name, the PDB half of what [`crate::dwarf`] does for DWARF.
//! The unlace analog of Ghidra's `PdbApplicator` symbol appliers
//! (`FunctionSymbolApplier`, `LocalOptimizedSymbolApplier`,
//! `RegisterRelativeSymbolApplier`, `DataSymbolApplier`). For each procedure in
//! the module streams:
//!
//! - **Prototype.** The procedure's TPI type ([`TpiMapper::procedure`]), with its
//!   parameter names from the parameter records that follow it, emitted on
//!   [`AnalysisOutput::prototypes_at`]. A member function's `this` pointer is its
//!   first parameter. On i386 the stated calling convention binds the matching
//!   `x86win.cspec` model ([`AnalysisOutput::models`]). An address that
//!   identical-COMDAT folding gave several procedures of different types gets
//!   nothing, and a lone `T_NOTYPE` argument (C's `int f()`) states no
//!   parameters rather than a variadic list.
//! - **Stack locals.** `S_LOCAL` with an `S_DEFRANGE_FRAMEPOINTER_REL`,
//!   `S_DEFRANGE_FRAMEPOINTER_REL_FULL_SCOPE` or `S_DEFRANGE_REGISTER_REL` range, and
//!   the MSVC `S_REGREL32`/`S_BPREL32` records, placed in unlace stack coordinates
//!   (0 is the return-address slot) by [`base_offset`]. Only a slot below the
//!   return address becomes a [`crate::pass::LocalFact`]; one above it is an
//!   incoming argument, which the prototype already describes.
//! - **Register locals.** A non-parameter `S_LOCAL` whose first range is an
//!   `S_DEFRANGE_REGISTER`, and `S_REGISTER`, become
//!   [`crate::pass::RegLocalFact`]s from the range's start.
//! - **Globals.** `S_GDATA32`/`S_LDATA32` with a complete type become typed data.
//! - **Vftables.** A `??_7` public is typed as an array of code pointers, one per
//!   slot its class's virtuals occupy ([`TpiMapper::vftable_slots`]); a
//!   multiply-inheriting class's table for another base (`C::vftable_for_B`)
//!   has that base's slots.
//!
//! ## Where a frame-relative slot is
//!
//! A CodeView record gives an offset from a base register in the procedure body.
//! The x64 stack pointer there is the entry stack pointer less the callee-saved
//! pushes and the fixed allocation `S_FRAMEPROC` records (`cbSaveRegs + cbFrame`,
//! the convention both MSVC and LLVM write); an x64 frame register (`RBP`,
//! `R13`) points where the function's unwind data puts it
//! ([`super::pdbframe`]); and an i386 `EBP` frame pointer is the entry stack
//! pointer less the pushed `EBP`. Under i386 frame-pointer omission the virtual
//! frame `$T0` is the address of the return address, and the stack pointer is
//! placed like the x64 one, both only when the locals and the parameters share a
//! base: a realigned frame (locals off `$T0`, parameters off `EBP`) addresses its
//! locals off a stack pointer whose distance from the entry is known only at run
//! time. An x64 frame-register slot of a function with no unwind data is left
//! out, and so is a variable spilled in pieces (`spilledUdtMember` or a nonzero
//! `offsetParent`) or one whose slot would reach the return address. Locals of
//! inlined call sites belong to the inlinee and are skipped.
//!
//! Inert unless `pdb` locates a fingerprint-matching `.pdb` beside a PE. Run at
//! the commit (a deferred pass) and only under `option pdbtypes on` (default
//! off), so a default load never reads the type or module streams.

use std::collections::BTreeMap;
use std::rc::Rc;

use object::Object;
use pdb::FallibleIterator;
use unlace_decomp::dtype::{Datatype, type_metatype};

use super::pdbshape;
use super::pdbtpi::TpiMapper;
use crate::pass::{
    AnalysisCtx, AnalysisOutput, AnalysisPass, LocalFact, ModelFact, Phase, RegLocalFact,
    TypedDataFact,
};

const S_FRAMEPROC: u16 = 0x1012;
const S_BPREL32: u16 = 0x110b;
const S_INLINESITE: u16 = 0x114d;
const S_INLINESITE_END: u16 = 0x114e;
const S_INLINESITE2: u16 = 0x115d;
const S_DEFRANGE_REGISTER: u16 = 0x1141;
const S_DEFRANGE_FRAMEPOINTER_REL: u16 = 0x1142;
const S_DEFRANGE_SUBFIELD_REGISTER: u16 = 0x1143;
const S_DEFRANGE_FRAMEPOINTER_REL_FULL_SCOPE: u16 = 0x1144;
const S_DEFRANGE_REGISTER_REL: u16 = 0x1145;

/// Most sibling images read for `pdbunify`, and the largest one read.
const MAX_SIBLINGS: usize = 64;
const MAX_SIBLING_BYTES: u64 = 256 << 20;

/// Scope bound inside one procedure.
const MAX_SCOPE_DEPTH: u32 = 256;

/// (unlace) The PDB types/prototypes/locals pass (`pdbtypes`).
#[derive(Default)]
pub struct PdbTypesPass;

impl AnalysisPass for PdbTypesPass {
    fn phase(&self) -> Phase {
        Phase::P1
    }

    fn id(&self) -> &'static str {
        "pdbtypes"
    }

    fn run(&self, ctx: &AnalysisCtx) -> AnalysisOutput {
        super::guarded("pdbtypes", || {
            let mut out = AnalysisOutput::default();
            if let Some((mut pdb, image_base)) = super::open_matched(ctx) {
                collect(&mut pdb, image_base, ctx, &mut out);
                if ctx
                    .arch
                    .unlace_options
                    .get::<unlace_decomp::analysisgates::Pdbunify>()
                    .0
                {
                    unify_outputs(ctx, &mut out);
                }
            }
            out
        })
    }
}

/// Sibling PEs beside the image give same-shape structs one name (the `pdbunify`
/// option, default off, read only under `pdbtypes`). The canonical name of a shape is the
/// first one a sibling's fingerprint-matched `.pdb` gives it, siblings taken in
/// file-name order; the image's own types, locals and prototypes are renamed to it.
fn unify_outputs(ctx: &AnalysisCtx, out: &mut AnalysisOutput) {
    let Some(image) = ctx.image_path else {
        return;
    };
    let siblings = sibling_images(image);
    let word_size = ctx.arch.data_org().1;
    let mut structs: Vec<Rc<Datatype>> = Vec::new();
    for path in &siblings {
        let Some(bytes) = read_bounded(path, MAX_SIBLING_BYTES) else {
            continue;
        };
        // A sibling whose PDB panics the parser is skipped on its own; the
        // image's facts are already collected.
        structs.extend(super::guarded("pdbunify", || {
            let Some(cv) = super::codeview::extract_codeview(&bytes) else {
                return Vec::new();
            };
            let candidates = super::locate::pdb_candidates(Some(path.as_path()), &cv);
            let Some(mut pdb) = super::open_fingerprint_matched(&candidates, &cv) else {
                return Vec::new();
            };
            let Ok(info) = pdb.type_information() else {
                return Vec::new();
            };
            TpiMapper::new(&info, ctx.arch.types(), word_size).complete_structs()
        }));
    }
    let canon = pdbshape::canonical_shape_names(structs.iter().map(|ty| &**ty));
    if canon.is_empty() {
        return;
    }
    for fact in &mut out.typed_data {
        fact.type_ = pdbshape::rename_struct_shapes(&fact.type_, &canon);
    }
    for fact in &mut out.locals {
        fact.type_ = pdbshape::rename_struct_shapes(&fact.type_, &canon);
    }
    for fact in &mut out.dwarf_reg_locals {
        fact.type_ = pdbshape::rename_struct_shapes(&fact.type_, &canon);
    }
    for (_, proto) in &mut out.prototypes_at {
        proto.outtype = proto
            .outtype
            .as_ref()
            .map(|ty| pdbshape::rename_struct_shapes(ty, &canon));
        for ty in &mut proto.intypes {
            *ty = pdbshape::rename_struct_shapes(ty, &canon);
        }
    }
}

/// The directory the image's siblings are in: its parent, or the current
/// directory for an image named by a bare file name.
fn sibling_dir(image: &std::path::Path) -> &std::path::Path {
    image
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
}

/// The `.dll` and `.exe` files beside `image`, in file-name order, at most
/// [`MAX_SIBLINGS`]. The image itself is told apart by its file name, since the
/// directory listing spells a bare `app.exe` as `./app.exe`.
fn sibling_images(image: &std::path::Path) -> Vec<std::path::PathBuf> {
    sibling_images_in(sibling_dir(image), image)
}

/// [`sibling_images`] listed from `dir`, the directory `image` is in.
fn sibling_images_in(dir: &std::path::Path, image: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut siblings: Vec<std::path::PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name() != image.file_name()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("exe")
                    })
        })
        .collect();
    siblings.sort();
    siblings.truncate(MAX_SIBLINGS);
    siblings
}

/// The bytes of the regular file `path`, `None` when it is longer than `max`.
/// The limit is applied while reading, so a file that grows after it is
/// opened cannot make the read exceed it.
fn read_bounded(path: &std::path::Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= max).then_some(bytes)
}

/// Which x86 family the image is, for the register table and frame math.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Family {
    X86,
    X64,
    Other,
}

impl Family {
    fn of(arch: object::Architecture) -> Family {
        match arch {
            object::Architecture::I386 => Family::X86,
            object::Architecture::X86_64 => Family::X64,
            _ => Family::Other,
        }
    }
}

/// The base register of a frame-relative record: the stack pointer, or another
/// register by its CodeView number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Base {
    StackPointer,
    Register(u16),
}

/// The `S_FRAMEPROC` fields the frame math reads.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct FrameProc {
    pub frame: u32,
    pub saved_regs: u32,
    pub flags: u32,
}

impl FrameProc {
    /// Parse an `S_FRAMEPROC` record (kind included): `cbFrame`, `cbPad`,
    /// `offPad`, `cbSaveRegs`, `offExHdlr`, `sectExHdlr`, `flags`.
    pub(crate) fn parse(raw: &[u8]) -> Option<FrameProc> {
        Some(FrameProc {
            frame: read_u32(raw, 2)?,
            saved_regs: read_u32(raw, 14)?,
            flags: read_u32(raw, 24)?,
        })
    }

    /// The register `S_DEFRANGE_FRAMEPOINTER_REL` offsets are from: the encoded
    /// local or parameter base pointer.
    fn base(&self, family: Family, param: bool) -> Option<Base> {
        let encoded = if param {
            (self.flags >> 16) & 3
        } else {
            (self.flags >> 14) & 3
        };
        match (family, encoded) {
            (Family::X64, 1) => Some(Base::StackPointer),
            (Family::X64, 2) => Some(Base::Register(334)),
            (Family::X64, 3) => Some(Base::Register(341)),
            (Family::X86, 1) => Some(Base::Register(CV_VFRAME)),
            (Family::X86, 2) => Some(Base::Register(22)),
            _ => None,
        }
    }

    /// Whether the locals and the parameters share one base, i.e. the frame
    /// was not realigned: a realigned frame addresses its locals off a stack
    /// pointer whose distance from the entry one is only known at run time.
    fn unaligned(&self) -> bool {
        (self.flags >> 14) & 3 == (self.flags >> 16) & 3
    }
}

/// CodeView's `CV_ALLREG_VFRAME`, the i386 virtual frame `$T0` that frame-pointer
/// omission defines as the address of the return address (`$T0 .raSearch =`).
const CV_VFRAME: u16 = 30006;

/// The base a CodeView register number names.
fn register_base(family: Family, reg: u16) -> Option<Base> {
    match (family, reg) {
        (Family::X64, 335) | (Family::X86, 21) => Some(Base::StackPointer),
        (Family::X64 | Family::X86, _) => Some(Base::Register(reg)),
        _ => None,
    }
}

/// Where `base` points in unlace stack coordinates during the procedure body (0
/// is the return-address slot), when it is known: the x64 stack pointer from
/// `S_FRAMEPROC`, the x64 frame register from the function's unwind data
/// (`frame_register`, [`super::pdbframe`]), the i386 `EBP` frame.
pub(crate) fn base_offset(
    family: Family,
    base: Base,
    frame: Option<&FrameProc>,
    frame_register: Option<(u16, i64)>,
) -> Option<i64> {
    match (family, base) {
        (Family::X64, Base::StackPointer) => {
            let f = frame?;
            Some(-(i64::from(f.frame) + i64::from(f.saved_regs)))
        }
        (Family::X64, Base::Register(reg)) => frame_register
            .filter(|&(r, _)| r == reg)
            .map(|(_, offset)| offset),
        (Family::X86, Base::Register(22)) => Some(-4),
        (Family::X86, Base::Register(CV_VFRAME)) => frame.filter(|f| f.unaligned()).map(|_| 0),
        (Family::X86, Base::StackPointer) => {
            let f = frame.filter(|f| f.unaligned())?;
            Some(-(i64::from(f.frame) + i64::from(f.saved_regs)))
        }
        _ => None,
    }
}

/// The SLEIGH name of a CodeView x86/x64 register number.
pub(crate) fn sleigh_register(family: Family, reg: u16) -> Option<String> {
    const LOW: [&str; 24] = [
        "AL", "CL", "DL", "BL", "AH", "CH", "DH", "BH", "AX", "CX", "DX", "BX", "SP", "BP", "SI",
        "DI", "EAX", "ECX", "EDX", "EBX", "ESP", "EBP", "ESI", "EDI",
    ];
    const X64: [&str; 8] = ["RAX", "RBX", "RCX", "RDX", "RSI", "RDI", "RBP", "RSP"];
    const SMALL: [&str; 4] = ["SIL", "DIL", "BPL", "SPL"];
    let name = match (family, reg) {
        (Family::X86 | Family::X64, 1..=24) => LOW[usize::from(reg - 1)].to_string(),
        (Family::X86 | Family::X64, 154..=161) => format!("XMM{}", reg - 154),
        (Family::X64, 252..=259) => format!("XMM{}", reg - 244),
        (Family::X64, 324..=327) => SMALL[usize::from(reg - 324)].to_string(),
        (Family::X64, 328..=335) => X64[usize::from(reg - 328)].to_string(),
        (Family::X64, 336..=343) => format!("R{}", reg - 328),
        (Family::X64, 344..=351) => format!("R{}B", reg - 336),
        (Family::X64, 352..=359) => format!("R{}W", reg - 344),
        (Family::X64, 360..=367) => format!("R{}D", reg - 352),
        _ => return None,
    };
    Some(name)
}

/// The i386 `x86win.cspec` model a CodeView calling convention names.
fn x86_model(cc: u8) -> Option<&'static str> {
    match cc {
        0x00 => Some("__cdecl"),
        0x04 => Some("__fastcall"),
        0x07 => Some("__stdcall"),
        0x0b => Some("__thiscall"),
        _ => None,
    }
}

/// Where one variable lives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Loc {
    /// Unlace stack coordinates.
    Stack(i64),
    /// A CodeView register from the given address on.
    Register(u16, u64),
    Unknown,
}

/// A variable record of one procedure.
#[derive(Clone, Debug)]
pub(crate) struct Var {
    pub name: String,
    pub type_index: pdb::TypeIndex,
    /// `Some` when the record says, `None` for the MSVC records that do not.
    pub param: Option<bool>,
    pub loc: Loc,
}

/// One procedure record with the variables at its own level.
#[derive(Clone, Debug)]
pub(crate) struct Proc {
    pub start: u64,
    pub name: String,
    /// The procedure's type; for an `S_*PROC32_ID` record an IPI index until
    /// [`resolve_id_types`] maps it to the TPI function type.
    pub type_index: pdb::TypeIndex,
    pub id_index: bool,
    pub frame: Option<FrameProc>,
    /// The x64 frame register and where it points, from the unwind data.
    pub frame_register: Option<(u16, i64)>,
    pub vars: Vec<Var>,
}

/// `S_LPROC32_ID`, `S_GPROC32_ID` and their DPC forms: the type index is an
/// IPI `LF_FUNC_ID`/`LF_MFUNC_ID`, not a TPI type.
const ID_PROCEDURE_KINDS: [u16; 4] = [0x1146, 0x1147, 0x1155, 0x1156];

/// Map each `_ID` procedure's IPI index to the function type its
/// `LF_FUNC_ID`/`LF_MFUNC_ID` names; one that does not resolve keeps no type.
pub(crate) fn resolve_id_types(pdb: &mut pdb::PDB<'_, std::fs::File>, procs: &mut [Proc]) {
    if !procs.iter().any(|p| p.id_index) {
        return;
    }
    let ipi = pdb.id_information().ok();
    let finder = ipi.as_ref().map(|ipi| {
        let mut finder = ipi.finder();
        let mut items = ipi.iter();
        while let Ok(Some(_)) = items.next() {
            finder.update(&items);
        }
        finder
    });
    for p in procs.iter_mut().filter(|p| p.id_index) {
        let function = finder
            .as_ref()
            .and_then(|f| f.find(pdb::IdIndex(p.type_index.0)).ok())
            .and_then(|item| item.parse().ok())
            .and_then(|data| match data {
                pdb::IdData::Function(f) => Some(f.function_type),
                pdb::IdData::MemberFunction(m) => Some(m.function_type),
                _ => None,
            });
        p.type_index = function.unwrap_or(pdb::TypeIndex(0));
        p.id_index = false;
    }
}

/// Walk one module's symbols into procedures with their variables.
pub(crate) fn module_procs(
    symbols: &mut pdb::SymbolIter<'_>,
    map: &pdb::AddressMap<'_>,
    image_base: u64,
    family: Family,
    frame_registers: &BTreeMap<u64, (u16, i64)>,
) -> Vec<Proc> {
    let mut out: Vec<Proc> = Vec::new();
    let mut current: Option<Proc> = None;
    let mut depth: u32 = 0;
    let mut inline_depth: u32 = 0;
    let mut pending: Option<usize> = None;
    let vma = |offset: pdb::PdbInternalSectionOffset| -> Option<u64> {
        image_base.checked_add(u64::from(offset.to_rva(map)?.0))
    };
    while let Ok(Some(symbol)) = symbols.next() {
        let kind = symbol.raw_kind();
        let raw = symbol.raw_bytes();
        let Some(proc) = current.as_mut() else {
            if super::walk::PROCEDURE_KINDS.contains(&kind)
                && let Ok(pdb::SymbolData::Procedure(p)) = symbol.parse()
                && let Some(start) = vma(p.offset)
            {
                current = Some(Proc {
                    start,
                    name: p.name.to_string().into_owned(),
                    type_index: p.type_index,
                    id_index: ID_PROCEDURE_KINDS.contains(&kind),
                    frame: None,
                    frame_register: frame_registers.get(&start).copied(),
                    vars: Vec::new(),
                });
                depth = 1;
                inline_depth = 0;
                pending = None;
            }
            continue;
        };
        if symbol.ends_scope() {
            if kind == S_INLINESITE_END {
                inline_depth = inline_depth.saturating_sub(1);
            }
            depth = depth.saturating_sub(1);
            pending = None;
            if depth == 0 {
                out.extend(current.take());
            }
            continue;
        }
        if symbol.starts_scope() {
            depth += 1;
            if matches!(kind, S_INLINESITE | S_INLINESITE2) {
                inline_depth += 1;
            }
            pending = None;
            if depth > MAX_SCOPE_DEPTH {
                current = None;
                depth = 0;
            }
            continue;
        }
        let frame = proc.frame;
        let frame_register = proc.frame_register;
        let place = |base: Option<Base>, off: i64| -> Loc {
            base.and_then(|b| base_offset(family, b, frame.as_ref(), frame_register))
                .and_then(|b| b.checked_add(off))
                .map_or(Loc::Unknown, Loc::Stack)
        };
        match kind {
            S_FRAMEPROC => {
                proc.frame = FrameProc::parse(raw);
                pending = None;
            }
            S_DEFRANGE_FRAMEPOINTER_REL | S_DEFRANGE_FRAMEPOINTER_REL_FULL_SCOPE => {
                let Some(i) = pending else { continue };
                let (Some(off), Some(var)) = (read_i32(raw, 2), proc.vars.get(i)) else {
                    continue;
                };
                if var.loc != Loc::Unknown {
                    continue;
                }
                let base = frame.and_then(|f| f.base(family, var.param == Some(true)));
                let loc = place(base, i64::from(off));
                if let Some(var) = proc.vars.get_mut(i) {
                    var.loc = loc;
                }
            }
            S_DEFRANGE_REGISTER_REL => {
                let Some(i) = pending else { continue };
                let (Some(reg), Some(flags), Some(off)) =
                    (read_u16(raw, 2), read_u16(raw, 4), read_i32(raw, 6))
                else {
                    continue;
                };
                // A spilled piece of an aggregate (`spilledUdtMember`, or a
                // nonzero `offsetParent`): the pieces need not be contiguous,
                // so the variable has no single slot.
                if flags & 1 != 0 || flags >> 4 != 0 {
                    pending = None;
                    continue;
                }
                let loc = place(register_base(family, reg), i64::from(off));
                if let Some(var) = proc.vars.get_mut(i).filter(|v| v.loc == Loc::Unknown) {
                    var.loc = loc;
                }
            }
            S_DEFRANGE_REGISTER => {
                let Some(i) = pending else { continue };
                let (Some(reg), Some(offset), Some(section)) =
                    (read_u16(raw, 2), read_u32(raw, 6), read_u16(raw, 10))
                else {
                    continue;
                };
                let Some(at) = vma(pdb::PdbInternalSectionOffset { offset, section }) else {
                    continue;
                };
                if let Some(var) = proc.vars.get_mut(i).filter(|v| v.loc == Loc::Unknown) {
                    var.loc = Loc::Register(reg, at);
                }
            }
            S_DEFRANGE_SUBFIELD_REGISTER => pending = None,
            _ if inline_depth > 0 => pending = None,
            S_BPREL32 => {
                pending = None;
                let (Some(off), Some(ti)) = (read_i32(raw, 2), read_u32(raw, 6)) else {
                    continue;
                };
                proc.vars.push(Var {
                    name: read_cstr(raw, 10),
                    type_index: pdb::TypeIndex(ti),
                    param: None,
                    loc: place(
                        register_base(family, if family == Family::X64 { 334 } else { 22 }),
                        i64::from(off),
                    ),
                });
            }
            _ => {
                pending = None;
                match symbol.parse() {
                    Ok(pdb::SymbolData::Local(l)) => {
                        proc.vars.push(Var {
                            name: l.name.to_string().into_owned(),
                            type_index: l.type_index,
                            param: Some(l.flags.isparam),
                            loc: Loc::Unknown,
                        });
                        pending = Some(proc.vars.len() - 1);
                    }
                    Ok(pdb::SymbolData::RegisterRelative(r)) => {
                        proc.vars.push(Var {
                            name: r.name.to_string().into_owned(),
                            type_index: r.type_index,
                            param: None,
                            loc: place(register_base(family, r.register.0), i64::from(r.offset)),
                        });
                    }
                    Ok(pdb::SymbolData::RegisterVariable(r)) => {
                        let start = proc.start;
                        proc.vars.push(Var {
                            name: r.name.to_string().into_owned(),
                            type_index: r.type_index,
                            param: None,
                            loc: Loc::Register(r.register.0, start),
                        });
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

/// The parameter records of `proc` in order: the flagged ones, or for the MSVC
/// records that carry no flag, the ones above the return address.
pub(crate) fn parameters(proc: &Proc) -> Vec<&Var> {
    proc.vars
        .iter()
        .filter(|v| match v.param {
            Some(p) => p,
            None => matches!(v.loc, Loc::Stack(off) if off > 0),
        })
        .collect()
}

/// Distinct names in one function: a repeated name gets `_1`, `_2`, ...
#[derive(Default)]
struct Names(BTreeMap<String, u32>);

impl Names {
    fn unique(&mut self, name: &str) -> String {
        let n = self.0.entry(name.to_string()).or_insert(0);
        *n += 1;
        if *n == 1 {
            name.to_string()
        } else {
            format!("{name}_{}", *n - 1)
        }
    }
}

/// A global's type is worth committing when it has a size and says more than a
/// raw word.
fn whole(t: &Datatype) -> bool {
    t.get_size() > 0
        && !t.is_incomplete()
        && !matches!(
            t.get_metatype(),
            type_metatype::TYPE_VOID | type_metatype::TYPE_UNKNOWN
        )
}

fn collect(
    pdb: &mut pdb::PDB<'static, std::fs::File>,
    image_base: u64,
    ctx: &AnalysisCtx,
    out: &mut AnalysisOutput,
) {
    let family = Family::of(ctx.file.architecture());
    let (Ok(map), Ok(info), Ok(dbi)) = (
        pdb.address_map(),
        pdb.type_information(),
        pdb.debug_information(),
    ) else {
        return;
    };
    let (_, word_size) = ctx.arch.data_org();
    let frame_registers = if family == Family::X64 {
        super::pdbframe::x64_frame_registers(ctx.bytes)
    } else {
        BTreeMap::new()
    };
    let mut tpi = TpiMapper::new(&info, ctx.arch.types(), word_size);
    let mut globals: BTreeMap<u64, TypedDataFact> = BTreeMap::new();

    let mut procs: Vec<Proc> = Vec::new();
    if let Ok(mut modules) = dbi.modules() {
        while let Ok(Some(module)) = modules.next() {
            let Ok(Some(module_info)) = pdb.module_info(&module) else {
                continue;
            };
            if let Ok(mut symbols) = module_info.symbols() {
                procs.extend(module_procs(
                    &mut symbols,
                    &map,
                    image_base,
                    family,
                    &frame_registers,
                ));
            }
            if let Ok(mut symbols) = module_info.symbols() {
                collect_data(&mut symbols, &map, image_base, &mut tpi, &mut globals);
            }
        }
    }
    resolve_id_types(pdb, &mut procs);
    if let Ok(table) = pdb.global_symbols() {
        collect_data(&mut table.iter(), &map, image_base, &mut tpi, &mut globals);
        collect_vftables(&mut table.iter(), &map, image_base, &mut tpi, &mut globals);
    }
    procs.sort_by_key(|p| p.start);
    for group in procs.chunk_by(|a, b| a.start == b.start) {
        // Identical-COMDAT folding gives several procedures one address; when
        // their types differ the address has no single prototype or frame.
        if group.iter().all(|p| p.type_index == group[0].type_index) {
            emit_proc(&group[0], family, &mut tpi, out);
        }
    }
    out.typed_data.extend(globals.into_values());
}

fn emit_proc(proc: &Proc, family: Family, tpi: &mut TpiMapper<'_, '_>, out: &mut AnalysisOutput) {
    if let Some(mut ty) = tpi.procedure(proc.type_index) {
        let params = parameters(proc);
        if params.len() == ty.pieces.intypes.len() {
            ty.pieces.innames = params.iter().map(|v| v.name.clone()).collect();
        }
        if ty.has_this
            && let Some(first) = ty.pieces.innames.first_mut().filter(|n| n.is_empty())
        {
            *first = "this".to_string();
        }
        ty.pieces.name = proc.name.clone();
        if family == Family::X86
            && let Some(model) = x86_model(ty.calling_convention)
        {
            out.models.push(ModelFact {
                func_addr: proc.start,
                model,
                leaf_stack_inputs: None,
                maybe_self: false,
            });
        }
        out.prototypes_at.push((proc.start, ty.pieces));
    }
    let mut names = Names::default();
    for var in &proc.vars {
        if var.name.is_empty() {
            continue;
        }
        match var.loc {
            Loc::Stack(off) if off < 0 => {
                let Some(t) = tpi.map(var.type_index).filter(|t| t.get_size() > 0) else {
                    continue;
                };
                if off.saturating_add(i64::from(t.get_size())) > 0 {
                    continue;
                }
                out.locals.push(LocalFact {
                    func_addr: proc.start,
                    name: names.unique(&var.name),
                    type_: t,
                    stack_offset: off,
                    cfa_rbp_delta: None,
                    cfa_shiftable: false,
                });
            }
            Loc::Register(reg, start) if var.param != Some(true) => {
                let Some(name) = sleigh_register(family, reg) else {
                    continue;
                };
                let Some(t) = tpi.map(var.type_index).filter(|t| t.get_size() > 0) else {
                    continue;
                };
                out.dwarf_reg_locals.push(RegLocalFact {
                    func_addr: proc.start,
                    name: names.unique(&var.name),
                    type_: t,
                    dwarf_reg: reg,
                    reg: name,
                    start,
                });
            }
            _ => {}
        }
    }
}

/// `S_GDATA32`/`S_LDATA32` records with a complete type, the first per address.
fn collect_data(
    symbols: &mut pdb::SymbolIter<'_>,
    map: &pdb::AddressMap<'_>,
    image_base: u64,
    tpi: &mut TpiMapper<'_, '_>,
    globals: &mut BTreeMap<u64, TypedDataFact>,
) {
    while let Ok(Some(symbol)) = symbols.next() {
        let Ok(pdb::SymbolData::Data(d)) = symbol.parse() else {
            continue;
        };
        let Some(addr) = d
            .offset
            .to_rva(map)
            .and_then(|rva| image_base.checked_add(u64::from(rva.0)))
        else {
            continue;
        };
        let name = d.name.to_string().into_owned();
        if name.is_empty() || globals.contains_key(&addr) {
            continue;
        }
        if let Some(t) = tpi.map(d.type_index).filter(|t| whole(t)) {
            globals.insert(
                addr,
                TypedDataFact {
                    addr,
                    name,
                    type_: t,
                },
            );
        }
    }
}

/// Each `??_7` vftable public whose class the TPI stream describes, typed as its
/// slots of code pointers. A multiply-inheriting class has one table per base
/// that brings a table of its own (`C::vftable_for_B`); its slots are the
/// base's, the class's new virtuals going into its primary table.
fn collect_vftables(
    symbols: &mut pdb::SymbolIter<'_>,
    map: &pdb::AddressMap<'_>,
    image_base: u64,
    tpi: &mut TpiMapper<'_, '_>,
    globals: &mut BTreeMap<u64, TypedDataFact>,
) {
    while let Ok(Some(symbol)) = symbols.next() {
        let Ok(pdb::SymbolData::Public(p)) = symbol.parse() else {
            continue;
        };
        if p.function || !p.name.as_bytes().starts_with(b"??_7") {
            continue;
        }
        let raw = p.name.to_string();
        let (class, base) = match vftable_names(&raw) {
            Some(names) => names,
            None => {
                let Some(demangled) = crate::demangle::demangle_name(&raw) else {
                    continue;
                };
                let Some(class) = vftable_class(&demangled) else {
                    continue;
                };
                (class.to_string(), None)
            }
        };
        let Some(addr) = p
            .offset
            .to_rva(map)
            .and_then(|rva| image_base.checked_add(u64::from(rva.0)))
        else {
            continue;
        };
        if globals.contains_key(&addr) {
            continue;
        }
        let owner = base.as_deref().unwrap_or(&class);
        let Some(slots) = tpi.vftable_slots(owner).and_then(|s| i32::try_from(s).ok()) else {
            continue;
        };
        let Some(slot) = tpi.code_pointer() else {
            continue;
        };
        let Ok(t) = tpi.factory().get_type_array(slots, Rc::clone(&slot)) else {
            continue;
        };
        globals.insert(
            addr,
            TypedDataFact {
                addr,
                name: match &base {
                    None => format!("{class}::vftable"),
                    Some(b) => format!(
                        "{class}::vftable_for_{}",
                        b.rsplit("::").next().unwrap_or(b)
                    ),
                },
                type_: t,
            },
        );
    }
}

/// The class of a `??_7` vftable symbol spelled with plain identifiers, and
/// the base it serves when it is not the class's primary table:
/// `??_7Square@geo@@6B@` is `geo::Square`'s own, `??_7C@@6BB@ns@@@` is `C`'s
/// table for its base `ns::B`. `None` for any other spelling (a template, a
/// back-reference), which the demangler path handles for a primary table.
pub(crate) fn vftable_names(raw: &str) -> Option<(String, Option<String>)> {
    let (scope, tail) = raw.strip_prefix("??_7")?.split_once("@@6B")?;
    let class = qualified(scope)?;
    let base = match tail {
        "@" => None,
        t => Some(qualified(t.strip_suffix("@@@")?)?),
    };
    Some((class, base))
}

/// `Square@geo` as `geo::Square`; `None` unless every component is a plain
/// identifier.
fn qualified(scope: &str) -> Option<String> {
    let parts: Vec<&str> = scope.split('@').collect();
    let plain = |p: &&str| {
        p.bytes().next().is_some_and(|b| !b.is_ascii_digit())
            && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    if !parts.iter().all(plain) {
        return None;
    }
    Some(parts.into_iter().rev().collect::<Vec<_>>().join("::"))
}

/// The class a demangled vftable name belongs to (`geo::Square` for the table
/// of `geo::Square`).
pub(crate) fn vftable_class(demangled: &str) -> Option<&str> {
    let name = demangled.strip_prefix("const ").unwrap_or(demangled);
    if name.contains("{for") {
        return None;
    }
    let class = name
        .strip_suffix("::`vftable'")
        .or_else(|| name.strip_suffix("::vftable"))?;
    (!class.is_empty()).then_some(class)
}

fn read_u16(raw: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        raw.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn read_u32(raw: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        raw.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn read_i32(raw: &[u8], at: usize) -> Option<i32> {
    read_u32(raw, at).map(|v| v as i32)
}

fn read_cstr(raw: &[u8], at: usize) -> String {
    let tail = raw.get(at..).unwrap_or(&[]);
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
    String::from_utf8_lossy(&tail[..end]).into_owned()
}

#[cfg(test)]
mod tests;
