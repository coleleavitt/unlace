//! (unlace `globalref`) A constant address used as a pointer prints as the global
//! it names.
//!
//! `PrintC::pushConstant`'s pointer arm renders a pointer-typed constant as a
//! forced-hex integer behind a typecast, `sub_e4ca((struct_2 *)0x2b080)`.
//! Upstream reaches a symbol only through `ActionConstantPtr`, which links a
//! constant to a global Symbol that already exists; a stripped image carries none
//! for most of its data, so every address a callee's recovered pointer type
//! reaches keeps the cast. The type campaign made that more common, not less:
//! the more parameters are typed as pointers, the more constant arguments are
//! typed as pointers too.
//!
//! When on, such a constant prints as `&dat_<addr>` -- the name unlace already
//! gives an unnamed global it reads directly -- and the function records the
//! global as an object of the pointed-to type, which the `decompile-project`
//! header declares. The expression has exactly the constant's pointer type, so
//! the cast is gone because the object is declared at that type, and its value
//! is the address it replaces wherever `dat_<addr>` is placed at `<addr>`.
//!
//! The rewrite is refused where the name would claim something the function
//! does not show: an address outside every section the loader classifies as
//! holding program data (code, TLS templates, the run-time loader's tables, or
//! no section at all); an address a global Symbol already covers; a value the
//! same function also reads as a number (an ordering compare, a multiply, a
//! divide, a shift on a non-pointer); an object this function also reads or
//! writes directly at another width or type; a pointer to code; and, when the
//! pointed-to type is `void`, any reader for which C's implicit conversion from
//! the declared object's pointer is not exactly the conversion the cast
//! performed.

use crate::elemptr::FuncdataElemptrExt;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::error::UnlaceResult;
use unlace_base::types::uintb;
use unlace_num::opcodes::OpCode;

use crate::architecture::Architecture;
use crate::context::{OpId, VarnodeId};
use crate::dataret::added_base_pointer;
use crate::dtype::{Datatype, TypeFactory, type_metatype};
use crate::elemptr::{GlobalVerdict, Obj};
use crate::funcdata::Funcdata;
use crate::options::on_or_off;

/// `globalref on|off`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OptionGlobalRef;

impl OptionGlobalRef {
    /// The option name.
    pub const NAME: &'static str = "globalref";

    /// Parse + validate the `on`/`off` value; the caller performs the printer
    /// write ([`crate::printc::PrintCOptions::set_global_ref`]).
    pub fn apply(&self, p1: &str) -> UnlaceResult<(bool, String)> {
        let val = on_or_off(p1)?;
        let prop = if val { "on" } else { "off" };
        Ok((
            val,
            format!("Constant-address global references turned {prop}"),
        ))
    }
}

/// One global a function's C names by address.
#[derive(Debug, Clone)]
pub struct Minted {
    /// The type the function uses the object at.
    pub decl_type: Rc<Datatype>,
    /// True when `decl_type` is the unknown byte: the function only ever used
    /// the address through `void *` and never reads the storage there directly.
    pub unknown: bool,
    /// (unlace `elemptr`) True when the function indexes the address with a value
    /// it computes: the global is an array of `decl_type`, named without `&`
    /// (`dat_4020[v1]`), and declared `T dat_4020[]`.
    pub array: bool,
}

/// A direct access this function makes to global storage.
#[derive(Debug, Clone)]
struct Direct {
    /// The varnode the access reads or writes.
    vn: VarnodeId,
    start: u64,
    size: u64,
    ty: Rc<Datatype>,
    /// No global Symbol covers it, so the body prints it as `dat_<start>`.
    unnamed: bool,
    /// (unlace `elemptr`) The rule typed it an element pointer: the header
    /// declares it, since a subscript of it reads the declared element.
    elem: bool,
    /// The body stores to it: an op other than a phi, an INDIRECT or a
    /// truncation of the storage at the same address defines it.
    stored: bool,
    /// The body prints it at no type of its own: never stored, and read only
    /// by INDIRECTs, phis and explicit integer or pointer casts of its width
    /// (`(unsigned long)dat_4090`), see `untyped_access`.
    untyped: bool,
}

/// What one function reads an address at.
#[derive(Debug, Clone)]
enum Seen {
    /// Only ever through `void *`.
    Void(Rc<Datatype>),
    /// One pointed-to type other than `void`, perhaps also through `void *`.
    One(Rc<Datatype>),
    /// Two different pointed-to types other than `void`.
    Conflict,
}

impl Seen {
    /// `sized` (unlace `elemptr`): an unknown pointee wider than a byte is the
    /// same object as an unsigned one of its size, as [`same_object`] reads a
    /// direct access -- the undefined words a copy reads where a callee's
    /// parameter reads the elements `elemptr` gave it -- and the typed one names it.
    #[cfg(test)]
    fn merge(prev: Option<Seen>, to: Rc<Datatype>, sized: bool) -> Seen {
        Seen::merge_spelled(prev, to, sized, &|_, _| false)
    }

    /// [`Seen::merge`], where `spelled(a, b)` says that the unknown `a` is
    /// declared exactly as `b` on this surface (a one-byte unknown that is
    /// `char` where `b` is `char`): the typed one names it.
    fn merge_spelled(
        prev: Option<Seen>,
        to: Rc<Datatype>,
        sized: bool,
        spelled: &dyn Fn(&Rc<Datatype>, &Rc<Datatype>) -> bool,
    ) -> Seen {
        let is_void = to.get_metatype() == type_metatype::TYPE_VOID;
        let unknown_of = |a: &Rc<Datatype>, b: &Rc<Datatype>| {
            (sized
                && a.get_metatype() == type_metatype::TYPE_UNKNOWN
                && b.get_metatype() == type_metatype::TYPE_UINT
                && a.get_size() == b.get_size()
                && a.get_size() > 1)
                || spelled(a, b)
        };
        match prev {
            None | Some(Seen::Void(_)) if is_void => Seen::Void(to),
            None | Some(Seen::Void(_)) => Seen::One(to),
            Some(Seen::One(t)) if is_void || same_type(&t, &to) || unknown_of(&to, &t) => {
                Seen::One(t)
            }
            Some(Seen::One(t)) if unknown_of(&t, &to) => Seen::One(to),
            _ => Seen::Conflict,
        }
    }

    fn object(&self) -> Option<Rc<Datatype>> {
        match self {
            Seen::Void(t) | Seen::One(t) => Some(Rc::clone(t)),
            Seen::Conflict => None,
        }
    }
}

/// The per-function state: the facts every decision reads, computed once when
/// the function's document starts, and the globals it has named so far.
#[derive(Debug, Default)]
pub struct Plan {
    on: bool,
    trace: bool,
    /// Program data is little-endian: a truncation of an object reads the
    /// bytes at its own address.
    little_endian: bool,
    numeric: HashSet<uintb>,
    direct: Vec<Direct>,
    /// The pointed-to types each in-range constant address is read at.
    pointees: BTreeMap<u64, Seen>,
    /// (unlace `elemptr`) The addresses this function indexes with a computed
    /// value: a constant that is the base of a `PTRADD` whose index is not.
    indexed: HashSet<u64>,
    /// (unlace `dataret`) Integer constants that are the base term of a sum the
    /// function uses as a pointer (`dataret::added_base_type`).
    sums: HashSet<VarnodeId>,
    /// Integer constants of pointer width in program data that the function
    /// stores to memory or copies into a global as a whole word (`stored_word`).
    words: HashSet<VarnodeId>,
    /// Every global this function's C names, by address.
    pub minted: BTreeMap<u64, Minted>,
}

/// Build the plan for `fd`. Off (and empty) unless the option is on, the image
/// reported data sections, and the output language is C.
pub fn plan(fd: &Funcdata, arch: &Architecture, on: bool, is_c: bool) -> Plan {
    if !on || !is_c || arch.globalref_ranges.is_empty() {
        return Plan::default();
    }
    let data_space = arch
        .manage()
        .get_default_data_space()
        .map(|s| s.get_index());
    let mut numeric = HashSet::new();
    let mut direct = Vec::new();
    let mut pointees: BTreeMap<u64, Seen> = BTreeMap::new();
    let mut indexed = HashSet::new();
    let mut sums = HashSet::new();
    let mut words = HashSet::new();
    // The addresses a position-independent image reaches: computed when the first integer
    // constant in program data asks for them.
    let rip_cell: std::cell::OnceCell<HashSet<u64>> = std::cell::OnceCell::new();
    let rip = || {
        rip_cell.get_or_init(|| {
            let mut reached = rip_targets(fd);
            if fd.get_arch().image_pic_x86_64 {
                reached.extend(relocated_targets(arch));
            }
            reached
        })
    };
    let rt = crate::printc::RealTypeCtx::from_arch(arch, crate::lang::OutLang::C);
    let elem_held = if arch.unlace_options.get::<crate::elemptr::ElemPtr>().0 {
        fd.unlace_elemptr_verdicts()
    } else {
        BTreeMap::new()
    };
    for vn in fd.vbank().iter_loc() {
        let Some(v) = fd.vbank().get(vn) else {
            continue;
        };
        if v.is_constant() {
            let off = v.get_offset();
            for op in v.descend_iter() {
                let Some(code) = fd.obank().get(op).map(|o| o.code()) else {
                    continue;
                };
                let ct = v.get_type_read_facing(op);
                let ct = match added_base_pointer(fd, vn, op) {
                    Some(ptr) if ct.get_metatype() != type_metatype::TYPE_PTR => {
                        sums.insert(vn);
                        ptr
                    }
                    _ => Rc::clone(ct),
                };
                if ct.get_metatype() != type_metatype::TYPE_PTR {
                    if in_ranges(&arch.globalref_ranges, off)
                        && rip_word(fd, arch, vn, op, &ct, rip())
                    {
                        words.insert(vn);
                    } else if reads_as_number(code) {
                        numeric.insert(off);
                    } else if stored_word(fd, arch, vn, op, &ct) {
                        words.insert(vn);
                    }
                    continue;
                }
                if !in_ranges(&arch.globalref_ranges, off) {
                    continue;
                }
                let Some(to) = ct.get_ptr_to() else { continue };
                if arch.unlace_options.get::<crate::elemptr::ElemPtr>().0
                    && fd.unlace_elemptr_objects()
                    && is_indexed_base(fd, op, vn)
                {
                    indexed.insert(off);
                }
                let seen = pointees.remove(&off);
                pointees.insert(
                    off,
                    Seen::merge_spelled(
                        seen,
                        to,
                        arch.unlace_options.get::<crate::elemptr::ElemPtr>().0,
                        &|a, b| spelled_alike(a, b, &rt),
                    ),
                );
            }
        } else if data_space.is_some()
            && v.get_addr().get_space().map(|s| s.get_index()) == data_space
        {
            // A read wider than the Symbol it starts at prints through that
            // Symbol (`*(unsigned long *)&s_7b50`), which the header declares.
            let unnamed = in_ranges(&arch.globalref_ranges, v.get_offset())
                && fd
                    .get_arch()
                    .query_container_global(v.get_addr(), v.get_size(), &Address::new_invalid())
                    .is_none()
                && fd
                    .get_arch()
                    .global_data_symbol_at(v.get_addr())
                    .is_none_or(|(start, _, _)| start != v.get_offset());
            // (unlace `elemptr`) A global the rule typed, or whose fold names its
            // pointee and which nothing uses as a number, is used only as that
            // pointer: one of another type (its value before a call, which
            // nothing prints) is not a read of it at that type.
            let elem = arch.unlace_options.get::<crate::elemptr::ElemPtr>().0
                && matches!(
                    elem_held.get(&Obj::Held(v.get_offset())),
                    Some(GlobalVerdict::Typed { .. } | GlobalVerdict::Claimed { .. })
                );
            if elem && v.get_type().get_metatype() != type_metatype::TYPE_PTR {
                continue;
            }
            let stored = v
                .get_def()
                .and_then(|d| fd.obank().get(d))
                .is_some_and(|d| match d.code() {
                    OpCode::CPUI_MULTIEQUAL | OpCode::CPUI_INDIRECT => false,
                    OpCode::CPUI_SUBPIECE => !d
                        .get_in(0)
                        .and_then(|i| fd.vbank().get(i))
                        .is_some_and(|i| i.get_addr() == v.get_addr()),
                    _ => true,
                });
            if unlace_base::env::var_os("UNLACE_GLOBALREF_TRACE").is_some() {
                let readers: Vec<String> = v
                    .descend_iter()
                    .filter_map(|o| fd.obank().get(o).map(|o| format!("{:?}", o.code())))
                    .collect();
                let def = v
                    .get_def()
                    .and_then(|d| fd.obank().get(d))
                    .map(|d| format!("{:?}", d.code()));
                eprintln!(
                    "globalref direct 0x{:x}+{} ty={} unnamed={} elem={} stored={} untyped={} def={:?} readers={:?}",
                    v.get_offset(),
                    v.get_size(),
                    v.get_type().get_name(),
                    unnamed,
                    elem,
                    stored,
                    untyped_access(fd, vn),
                    def,
                    readers
                );
            }
            direct.push(Direct {
                vn,
                start: v.get_offset(),
                size: v.get_size().max(1) as u64,
                ty: Rc::clone(v.get_type()),
                unnamed,
                elem,
                stored,
                untyped: untyped_access(fd, vn),
            });
        }
    }
    let trace = unlace_base::env::var_os("UNLACE_GLOBALREF_TRACE").is_some();
    let little_endian = arch
        .manage()
        .get_default_data_space()
        .is_some_and(|s| !s.is_big_endian());
    Plan {
        on: true,
        trace,
        little_endian,
        numeric,
        direct,
        pointees,
        indexed,
        sums,
        words,
        minted: BTreeMap::new(),
    }
}

/// Is an integer or pointer type: a cast between two of these of one width
/// keeps the bits.
fn bit_scalar(ty: &Datatype) -> bool {
    matches!(
        ty.get_metatype(),
        type_metatype::TYPE_INT
            | type_metatype::TYPE_UINT
            | type_metatype::TYPE_UNKNOWN
            | type_metatype::TYPE_PTR
    )
}

/// Does the C print the global `vn` holds at no type of its own? Nothing the
/// body prints stores it: its definition is a call's INDIRECT, a phi or the
/// function's input. And every reader is an INDIRECT or a phi, which print
/// nothing, or an explicit cast to an integer or pointer of its width, which
/// compiles against any integer or pointer declaration of that width and
/// keeps its bits.
fn untyped_access(fd: &Funcdata, vn: VarnodeId) -> bool {
    let Some(v) = fd.vbank().get(vn) else {
        return false;
    };
    let unwritten = v
        .get_def()
        .and_then(|d| fd.obank().get(d))
        .is_none_or(|d| matches!(d.code(), OpCode::CPUI_MULTIEQUAL | OpCode::CPUI_INDIRECT));
    let reads = v.descend_iter().all(|op| {
        let Some(o) = fd.obank().get(op) else {
            return false;
        };
        match o.code() {
            OpCode::CPUI_MULTIEQUAL | OpCode::CPUI_INDIRECT => true,
            OpCode::CPUI_CAST => o
                .get_out()
                .and_then(|out| fd.vbank().get(out))
                .is_some_and(|out| out.get_size() == v.get_size() && bit_scalar(out.get_type())),
            _ => false,
        }
    });
    unwritten && reads && bit_scalar(v.get_type())
}

/// Is the constant `vn`, read by `op` at the integer type `ct`, a whole
/// pointer-width word of program data's address range that `op` stores to
/// memory, copies into a global (`isPointer`'s COPY arm) or passes to a callee
/// with no stated prototype (its CALL arm)? A copy into a register or a local
/// is not: the value may go on to arithmetic there.
fn stored_word(
    fd: &Funcdata,
    arch: &Architecture,
    vn: VarnodeId,
    op: OpId,
    ct: &Rc<Datatype>,
) -> bool {
    let (Some(v), Some(o)) = (fd.vbank().get(vn), fd.obank().get(op)) else {
        return false;
    };
    let Some(spc) = arch.manage().get_default_data_space() else {
        return false;
    };
    let off = v.get_offset();
    if !v.is_constant()
        || spelled_in_pic(fd, op, off)
        || v.is_type_lock()
        || v.get_size() != spc.get_addr_size() as i32
        || !matches!(
            ct.get_metatype(),
            type_metatype::TYPE_INT | type_metatype::TYPE_UINT | type_metatype::TYPE_UNKNOWN
        )
        || !in_ranges(&arch.globalref_ranges, off)
        || unlace_base::address::bit_transitions(off, v.get_size()) < 3
    {
        return false;
    }
    match o.code() {
        OpCode::CPUI_STORE => o.get_slot(vn) == 2,
        OpCode::CPUI_COPY => o
            .get_out()
            .and_then(|out| fd.vbank().get(out))
            .is_some_and(|out| {
                out.get_addr().get_space().map(|s| s.get_index()) == Some(spc.get_index())
            }),
        // An argument to a callee whose prototype nobody stated: the recovered
        // parameter is an integer only because the callee's own recovery saw a
        // register, and `wrap(&G, ..)` printed `sub_1169(a0,0x4018)`.
        OpCode::CPUI_CALL | OpCode::CPUI_CALLIND => {
            o.get_slot(vn) >= 1
                && fd
                    .get_call_specs_index(op)
                    .is_none_or(|i| !fd.get_call_specs(i).is_input_locked())
                // A literal `cstringconst` prints for the argument is the
                // better spelling of the same address.
                && crate::cstringconst::call_literal_char(arch, fd, op, vn, off, v.get_size())
                    .is_none()
        }
        _ => false,
    }
}

/// Does the x86-64 instruction `op` came from spell `off` outright, in a
/// position-independent image? Such code reaches its own data RIP-relative
/// (`lea 0x2eb5(%rip),%rax` encodes the distance, not the address), so a
/// constant an instruction encodes as an immediate or a displacement is a
/// number however near the data it lands: Stanford's `seed = 74755L` is
/// `movq $0x12403,seed(%rip)`, and gcc torture pr60822's `p->b` at byte
/// 800000 of a structure is `mov 0xc3500(%rdi),%eax`, both inside a large
/// `.bss`. A constant another instruction computed reaches `op` without its
/// bytes, and the bytes do not decide it.
pub(crate) fn spelled_in_pic(fd: &Funcdata, op: OpId, off: u64) -> bool {
    let Ok(word) = u32::try_from(off) else {
        return false;
    };
    if !fd.get_arch().image_pic_x86_64 {
        return false;
    }
    let Some(addr) = fd.obank().get(op).map(|o| o.get_addr().clone()) else {
        return false;
    };
    let mut bytes = [0u8; 15];
    if fd.get_arch().loader_fill(&mut bytes, &addr).is_err() {
        return false;
    }
    let needle = word.to_le_bytes();
    bytes.windows(4).any(|w| w == needle)
}

/// The addresses `fd`'s position-independent x86-64 instructions reach
/// RIP-relative: every 4-byte window of an instruction's bytes taken as a
/// displacement from the instruction's end (`lea 0x2df5(%rip),%rax` at 0x1214,
/// 7 bytes, reaches 0x4010). A window that is no displacement lands on a
/// value no constant is compared with in practice.
fn rip_targets(fd: &Funcdata) -> HashSet<u64> {
    let mut out = HashSet::new();
    if !fd.get_arch().image_pic_x86_64 {
        return out;
    }
    // Each block's original instruction range, which keeps the bytes of
    // instructions whose p-code is gone (the `lea` a constant folded out of).
    // Without instruction boundaries, a displacement may end 0, 1, 2 or 4 bytes
    // before its instruction does (an immediate after it).
    let graph = fd.bblocks_ref();
    for i in 0..fd.bblocks_get_size() {
        let crate::block::BlockKind::Basic(b) = graph.block(fd.bblocks_get_block(i)).kind() else {
            continue;
        };
        for range in b.cover.iter() {
            let (first, last) = (range.get_first(), range.get_last());
            let len = last.saturating_sub(first) as usize + 1;
            if len > 0x10000 {
                continue;
            }
            let mut bytes = vec![0u8; len];
            if fd
                .get_arch()
                .loader_fill(&mut bytes, &range.get_first_addr())
                .is_err()
            {
                continue;
            }
            for (p, w) in bytes.windows(4).enumerate() {
                let d = i32::from_le_bytes([w[0], w[1], w[2], w[3]]) as i64 as u64;
                for tail in [4u64, 5, 6, 8] {
                    out.insert((first + p as u64 + tail).wrapping_add(d));
                }
            }
        }
    }
    out
}

/// The program-data addresses the image's relocated read-only slots hold (the GOT's `R_X86_64_GLOB_DAT`
/// and `RELATIVE` words): a position-independent function reaches its own variable by
/// loading the slot (`cmp 0x2e42(%rip),%rdi`), and the load folds to the constant the slot
/// holds, which no instruction of the function reaches RIP-relative.
fn relocated_targets(arch: &Architecture) -> HashSet<u64> {
    const SLOTS: u64 = 4096;
    let mut out = HashSet::new();
    let Some(space) = arch.manage().get_default_data_space() else {
        return out;
    };
    let width = u64::from(space.get_addr_size());
    if width != 4 && width != 8 {
        return out;
    }
    let loader = arch.translate().loader_rc();
    let Ok(mut loader) = loader.try_borrow_mut() else {
        return out;
    };
    for &(lo, hi) in arch.dynreloc_const.iter() {
        if hi < lo || (hi - lo + 1) / width > SLOTS {
            continue;
        }
        let mut slot = lo;
        while slot.saturating_add(width - 1) <= hi {
            let mut bytes = [0u8; 8];
            let word = &mut bytes[..width as usize];
            let at = Address::new(Rc::clone(space), slot);
            if loader.load_fill(word, &at).is_ok() {
                let value = if space.is_big_endian() {
                    word.iter().fold(0u64, |v, &b| (v << 8) | u64::from(b))
                } else {
                    word.iter()
                        .rev()
                        .fold(0u64, |v, &b| (v << 8) | u64::from(b))
                };
                if in_ranges(&arch.globalref_ranges, value) {
                    out.insert(value);
                }
            }
            slot += width;
        }
    }
    out
}

/// Is the pointer-width integer constant `vn`, read by `op` at the integer
/// type `ct`, an address a position-independent x86-64 instruction of the
/// function reaches RIP-relative, in program data, and spelled by no
/// instruction outright? Such code has no other way to hold its own
/// addresses, so a compare, a sum or a return of the value is the address:
/// gcc torture 20021015-1's `*nextPtr != g_list` printed `*a4 != 0x4010`.
fn rip_word(
    fd: &Funcdata,
    arch: &Architecture,
    vn: VarnodeId,
    op: OpId,
    ct: &Rc<Datatype>,
    rip: &HashSet<u64>,
) -> bool {
    let Some(v) = fd.vbank().get(vn) else {
        return false;
    };
    let off = v.get_offset();
    v.is_constant()
        && rip.contains(&off)
        && !v.is_type_lock()
        && v.get_size() == 8
        && matches!(
            ct.get_metatype(),
            type_metatype::TYPE_INT | type_metatype::TYPE_UINT | type_metatype::TYPE_UNKNOWN
        )
        && in_ranges(&arch.globalref_ranges, off)
        && !spelled_in_pic(fd, op, off)
        && !compared_with_number(fd, op, rip)
}

/// Does the value `op` makes of a RIP-relative address, followed through
/// joins, copies and constant steps, meet a constant compare against a number
/// no instruction reaches RIP-relative? gcc folds a loop's end into a plain
/// constant (`lea 0x208(%rax),%rcx` after `lea bad_addr(%rip),%rax`): naming
/// the start alone made `v1 = (long)&dat_4060; ... while (v1 != 17000)` never
/// end, so the start stays a number with its end.
fn compared_with_number(fd: &Funcdata, op: OpId, rip: &HashSet<u64>) -> bool {
    const LIMIT: usize = 32;
    let Some(start) = fd.obank().get(op).and_then(|o| o.get_out()) else {
        return false;
    };
    let mut work = vec![start];
    let mut seen: Vec<VarnodeId> = Vec::new();
    while let Some(cur) = work.pop() {
        if seen.contains(&cur) || seen.len() >= LIMIT {
            continue;
        }
        seen.push(cur);
        let Some(v) = fd.vbank().get(cur) else {
            continue;
        };
        for reader in v.descend_iter() {
            let Some(o) = fd.obank().get(reader) else {
                continue;
            };
            let other = || {
                (0..o.num_input())
                    .filter_map(|i| o.get_in(i))
                    .find(|&i| i != cur)
                    .and_then(|i| fd.vbank().get(i))
            };
            match o.code() {
                OpCode::CPUI_INT_EQUAL
                | OpCode::CPUI_INT_NOTEQUAL
                | OpCode::CPUI_INT_LESS
                | OpCode::CPUI_INT_LESSEQUAL
                | OpCode::CPUI_INT_SLESS
                | OpCode::CPUI_INT_SLESSEQUAL => {
                    if other().is_some_and(|c| c.is_constant() && !rip.contains(&c.get_offset())) {
                        return true;
                    }
                }
                OpCode::CPUI_MULTIEQUAL | OpCode::CPUI_COPY | OpCode::CPUI_CAST => {
                    work.extend(o.get_out());
                }
                OpCode::CPUI_INT_ADD | OpCode::CPUI_INT_SUB | OpCode::CPUI_PTRADD
                    if other().is_some_and(|c| c.is_constant()) =>
                {
                    work.extend(o.get_out());
                }
                _ => {}
            }
        }
    }
    false
}

/// How far past an object's start [`Plan::decide_end_pointer`] reads a compared
/// constant as an address in that object.
const END_REACH: u64 = 0x10000;

/// The one constant start `vn` walks from, and the op that reads it: up
/// through joins, copies, casts, and pointer steps (`PTRADD`, or an `INT_ADD`
/// of a constant). `None` when `vn` may come from anywhere else, or from two
/// different constants.
fn walk_start(fd: &Funcdata, vn: VarnodeId, compared: VarnodeId) -> Option<(VarnodeId, OpId)> {
    const LIMIT: usize = 16;
    let mut work = vec![vn];
    let mut seen: Vec<VarnodeId> = Vec::new();
    let mut found: Option<(VarnodeId, OpId)> = None;
    while let Some(cur) = work.pop() {
        if seen.contains(&cur) {
            continue;
        }
        if seen.len() >= LIMIT {
            return None;
        }
        seen.push(cur);
        let def = fd.vbank().get(cur)?.get_def()?;
        let d = fd.obank().get(def)?;
        let inputs: Vec<VarnodeId> = match d.code() {
            OpCode::CPUI_MULTIEQUAL => (0..d.num_input()).filter_map(|i| d.get_in(i)).collect(),
            OpCode::CPUI_COPY | OpCode::CPUI_CAST | OpCode::CPUI_PTRADD => vec![d.get_in(0)?],
            OpCode::CPUI_INT_ADD => {
                let (a, b) = (d.get_in(0)?, d.get_in(1)?);
                if fd.vbank().get(b)?.is_constant() {
                    vec![a]
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        for i in inputs {
            let v = fd.vbank().get(i)?;
            if !v.is_constant() {
                work.push(i);
                continue;
            }
            if i == compared || v.get_offset() == 0 {
                return None;
            }
            match found {
                Some((f, _)) if fd.vbank().get(f)?.get_offset() != v.get_offset() => return None,
                Some(_) => {}
                None => found = Some((i, def)),
            }
        }
    }
    found
}

/// (unlace `elemptr`) Is `vn` the base of the `PTRADD` `op`, indexed by a value
/// the program computes?
fn is_indexed_base(fd: &Funcdata, op: OpId, vn: VarnodeId) -> bool {
    fd.obank().get(op).is_some_and(|o| {
        o.code() == OpCode::CPUI_PTRADD
            && o.get_in(0) == Some(vn)
            && o.get_in(1)
                .and_then(|i| fd.vbank().get(i))
                .is_some_and(|i| !i.is_constant())
    })
}

/// Does `opcode` read its operand as a number rather than as an address?
fn reads_as_number(opcode: OpCode) -> bool {
    crate::inferfuncentry::reads_as_integer(opcode)
}

impl Plan {
    /// Decide whether the pointer-typed constant `vn` (value `off`, read by
    /// `op` at type `ct`) names a global, and record it. Returns the address to
    /// name, and whether the name's address needs a cast to `ct` (the function
    /// reads the address at two pointed-to types), or `None` to keep the
    /// upstream cast.
    pub fn decide(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        vn: VarnodeId,
        op: OpId,
        off: uintb,
        ct: &Rc<Datatype>,
    ) -> Option<(u64, bool)> {
        if !self.on {
            return None;
        }
        let verdict = self.judge(fd, arch, vn, op, off, ct);
        self.trace_verdict(fd, off, ct, &verdict);
        verdict.ok().map(|cast| (off, cast))
    }

    fn trace_verdict(
        &self,
        fd: &Funcdata,
        off: uintb,
        ct: &Rc<Datatype>,
        verdict: &Result<bool, Refusal>,
    ) {
        if self.trace {
            eprintln!(
                "[globalref] {} 0x{off:x} {} {}",
                fd.get_name(),
                ct.get_name(),
                match verdict {
                    Ok(false) => "named",
                    Ok(true) => "named-cast",
                    Err(why) => why.as_str(),
                }
            );
        }
    }

    /// Decide whether the integer constant `vn` of pointer width, which the
    /// function stores to memory or copies into a global as a whole word, is
    /// the address of program data: `ActionConstantPtr::isPointer`'s COPY arm,
    /// whose Symbol a stripped image lacks. The address is named behind a cast to the
    /// constant's own integer type, `dat_4028 = (unsigned long)&dat_4038;`, so
    /// the stored word keeps its type and its value. Refused for a value the
    /// function also reads as a number, outside program data, that looks like a
    /// mask (`isPointer`'s `bit_transitions` filter), or that a Symbol covers.
    pub fn decide_stored_word(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        vn: VarnodeId,
        off: uintb,
        ct: &Rc<Datatype>,
    ) -> Option<u64> {
        if !self.on || !self.words.contains(&vn) {
            return None;
        }
        let verdict = if self.numeric.contains(&off) {
            Err(Refusal::Numeric)
        } else {
            let object = self.pointer_object(off);
            self.mint(fd, arch, off, object).map(|_| true)
        };
        self.trace_verdict(fd, off, ct, &verdict);
        verdict.ok().map(|_| off)
    }

    /// The one sized object a pointer reader of `off` names, so that a name
    /// minted without a pointer type spells the same declaration.
    fn pointer_object(&self, off: uintb) -> Option<Rc<Datatype>> {
        self.pointees.get(&off).and_then(Seen::object).filter(|t| {
            !matches!(
                t.get_metatype(),
                type_metatype::TYPE_VOID | type_metatype::TYPE_CODE | type_metatype::TYPE_SPACEBASE
            )
        })
    }

    fn judge(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        vn: VarnodeId,
        op: OpId,
        off: uintb,
        ct: &Rc<Datatype>,
    ) -> Result<bool, Refusal> {
        if off == 0
            || ct.get_metatype() != type_metatype::TYPE_PTR
            || ct.get_word_size().unwrap_or(1) != 1
        {
            return Err(Refusal::NotAPointer);
        }
        if fd.vbank().get(vn).map(|v| v.get_size()) != Some(ct.get_size()) {
            return Err(Refusal::NotAPointer);
        }
        let pointee = ct.get_ptr_to().ok_or(Refusal::NotAPointer)?;
        if matches!(
            pointee.get_metatype(),
            type_metatype::TYPE_CODE | type_metatype::TYPE_SPACEBASE
        ) {
            return Err(Refusal::Code);
        }
        if !in_ranges(&arch.globalref_ranges, off) {
            return Err(Refusal::OutsideData);
        }
        if self.numeric.contains(&off) {
            return Err(Refusal::Numeric);
        }
        // Two pointed-to types at one address (`char *` for a callee, `unsigned
        // char *` for a walk) say nothing about the object itself: it is declared
        // as the one type the function reads it at directly, else as a byte, and
        // every reader that names another type converts its address by a cast.
        let seen = self.pointees.get(&off).ok_or(Refusal::NotAPointer)?;
        let conflict = matches!(seen, Seen::Conflict);
        let object = match seen.object() {
            Some(object) => {
                if matches!(
                    object.get_metatype(),
                    type_metatype::TYPE_CODE | type_metatype::TYPE_SPACEBASE
                ) {
                    return Err(Refusal::Code);
                }
                (object.get_metatype() != type_metatype::TYPE_VOID).then_some(object)
            }
            None => None,
        };
        if pointee.get_metatype() == type_metatype::TYPE_VOID && !void_reader_converts(fd, op, vn) {
            return Err(Refusal::VoidReader);
        }
        let decl_type = self.mint(fd, arch, off, object)?;
        Ok(conflict
            && pointee.get_metatype() != type_metatype::TYPE_VOID
            && !same_type(&pointee, &decl_type))
    }

    /// Record the unnamed global at `off` as an object of type `object`, or,
    /// with none, of the one type this function reads it at directly, else of
    /// the unknown byte; refused where a Symbol covers it or a direct access
    /// reads its storage at another width or type. Returns the declared type.
    fn mint(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        off: uintb,
        object: Option<Rc<Datatype>>,
    ) -> Result<Rc<Datatype>, Refusal> {
        let space = Rc::clone(
            arch.manage()
                .get_default_data_space()
                .ok_or(Refusal::OutsideData)?,
        );
        let addr = Address::new(space, off);
        let invalid = Address::new_invalid();
        if fd
            .get_arch()
            .query_container_global(&addr, 1, &invalid)
            .is_some()
        {
            return Err(Refusal::Symbol);
        }
        let (decl_type, unknown) = if let Some(object) = object {
            (object, false)
        } else {
            match self.direct_type_at(off) {
                Some(read) => (read, false),
                _ => {
                    let byte = arch
                        .types_impl()
                        .get_base(1, type_metatype::TYPE_UNKNOWN)
                        .map_err(|_| Refusal::NotAPointer)?;
                    (byte, true)
                }
            }
        };
        let size = decl_type.get_size().max(1) as u64;
        // (unlace `elemptr`) An indexed address is an array only where the function
        // does not also read or write its first element by name: that name would
        // be the array. It is then the scalar's address, `(&dat_5c000)[i]`.
        let array = self.indexed.contains(&off)
            && !unknown
            && !self.direct.iter().any(|d| overlaps(d, off, size));
        let rt = crate::printc::RealTypeCtx::from_arch(arch, crate::lang::OutLang::C);
        if let Some(d) = self.direct.iter().find(|d| {
            overlaps(d, off, size)
                && !same_object(d, off, size, &decl_type)
                && !same_declaration(d, off, size, &decl_type, &rt)
        }) {
            if self.trace {
                eprintln!(
                    "[globalref-direct] {} 0x{off:x} decl={}:{} direct=0x{:x}:{}:{}",
                    fd.get_name(),
                    decl_type.get_name(),
                    size,
                    d.start,
                    d.size,
                    d.ty.get_name()
                );
            }
            return Err(Refusal::DirectAccess);
        }
        let minted = self.minted.entry(off).or_insert(Minted {
            decl_type,
            unknown,
            array,
        });
        Ok(Rc::clone(&minted.decl_type))
    }

    /// Decide whether the pointer-typed constant `vn` (value `off`, type `ct`),
    /// which `op` compares with a pointer that walks an object from that
    /// object's named start, is an address past the start of that object: the
    /// end of a table a loop stops at, `v16 != (unsigned long *)0x3d28` for a
    /// 13-entry table at 0x3cc0, which may lie one past the object's end and so
    /// outside every section of program data. Returns the start, the element
    /// index (`&dat_3cc0 + 0xd`), and whether the start's address needs a cast to
    /// `ct`.
    pub fn decide_end_pointer(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        vn: VarnodeId,
        op: OpId,
        off: uintb,
        ct: &Rc<Datatype>,
    ) -> Option<(u64, u64, bool)> {
        if !self.on || self.numeric.contains(&off) {
            return None;
        }
        let o = fd.obank().get(op)?;
        if !matches!(
            o.code(),
            OpCode::CPUI_INT_EQUAL
                | OpCode::CPUI_INT_NOTEQUAL
                | OpCode::CPUI_INT_LESS
                | OpCode::CPUI_INT_LESSEQUAL
        ) || o.num_input() != 2
        {
            return None;
        }
        let pointee = ct.get_ptr_to()?;
        let elem = u64::try_from(pointee.get_size()).ok().filter(|&s| s > 0)?;
        if ct.get_word_size().unwrap_or(1) != 1
            || matches!(
                pointee.get_metatype(),
                type_metatype::TYPE_VOID | type_metatype::TYPE_CODE | type_metatype::TYPE_SPACEBASE
            )
        {
            return None;
        }
        let other = o.get_in(1 - o.get_slot(vn))?;
        let (base, base_op) = walk_start(fd, other, vn)?;
        let b = fd.vbank().get(base)?;
        let start = b.get_offset();
        let bct = Rc::clone(b.get_type_read_facing(base_op));
        if start >= off
            || (off - start) % elem != 0
            || off - start > END_REACH
            || bct.get_metatype() != type_metatype::TYPE_PTR
            || !bct.get_ptr_to().is_some_and(|t| same_type(&t, &pointee))
        {
            return None;
        }
        let (start, cast) = self.decide(fd, arch, base, base_op, start, &bct)?;
        Some((start, (off - start) / elem, cast))
    }

    /// (unlace `dataret`) Decide whether the integer constant `vn`, the base term
    /// of a sum the function uses as a pointer, names a global: the address to
    /// name behind a cast to the constant's own integer type, or `None`. A sum
    /// used as a `void *` says nothing of the element: the global is declared
    /// like a `void *` use, and the integer cast is the only conversion.
    pub fn decide_sum_term(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        vn: VarnodeId,
        op: OpId,
        off: uintb,
    ) -> Option<u64> {
        if !self.on || !self.sums.contains(&vn) || spelled_in_pic(fd, op, off) {
            return None;
        }
        let ptr = added_base_pointer(fd, vn, op)?;
        if ptr
            .get_ptr_to()
            .is_some_and(|t| t.get_metatype() != type_metatype::TYPE_VOID)
        {
            return self
                .decide(fd, arch, vn, op, off, &ptr)
                .map(|(addr, _)| addr);
        }
        let verdict = if !in_ranges(&arch.globalref_ranges, off) {
            Err(Refusal::OutsideData)
        } else if self.numeric.contains(&off) {
            Err(Refusal::Numeric)
        } else {
            let object = self.pointer_object(off);
            self.mint(fd, arch, off, object).map(|_| false)
        };
        self.trace_verdict(fd, off, &ptr, &verdict);
        verdict.ok().map(|_| off)
    }

    /// Does this function read or write the unnamed object `dat_<off>` directly,
    /// and use `off` only as an address? A pointer-typed constant `decide`
    /// refused at `off` is then that object's address behind the constant's own
    /// pointer type, `((char *)&dat_4018)[v2]` beside `dat_4018 = ...` at another
    /// type: the header declares `dat_4018` for the direct access, and the bare
    /// `(char *)0x4018` is wrong wherever the image is not loaded at its link
    /// address. A constant the function also reads as a number keeps its value.
    pub fn accesses_directly(&self, off: u64) -> bool {
        self.on
            && !self.numeric.contains(&off)
            && self.direct.iter().any(|d| d.unnamed && d.start == off)
    }

    /// (unlace `elemptr`) Is the global this function names at `addr` an array,
    /// printed by its name alone?
    pub fn is_array(&self, addr: u64) -> bool {
        self.minted.get(&addr).is_some_and(|m| m.array)
    }
}

impl Plan {
    /// The unnamed program data this function reads or writes directly, by
    /// start and type: the `dat_<addr>` it prints that are not addresses taken.
    pub fn direct_objects(&self) -> impl Iterator<Item = (u64, &Rc<Datatype>, bool)> + '_ {
        self.declared_directs().map(|d| (d.start, &d.ty, d.elem))
    }

    fn declared_directs(&self) -> impl Iterator<Item = &Direct> + '_ {
        self.direct.iter().filter(|d| {
            d.unnamed && self.widened(d.start, d.size).is_none() && !self.typed_elsewhere(d)
        })
    }

    /// [`Self::direct_objects`] as the body's C printed them: the plan sees every varnode
    /// at the address (the copy a call carries along, a value no statement prints, the
    /// phi a loop merges), and each has the type its own producer gave it, so one global
    /// the C names once looked like an object read at two types, which no header can
    /// declare. Where `printed` says the C spelled at least one access at a start, only
    /// those accesses declare it; a start none of whose accesses is known to be printed
    /// keeps all of them.
    pub fn printed_direct_objects<'a>(
        &'a self,
        printed: &'a dyn Fn(VarnodeId) -> bool,
    ) -> impl Iterator<Item = (u64, &'a Rc<Datatype>, bool)> + 'a {
        let seen: HashSet<u64> = self
            .declared_directs()
            .filter(|d| !d.elem && printed(d.vn))
            .map(|d| d.start)
            .collect();
        // The accesses of one start and width are one storage, so one HighVariable, and
        // the C types its name by the member that ranks best (`getTypeRepresentative`):
        // an undefined word beside a float is the float.
        let mut chosen: Vec<&Direct> = Vec::new();
        for d in self
            .declared_directs()
            .filter(move |d| d.elem || !seen.contains(&d.start) || printed(d.vn))
        {
            match chosen
                .iter_mut()
                .find(|c| !c.elem && !d.elem && c.start == d.start && c.size == d.size)
            {
                Some(c) => {
                    // The vector a 16-byte access names ranks before the byte array that
                    // stands for the same bytes (`vectorvote`).
                    let ranks_first = match crate::vectorvote::order(&d.ty, &c.ty) {
                        Some(order) => order == std::cmp::Ordering::Less,
                        None => 0 > d.ty.type_order_formal(&c.ty).unwrap_or(0),
                    };
                    if ranks_first {
                        *c = d;
                    }
                }
                None => chosen.push(d),
            }
        }
        chosen.into_iter().map(|d| (d.start, &d.ty, d.elem))
    }

    /// An untyped access (a value a call carries along, or a read printed only
    /// as `(unsigned long)dat_4090`) beside an integer or pointer access of the
    /// same object the body does print at its type (`dat_4090 = p;`): the
    /// untyped one compiles against that type and keeps its bits, so the header
    /// declares that one.
    fn typed_elsewhere(&self, d: &Direct) -> bool {
        d.untyped
            && self.direct.iter().any(|o| {
                !o.untyped
                    && o.unnamed
                    && o.start == d.start
                    && o.size == d.size
                    && bit_scalar(&o.ty)
            })
    }

    /// The type of the wider object an unnamed direct read of `size` bytes at
    /// `off` truncates, which the body then prints as `(T)dat_<off>`.
    ///
    /// One unnamed integer this function reads at a narrower width than it
    /// stores or reads it at (clang's `mov eax,[b]; and eax,[c]; mov [b],rax`
    /// for `uint64_t b; b &= c;`) would otherwise be `dat_4018` at two types,
    /// which the header cannot declare. On a little-endian image the narrow
    /// read is the low bytes of the wide object, so it is the wide one under
    /// a truncating cast. Every direct access over the wide object must be
    /// unnamed integer storage that starts at `off` and is no narrower than the
    /// wide one unless it is only read (a narrow store is not a cast), or that
    /// lies inside the wide object from a later start, where the header names it
    /// as a view of the object (`pieceviews`).
    pub fn widened(&self, off: u64, size: u64) -> Option<Rc<Datatype>> {
        if !self.on || !self.little_endian {
            return None;
        }
        let wide = self
            .direct
            .iter()
            .filter(|d| d.start == off)
            .max_by_key(|d| d.size)?;
        if wide.size <= size
            || !self
                .direct
                .iter()
                .any(|d| d.start == off && d.size == size && !d.stored)
        {
            return None;
        }
        let integer = |d: &Direct| {
            matches!(
                d.ty.get_metatype(),
                type_metatype::TYPE_INT | type_metatype::TYPE_UINT | type_metatype::TYPE_UNKNOWN
            )
        };
        self.direct
            .iter()
            .filter(|d| overlaps(d, off, wide.size))
            .all(|d| {
                d.unnamed
                    && !d.elem
                    && integer(d)
                    && if d.start == off {
                        d.size == wide.size || !d.stored
                    } else {
                        // A piece inside the wide object: the header names it as a view
                        // of the object, which is what its own accesses read and write.
                        d.start > off && d.start.saturating_add(d.size) <= off + wide.size
                    }
            })
            .then(|| Rc::clone(&wide.ty))
    }

    /// (unlace `elemptr`) The type a project header declares the global at `off`
    /// as, when no symbol names it and the rule typed it an element pointer:
    /// the one type this function reads and writes it at.
    pub fn declared_type(&self, off: u64) -> Option<Rc<Datatype>> {
        if !self
            .direct
            .iter()
            .filter(|d| overlaps(d, off, 1))
            .all(|d| d.unnamed && d.elem)
        {
            return None;
        }
        self.direct_type_at(off)
    }

    /// The one type this function reads or writes the storage at `off` at,
    /// when every direct access that touches it starts there at that type.
    fn direct_type_at(&self, off: u64) -> Option<Rc<Datatype>> {
        let mut found: Option<&Direct> = None;
        for d in self.direct.iter().filter(|d| overlaps(d, off, 1)) {
            match found {
                None if d.start == off => found = Some(d),
                Some(f) if d.start == off && d.size == f.size && same_type(&d.ty, &f.ty) => {}
                _ => return None,
            }
        }
        found.map(|d| Rc::clone(&d.ty))
    }
}

/// Why a pointer-typed constant keeps its cast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Not a byte-addressed data pointer the size of the constant.
    NotAPointer,
    /// A pointer to code.
    Code,
    /// No section the loader classifies as program data holds the address.
    OutsideData,
    /// The function also reads the value as a number.
    Numeric,
    /// A `void *` reader for which the declared object's pointer does not convert.
    VoidReader,
    /// A global Symbol already covers the address.
    Symbol,
    /// The function reads or writes the storage directly at another width or type.
    DirectAccess,
}

impl Refusal {
    /// The trace spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::NotAPointer => "not-a-pointer",
            Refusal::Code => "code",
            Refusal::OutsideData => "outside-data",
            Refusal::Numeric => "numeric",
            Refusal::VoidReader => "void-reader",
            Refusal::Symbol => "symbol",
            Refusal::DirectAccess => "direct-access",
        }
    }
}

pub use crate::rangeutil::in_ranges;

fn overlaps(d: &Direct, off: u64, size: u64) -> bool {
    d.start < off.saturating_add(size) && off < d.start.saturating_add(d.size)
}

/// Is the direct access `d` a read or write of exactly the object `off` names,
/// at a type that spells the same C type as `ty`? A wider unknown is the
/// unsigned integer of its size on every surface; a one-byte unknown is `char`
/// on one and `unsigned char` on another, so it matches only itself.
fn same_object(d: &Direct, off: u64, size: u64, ty: &Rc<Datatype>) -> bool {
    if d.start != off || d.size != size {
        return false;
    }
    same_type(&d.ty, ty)
        || (d.ty.get_metatype() == type_metatype::TYPE_UNKNOWN
            && ty.get_metatype() == type_metatype::TYPE_UINT
            && ty.get_size() == d.ty.get_size()
            && ty.get_size() > 1)
}

/// Is the direct access `d`, of unknown type, a read or write of exactly the
/// object `off` names, where this surface declares both types alike? The
/// header declares an object by its text, so a one-byte unknown that `rt`
/// spells `char` is the `char` a pointer names there.
fn same_declaration(
    d: &Direct,
    off: u64,
    size: u64,
    ty: &Rc<Datatype>,
    rt: &crate::printc::RealTypeCtx,
) -> bool {
    d.start == off && d.size == size && spelled_alike(&d.ty, ty, rt)
}

/// Is the unknown `a` declared exactly as `b` on the surface `rt`?
fn spelled_alike(a: &Rc<Datatype>, b: &Rc<Datatype>, rt: &crate::printc::RealTypeCtx) -> bool {
    a.get_metatype() == type_metatype::TYPE_UNKNOWN
        && a.get_size() == b.get_size()
        && crate::printc::declaration_text(a, "x", rt.clone())
            == crate::printc::declaration_text(b, "x", rt.clone())
}

fn same_type(a: &Rc<Datatype>, b: &Rc<Datatype>) -> bool {
    Rc::ptr_eq(a, b) || a.type_order(b).map(|o| o == 0).unwrap_or(false)
}

/// Is `ct` a pointer to `void`?
fn is_void_pointer(ct: &Datatype) -> bool {
    ct.get_metatype() == type_metatype::TYPE_PTR
        && ct
            .get_ptr_to()
            .is_some_and(|p| p.get_metatype() == type_metatype::TYPE_VOID)
}

/// For a `void *` constant: does the reader convert any object pointer to
/// `void *` exactly as the cast did? An argument, a returned value, a value
/// stored or copied into `void *` storage, and an equality test against another
/// `void *` do; anything else keeps the cast.
fn void_reader_converts(fd: &Funcdata, op: OpId, vn: VarnodeId) -> bool {
    let Some(o) = fd.obank().get(op) else {
        return false;
    };
    let slot = o.get_slot(vn);
    let ty_of = |v: Option<VarnodeId>| {
        v.and_then(|v| fd.vbank().get(v))
            .map(|v| Rc::clone(v.get_type()))
    };
    match o.code() {
        OpCode::CPUI_CALL | OpCode::CPUI_CALLIND | OpCode::CPUI_RETURN => slot >= 1,
        OpCode::CPUI_CALLOTHER => {
            fd.get_arch()
                .unlace_options
                .get::<crate::repstring::RepString>()
                .0
                && crate::repstring::input_type(fd, op, slot).is_some()
        }
        OpCode::CPUI_COPY => ty_of(o.get_out()).is_some_and(|t| is_void_pointer(&t)),
        OpCode::CPUI_STORE => {
            slot == 2
                && ty_of(o.get_in(1)).is_some_and(|t| {
                    t.get_metatype() == type_metatype::TYPE_PTR
                        && t.get_ptr_to().is_some_and(|p| is_void_pointer(&p))
                })
        }
        OpCode::CPUI_INT_EQUAL | OpCode::CPUI_INT_NOTEQUAL => {
            let other = o.get_in(1 - slot);
            other
                .and_then(|v| fd.vbank().get(v))
                .is_some_and(|v| is_void_pointer(v.get_type_read_facing(op)))
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "globalref/tests.rs"]
mod tests;
