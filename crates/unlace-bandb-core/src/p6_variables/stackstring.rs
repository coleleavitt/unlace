//! (unlace `stackstring`) Type a frame buffer that constant stores fill with text
//! as a character array, so the string the stores spell prints as one literal.
//!
//! A compiler builds a short string literal (`char b[16] = "hello";`, a run of
//! `s[i] = 'c'` assignments, an obfuscated API name) in place with immediate
//! stores of whatever widths fit: `movabs rax, 0x7250657461657243; mov [rsp], rax`
//! on x86-64, `MOVZ`/`MOVK` then `STR` on AArch64, `MOVW`/`MOVT` on ARM, `LUI`/`ADDI`
//! on RISC-V, or a load of a literal-pool word stored into the frame. Constant
//! propagation already folds each build-up into one number, but in a stripped
//! binary the frame layout makes one scalar per store, so the text prints as
//! `v1 = 0x7250657461657243; v2 = 0x7365636f;` over unrelated locals. Ghidra's
//! `RuleStringCopy` turns a run of constant character COPYs into
//! `builtin_strncpy`, but only into a local some other evidence already typed as
//! a character array.
//!
//! This pass supplies that type, before `restructure_varnode` merges the hints:
//!
//! * the buffer lies inside a frame object whose start address reaches a call
//!   as an argument with no index added (the consumer that treats it as bytes),
//!   and ends before the next such address;
//! * the COPYs of one basic block write it contiguously, starting at a COPY's
//!   first byte, with no byte written twice; each stores a constant or a free
//!   read-only image varnode, and no COPY's value is read as a number; the write
//!   just below it, when the same block has one, stores known bytes that do not
//!   continue the text (otherwise the text could start lower);
//! * the bytes, read as elements of one, two or four bytes (UTF-8, UTF-16 and
//!   UTF-32 in the space's byte order), are at least [`MIN_CHARS`] printable
//!   characters, at least half of them letters, at least three distinct, and
//!   then a zero element. A run without its terminator counts only from
//!   [`MIN_UNTERMINATED`] characters, when its stores are not all one width of
//!   four or more bytes (an initialized integer array) and a call the object's
//!   address reaches is passed exactly its byte length.
//!
//! The buffer's hints are replaced by one fixed hint of `char[N]` (or the wide
//! character of its element width) covering the COPYs that hold the text and
//! terminator, and each read-only source among them becomes the constant the
//! image holds. `RuleSplitCopy` then splits the wide COPYs into characters and
//! `RuleStringCopy` replaces them with `builtin_strncpy` (`builtin_wcsncpy`, or
//! `builtin_memcpy` of the byte count for a wide character that is not the
//! platform's `wchar_t`). Buffers of one width that overlap (the branches of a
//! conditional filling one buffer) are typed as their union, and each function
//! remembers its buffers across restarts. The string copies that result are
//! recorded where they are built, for `unlace strings --stack`.

use std::collections::BTreeMap;
use std::rc::Rc;

use unlace_base::address::{Address, sign_extend};
use unlace_base::space::{AddrSpace, spacetype};
use unlace_base::types::{int4, intb, uintb};
use unlace_num::opcodes::OpCode;

use crate::context::{BlockId, OpId, VarnodeId};
use crate::dtype::{TypeFactory, type_metatype};
use crate::funcdata::Funcdata;
use crate::storestring::{element, printable, text, wordlike};
use crate::varmap::{MapState, RangeHint, RangeType, SHARED_STORAGE, TYPELOCK};

/// The fewest characters a terminated string has.
pub const MIN_CHARS: usize = crate::storestring::MIN_CHARS;

/// The fewest characters a string without a terminator has.
pub const MIN_UNTERMINATED: usize = 8;

/// The widest buffer this pass types.
const MAX_BUFFER: intb = 0x1000;

/// A COPY into a recognized buffer whose input is a read-only image varnode,
/// to be replaced by the constant the image holds.
#[derive(Clone, Copy, Debug)]
pub struct Fold {
    pub op: OpId,
    pub size: int4,
    pub value: uintb,
}

/// A frame buffer the pass typed: signed start, byte size, element width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Buffer {
    start: intb,
    size: int4,
    width: int4,
}

impl Buffer {
    fn end(&self) -> intb {
        self.start + self.size as intb
    }
}

/// One write into the frame: signed offset, width, the bytes it stores in
/// address order (empty when they are not a value this pass can read), its
/// block, and the read-only source it copies.
struct Write {
    off: intb,
    size: int4,
    bytes: Vec<u8>,
    block: BlockId,
    fold: Option<Fold>,
}

impl Write {
    fn end(&self) -> intb {
        self.off + self.size as intb
    }
}

fn is_plumbing(code: OpCode) -> bool {
    matches!(code, OpCode::CPUI_INDIRECT | OpCode::CPUI_MULTIEQUAL)
}

/// The value a write stores when it is a constant COPY, or a COPY or low
/// SUBPIECE of a free read-only image varnode of at most eight bytes (a
/// literal pool or a `.rodata` copy), with the fold that makes the second a
/// constant.
fn copied_value(fd: &Funcdata, def: OpId) -> Option<(uintb, Option<Fold>)> {
    let out = fd.vbank().get(fd.obank().get(def)?.get_out()?)?.get_size();
    let mut shift: uintb = 0;
    let mut cur = def;
    let mut hops = 0;
    let k = loop {
        let op = fd.obank().get(cur)?;
        match op.code() {
            OpCode::CPUI_COPY => {}
            OpCode::CPUI_SUBPIECE => shift += fd.vbank().get(op.get_in(1)?)?.get_offset(),
            _ => return None,
        }
        let k = fd.vbank().get(op.get_in(0)?)?;
        match k.get_def() {
            Some(d) if hops < 3 => {
                cur = d;
                hops += 1;
            }
            Some(_) => return None,
            None => break k,
        }
    };
    if k.is_constant() && cur == def && shift == 0 {
        return Some((k.get_offset(), None));
    }
    let size = k.get_size();
    if k.is_written()
        || k.is_constant()
        || !k.is_read_only()
        || !(1..=8).contains(&size)
        || shift as int4 + out > size
        || k.get_space().get_type() != spacetype::IPTR_PROCESSOR
    {
        return None;
    }
    let mut buf = [0u8; 8];
    fd.get_arch()
        .loader_fill(&mut buf[..size as usize], k.get_addr())
        .ok()?;
    let whole = element(&buf[..size as usize], k.get_space().is_big_endian());
    let value = (whole >> (8 * shift)) & (uintb::MAX >> (64 - 8 * out as u32));
    let fold = Fold {
        op: def,
        size: out,
        value,
    };
    Some((value, Some(fold)))
}

/// Every write of at most eight bytes into `[lo, hi)` of the frame.
fn writes(fd: &Funcdata, space: &Rc<AddrSpace>, lo: intb, hi: intb) -> Vec<Write> {
    let bits = space.get_addr_size() as int4 * 8 - 1;
    let big = space.is_big_endian();
    let from = Address::new(Rc::clone(space), space.wrap_offset(lo as uintb));
    let to = Address::new(Rc::clone(space), space.wrap_offset(hi as uintb));
    let mut out = Vec::new();
    for vn in fd.vbank().iter_loc_addr_range(&from, &to) {
        let Some(v) = fd.vbank().get(vn) else {
            continue;
        };
        if v.is_free() || v.get_space().get_index() != space.get_index() {
            continue;
        }
        let off = sign_extend(v.get_offset() as intb, bits);
        let size = v.get_size();
        if off < lo || off >= hi || !(1..=8).contains(&size) {
            continue;
        }
        let Some(def) = v.get_def() else { continue };
        let Some(op) = fd.obank().get(def) else {
            continue;
        };
        if is_plumbing(op.code()) {
            continue;
        }
        let Some(block) = op.get_parent() else {
            continue;
        };
        let read = v
            .descend_iter()
            .any(|d| fd.obank().get(d).is_some_and(|o| !is_plumbing(o.code())));
        let known = copied_value(fd, def).filter(|_| !read);
        let mut bytes: Vec<u8> = match known {
            Some((value, _)) => (0..size).map(|i| (value >> (8 * i)) as u8).collect(),
            None => Vec::new(),
        };
        if big {
            bytes.reverse();
        }
        out.push(Write {
            off,
            size,
            bytes,
            block,
            fold: known.and_then(|(_, f)| f),
        });
    }
    out.sort_by_key(|w| w.off);
    out
}

/// The constant arguments of the calls the frame address `base` reaches, or
/// `None` when it reaches no call.
fn call_constants(fd: &Funcdata, base: VarnodeId) -> Option<Vec<uintb>> {
    let v = fd.vbank().get(base)?;
    let mut called = false;
    let mut out = Vec::new();
    for d in v.descend_iter() {
        let Some(o) = fd.obank().get(d) else { continue };
        if !matches!(o.code(), OpCode::CPUI_CALL | OpCode::CPUI_CALLIND) {
            continue;
        }
        if !(1..o.num_input()).any(|s| o.get_in(s) == Some(base)) {
            continue;
        }
        called = true;
        out.extend(
            (1..o.num_input())
                .filter_map(|s| o.get_in(s).and_then(|i| fd.vbank().get(i)))
                .filter(|c| c.is_constant())
                .map(|c| c.get_offset()),
        );
    }
    called.then_some(out)
}

/// The string a run of contiguous writes spells from its first byte: how many
/// of the writes hold it, and the element width.
fn recognize(run: &[&Write], big: bool, sized: &[uintb]) -> Option<(usize, int4)> {
    let start = run.first()?.off;
    let bytes: Vec<u8> = run.iter().flat_map(|w| w.bytes.iter().copied()).collect();
    for width in [1usize, 2, 4] {
        let Some((s, terminated)) = text(&bytes, width, big) else {
            continue;
        };
        let chars = s.chars().count();
        let body = if width == 1 { s.len() } else { chars * width };
        let used = (body + if terminated { width } else { 0 }) as intb;
        let Some(last) = run.iter().position(|w| w.end() >= start + used) else {
            continue;
        };
        let end = run[last].end();
        if (end - start) % width as intb != 0 || end - start > MAX_BUFFER || !wordlike(&s) {
            continue;
        }
        let accepted = if terminated {
            chars >= MIN_CHARS
        } else {
            let widths: Vec<int4> = run[..=last].iter().map(|w| w.size).collect();
            let integer_array = widths.iter().all(|w| *w == widths[0] && *w >= 4);
            chars >= MIN_UNTERMINATED
                && end == start + used
                && !integer_array
                && sized.contains(&(used as uintb))
        };
        if accepted {
            return Some((last + 1, width as int4));
        }
    }
    None
}

/// Is a hint over the buffer a decision this pass must not override?
fn is_decided(h: &RangeHint) -> bool {
    if h.flags & (TYPELOCK | SHARED_STORAGE) != 0
        || (h.range_type == RangeType::Open && h.highind >= 0)
    {
        return true;
    }
    match h.type_.get_metatype() {
        type_metatype::TYPE_STRUCT | type_metatype::TYPE_UNION | type_metatype::TYPE_PTR => true,
        type_metatype::TYPE_ARRAY => h.type_.get_array_base().is_none_or(|e| {
            let byte = e.get_size() == 1
                && matches!(
                    e.get_metatype(),
                    type_metatype::TYPE_UNKNOWN
                        | type_metatype::TYPE_INT
                        | type_metatype::TYPE_UINT
                );
            !byte && !e.is_char_print()
        }),
        _ => false,
    }
}

/// The strings the writes of the frame spell, each inside the object of an
/// escaped frame address, and the read-only folds each needs.
fn find(
    fd: &Funcdata,
    space: &Rc<AddrSpace>,
    bases: &BTreeMap<intb, Vec<uintb>>,
    frame_end: intb,
) -> Vec<(Buffer, Vec<Fold>)> {
    let Some(&lowest) = bases.keys().next() else {
        return Vec::new();
    };
    let all = writes(fd, space, lowest, frame_end);
    let big = space.is_big_endian();
    let limits: Vec<intb> = bases.keys().copied().chain([frame_end]).collect();
    let mut out = Vec::new();
    let mut taken: BTreeMap<BlockId, intb> = BTreeMap::new();
    for (i, w) in all.iter().enumerate() {
        if taken.get(&w.block).is_some_and(|t| w.off < *t) || w.bytes.is_empty() {
            continue;
        }
        let Some(pos) = limits.iter().rposition(|b| *b <= w.off) else {
            continue;
        };
        let (Some(&obj), Some(&limit)) = (limits.get(pos), limits.get(pos + 1)) else {
            continue;
        };
        if w.end() > limit {
            continue;
        }
        let below = all[..i]
            .iter()
            .rev()
            .find(|p| p.block == w.block && p.end() > obj && p.off < w.off);
        if let Some(p) = below {
            let continues_text = p.bytes.last().is_some_and(|b| printable(*b as uintb));
            if p.end() > w.off || (p.end() == w.off && (p.bytes.is_empty() || continues_text)) {
                continue;
            }
        }
        let mut run: Vec<&Write> = vec![w];
        let mut end = w.end();
        let mut clashes = false;
        for n in &all[i + 1..] {
            if n.block != w.block {
                continue;
            }
            if n.off < end {
                clashes = true;
                break;
            }
            if n.off > end || n.bytes.is_empty() || n.end() > limit {
                break;
            }
            run.push(n);
            end = n.end();
        }
        if clashes {
            continue;
        }
        let sized = bases.get(&obj).cloned().unwrap_or_default();
        let Some((count, width)) = recognize(&run, big, &sized) else {
            continue;
        };
        let held = &run[..count];
        let size = (held[count - 1].end() - w.off) as int4;
        taken.insert(w.block, w.off + size as intb);
        out.push((
            Buffer {
                start: w.off,
                size,
                width,
            },
            held.iter().filter_map(|w| w.fold).collect(),
        ));
    }
    merge(out)
}

/// Join the buffers of one element width that overlap (the branches of a
/// conditional fill the same buffer with different text) into their union.
fn merge(mut found: Vec<(Buffer, Vec<Fold>)>) -> Vec<(Buffer, Vec<Fold>)> {
    found.sort_by_key(|(b, _)| b.start);
    let mut out: Vec<(Buffer, Vec<Fold>)> = Vec::new();
    for (b, folds) in found {
        match out.last_mut() {
            Some((last, lf)) if b.start < last.end() => {
                if b.width == last.width {
                    let end = last.end().max(b.end());
                    last.size = (end - last.start) as int4;
                    lf.extend(folds);
                }
            }
            _ => out.push((b, folds)),
        }
    }
    out
}

/// Replace the hints of every frame buffer constant stores fill with text by
/// one fixed hint of a character array. Returns the read-only COPY sources to
/// fold into constants.
#[doc(hidden)]
pub fn coalesce(fd: &Funcdata, state: &mut MapState, space: &Rc<AddrSpace>) -> Vec<Fold> {
    if !fd
        .get_arch()
        .unlace_options
        .get::<crate::storestring::StackStringOpt>()
        .0
        || space.get_word_size() != 1
    {
        return Vec::new();
    }
    let Some(types) = fd.get_arch().types_rc() else {
        return Vec::new();
    };
    let frame_end = state.end_sstart().unwrap_or(0).min(0);
    let bits = space.get_addr_size() as int4 * 8 - 1;
    let mut bases: BTreeMap<intb, Vec<uintb>> = BTreeMap::new();
    {
        let checker = state.checker_mut();
        for (off, b) in checker
            .get_alias()
            .iter()
            .copied()
            .zip(checker.get_add_base())
        {
            let start = sign_extend(space.wrap_offset(off) as intb, bits);
            if b.index.is_some() || start >= frame_end {
                continue;
            }
            if let Some(k) = call_constants(fd, b.base) {
                bases.entry(start).or_default().extend(k);
            }
        }
    }
    let mut found = find(fd, space, &bases, frame_end);
    for k in fd.stack_string_buffers() {
        if !found
            .iter()
            .any(|(f, _)| f.start < k.end() && k.start < f.end())
        {
            found.push((k, Vec::new()));
        }
    }
    let mut folds = Vec::new();
    for (s, fold) in found {
        let Ok(ch) = types.get_type_char(s.width) else {
            continue;
        };
        let Ok(array) = types.get_type_array(s.size / s.width, ch) else {
            continue;
        };
        let end = s.start + s.size as intb;
        let at: uintb = space.wrap_offset(s.start as uintb);
        let overlaps = |h: &RangeHint| h.sstart < end && h.sstart + h.size as intb > s.start;
        if !state.covers(at, s.size)
            || state
                .hints_mut()
                .iter()
                .any(|h| overlaps(h) && is_decided(h))
        {
            continue;
        }
        state.hints_mut().retain(|h| !overlaps(h));
        state.add_range_pub(at, Some(array), 0, RangeType::Fixed, -1);
        fd.record_stack_string_buffer(s);
        folds.extend(fold);
    }
    folds
}

/// Make each fold's write a COPY of the constant its read-only source holds.
#[doc(hidden)]
pub fn apply_folds(fd: &mut Funcdata, folds: &[Fold]) {
    for f in folds {
        let Some((code, inputs)) = fd
            .obank()
            .get(f.op)
            .filter(|o| !o.is_dead())
            .map(|o| (o.code(), o.num_input()))
        else {
            continue;
        };
        if !matches!(code, OpCode::CPUI_COPY | OpCode::CPUI_SUBPIECE) {
            continue;
        }
        if inputs > 1 {
            fd.op_remove_input(f.op, 1);
        }
        fd.op_set_opcode_code(f.op, OpCode::CPUI_COPY);
        let k = fd.new_constant(f.size, f.value);
        let _ = fd.op_set_input(f.op, k, 0);
    }
}

/// (unlace `stackstring`) Every buffer a `restructure_varnode` pass typed, so a
/// later pass keeps it after its stores became one string copy. Kept across
/// `Funcdata::clear`.
#[derive(Default)]
struct BuffersSlot(std::cell::RefCell<Vec<Buffer>>);
crate::unlace_func_state!(BuffersSlot, keep_across_clear: true);

trait FuncdataBuffersExt {
    fn stack_string_buffers(&self) -> Vec<Buffer>;
    fn record_stack_string_buffer(&self, b: Buffer);
}

impl FuncdataBuffersExt for Funcdata {
    fn stack_string_buffers(&self) -> Vec<Buffer> {
        self.unlace_state::<BuffersSlot>().0.borrow().clone()
    }
    fn record_stack_string_buffer(&self, b: Buffer) {
        let mut all = self.unlace_state::<BuffersSlot>().0.borrow_mut();
        all.retain(|o| o.start != b.start);
        all.push(b);
    }
}

#[cfg(test)]
mod tests;
