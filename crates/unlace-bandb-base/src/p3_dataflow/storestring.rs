//! (unlace `stackstring`) A run of constant stores through a pointer that spells
//! text becomes `builtin_strncpy`.
//!
//! The frame half of the option (`stackstring` in P6) types a local buffer; this
//! half handles the same in-place build through a pointer that is not the
//! frame's: a heap block, a global, a structure the caller passed. gcc expands
//! `memcpy(p, "secret key", 11)` into
//!
//! ```text
//!     movabs rdx, 0x6b20746572636573   ; "secret k"
//!     mov    [rax], rdx
//!     mov    dword [rax+7], 0x79656b   ; "key\0", overlapping byte 7
//! ```
//!
//! which prints as `*p = 0x6b20746572636573; *(uint *)((long)p + 7) = 0x79656b;`.
//!
//! # What is proved
//!
//! After the main loop has settled, the pass groups the STOREs of each basic
//! block whose value is a constant of at most eight bytes by the base of their
//! destination (a pointer read as a base plus a constant offset, as `copyrun`
//! reads it). A window of a group, cut wherever another op between two of its
//! stores reads or writes memory or calls, becomes
//! `builtin_strncpy(base + lo, "text", n)` when:
//!
//! * it has at least two stores, they write one contiguous range of `n` bytes
//!   (a later store overwrites an earlier one's bytes, as the machine would),
//!   and the base is not in the function's own frame;
//! * the bytes are at least [`MIN_CHARS`] printable ASCII or UTF-8 characters,
//!   at least half of them letters and at least three distinct, then only zero
//!   bytes, at least one. `strncpy` writes exactly that: the text, then zeros
//!   up to `n`.
//!
//! The rewrite places the builtin at the window's last store, folds the
//! INDIRECT chains heritage hung on the stores onto it as `copyrun` does, and
//! destroys the stores. A window whose chain has another reader is left alone.

use std::collections::BTreeMap;
use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode::*;

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::context::{BlockId, OpId, VarnodeId};
use crate::copyrun::{
    base_offset, fold_chains, in_frame, indirects_on, offset, store_indirect_chains, touches_memory,
};
use crate::dtype::TypeFactory;
use crate::funcdata::Funcdata;
use crate::userop::BUILTIN_STRNCPY;
use crate::varnode::varnode_flags;

/// The fewest characters a terminated string has.
pub const MIN_CHARS: usize = 4;

/// One constant store: block position, op, offset from its base, bytes.
struct Store {
    at: usize,
    op: OpId,
    off: i64,
    bytes: Vec<u8>,
}

/// A window to rewrite: the base, its lowest offset, the text, the byte count
/// and the stores.
struct Window {
    base: VarnodeId,
    lo: i64,
    text: String,
    bytes: i64,
    stores: Vec<(usize, OpId)>,
}

/// (unlace) `ActionStoreString` — print a run of constant stores that spells
/// text through a non-frame pointer as `builtin_strncpy` (option `stackstring`).
pub struct ActionStoreString {
    base: ActionBase,
}

impl ActionStoreString {
    pub fn new(g: impl Into<String>) -> Self {
        Self {
            base: ActionBase::new(0, "storestring", g),
        }
    }
}

impl Action for ActionStoreString {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Action>> {
        grouplist.contains(self.get_group()).then(|| {
            Box::new(Self {
                base: self.base.clone(),
            }) as Box<dyn Action>
        })
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        if !data.get_arch().unlace_options.get::<StackStringOpt>().0 {
            return 0;
        }
        let blocks: Vec<BlockId> = (0..data.bblocks_get_size())
            .map(|i| data.bblocks_get_block(i))
            .collect();
        let mut changed = 0;
        for block in blocks {
            for w in windows(data, block) {
                if rewrite(data, &w).is_err() {
                    return (changed != 0) as ApplyResult;
                }
                changed += 1;
            }
        }
        self.base.count += changed;
        (changed != 0) as ApplyResult
    }
}

/// The value of one element, in the given byte order.
pub fn element(bytes: &[u8], big: bool) -> uintb {
    if big {
        bytes.iter().fold(0, |v, b| (v << 8) | *b as uintb)
    } else {
        bytes.iter().rev().fold(0, |v, b| (v << 8) | *b as uintb)
    }
}

/// Is `c` a printable ASCII character or a tab, newline or return?
pub fn printable(c: uintb) -> bool {
    (0x20..0x7f).contains(&c) || c == b'\t' as uintb || c == b'\n' as uintb || c == b'\r' as uintb
}

/// The text at the start of `bytes` read as elements of `width` bytes (UTF-8
/// at width 1): its characters, and whether a zero element ends it.
pub fn text(bytes: &[u8], width: usize, big: bool) -> Option<(String, bool)> {
    let mut s = String::new();
    let mut i = 0usize;
    while i + width <= bytes.len() {
        let c = element(&bytes[i..i + width], big);
        if c == 0 {
            return (!s.is_empty()).then_some((s, true));
        }
        if width == 1 && c >= 0x80 {
            let len = match c {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => break,
            };
            let Some(t) = bytes
                .get(i..i + len)
                .and_then(|seq| std::str::from_utf8(seq).ok())
            else {
                break;
            };
            s.push_str(t);
            i += len;
            continue;
        }
        if !printable(c) {
            break;
        }
        s.push(char::from(c as u8));
        i += width;
    }
    (!s.is_empty()).then_some((s, false))
}

/// Does the text read like words rather than a number's bytes: at least half
/// letters and at least three distinct characters?
pub fn wordlike(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    let letters = chars.iter().filter(|c| c.is_alphabetic()).count();
    let mut distinct = chars.clone();
    distinct.sort_unstable();
    distinct.dedup();
    letters * 2 >= chars.len() && distinct.len() >= 3
}

/// The read-only image address a LOAD reads at a constant pointer.
fn readonly_load(data: &Funcdata, load: OpId) -> Option<Address> {
    let ld = data.obank().get(load).filter(|p| p.code() == CPUI_LOAD)?;
    let (base, off) = base_offset(data, ld.get_in(1)?)?;
    let b = data.vbank().get(base).filter(|b| b.is_constant())?;
    let spc = data.get_arch().manage().get_default_data_space().cloned()?;
    let addr = Address::new(spc, b.get_offset().wrapping_add(off as uintb));
    let size = data.vbank().get(ld.get_out()?)?.get_size();
    let flags = data.get_arch().query_global_properties(&addr, size, &addr);
    (flags & varnode_flags::readonly != 0).then_some(addr)
}

/// The bytes a STORE writes, in address order: a constant, or a value read
/// from read-only image memory.
fn stored_bytes(data: &Funcdata, op: OpId) -> Option<Vec<u8>> {
    let st = data.obank().get(op)?;
    let v = data.vbank().get(st.get_in(2)?)?;
    let size = v.get_size();
    if !(1..=8).contains(&size) {
        return None;
    }
    let spc = data.get_arch().manage().get_default_data_space().cloned()?;
    if v.is_constant() {
        let k = v.get_offset();
        let mut bytes: Vec<u8> = (0..size).map(|i| (k >> (8 * i)) as u8).collect();
        if spc.is_big_endian() {
            bytes.reverse();
        }
        return Some(bytes);
    }
    let readonly = |a: &Address| {
        data.get_arch().query_global_properties(a, size, a) & varnode_flags::readonly != 0
    };
    let mut v = v;
    for _ in 0..4 {
        let through = v
            .get_def()
            .and_then(|d| data.obank().get(d))
            .filter(|d| d.code() == CPUI_INDIRECT && readonly(v.get_addr()))
            .and_then(|d| d.get_in(0))
            .and_then(|i| data.vbank().get(i));
        match through {
            Some(n) => v = n,
            None => break,
        }
    }
    let addr = match v.get_def() {
        None if v.is_read_only() || readonly(v.get_addr()) => v.get_addr().clone(),
        Some(d) => readonly_load(data, d)?,
        None => return None,
    };
    if v.get_space().get_type() != unlace_base::space::spacetype::IPTR_PROCESSOR {
        return None;
    }
    let mut bytes = vec![0u8; size as usize];
    data.get_arch().loader_fill(&mut bytes, &addr).ok()?;
    Some(bytes)
}

/// The text a window of stores spells, and its byte count.
fn spelled(stores: &[&Store]) -> Option<(i64, String, i64)> {
    let lo = stores.iter().map(|s| s.off).min()?;
    let hi = stores.iter().map(|s| s.off + s.bytes.len() as i64).max()?;
    let mut bytes: Vec<Option<u8>> = vec![None; (hi - lo) as usize];
    for s in stores {
        for (i, b) in s.bytes.iter().enumerate() {
            bytes[(s.off - lo) as usize + i] = Some(*b);
        }
    }
    let bytes: Vec<u8> = bytes.into_iter().collect::<Option<Vec<u8>>>()?;
    let (s, terminated) = text(&bytes, 1, false)?;
    let tail_zero = bytes[s.len()..].iter().all(|b| *b == 0);
    (terminated && tail_zero && s.chars().count() >= MIN_CHARS && wordlike(&s)).then_some((
        lo,
        s,
        hi - lo,
    ))
}

fn windows(data: &Funcdata, block: BlockId) -> Vec<Window> {
    let ops = data.bb_ops(block);
    let mut groups: BTreeMap<(uintb, VarnodeId), Vec<Store>> = BTreeMap::new();
    for (at, &o) in ops.iter().enumerate() {
        let Some(st) = data.obank().get(o).filter(|p| p.code() == CPUI_STORE) else {
            continue;
        };
        let (Some(sp), Some(ptr)) = (st.get_in(0), st.get_in(1)) else {
            continue;
        };
        let Some(bytes) = stored_bytes(data, o) else {
            continue;
        };
        let Some((base, off)) = base_offset(data, ptr) else {
            continue;
        };
        if in_frame(data, base) {
            continue;
        }
        let space = data.vbank().get(sp).map_or(0, |v| v.get_offset());
        groups.entry((space, base)).or_default().push(Store {
            at,
            op: o,
            off,
            bytes,
        });
    }
    let mut out = Vec::new();
    for ((_, base), stores) in groups {
        let mine: Vec<OpId> = stores
            .iter()
            .flat_map(|t| indirects_on(data, &ops, t.op))
            .collect();
        let mut cut: Vec<Vec<&Store>> = Vec::new();
        for s in &stores {
            let joins = cut.last().and_then(|w| w.last()).is_some_and(|prev| {
                ops[prev.at + 1..s.at].iter().all(|o| {
                    mine.contains(o)
                        || readonly_load(data, *o).is_some()
                        || data
                            .obank()
                            .get(*o)
                            .is_some_and(|p| !touches_memory(p.code()))
                })
            });
            if joins {
                if let Some(w) = cut.last_mut() {
                    w.push(s);
                }
            } else {
                cut.push(vec![s]);
            }
        }
        for w in cut {
            if w.len() < 2 {
                continue;
            }
            let Some((lo, text, bytes)) = spelled(&w) else {
                continue;
            };
            let positions: Vec<(usize, OpId)> = w.iter().map(|s| (s.at, s.op)).collect();
            if store_indirect_chains(data, &ops, &positions).is_none() {
                continue;
            }
            out.push(Window {
                base,
                lo,
                text,
                bytes,
                stores: positions,
            });
        }
    }
    out
}

fn rewrite(data: &mut Funcdata, w: &Window) -> UnlaceResult<()> {
    let (_, last) = *w
        .stores
        .iter()
        .max_by_key(|s| s.0)
        .ok_or_else(|| UnlaceError::lowlevel("storestring: empty window"))?;
    let types = data
        .get_arch()
        .types_rc()
        .ok_or_else(|| UnlaceError::lowlevel("storestring: no type factory"))?;
    let ch = types.get_type_char(types.get_size_of_char())?;
    let ws = data
        .get_arch()
        .manage()
        .get_default_data_space()
        .map_or(1, |s| s.get_word_size());
    let ptr = types.get_type_pointer(types.get_size_of_pointer(), Rc::clone(&ch), ws)?;
    let mut raw = w.text.as_bytes().to_vec();
    raw.push(0);
    let src = data
        .get_internal_string(&raw, raw.len() as int4, ptr, last)
        .ok_or_else(|| UnlaceError::lowlevel("storestring: no string constant"))?;
    let dst = offset(data, w.base, w.lo, last)?;
    let at = data
        .obank()
        .get(last)
        .map(|p| p.get_addr().clone())
        .ok_or_else(|| UnlaceError::lowlevel("storestring: stale store"))?;
    let call = data.new_op(4, at);
    data.op_set_opcode_code(call, CPUI_CALLOTHER);
    let id = data.new_constant(4, BUILTIN_STRNCPY as uintb);
    data.op_set_input(call, id, 0)?;
    data.op_set_input(call, dst, 1)?;
    data.op_set_input(call, src, 2)?;
    let n = data.new_constant(4, w.bytes as uintb);
    data.op_set_input(call, n, 3)?;
    data.op_insert_before(call, last);
    let block = data.obank().get(call).and_then(|p| p.get_parent());
    let ops = block.map(|b| data.bb_ops(b)).unwrap_or_default();
    let chains = store_indirect_chains(data, &ops, &w.stores)
        .ok_or_else(|| UnlaceError::lowlevel("storestring: broken INDIRECT chain"))?;
    fold_chains(data, call, chains)?;
    let first_store = w
        .stores
        .iter()
        .min_by_key(|s| s.0)
        .and_then(|(_, s)| data.obank().get(*s))
        .map_or(0, |p| p.get_addr().get_offset());
    for (_, s) in &w.stores {
        data.op_destroy(*s);
    }
    data.record_stack_string(StackString {
        site: StringSite::Pointer,
        start: w.lo,
        size: w.bytes as int4,
        width: 1,
        text: w.text.clone(),
        first_store,
    });
    Ok(())
}

/// Where a recovered string was built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringSite {
    /// A buffer in the function's own frame; `start` is its signed frame offset.
    Frame,
    /// Memory through a pointer that is not the frame's; `start` is the offset
    /// from that pointer.
    Pointer,
    /// A global array; `start` is its address.
    Global,
}

/// A string a compiler built in place with constant stores, as the
/// `stackstring` passes recovered it: where, its byte offset and size, the
/// element width, the text (without its terminator) and the address of the
/// first store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackString {
    pub site: StringSite,
    pub start: i64,
    pub size: int4,
    pub width: int4,
    pub text: String,
    pub first_store: u64,
}

/// (unlace `stackstring`) Every string the passes recovered in a function.
/// Kept across `Funcdata::clear`.
#[derive(Default)]
struct StringsSlot(std::cell::RefCell<Vec<StackString>>);
crate::unlace_func_state!(StringsSlot, keep_across_clear: true);

/// The `stackstring` passes' methods on [`Funcdata`], as an extension trait so
/// the type can live in a lower crate.
pub trait FuncdataStackstringExt {
    /// (unlace `stackstring`) The strings earlier passes recovered.
    fn stack_strings(&self) -> Vec<StackString>;
    /// (unlace `stackstring`) Remember a string, replacing one of the same
    /// site and start.
    fn record_stack_string(&self, s: StackString);
}

impl FuncdataStackstringExt for Funcdata {
    fn stack_strings(&self) -> Vec<StackString> {
        self.unlace_state::<StringsSlot>().0.borrow().clone()
    }
    fn record_stack_string(&self, s: StackString) {
        let mut all = self.unlace_state::<StringsSlot>().0.borrow_mut();
        all.retain(|o| (o.site, o.start, o.first_store) != (s.site, s.start, s.first_store));
        all.push(s);
    }
}

crate::unlace_flag!(
    /// (unlace `stackstring`) Recover strings a compiler builds with constant
    /// stores: the frame buffer typing of `stackstring` and the pointer runs of
    /// [`crate::storestring`].
    StackStringOpt,
    "stackstring",
    "Constant-store stack strings",
    unset: false,
    shipped: false
);

#[cfg(test)]
mod tests;
