//! (unlace `emustrings`) Strings a program computes at run time, recovered by
//! emulating the code that computes them on [`super::pcodeemu`] — the FLOSS idea
//! (Mandiant's FLARE obfuscated string solver) on unlace's own p-code.
//!
//! Two kinds of string are recovered:
//!
//! - **Returned.** A function whose result is a string value: a Swift `String` (two
//!   words: a small string held in the words themselves, or a pointer to a payload),
//!   a C `char *`, or a `(ptr, len)` pair. Every function is run once with its first
//!   argument unknown. When the run ends on a branch that argument decides, the
//!   argument is a selector (a Swift enum's tag, a C `switch`), and the function is
//!   run again for tag `0, 1, 2, …` until a tag yields no string or the tag bound is
//!   reached. A Swift `serialized()` that builds `"chess_pvp_match"` from `MOVZ`/`MOVK`
//!   immediates and hands it to `String.uppercased()` is answered with
//!   `"CHESS_PVP_MATCH"` for the tag that selects it.
//! - **Decoded.** A *decoder* is a function with a loop that loads bytes, transforms
//!   them (XOR, add, subtract, shift or rotate, a table lookup) and stores the result
//!   ([`decoding_loop`]), or whose straight-line body XORs at least eight loaded
//!   bytes and stores them (a decoding loop the compiler unrolled and vectorized,
//!   [`unrolled_xor`]). Each decoder, and each caller of one, is run from its entry
//!   with its own arguments unknown, so the decoder sees the concrete buffer, length
//!   and key the caller passes. Afterwards the printable runs of bytes the decoder
//!   wrote (in the image's data, on the stack or in a heap buffer) are the decoded
//!   strings. A run identical to a string already in the image is a copy, not a
//!   decoding, and is dropped.
//!
//! Every run has a step budget, the whole scan has a total budget, and nothing
//! depends on time or iteration order, so the same image gives the same answer.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use unlace_decomp::fasthash::{FxHashMap, FxHashSet};
use unlace_num::opcodes::OpCode;

use super::pcodeemu::{Insn, Machine, Outcome, Setup, Stop, region};

/// The bounds of a scan.
#[derive(Clone, Debug)]
pub struct Limits {
    pub min_len: usize,
    /// Steps (instructions) one run may take.
    pub steps_per_run: u64,
    /// Steps all runs of one function (every tag) may take.
    pub steps_per_function: u64,
    /// Steps the whole scan may take.
    pub total_steps: u64,
    /// The largest tag tried for a selector argument.
    pub max_tag: u64,
    /// How deep a run follows calls into the image.
    pub max_depth: usize,
    /// How many callers of one decoder are run.
    pub max_callers: usize,
    /// How many instructions of one function the static scan decodes.
    pub max_scan_insns: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            min_len: 4,
            steps_per_run: 20_000,
            steps_per_function: 200_000,
            total_steps: 50_000_000,
            max_tag: 255,
            max_depth: 8,
            max_callers: 64,
            max_scan_insns: 4096,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FoundKind {
    Returned,
    Decoded,
}

impl FoundKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FoundKind::Returned => "returned",
            FoundKind::Decoded => "decoded",
        }
    }
}

/// One recovered string.
#[derive(Clone, Debug)]
pub struct Found {
    pub kind: FoundKind,
    pub text: String,
    /// The function that returned it, or the decoder that wrote it.
    pub function: u64,
    /// The first-argument values that produce it; empty when the function needs none.
    pub args: Vec<u64>,
    /// The functions whose runs produced it (a decoded string's callers).
    pub roots: Vec<u64>,
    /// Call sites: of the returning function, or the call in the root that reached
    /// the decoder.
    pub sites: Vec<u64>,
    /// Where the bytes live, when they live in memory.
    pub location: Option<u64>,
    /// `swift`, `c`, `ptr-len` or `memory`.
    pub repr: &'static str,
    /// The text is already in the image as it is (a static string).
    pub static_text: bool,
}

impl Found {
    /// `image`, `stack`, `heap` or `register` (a small Swift string).
    pub fn storage(&self) -> &'static str {
        match self.location {
            None => "register",
            Some(a) => region(a).unwrap_or("image"),
        }
    }
}

/// The answer of a scan.
#[derive(Debug, Default)]
pub struct Report {
    pub found: Vec<Found>,
    pub functions: usize,
    pub decoders: Vec<u64>,
    pub runs: u64,
    pub steps: u64,
    /// The total budget ran out before the scan finished.
    pub exhausted: bool,
}

/// What the scan knows about the program.
pub struct Program<'p> {
    /// Function entries to consider, ascending.
    pub functions: &'p [u64],
    /// Texts of the static string inventory, to tell a copy from a decoding.
    pub static_texts: &'p FxHashSet<String>,
    /// Restrict the scan to these entries (all when empty): only their bodies are
    /// scanned, so a decoder among them is run but callers elsewhere are not known.
    pub only: &'p [u64],
}

/// The static shape of one function: the calls it makes and whether it decodes.
struct Shape {
    calls: Vec<(u64, u64)>,
    decoder: bool,
}

/// Recover the computed strings of `prog` on `m`.
pub fn recover(m: &mut Machine, prog: &Program, limits: &Limits) -> Report {
    let mut report = Report {
        functions: prog.functions.len(),
        ..Report::default()
    };
    let entries: FxHashSet<u64> = prog.functions.iter().copied().collect();
    let mut callers: BTreeMap<u64, Vec<(u64, u64)>> = BTreeMap::new();
    let mut decoders: Vec<u64> = Vec::new();
    let scope = if prog.only.is_empty() {
        prog.functions
    } else {
        prog.only
    };
    for &f in scope {
        if m.models.contains_key(&f) {
            continue;
        }
        let shape = scan(m, f, &entries, limits.max_scan_insns);
        for (site, target) in shape.calls {
            callers.entry(target).or_default().push((site, f));
        }
        if shape.decoder {
            decoders.push(f);
        }
    }
    for list in callers.values_mut() {
        list.sort_unstable();
        list.dedup();
    }
    m.decoders = decoders.iter().copied().collect();
    report.decoders = decoders.clone();

    let mut found: Vec<Found> = Vec::new();
    decoded_pass(
        m,
        prog,
        limits,
        &decoders,
        &callers,
        &mut report,
        &mut found,
    );
    returned_pass(m, prog, limits, &callers, &mut report, &mut found);
    found.sort_by(|a, b| {
        (a.kind, a.function, &a.args, &a.text).cmp(&(b.kind, b.function, &b.args, &b.text))
    });
    report.found = found;
    report
}

fn budget_left(report: &Report, limits: &Limits) -> u64 {
    limits.total_steps.saturating_sub(report.steps)
}

fn run(
    m: &mut Machine,
    entry: u64,
    arg0: Option<u64>,
    cap: u64,
    limits: &Limits,
    report: &mut Report,
) -> Option<Outcome> {
    let left = budget_left(report, limits).min(cap);
    if left == 0 {
        report.exhausted = true;
        return None;
    }
    let out = m.run(
        entry,
        &Setup {
            arg0,
            max_steps: left,
            max_depth: limits.max_depth,
        },
    );
    report.runs += 1;
    report.steps += out.steps;
    if out.stop == Stop::Budget && budget_left(report, limits) == 0 {
        report.exhausted = true;
    }
    Some(out)
}

// --- the returned pass ---------------------------------------------------------

fn returned_pass(
    m: &mut Machine,
    prog: &Program,
    limits: &Limits,
    callers: &BTreeMap<u64, Vec<(u64, u64)>>,
    report: &mut Report,
    found: &mut Vec<Found>,
) {
    let roots: Vec<u64> = if prog.only.is_empty() {
        prog.functions.to_vec()
    } else {
        prog.only.to_vec()
    };
    for f in roots {
        if report.exhausted {
            return;
        }
        if m.models.contains_key(&f) {
            continue;
        }
        let mut spent = 0u64;
        let Some(first) = run(m, f, None, limits.steps_per_run, limits, report) else {
            return;
        };
        spent += first.steps;
        // (text, repr, location, static) -> tags
        let mut by_text: BTreeMap<(String, &'static str, Option<u64>, bool), Vec<u64>> =
            BTreeMap::new();
        if let Some(r) = returned_string(m, &first, prog, limits) {
            by_text.entry(r).or_default();
        } else if first.stop.tainted() {
            for tag in 0..=limits.max_tag {
                let cap = limits
                    .steps_per_run
                    .min(limits.steps_per_function.saturating_sub(spent));
                if cap == 0 {
                    break;
                }
                let Some(out) = run(m, f, Some(tag), cap, limits, report) else {
                    break;
                };
                spent += out.steps;
                match returned_string(m, &out, prog, limits) {
                    Some(r) => by_text.entry(r).or_default().push(tag),
                    None => break,
                }
            }
        }
        if by_text.is_empty() {
            continue;
        }
        let sites: Vec<u64> = callers
            .get(&f)
            .map(|l| l.iter().map(|(s, _)| *s).collect())
            .unwrap_or_default();
        for ((text, repr, location, static_text), args) in by_text {
            found.push(Found {
                kind: FoundKind::Returned,
                text,
                function: f,
                args,
                roots: vec![f],
                sites: sites.clone(),
                location,
                repr,
                static_text,
            });
        }
    }
}

/// Is `bytes` text worth reporting: UTF-8, no control characters but `\t\n\r`.
fn text_of(bytes: &[u8], min_len: usize) -> Option<String> {
    let s = std::str::from_utf8(bytes).ok()?;
    if s.chars().count() < min_len
        || s.chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return None;
    }
    Some(s.to_string())
}

/// The string `out`'s result registers hold, if any.
fn returned_string(
    m: &Machine,
    out: &Outcome,
    prog: &Program,
    limits: &Limits,
) -> Option<(String, &'static str, Option<u64>, bool)> {
    if out.stop != Stop::Returned {
        return None;
    }
    let r0 = out.rets.first().and_then(|v| v.get());
    let r1 = out.rets.get(1).and_then(|v| v.get());
    if let (Some(c), Some(o)) = (r0, r1)
        && let Some(s) = m.swift_string(out, c, o)
    {
        let text = text_of(&s.bytes, limits.min_len)?;
        let untouched = s.payload.is_some_and(|p| {
            region(p).is_none() && (p..p + s.bytes.len() as u64).all(|a| m.untouched(out, a))
        });
        let st = untouched || prog.static_texts.contains(&text);
        return Some((text, "swift", s.payload, st));
    }
    let p = r0?;
    if p < 0x1000 {
        return None;
    }
    if let Some(n) = r1
        && (limits.min_len as u64..=4096).contains(&n)
    {
        let bytes: Option<Vec<u8>> = m.bytes(out, p, n).into_iter().collect();
        if let Some(text) = bytes.and_then(|b| text_of(&b, limits.min_len)) {
            let st = prog.static_texts.contains(&text);
            return Some((text, "ptr-len", Some(p), st));
        }
    }
    let bytes = m.c_string(out, p, 4096)?;
    let text = text_of(&bytes, limits.min_len)?;
    let untouched =
        region(p).is_none() && (p..=p + bytes.len() as u64).all(|a| m.untouched(out, a));
    let st = untouched || prog.static_texts.contains(&text);
    Some((text, "c", Some(p), st))
}

// --- the decoded pass ------------------------------------------------------------

fn decoded_pass(
    m: &mut Machine,
    prog: &Program,
    limits: &Limits,
    decoders: &[u64],
    callers: &BTreeMap<u64, Vec<(u64, u64)>>,
    report: &mut Report,
    found: &mut Vec<Found>,
) {
    let mut roots: BTreeSet<u64> = BTreeSet::new();
    for &d in decoders {
        roots.insert(d);
        if let Some(list) = callers.get(&d) {
            let mut seen: BTreeSet<u64> = BTreeSet::new();
            for &(_, caller) in list {
                if seen.len() >= limits.max_callers {
                    break;
                }
                seen.insert(caller);
            }
            roots.extend(seen);
        }
    }
    let mut merged: BTreeMap<(u64, String), Found> = BTreeMap::new();
    for root in roots {
        if report.exhausted {
            break;
        }
        let Some(out) = run(m, root, None, limits.steps_per_run, limits, report) else {
            break;
        };
        for (decoder, at, site, bytes) in decoded_runs(m, &out) {
            for (off, piece) in printable_pieces(&bytes, limits.min_len) {
                let Some(text) = text_of(piece, limits.min_len) else {
                    continue;
                };
                if prog.static_texts.contains(&text) {
                    continue;
                }
                let e = merged
                    .entry((decoder, text.clone()))
                    .or_insert_with(|| Found {
                        kind: FoundKind::Decoded,
                        text,
                        function: decoder,
                        args: Vec::new(),
                        roots: Vec::new(),
                        sites: Vec::new(),
                        location: Some(at + off as u64),
                        repr: "memory",
                        static_text: false,
                    });
                if !e.roots.contains(&root) {
                    e.roots.push(root);
                }
                if !e.sites.contains(&site) {
                    e.sites.push(site);
                }
            }
        }
    }
    for (_, mut f) in merged {
        f.roots.sort_unstable();
        f.sites.sort_unstable();
        found.push(f);
    }
}

/// The contiguous runs of bytes a decoder wrote, with their address and the root
/// call site they were written under.
fn decoded_runs(m: &Machine, out: &Outcome) -> Vec<(u64, u64, u64, Vec<u8>)> {
    let mut runs: Vec<(u64, u64, u64, Vec<u8>)> = Vec::new();
    for (addr, b) in m.written(out) {
        if b.decoder == 0 {
            continue;
        }
        let Some(v) = b.value() else { continue };
        match runs.last_mut() {
            Some((d, start, _, bytes))
                if *d == b.decoder && *start + bytes.len() as u64 == addr =>
            {
                bytes.push(v);
            }
            _ => runs.push((b.decoder, addr, b.site, vec![v])),
        }
    }
    runs
}

/// The maximal printable pieces of `bytes` of at least `min_len` bytes.
fn printable_pieces(bytes: &[u8], min_len: usize) -> Vec<(usize, &[u8])> {
    let ok = |b: u8| (0x20..0x7f).contains(&b) || matches!(b, b'\t' | b'\n' | b'\r');
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !ok(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && ok(bytes[i]) {
            i += 1;
        }
        if i - start >= min_len {
            out.push((start, &bytes[start..i]));
        }
    }
    out
}

// --- the static scan ---------------------------------------------------------------

/// Decode `entry`'s body (not its callees, nor another entry a branch reaches) and
/// report its direct calls and whether it has a decoding loop.
fn scan(m: &mut Machine, entry: u64, entries: &FxHashSet<u64>, max: usize) -> Shape {
    let mut body: BTreeMap<u64, Rc<Insn>> = BTreeMap::new();
    let mut work = vec![entry];
    let mut calls = Vec::new();
    while let Some(a) = work.pop() {
        if body.len() >= max || body.contains_key(&a) {
            continue;
        }
        let Some(insn) = m.peek(a) else { continue };
        let mut falls = true;
        for op in insn.ops() {
            match op.opcode() {
                OpCode::CPUI_BRANCH | OpCode::CPUI_CBRANCH => {
                    if let Some(t) = op.code_target()
                        && (t == entry || !entries.contains(&t))
                    {
                        work.push(t);
                    }
                    if op.opcode() == OpCode::CPUI_BRANCH && op.code_target().is_some() {
                        falls = false;
                    }
                }
                OpCode::CPUI_BRANCHIND | OpCode::CPUI_RETURN => falls = false,
                OpCode::CPUI_CALL => {
                    if let Some(t) = op.code_target() {
                        calls.push((a, t));
                    }
                }
                _ => {}
            }
        }
        if falls {
            work.push(a + u64::from(insn.len));
        }
        body.insert(a, insn);
    }
    let decoder = body.iter().any(|(&a, insn)| {
        insn.ops().iter().any(|op| {
            matches!(op.opcode(), OpCode::CPUI_BRANCH | OpCode::CPUI_CBRANCH)
                && op.code_target().is_some_and(|t| {
                    t <= a && body.contains_key(&t) && decoding_loop(m, &body, t, a)
                })
        })
    }) || unrolled_xor(m, &body);
    Shape { calls, decoder }
}

/// Does the loop `[head, tail]` load data, transform it and store the result?
pub fn decoding_loop(m: &Machine, body: &BTreeMap<u64, Rc<Insn>>, head: u64, tail: u64) -> bool {
    transformed_store_bytes(m, body, head, tail, false) > 0
}

/// Is the straight-line body of a function an unrolled XOR decoder: at least
/// eight bytes of loaded data XORed and stored back?
pub fn unrolled_xor(m: &Machine, body: &BTreeMap<u64, Rc<Insn>>) -> bool {
    match (body.keys().next(), body.keys().next_back()) {
        (Some(&lo), Some(&hi)) => transformed_store_bytes(m, body, lo, hi, true) >= 8,
        _ => false,
    }
}

/// The bytes the instructions `[head, tail]` store of transformed data.
///
/// A value is *data* when it comes from a load narrower or wider than a pointer
/// (a byte, a halfword, a vector), so a reloaded pointer is not data. Data is
/// *transformed* by XOR, add, subtract, multiply, a shift or negation, by a
/// user-defined (vector) operation, or by indexing a table load with it (`xor_only`:
/// by XOR alone). Tracking is per byte of storage, so a vector register's lanes,
/// written one byte at a time, stay data. A plain copy or a compare loop stores
/// nothing transformed.
fn transformed_store_bytes(
    m: &Machine,
    body: &BTreeMap<u64, Rc<Insn>>,
    head: u64,
    tail: u64,
    xor_only: bool,
) -> u64 {
    use OpCode::*;
    type Bytes = FxHashMap<(u8, u8, u64), bool>;
    let ptr = u32::from(m.conv.ptr);
    let span = |v: &super::pcodeemu::Vn| {
        let (k, s, o) = v.key();
        (0..u64::from(v.size().min(64))).map(move |i| (k, s, o + i))
    };
    // None: not data; Some(t): data, transformed when t.
    let state = |data: &Bytes, v: Option<&super::pcodeemu::Vn>| -> Option<bool> {
        let v = v?;
        if v.is_const() {
            return None;
        }
        let mut any = None;
        for k in span(v) {
            if let Some(&t) = data.get(&k) {
                any = Some(any.unwrap_or(false) || t);
            }
        }
        // A memory operand the instruction names directly is a load.
        if any.is_none() && v.is_ram() && v.size() != ptr {
            any = Some(false);
        }
        any
    };
    let set = |data: &mut Bytes, v: &super::pcodeemu::Vn, t: Option<bool>| {
        for k in span(v) {
            match t {
                Some(t) => {
                    data.insert(k, t);
                }
                None => {
                    data.remove(&k);
                }
            }
        }
    };
    let mut data: Bytes = FxHashMap::default();
    let mut stored = 0u64;
    for insn in body.range(head..=tail).map(|(_, i)| i) {
        for op in insn.ops() {
            match op.opcode() {
                CPUI_STORE => {
                    if let Some(v) = op.input(2)
                        && state(&data, Some(v)) == Some(true)
                    {
                        stored += u64::from(v.size());
                    }
                }
                CPUI_LOAD => {
                    if let Some(out) = op.output() {
                        let by_data = state(&data, op.input(1)).is_some();
                        let t = (out.size() != ptr || by_data).then_some(by_data && !xor_only);
                        set(&mut data, out, t);
                    }
                }
                opc => {
                    let Some(out) = op.output() else { continue };
                    let ins: Vec<Option<bool>> =
                        op.inputs().iter().map(|v| state(&data, Some(v))).collect();
                    if ins.iter().all(Option::is_none) {
                        set(&mut data, out, None);
                        continue;
                    }
                    let before = ins.iter().any(|t| *t == Some(true));
                    let transforms = if xor_only {
                        opc == CPUI_INT_XOR
                    } else {
                        matches!(
                            opc,
                            CPUI_INT_XOR
                                | CPUI_INT_ADD
                                | CPUI_INT_SUB
                                | CPUI_INT_MULT
                                | CPUI_INT_LEFT
                                | CPUI_INT_RIGHT
                                | CPUI_INT_SRIGHT
                                | CPUI_INT_NEGATE
                                | CPUI_INT_2COMP
                                | CPUI_CALLOTHER
                        )
                    };
                    let t = before || transforms;
                    if t && out.is_ram() {
                        stored += u64::from(out.size());
                    }
                    set(&mut data, out, Some(t));
                }
            }
        }
    }
    stored
}

#[cfg(test)]
mod tests;
