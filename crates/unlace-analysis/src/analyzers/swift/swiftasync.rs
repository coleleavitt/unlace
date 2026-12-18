//! (unlace `swiftasync`) Swift `async` functions as chains of partial functions.
//!
//! swiftc splits an `async` function at each suspension point (IRGen's
//! coroutine lowering, `lib/IRGen/GenCall.cpp`, `GenFunc.cpp`) into its entry
//! and one resume partial per suspension: `…TQn_` continues after an awaited
//! call returns, `…TYn_` after the task was suspended (`docs/ABI/Mangling.rst`;
//! one counter numbers both kinds). The pieces share one frame, the async
//! context the `swiftasync` register points at (x22 on arm64, r14 on
//! x86-64), whose first two words are the caller's context and the function
//! that resumes it (`AsyncContext`, `include/swift/ABI/Task.h`). A piece ends
//! in a tail branch that leaves the task:
//!
//! * an awaited call allocates the callee's context (`swift_task_alloc`),
//!   stores the frame and the resume partial in its first two words and
//!   branches to the callee with that context in the register. The partial
//!   is entered when the callee returns, with the callee's context in the
//!   register; its first word is the frame (`ldr x19, [x22]`).
//! * a continuation or a runtime suspension (`swift_continuation_await`,
//!   `swift_task_future_wait`, `swift_asyncLet_get`, …) takes a context that
//!   lives in the frame, or the resume function as an argument, and resumes
//!   the same way.
//! * an executor hop passes the resume partial to `swift_task_switch`, which
//!   enters it with the frame itself.
//!
//! The pass reads each function that branches to the task runtime (directly,
//! through its stub, or through a machine-outlined epilogue that ends in that
//! branch). On arm64 a forward data flow over the function's blocks tracks
//! addresses formed with `adr`/`adrp`+`add`, the context `swift_task_alloc`
//! returns, and the incoming context and its first word with a byte offset;
//! a short straight-line outlined body (`ldr x19, [x22]; ret`) is evaluated in
//! place. On x86-64 the same stores and branches are matched as instruction
//! patterns around each `lea` of a function entry. Every suspension point
//! found becomes an edge from the piece to its resume partial; the pieces no
//! edge enters are the entries, and each one's chain is what its edges reach.
//! Symbols (`…TQn_`/`…TYn_` of a kept symbol table) decide membership and
//! numbering where present; a stripped chain is numbered in address order,
//! which is the order swiftc emits its partials in.
//!
//! Every access through the frame (the register in the entry and the `TY`
//! partials, the context's first word in the `TQ` partials) is a slot of the
//! frame the chain shares. The async function pointer record (`…Tu`: a
//! relative pointer to the entry and the context size) gives the frame's size.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use object::read::{Object, ObjectSection, ObjectSymbol};
use smallvec::SmallVec;

use crate::pass::{
    AnalysisCtx, AnalysisOutput, AnalysisPass, AsyncAwait, AsyncChainFact, AsyncPartialFact,
    AsyncSiteFact, Phase,
};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct SwiftAsyncPass;

impl AnalysisPass for SwiftAsyncPass {
    fn phase(&self) -> Phase {
        Phase::P1
    }

    fn id(&self) -> &'static str {
        "swiftasync"
    }

    fn run(&self, ctx: &AnalysisCtx) -> AnalysisOutput {
        let mut out = AnalysisOutput::default();
        if let Some(img) = Image::of(ctx.file, ctx.bytes) {
            out.swift_async = img.chains();
        }
        out
    }
}

impl<'a> Image<'a> {
    /// The image of `file`, or `None` for an architecture the pass does not
    /// read or an image that imports no task runtime.
    pub fn of(file: &'a object::File<'a>, bytes: &[u8]) -> Option<Image<'a>> {
        let arm64 = match file.architecture() {
            object::Architecture::Aarch64 => true,
            object::Architecture::X86_64 => false,
            _ => return None,
        };
        let resolved = crate::loader::format::resolve_imports(file, bytes);
        let runtime: HashMap<u64, Runtime> = super::import_call_targets(file, bytes, &resolved)
            .into_iter()
            .filter_map(|(addr, name)| Some((addr, Runtime::of(&name)?)))
            .collect();
        if runtime.is_empty() {
            return None;
        }
        let code: Vec<(u64, &[u8])> = file
            .sections()
            .filter(|s| s.kind() == object::SectionKind::Text)
            .filter_map(|s| Some((s.address(), s.data().ok()?)))
            .collect();
        let symbols: Vec<(u64, String)> = file
            .symbols()
            .filter(|s| s.kind() == object::SymbolKind::Text && s.is_definition())
            .filter_map(|s| Some((s.address(), s.name().ok()?.to_string())))
            .collect();
        let mut starts = crate::entry::collect_entries(file, bytes);
        starts.extend(crate::entry::existing_function_addrs(file, bytes));
        starts.extend(symbols.iter().map(|(a, _)| *a));
        starts.sort_unstable();
        starts.dedup();
        Some(Image {
            arm64,
            code,
            starts,
            runtime,
            symbols,
            context_sizes: context_sizes(file),
        })
    }
}

/// What a task-runtime entry point does to the calling task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Runtime {
    /// `swift_task_alloc`: a callee's context.
    Alloc,
    /// `swift_task_switch`: resume on another executor.
    Switch,
    /// A runtime suspension the task resumes from in a context of the frame
    /// (`swift_continuation_await`, `swift_task_future_wait`, …).
    Suspend(String),
}

impl Runtime {
    pub fn of(import: &str) -> Option<Runtime> {
        let name = import.trim_start_matches('_');
        match name {
            "swift_task_alloc" => Some(Runtime::Alloc),
            "swift_task_switch" => Some(Runtime::Switch),
            "swift_continuation_await" => Some(Runtime::Suspend(name.to_string())),
            _ => super::swiftconcurrency::CONCURRENCY
                .iter()
                .any(|e| e.name == name && e.context.is_some())
                .then(|| Runtime::Suspend(name.to_string())),
        }
    }
}

/// Does the runtime suspension `name` resume its partial with the context it
/// was handed (`TQ`), rather than the frame (`TY`, `async let`)?
fn resumes_with_callee(name: &str) -> bool {
    !name.starts_with("swift_asyncLet_")
}

/// The image as the pass reads it.
pub struct Image<'a> {
    pub arm64: bool,
    /// The text sections, `(address, bytes)`.
    pub code: Vec<(u64, &'a [u8])>,
    /// Every function entry, sorted.
    pub starts: Vec<u64>,
    /// The task runtime's stubs (PLT entries), by address.
    pub runtime: HashMap<u64, Runtime>,
    /// The defined text symbols, `(address, mangled name)`.
    pub symbols: Vec<(u64, String)>,
    /// The context size of each `async` function an async function pointer
    /// record states, by entry.
    pub context_sizes: HashMap<u64, u32>,
}

/// The largest function body the pass reads, in bytes.
const MAX_BODY: u64 = 1 << 18;

/// A suspension point found in one function.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edge {
    pub site: u64,
    pub resume: u64,
    /// The resume partial is entered with the callee's (or a runtime)
    /// context whose first word is the frame (`TQ`), not the frame (`TY`).
    pub after_call: bool,
    pub awaits: AsyncAwait,
}

/// What one function's scan found.
#[derive(Default, Debug)]
pub struct FuncScan {
    pub edges: BTreeSet<Edge>,
    /// Accesses through the incoming context (`[0]`) and through its first
    /// word (`[1]`): `(offset, size)` to the number of accesses.
    pub slots: [BTreeMap<(i64, u32), u32>; 2],
    /// The slots (as in [`Self::slots`]) a `swift_task_alloc` result is
    /// stored in: where the frame keeps a callee's context.
    pub context_slots: [BTreeSet<i64>; 2],
}

impl Image<'_> {
    fn bytes_at(&self, addr: u64, len: usize) -> Option<&[u8]> {
        let (base, data) = self
            .code
            .iter()
            .find(|(lo, d)| addr >= *lo && addr - lo < d.len() as u64)?;
        let off = (addr - base) as usize;
        data.get(off..off.checked_add(len)?)
    }

    fn word(&self, addr: u64) -> Option<u32> {
        let b = self.bytes_at(addr, 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn is_code(&self, addr: u64) -> bool {
        self.code
            .iter()
            .any(|(lo, d)| addr >= *lo && addr - lo < d.len() as u64)
    }

    fn is_start(&self, addr: u64) -> bool {
        self.starts.binary_search(&addr).is_ok()
    }

    /// The function containing `addr` and where it ends.
    fn function_at(&self, addr: u64) -> Option<(u64, u64)> {
        let i = self.starts.partition_point(|&s| s <= addr).checked_sub(1)?;
        let start = self.starts[i];
        let end = self
            .starts
            .get(i + 1)
            .copied()
            .unwrap_or(u64::MAX)
            .min(start.saturating_add(MAX_BODY));
        (addr < end).then_some((start, end))
    }

    /// Every function that branches to the task runtime, directly or through
    /// a short outlined body that ends in such a branch.
    fn candidates(&self) -> Vec<u64> {
        let mut targets: HashSet<u64> = self.runtime.keys().copied().collect();
        let mut funcs = BTreeSet::new();
        for round in 0..2 {
            let mut thunks = Vec::new();
            self.each_branch(|site, target, tail| {
                if !targets.contains(&target) {
                    return;
                }
                if let Some((start, _)) = self.function_at(site) {
                    funcs.insert(start);
                    if round == 0 && tail && self.straight_line(start, site) {
                        thunks.push(start);
                    }
                }
            });
            if thunks.is_empty() {
                break;
            }
            targets.extend(thunks);
        }
        funcs.into_iter().collect()
    }

    /// Call `f(site, target, is_tail)` for every direct branch of the text.
    fn each_branch(&self, mut f: impl FnMut(u64, u64, bool)) {
        for (base, data) in &self.code {
            if self.arm64 {
                for (i, w) in data.chunks_exact(4).enumerate() {
                    let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                    if matches!(w & 0xfc00_0000, 0x9400_0000 | 0x1400_0000) {
                        let at = base + 4 * i as u64;
                        f(at, branch26(at, w), w & 0x8000_0000 == 0);
                    }
                }
            } else {
                for off in 0..data.len().saturating_sub(4) {
                    if matches!(data[off], 0xe8 | 0xe9) {
                        let at = base + off as u64;
                        f(at, rel32(at, data, off), data[off] == 0xe9);
                    }
                }
            }
        }
    }

    /// Is `[start, site)` a few instructions with no branch, so that a branch
    /// into `start` reaches `site`?
    fn straight_line(&self, start: u64, site: u64) -> bool {
        if site - start > 48 {
            return false;
        }
        if !self.arm64 {
            return site - start <= 16;
        }
        (start..site)
            .step_by(4)
            .all(|a| self.word(a).is_some_and(|w| !is_branch(w)))
    }

    /// Every suspension point of every candidate function, and their slots.
    pub fn scan(&self) -> BTreeMap<u64, FuncScan> {
        let mut out = BTreeMap::new();
        for start in self.candidates() {
            let Some((_, end)) = self.function_at(start) else {
                continue;
            };
            let scan = if self.arm64 {
                self.scan_arm64(start, end)
            } else {
                self.scan_x86_64(start, end)
            };
            out.insert(start, scan);
        }
        out
    }

    /// The `(root, index, after_call)` a kept `…TQn_`/`…TYn_` symbol states
    /// for each partial, by address.
    fn named_partials(&self) -> HashMap<u64, (u64, u32, bool)> {
        let by_name: HashMap<&str, u64> =
            self.symbols.iter().map(|(a, n)| (n.as_str(), *a)).collect();
        self.symbols
            .iter()
            .filter_map(|(addr, name)| {
                let (root, index, after_call) = partial_suffix(name)?;
                Some((*addr, (*by_name.get(root)?, index, after_call)))
            })
            .collect()
    }

    /// The chains, in entry address order.
    pub fn chains(&self) -> Vec<AsyncChainFact> {
        let scans = self.scan();
        let named = self.named_partials();
        let mut next: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        let mut entered: HashMap<u64, bool> = HashMap::new();
        for (&func, scan) in &scans {
            for e in &scan.edges {
                if e.resume == func {
                    continue;
                }
                next.entry(func).or_default().push(e.resume);
                entered.entry(e.resume).or_insert(e.after_call);
            }
        }
        let mut root_of: BTreeMap<u64, u64> = named.iter().map(|(&p, &(r, ..))| (p, r)).collect();
        let mut roots: BTreeSet<u64> = named.values().map(|&(r, ..)| r).collect();
        roots.extend(
            next.keys()
                .filter(|f| !entered.contains_key(f) && !named.contains_key(f)),
        );
        for &root in &roots {
            let mut work = vec![root];
            let mut seen = HashSet::from([root]);
            while let Some(f) = work.pop() {
                for &r in next.get(&f).into_iter().flatten() {
                    if r == root || roots.contains(&r) || !seen.insert(r) {
                        continue;
                    }
                    match root_of.get(&r) {
                        Some(&owner) if owner != root => continue,
                        Some(_) => {}
                        None => {
                            root_of.insert(r, root);
                        }
                    }
                    work.push(r);
                }
            }
        }
        let mut members: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        for (&p, &r) in &root_of {
            members.entry(r).or_default().push(p);
        }
        let mut out = Vec::new();
        for (root, mut parts) in members {
            parts.sort_unstable();
            let all_named = parts.iter().all(|p| named.contains_key(p));
            let mut partials: Vec<AsyncPartialFact> = parts
                .iter()
                .enumerate()
                .map(|(k, &addr)| {
                    let (index, after_call) = match named.get(&addr) {
                        Some(&(_, index, after_call)) if all_named => (index, after_call),
                        Some(&(_, _, after_call)) => (k as u32 + 1, after_call),
                        None => (k as u32 + 1, entered.get(&addr).copied().unwrap_or(true)),
                    };
                    AsyncPartialFact {
                        addr,
                        index,
                        after_call,
                    }
                })
                .collect();
            partials.sort_by_key(|p| (p.index, p.addr));
            let mut sites = Vec::new();
            let mut counts: BTreeMap<(i64, u32), u32> = BTreeMap::new();
            let mut contexts: BTreeSet<i64> = BTreeSet::new();
            let frame_depth = |addr: u64| {
                partials
                    .iter()
                    .find(|p| p.addr == addr)
                    .map_or(0, |p| usize::from(p.after_call))
            };
            for &func in std::iter::once(&root).chain(parts.iter()) {
                let Some(scan) = scans.get(&func) else {
                    continue;
                };
                for e in &scan.edges {
                    if parts.binary_search(&e.resume).is_ok() {
                        sites.push(AsyncSiteFact {
                            func,
                            site: e.site,
                            resume: e.resume,
                            awaits: e.awaits.clone(),
                        });
                    }
                }
                for (&k, &n) in &scan.slots[frame_depth(func)] {
                    *counts.entry(k).or_default() += n;
                }
                contexts.extend(&scan.context_slots[frame_depth(func)]);
            }
            sites.sort();
            sites.dedup();
            let slots = frame_slots(&counts, self.context_sizes.get(&root).copied());
            let context_slots = slots
                .iter()
                .filter(|&&(off, size)| size == 8 && contexts.contains(&i64::from(off)))
                .map(|&(off, _)| off)
                .collect();
            out.push(AsyncChainFact {
                root,
                context_reg: if self.arm64 { "x22" } else { "R14" },
                context_size: self.context_sizes.get(&root).copied(),
                slots,
                context_slots,
                partials,
                sites,
            });
        }
        out
    }
}

/// The frame's slots past its 16-byte header from every access: at each
/// offset the size most accesses use (the larger on a tie), then in offset
/// order each slot that does not overlap the one before it.
fn frame_slots(counts: &BTreeMap<(i64, u32), u32>, size: Option<u32>) -> Vec<(u32, u32)> {
    let mut best: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    for (&(off, len), &n) in counts {
        let Ok(off) = u32::try_from(off) else {
            continue;
        };
        if off < 16 || size.is_some_and(|s| off.saturating_add(len) > s) {
            continue;
        }
        let e = best.entry(off).or_insert((len, n));
        if (n, len) > (e.1, e.0) {
            *e = (len, n);
        }
    }
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (off, (len, _)) in best {
        if out.last().is_none_or(|&(o, l)| o + l <= off) {
            out.push((off, len));
        }
    }
    out
}

/// `(root mangled name, index, after_call)` of a `…TQn_`/`…TYn_` symbol. The
/// index is the demangler's (`TQ0_` is `await_resume_1`).
pub fn partial_suffix(name: &str) -> Option<(&str, u32, bool)> {
    let body = name.strip_suffix('_')?;
    let digits = body.len() - body.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (head, n) = body.split_at(digits);
    let index = if n.is_empty() {
        0
    } else {
        n.parse::<u32>().ok()?.checked_add(1)?
    };
    if let Some(root) = head.strip_suffix("TQ") {
        Some((root, index, true))
    } else {
        head.strip_suffix("TY").map(|root| (root, index, false))
    }
}

/// The context size each async function pointer record (`…Tu`) states, by
/// the function it points at.
fn context_sizes(file: &object::File) -> HashMap<u64, u32> {
    let mut out = HashMap::new();
    for s in file.symbols() {
        let Ok(name) = s.name() else { continue };
        if !name.ends_with("Tu") || !name.trim_start_matches('_').starts_with("$s") {
            continue;
        }
        let addr = s.address();
        let Some(sec) = s
            .section_index()
            .and_then(|i| file.section_by_index(i).ok())
        else {
            continue;
        };
        let Some(off) = addr.checked_sub(sec.address()) else {
            continue;
        };
        let Some(b) = sec
            .data()
            .ok()
            .and_then(|d| d.get(off as usize..off as usize + 8))
        else {
            continue;
        };
        let rel = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let size = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        out.insert(addr.wrapping_add(rel as i64 as u64), size);
    }
    out
}

// ===========================================================================
// arm64
// ===========================================================================

/// A value a register holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Val {
    /// An address formed from the PC (`adr`, `adrp` + `add`).
    Code(u64),
    /// An `adrp` page.
    Page(u64),
    /// A context `swift_task_alloc` returned.
    Fresh,
    /// The incoming context (`depth` 0) or its first word (1), plus `off`.
    Ctx { depth: u8, off: i64 },
}

type Vals = SmallVec<[Val; 2]>;

/// How many values a register may hold at once.
const MAX_VALS: usize = 4;

#[derive(Clone, Debug, PartialEq)]
struct State {
    regs: [Vals; 32],
    /// Partials stored in a context's resume slot, waiting for the branch
    /// that leaves the task: `(address, whether the context is fresh)`.
    pending: SmallVec<[(u64, bool); 2]>,
}

impl State {
    fn entry(context: usize) -> State {
        let mut regs: [Vals; 32] = std::array::from_fn(|_| Vals::new());
        regs[context].push(Val::Ctx { depth: 0, off: 0 });
        State {
            regs,
            pending: SmallVec::new(),
        }
    }

    fn get(&self, r: u32) -> &[Val] {
        if r >= 31 { &[] } else { &self.regs[r as usize] }
    }

    fn set(&mut self, r: u32, v: Vals) {
        if r < 31 {
            self.regs[r as usize] = v;
        }
    }

    fn clear(&mut self, r: u32) {
        self.set(r, Vals::new());
    }

    /// Union `other` in; whether anything was added.
    fn join(&mut self, other: &State) -> bool {
        let mut grew = false;
        for (mine, theirs) in self.regs.iter_mut().zip(other.regs.iter()) {
            for v in theirs {
                if !mine.contains(v) && mine.len() < MAX_VALS {
                    mine.push(*v);
                    grew = true;
                }
            }
        }
        for p in &other.pending {
            if !self.pending.contains(p) && self.pending.len() < MAX_VALS {
                self.pending.push(*p);
                grew = true;
            }
        }
        grew
    }

    fn clobber_call(&mut self) {
        for r in 0..19 {
            self.clear(r);
        }
        self.clear(30);
    }
}

/// The target of the arm64 `b`/`bl` word `w` at `at`.
fn branch26(at: u64, w: u32) -> u64 {
    let imm = ((w & 0x03ff_ffff) << 6) as i32 >> 6;
    at.wrapping_add((imm as i64 * 4) as u64)
}

/// The target of the x86-64 `call`/`jmp rel32` whose opcode byte is `data[off]`.
fn rel32(at: u64, data: &[u8], off: usize) -> u64 {
    let b = &data[off + 1..off + 5];
    let rel = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    at.wrapping_add(5).wrapping_add(rel as i64 as u64)
}

fn sext(v: u64, bits: u32) -> i64 {
    ((v << (64 - bits)) as i64) >> (64 - bits)
}

/// The register branch family: 0 `br`, 1 `blr`, 2 `ret`, with their
/// authenticated forms.
fn reg_branch(w: u32) -> Option<u32> {
    (w & 0xfe9f_f000 == 0xd61f_0000).then_some((w >> 21) & 3)
}

fn is_branch(w: u32) -> bool {
    w & 0x7c00_0000 == 0x1400_0000
        || w & 0xff00_0010 == 0x5400_0000
        || w & 0x7e00_0000 == 0x3400_0000
        || w & 0x7e00_0000 == 0x3600_0000
        || reg_branch(w).is_some()
}

/// `orr x29, x29, #0x1000000000000000`: the first instruction of an Apple
/// `async` function, which marks its frame record as an async one.
const ASYNC_FRAME_MARK: u32 = 0xb244_03bd;

/// The control flow of one arm64 word.
enum Flow {
    Next,
    /// A conditional branch within the function, and the next word.
    Fork(u64),
    /// An unconditional branch within the function.
    Jump(u64),
    /// A branch that leaves the task, or a return.
    Stop,
}

/// One memory access's shape: base register, offset, element size, the
/// transfer registers, whether it loads, and the base's writeback.
struct Access {
    base: u32,
    off: i64,
    size: u32,
    regs: SmallVec<[u32; 2]>,
    load: bool,
    gpr: bool,
    writeback: Option<i64>,
}

/// Decode an arm64 load or store with an immediate offset.
fn access(w: u32) -> Option<Access> {
    let rt = w & 31;
    let base = (w >> 5) & 31;
    let v = (w >> 26) & 1 == 1;
    if w & 0x3b00_0000 == 0x3900_0000 {
        let size = (w >> 30) & 3;
        let opc = (w >> 22) & 3;
        let scale = if v { size | ((opc >> 1) << 2) } else { size };
        let load = if v { opc & 1 == 1 } else { opc != 0 };
        return Some(Access {
            base,
            off: (((w >> 10) & 0xfff) as i64) << scale,
            size: 1 << scale,
            regs: SmallVec::from_slice(&[rt]),
            load,
            gpr: !v,
            writeback: None,
        });
    }
    if w & 0x3b20_0000 == 0x3800_0000 {
        let size = (w >> 30) & 3;
        let opc = (w >> 22) & 3;
        let scale = if v { size | ((opc >> 1) << 2) } else { size };
        let load = if v { opc & 1 == 1 } else { opc != 0 };
        let imm = sext(((w >> 12) & 0x1ff) as u64, 9);
        let (off, writeback) = match (w >> 10) & 3 {
            0b01 => (0, Some(imm)),
            0b11 => (imm, Some(imm)),
            _ => (imm, None),
        };
        return Some(Access {
            base,
            off,
            size: 1 << scale,
            regs: SmallVec::from_slice(&[rt]),
            load,
            gpr: !v,
            writeback,
        });
    }
    if w & 0x3a00_0000 == 0x2800_0000 && (w >> 23) & 3 != 0 {
        let opc = (w >> 30) & 3;
        let scale = if v { 2 + opc } else { 2 + (opc >> 1) };
        let imm = sext(((w >> 15) & 0x7f) as u64, 7) << scale;
        let (off, writeback) = match (w >> 23) & 3 {
            0b01 => (0, Some(imm)),
            0b11 => (imm, Some(imm)),
            _ => (imm, None),
        };
        return Some(Access {
            base,
            off,
            size: 1 << scale,
            regs: SmallVec::from_slice(&[rt, (w >> 10) & 31]),
            load: (w >> 22) & 1 == 1,
            gpr: !v,
            writeback,
        });
    }
    None
}

impl Image<'_> {
    fn context_reg(&self) -> usize {
        if self.arm64 { 22 } else { 14 }
    }

    fn scan_arm64(&self, start: u64, end: u64) -> FuncScan {
        let mut scan = FuncScan::default();
        let words: Vec<u32> = (start..end)
            .step_by(4)
            .map_while(|a| self.word(a))
            .collect();
        let end = start + 4 * words.len() as u64;
        let mut incoming: HashMap<u64, State> = HashMap::new();
        for _ in 0..4 {
            let mut changed = false;
            let mut cur = Some(State::entry(self.context_reg()));
            for (i, &w) in words.iter().enumerate() {
                let pc = start + 4 * i as u64;
                if let Some(s) = incoming.get(&pc) {
                    match &mut cur {
                        Some(c) => {
                            c.join(s);
                        }
                        None => cur = Some(s.clone()),
                    }
                }
                let Some(st) = cur.as_mut() else { continue };
                let flow = self.step(st, pc, w, (start, end), &mut scan, 0);
                let target = match flow {
                    Flow::Fork(t) | Flow::Jump(t) => Some(t),
                    _ => None,
                };
                if let Some(t) = target {
                    match incoming.get_mut(&t) {
                        Some(s) => changed |= s.join(st),
                        None => {
                            incoming.insert(t, st.clone());
                            changed = true;
                        }
                    }
                }
                if matches!(flow, Flow::Jump(_) | Flow::Stop) {
                    cur = None;
                }
            }
            if !changed {
                break;
            }
        }
        scan
    }

    /// Evaluate the word `w` at `pc` on `st`.
    fn step(
        &self,
        st: &mut State,
        pc: u64,
        w: u32,
        (start, end): (u64, u64),
        scan: &mut FuncScan,
        depth: u32,
    ) -> Flow {
        let rd = w & 31;
        let rn = (w >> 5) & 31;
        let inside = |t: u64| t >= start && t < end;
        // adr / adrp
        if w & 0x1f00_0000 == 0x1000_0000 {
            let imm = sext(((((w >> 5) & 0x7ffff) << 2) | ((w >> 29) & 3)) as u64, 21);
            let v = if w & 0x8000_0000 == 0 {
                Val::Code(pc.wrapping_add(imm as u64))
            } else {
                Val::Page((pc & !0xfff).wrapping_add((imm << 12) as u64))
            };
            st.set(rd, SmallVec::from_slice(&[v]));
            return Flow::Next;
        }
        // add / sub (immediate, 64-bit)
        if w & 0x1f80_0000 == 0x1100_0000 && w & 0x8000_0000 != 0 && w & 0x2000_0000 == 0 {
            let imm = (((w >> 10) & 0xfff) as i64) << (12 * ((w >> 22) & 1));
            let imm = if w & 0x4000_0000 != 0 { -imm } else { imm };
            let vals: Vals = st
                .get(rn)
                .iter()
                .filter_map(|v| match *v {
                    Val::Page(p) | Val::Code(p) => Some(Val::Code(p.wrapping_add(imm as u64))),
                    Val::Ctx { depth, off } => Some(Val::Ctx {
                        depth,
                        off: off + imm,
                    }),
                    Val::Fresh => None,
                })
                .collect();
            st.set(rd, vals);
            return Flow::Next;
        }
        // mov (orr xD, xzr, xM)
        if w & 0xffe0_ffe0 == 0xaa00_03e0 {
            let v: Vals = st.get((w >> 16) & 31).iter().copied().collect();
            st.set(rd, v);
            return Flow::Next;
        }
        if let Some(a) = access(w) {
            self.memory(st, &a, scan);
            return Flow::Next;
        }
        // bl
        if w & 0xfc00_0000 == 0x9400_0000 {
            let target = branch26(pc, w);
            match self.runtime.get(&target) {
                Some(Runtime::Alloc) => {
                    st.clobber_call();
                    st.set(0, SmallVec::from_slice(&[Val::Fresh]));
                }
                Some(_) => st.clobber_call(),
                None => {
                    if depth > 0 || !self.simulate_call(st, target, scan, depth) {
                        st.clobber_call();
                    }
                }
            }
            return Flow::Next;
        }
        // b
        if w & 0xfc00_0000 == 0x1400_0000 {
            let target = branch26(pc, w);
            if inside(target) {
                return Flow::Jump(target);
            }
            self.tail(st, pc, Some(target), scan, depth);
            return Flow::Stop;
        }
        // b.cond, cbz/cbnz, tbz/tbnz
        let cond = if w & 0xff00_0010 == 0x5400_0000 || w & 0x7e00_0000 == 0x3400_0000 {
            Some(sext(((w >> 5) & 0x7ffff) as u64, 19) * 4)
        } else if w & 0x7e00_0000 == 0x3600_0000 {
            Some(sext(((w >> 5) & 0x3fff) as u64, 14) * 4)
        } else {
            None
        };
        if let Some(off) = cond {
            let target = pc.wrapping_add(off as u64);
            return if inside(target) {
                Flow::Fork(target)
            } else {
                Flow::Next
            };
        }
        match reg_branch(w) {
            Some(0) => {
                self.tail(st, pc, None, scan, depth);
                return Flow::Stop;
            }
            Some(1) => {
                st.clobber_call();
                return Flow::Next;
            }
            Some(_) => return Flow::Stop,
            None => {}
        }
        // Anything else that writes a general register.
        let group = (w >> 25) & 0xf;
        let data_proc = matches!(group, 0b1000 | 0b1001 | 0b0101 | 0b1101);
        let mrs = w & 0xfff0_0000 == 0xd530_0000;
        let ldst = group & 0b0101 == 0b0100;
        if data_proc || mrs || ldst {
            st.clear(rd);
            if ldst && w & 0x3a00_0000 == 0x2800_0000 {
                st.clear((w >> 10) & 31);
            }
        }
        Flow::Next
    }

    fn memory(&self, st: &mut State, a: &Access, scan: &mut FuncScan) {
        let bases: Vals = st.get(a.base).iter().copied().collect();
        for (k, &r) in a.regs.iter().enumerate() {
            let off = a.off + (k as i64) * i64::from(a.size);
            for b in &bases {
                if let Val::Ctx { depth, off: o } = *b {
                    *scan.slots[usize::from(depth.min(1))]
                        .entry((o + off, a.size))
                        .or_default() += 1;
                }
            }
            if a.load {
                if a.gpr {
                    let derefs: Vals = bases
                        .iter()
                        .filter(|b| matches!(b, Val::Ctx { depth: 0, off: 0 }))
                        .filter(|_| off == 0 && a.size == 8)
                        .map(|_| Val::Ctx { depth: 1, off: 0 })
                        .collect();
                    st.set(r, derefs);
                }
            } else if a.gpr && a.size == 8 {
                if st.get(r).contains(&Val::Fresh) {
                    for b in &bases {
                        if let Val::Ctx { depth, off: o } = *b {
                            scan.context_slots[usize::from(depth.min(1))].insert(o + off);
                        }
                    }
                }
                for v in st.get(r).to_vec() {
                    let Val::Code(target) = v else { continue };
                    if !self.is_code(target) {
                        continue;
                    }
                    for b in &bases {
                        let fresh = match *b {
                            Val::Fresh if off == 8 => true,
                            Val::Ctx { .. } => false,
                            _ => continue,
                        };
                        if !st.pending.contains(&(target, fresh)) && st.pending.len() < MAX_VALS {
                            st.pending.push((target, fresh));
                        }
                    }
                }
            }
        }
        if let Some(wb) = a.writeback {
            let moved: Vals = bases
                .iter()
                .filter_map(|b| match *b {
                    Val::Ctx { depth, off } => Some(Val::Ctx {
                        depth,
                        off: off + wb,
                    }),
                    _ => None,
                })
                .collect();
            st.set(a.base, moved);
        }
    }

    /// The branch at `site` leaves the function for `target` (`None`: through
    /// a register). Record the suspension points it completes.
    fn tail(
        &self,
        st: &mut State,
        site: u64,
        target: Option<u64>,
        scan: &mut FuncScan,
        depth: u32,
    ) {
        let mut target = target;
        let calls = st.pending.iter().any(|&(_, fresh)| fresh);
        if let Some(t) = target
            && !self.runtime.contains_key(&t)
            && depth == 0
            && !calls
            && let Some(next) = self.simulate_tail(st, t, scan)
        {
            target = next;
        }
        let runtime = target.and_then(|t| self.runtime.get(&t));
        let pending = std::mem::take(&mut st.pending);
        let mut edge = |resume: u64, after_call: bool, awaits: AsyncAwait| {
            scan.edges.insert(Edge {
                site,
                resume,
                after_call,
                awaits,
            });
        };
        match runtime {
            Some(Runtime::Switch) => {
                for v in st.get(0) {
                    if let Val::Code(r) = *v
                        && self.is_code(r)
                    {
                        edge(r, false, AsyncAwait::Executor);
                    }
                }
            }
            Some(Runtime::Suspend(name)) => {
                let after_call = resumes_with_callee(name);
                for (r, _) in pending {
                    edge(r, after_call, AsyncAwait::Import(name.clone()));
                }
                for reg in 0..8 {
                    for v in st.get(reg) {
                        if let Val::Code(r) = *v
                            && self.is_code(r)
                            && self.is_start(r)
                        {
                            edge(r, after_call, AsyncAwait::Import(name.clone()));
                        }
                    }
                }
            }
            Some(Runtime::Alloc) => {}
            None => {
                let awaits = match target {
                    Some(t) => AsyncAwait::Function(t),
                    None => AsyncAwait::Indirect,
                };
                for (r, fresh) in pending {
                    if fresh {
                        edge(r, true, awaits.clone());
                    }
                }
            }
        }
    }

    /// Evaluate the short straight-line body at `target` a `bl` enters, when
    /// it is one (a machine-outlined sequence ending in `ret`).
    fn simulate_call(&self, st: &mut State, target: u64, scan: &mut FuncScan, depth: u32) -> bool {
        let mut trial = st.clone();
        for k in 0..12u64 {
            let pc = target + 4 * k;
            let Some(w) = self.word(pc) else { return false };
            if reg_branch(w) == Some(2) {
                *st = trial;
                return true;
            }
            if is_branch(w) || w == ASYNC_FRAME_MARK {
                return false;
            }
            self.step(&mut trial, pc, w, (pc, pc), scan, depth + 1);
        }
        false
    }

    /// Evaluate the short straight-line body at `target` a tail branch enters
    /// up to its own tail branch, and return where that one goes (`Some(None)`
    /// through a register).
    fn simulate_tail(
        &self,
        st: &mut State,
        target: u64,
        scan: &mut FuncScan,
    ) -> Option<Option<u64>> {
        let mut trial = st.clone();
        for k in 0..12u64 {
            let pc = target + 4 * k;
            let w = self.word(pc)?;
            if w & 0xfc00_0000 == 0x1400_0000 {
                *st = trial;
                return Some(Some(branch26(pc, w)));
            }
            if reg_branch(w) == Some(0) {
                *st = trial;
                return Some(None);
            }
            if is_branch(w) || w == ASYNC_FRAME_MARK {
                return None;
            }
            self.step(&mut trial, pc, w, (pc, pc), scan, 1);
        }
        None
    }
}

// ===========================================================================
// x86-64
// ===========================================================================

impl Image<'_> {
    /// The direct tail branch (`jmp rel32`) or indirect one (`jmp reg`) at or
    /// after `from` within `limit` bytes: `(site, target)`.
    fn next_tail(
        &self,
        data: &[u8],
        base: u64,
        from: usize,
        limit: usize,
    ) -> Option<(u64, Option<u64>)> {
        let stop = data.len().min(from + limit);
        for i in from..stop {
            let at = base + i as u64;
            if data[i] == 0xe9 && i + 5 <= data.len() {
                return Some((at, Some(rel32(at, data, i))));
            }
            let indirect = |j: usize| {
                data.get(j) == Some(&0xff) && data.get(j + 1).is_some_and(|m| m & 0xf8 == 0xe0)
            };
            if indirect(i) || (data[i] == 0x41 && indirect(i + 1)) {
                return Some((at, None));
            }
        }
        None
    }

    fn scan_x86_64(&self, start: u64, end: u64) -> FuncScan {
        let mut scan = FuncScan::default();
        let Some(data) = self.bytes_at(start, (end - start) as usize).or_else(|| {
            let (base, d) = self
                .code
                .iter()
                .find(|(lo, d)| start >= *lo && start - lo < d.len() as u64)?;
            d.get((start - base) as usize..)
        }) else {
            return scan;
        };
        let mut frame_reg: Option<u8> = None;
        for i in 0..data.len() {
            let rex = data[i];
            if rex & 0xf0 != 0x40 || i + 3 > data.len() {
                continue;
            }
            let (op, modrm) = (data[i + 1], data[i + 2]);
            let reg = (((rex >> 2) & 1) << 3) | ((modrm >> 3) & 7);
            let rm = ((rex & 1) << 3) | (modrm & 7);
            let md = modrm >> 6;
            // lea r64, [rip + disp32]
            if rex & 0x08 != 0 && op == 0x8d && modrm & 0xc7 == 0x05 && i + 7 <= data.len() {
                let disp = i32::from_le_bytes([data[i + 3], data[i + 4], data[i + 5], data[i + 6]]);
                let target = (start + i as u64 + 7).wrapping_add(disp as i64 as u64);
                if target != start && self.is_start(target) && self.is_code(target) {
                    self.lea_x86_64(data, start, i + 7, reg, target, &mut scan);
                }
                continue;
            }
            // mov reg, [r14]: the frame, in a partial entered from a callee.
            if rex & 0x08 != 0 && op == 0x8b && md == 0 && rm == 14 {
                frame_reg = Some(reg);
                continue;
            }
            if (op == 0x89 || op == 0x8b) && (md == 1 || md == 2) && modrm & 7 != 4 {
                let disp = if md == 1 {
                    i64::from(data.get(i + 3).map_or(0, |&b| b as i8))
                } else {
                    data.get(i + 3..i + 7).map_or(0, |b| {
                        i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    })
                };
                let size = if rex & 0x08 != 0 { 8 } else { 4 };
                if rm == 14 {
                    *scan.slots[0].entry((disp, size)).or_default() += 1;
                } else if Some(rm) == frame_reg {
                    *scan.slots[1].entry((disp, size)).or_default() += 1;
                }
            }
        }
        scan
    }

    /// A `lea reg, [rip + target]` ends at `data[at]`: classify what the
    /// function does with the address.
    fn lea_x86_64(
        &self,
        data: &[u8],
        base: u64,
        at: usize,
        reg: u8,
        target: u64,
        scan: &mut FuncScan,
    ) {
        // mov [base + disp8], reg within the next few instructions
        let stop = data.len().min(at + 24);
        for j in at..stop.saturating_sub(3) {
            let rex = data[j];
            if rex & 0xf8 != 0x48 || data[j + 1] != 0x89 {
                continue;
            }
            let modrm = data[j + 2];
            if ((rex >> 2) & 1) << 3 | ((modrm >> 3) & 7) != reg
                || modrm >> 6 != 1
                || modrm & 7 == 4
            {
                continue;
            }
            let disp = data[j + 3];
            let Some((site, tail)) = self.next_tail(data, base, j + 4, 160) else {
                return;
            };
            let (after_call, awaits) = match tail.map(|t| (t, self.runtime.get(&t))) {
                Some((_, Some(Runtime::Suspend(name)))) => {
                    (resumes_with_callee(name), AsyncAwait::Import(name.clone()))
                }
                Some((_, Some(_))) => return,
                Some((t, None)) if disp == 8 => (true, AsyncAwait::Function(t)),
                None if disp == 8 => (true, AsyncAwait::Indirect),
                _ => return,
            };
            scan.edges.insert(Edge {
                site,
                resume: target,
                after_call,
                awaits,
            });
            return;
        }
        // An argument of a branch to the runtime: the resume function.
        let mut i = at;
        while let Some((site, tail)) = self.next_tail(data, base, i, data.len()) {
            let runtime = tail.and_then(|t| {
                self.runtime.get(&t).or_else(|| {
                    let (start, _) = self.function_at(t)?;
                    (start == t)
                        .then(|| self.next_tail_from(t))
                        .flatten()
                        .and_then(|t2| self.runtime.get(&t2))
                })
            });
            match runtime {
                Some(Runtime::Switch) if reg == 7 => {
                    scan.edges.insert(Edge {
                        site,
                        resume: target,
                        after_call: false,
                        awaits: AsyncAwait::Executor,
                    });
                    return;
                }
                Some(Runtime::Suspend(name)) if matches!(reg, 1 | 2 | 6 | 7 | 8 | 9) => {
                    scan.edges.insert(Edge {
                        site,
                        resume: target,
                        after_call: resumes_with_callee(name),
                        awaits: AsyncAwait::Import(name.clone()),
                    });
                    return;
                }
                _ => {}
            }
            let next = (site - base) as usize + 1;
            if next <= i || next - at > 256 {
                return;
            }
            i = next;
        }
    }

    /// Where a short outlined x86-64 body at `start` tail-branches.
    fn next_tail_from(&self, start: u64) -> Option<u64> {
        let data = self.bytes_at(start, 16)?;
        self.next_tail(data, start, 0, 16).and_then(|(_, t)| t)
    }
}
