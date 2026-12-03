//! (unlace `rawswitch`) Recover an x86-64 jump table from its instructions, as
//! IDA's switch matcher does, when the value-range models cannot.
//!
//! gcc and clang emit a PIC switch as
//!
//! ```text
//!   cmp  $N,%eax ; ja default        (either order with the lea)
//!   lea  table(%rip),%rdi
//!   movslq (%rdi,%rax,4),%rax
//!   add  %rdi,%rax
//!   jmp  *%rax                        (notrack, or a REX register)
//! ```
//!
//! and clang `-O0` spills the index first and bounds the spilled register:
//!
//! ```text
//!   mov  %rax,slot(%rbp) ; sub $N,%rax ; ja default
//!   mov  slot(%rbp),%rcx ; lea table(%rip),%rax   (either order)
//!   movslq (%rax,%rcx,4),%rcx ; add %rcx,%rax ; jmp *%rax
//! ```
//!
//! where the row is added into the base's register rather than the base into
//! the row's.
//!
//! The table holds `N + 1` offsets from its own start. The value-range models read
//! the index from the data flow, which can make it a constant: zlib's
//! `inflateBack` sets `state->mode = TYPE` just before its `switch (state->mode)`,
//! and gcc threaded every case straight to the next one, so the only path into
//! the dispatch carries `TYPE - TYPE = 0`. The model then reads one row (or none
//! once the constant folds the guard away), the dispatch prints as a computed
//! call, and the eighteen other cases are never decoded. This model matches the
//! instructions instead and takes all `N + 1` rows the `cmp`/`ja` admit.
//!
//! It is a fallback of `JumpTable::recover_addresses`: it runs only when the
//! recovered models failed, on a BRANCHIND in a 64-bit little-endian code space
//! whose bytes match the x86-64 shape (a 22-byte sequence no other ISA's code
//! reproduces by chance), and every row must land within [`MAX_SPAN`] bytes of
//! the jump.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::error::UnlaceResult;
use unlace_base::types::{int4, uint4, uintb};
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::jumptable::{JumpModel, JumpTable, LoadTable};

/// Widest distance from the jump at which a row is still taken as a case
/// (upstream's intraprocedural window, `JumpTable::sanityCheck`).
pub const MAX_SPAN: uintb = 0xffff;

/// The most rows a matched table may have.
pub const MAX_ROWS: uintb = 1024;

/// One matched table: its start and its row count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawTable {
    pub table: uintb,
    pub rows: uintb,
}

/// The bytes before and at `jmp` (`bytes[i]` is at `jmp - back + i`).
struct Window<'a> {
    bytes: &'a [u8],
    back: usize,
}

impl Window<'_> {
    /// The byte at `jmp + off` (`off` may be negative).
    fn at(&self, off: isize) -> Option<u8> {
        let i = self.back as isize + off;
        (i >= 0)
            .then(|| self.bytes.get(i as usize).copied())
            .flatten()
    }

    fn i32_at(&self, off: isize) -> Option<i32> {
        let b = [
            self.at(off)?,
            self.at(off + 1)?,
            self.at(off + 2)?,
            self.at(off + 3)?,
        ];
        Some(i32::from_le_bytes(b))
    }
}

/// The register an x86-64 `modrm` field names, with the REX extension bit.
fn reg(field: u8, rex_bit: bool) -> u8 {
    (field & 7) | if rex_bit { 8 } else { 0 }
}

/// `jmp *%r` ending at `end` (exclusive): its start and register.
fn match_jmp(w: &Window, end: isize) -> Option<(isize, u8)> {
    let modrm = w.at(end - 1)?;
    if w.at(end - 2)? != 0xff || modrm & 0xf8 != 0xe0 {
        return None;
    }
    let mut start = end - 2;
    let mut rex_b = false;
    if let Some(rex) = w.at(start - 1).filter(|&b| b & 0xf0 == 0x40) {
        rex_b = rex & 1 != 0;
        start -= 1;
    }
    if w.at(start - 1) == Some(0x3e) {
        start -= 1;
    }
    Some((start, reg(modrm, rex_b)))
}

/// `add %other,%dst` (REX.W 01 or 03, register form) ending at `end`: its
/// start and the other register.
fn match_add(w: &Window, end: isize, dst: u8) -> Option<(isize, u8)> {
    let (rex, op, modrm) = (w.at(end - 3)?, w.at(end - 2)?, w.at(end - 1)?);
    if rex & 0xf8 != 0x48 || modrm >> 6 != 3 {
        return None;
    }
    let (r, m) = (reg(modrm >> 3, rex & 4 != 0), reg(modrm, rex & 1 != 0));
    match op {
        0x01 if m == dst => Some((end - 3, r)),
        0x03 if r == dst => Some((end - 3, m)),
        _ => None,
    }
}

/// `movslq (%base,%idx,4),%dst` ending at `end`: its start and the index register.
fn match_movslq(w: &Window, end: isize, dst: u8, base: u8) -> Option<(isize, u8)> {
    let (rex, op, modrm, sib) = (
        w.at(end - 4)?,
        w.at(end - 3)?,
        w.at(end - 2)?,
        w.at(end - 1)?,
    );
    if rex & 0xf8 != 0x48 || op != 0x63 || modrm & 0xc7 != 0x04 || sib >> 6 != 2 {
        return None;
    }
    if reg(modrm >> 3, rex & 4 != 0) != dst || reg(sib, rex & 1 != 0) != base {
        return None;
    }
    let idx = reg(sib >> 3, rex & 2 != 0);
    (idx != 4).then_some((end - 4, idx))
}

/// `lea disp(%rip),%base` ending at `end`: its start and the table.
fn match_lea(w: &Window, end: isize, base: u8, jmp: uintb) -> Option<(isize, uintb)> {
    let start = end - 7;
    let (rex, op, modrm) = (w.at(start)?, w.at(start + 1)?, w.at(start + 2)?);
    if rex & 0xfb != 0x48 || op != 0x8d || modrm & 0xc7 != 0x05 {
        return None;
    }
    if reg(modrm >> 3, rex & 4 != 0) != base {
        return None;
    }
    let disp = w.i32_at(start + 3)? as i64;
    let next = (jmp as i64).wrapping_add(end as i64);
    Some((start, next.wrapping_add(disp) as uintb))
}

/// `ja rel` ending at `end`: its start.
fn match_ja(w: &Window, end: isize) -> Option<isize> {
    if w.at(end - 2) == Some(0x77) {
        return Some(end - 2);
    }
    (w.at(end - 6) == Some(0x0f) && w.at(end - 5) == Some(0x87)).then_some(end - 6)
}

/// `cmp $N,%idx` (32- or 64-bit) ending at `end`: its start and `N`.
fn match_cmp(w: &Window, end: isize, idx: u8) -> Option<(isize, uintb)> {
    let with_rex = |start: isize| -> (isize, bool) {
        match w.at(start - 1) {
            Some(r) if r & 0xf0 == 0x40 => (start - 1, r & 1 != 0),
            _ => (start, false),
        }
    };
    if w.at(end - 3) == Some(0x83) {
        let modrm = w.at(end - 2)?;
        let (start, rex_b) = with_rex(end - 3);
        if modrm & 0xf8 == 0xf8 && reg(modrm, rex_b) == idx {
            return Some((start, w.at(end - 1)? as i8 as i64 as uintb));
        }
    }
    if w.at(end - 6) == Some(0x81) {
        let modrm = w.at(end - 5)?;
        let (start, rex_b) = with_rex(end - 6);
        if modrm & 0xf8 == 0xf8 && reg(modrm, rex_b) == idx {
            return Some((start, w.i32_at(end - 4)? as i64 as uintb));
        }
    }
    if idx == 0 && w.at(end - 5) == Some(0x3d) {
        let (start, _) = with_rex(end - 5);
        return Some((start, w.i32_at(end - 4)? as i64 as uintb));
    }
    None
}

/// Match the dispatch shape in `bytes`, whose last `len` bytes are the jump.
/// `jmp` is the jump's address.
pub fn match_dispatch(bytes: &[u8], jmp: uintb, len: usize) -> Option<RawTable> {
    let w = Window {
        bytes,
        back: bytes.len().checked_sub(len)?,
    };
    let (jstart, dst) = match_jmp(&w, len as isize)?;
    if jstart != 0 {
        return None;
    }
    // The row is added to the table base in either register: `movslq` writes
    // the jump's register (gcc) or the one added into it (clang).
    let (astart, other) = match_add(&w, jstart, dst)?;
    let (mstart, idx, base) = match_movslq(&w, astart, dst, other)
        .map(|(m, i)| (m, i, other))
        .or_else(|| match_movslq(&w, astart, other, dst).map(|(m, i)| (m, i, dst)))?;
    let (table, bound) = match_bounded(&w, mstart, base, idx, jmp)
        .or_else(|| match_spilled(&w, mstart, base, idx, jmp))?;
    let rows = bound.checked_add(1)?;
    (2..=MAX_ROWS)
        .contains(&rows)
        .then_some(RawTable { table, rows })
}

/// The register-bound dispatch ending at `mstart`: its table and bound.
fn match_bounded(
    w: &Window,
    mstart: isize,
    base: u8,
    idx: u8,
    jmp: uintb,
) -> Option<(uintb, uintb)> {
    if let Some((lstart, table)) = match_lea(w, mstart, base, jmp) {
        // cmp ; ja ; lea
        let jastart = match_ja(w, lstart)?;
        return Some((table, match_cmp(w, jastart, idx)?.1));
    }
    // lea ; cmp ; ja
    let jastart = match_ja(w, mstart)?;
    let (cstart, bound) = match_cmp(w, jastart, idx)?;
    Some((match_lea(w, cstart, base, jmp)?.1, bound))
}

/// clang `-O0`'s dispatch ending at `mstart`, whose index goes through a stack
/// slot: `mov %s,slot(%rbp)` and `sub` or `cmp $N,%r` (with a `mov` joining `r`
/// and `s` when they differ), `ja`, then `mov slot(%rbp),%idx` and the `lea` in
/// either order.
fn match_spilled(
    w: &Window,
    mstart: isize,
    base: u8,
    idx: u8,
    jmp: uintb,
) -> Option<(uintb, uintb)> {
    let (top, table, slot) = if let Some((lstart, table)) = match_lea(w, mstart, base, jmp) {
        let (rstart, reg, slot) = match_rbp_mov(w, lstart, 0x8b)?;
        (reg == idx).then_some((rstart, table, slot))?
    } else {
        let (rstart, reg, slot) = match_rbp_mov(w, mstart, 0x8b)?;
        let (lstart, table) = match_lea(w, rstart, base, jmp)?;
        (reg == idx).then_some((lstart, table, slot))?
    };
    let mut end = match_ja(w, top)?;
    // Walk back over the spill, the bound and the copy, in whatever order
    // the compiler placed them; `step` numbers them from the `ja` back.
    let mut bound: Option<(usize, u8, uintb)> = None;
    let mut spill: Option<(usize, u8)> = None;
    let mut copy: Option<(usize, u8, u8)> = None;
    for step in 0..3 {
        if bound.is_none()
            && let Some((start, r, n)) = match_bound(w, end)
        {
            bound = Some((step, r, n));
            end = start;
        } else if spill.is_none()
            && let Some((start, s, at)) = match_rbp_mov(w, end, 0x89)
            && at == slot
        {
            spill = Some((step, s));
            end = start;
        } else if copy.is_none()
            && let Some((start, a, b)) = match_reg_copy(w, end)
        {
            copy = Some((step, a, b));
            end = start;
        } else {
            break;
        }
        if let (Some(b), Some(s)) = (bound, spill)
            && b.1 == s.1
        {
            break;
        }
    }
    let ((bstep, r, n), (sstep, s)) = (bound?, spill?);
    if s == r {
        // The spilled register is the bounded one: it is stored before `sub`.
        return (sstep > bstep).then_some((table, n));
    }
    // Otherwise a copy joins the two before the bound, and before the spill
    // when the spill stores the copy.
    let (cstep, src, dst) = copy?;
    let joins = (src, dst) == (r, s) || (src, dst) == (s, r);
    (joins && cstep > bstep && (dst != s || cstep > sstep)).then_some((table, n))
}

/// A 64-bit `mov` between a register and `disp(%rbp)` ending at `end` (`0x8b`
/// loads, `0x89` stores): its start, register and displacement.
fn match_rbp_mov(w: &Window, end: isize, op: u8) -> Option<(isize, u8, i32)> {
    let form = |start: isize, mod_bits: u8| -> Option<(isize, u8)> {
        let (rex, o, modrm) = (w.at(start)?, w.at(start + 1)?, w.at(start + 2)?);
        (rex & 0xfb == 0x48 && o == op && modrm & 0xc7 == mod_bits)
            .then(|| (start, reg(modrm >> 3, rex & 4 != 0)))
    };
    if let Some((start, r)) = form(end - 4, 0x45) {
        return Some((start, r, w.at(end - 1)? as i8 as i32));
    }
    let (start, r) = form(end - 7, 0x85)?;
    Some((start, r, w.i32_at(end - 4)?))
}

/// `sub` or `cmp $N,%r` ending at `end`: its start, `r` and `N`.
fn match_bound(w: &Window, end: isize) -> Option<(isize, u8, uintb)> {
    let with_rex = |start: isize| -> (isize, bool) {
        match w.at(start - 1) {
            Some(r) if r & 0xf0 == 0x40 => (start - 1, r & 1 != 0),
            _ => (start, false),
        }
    };
    let bounding = |modrm: u8| modrm >> 6 == 3 && matches!((modrm >> 3) & 7, 5 | 7);
    if w.at(end - 3) == Some(0x83) && bounding(w.at(end - 2)?) {
        let (start, rex_b) = with_rex(end - 3);
        let n = w.at(end - 1)? as i8 as i64 as uintb;
        return Some((start, reg(w.at(end - 2)?, rex_b), n));
    }
    if w.at(end - 6) == Some(0x81) && bounding(w.at(end - 5)?) {
        let (start, rex_b) = with_rex(end - 6);
        let n = w.i32_at(end - 4)? as i64 as uintb;
        return Some((start, reg(w.at(end - 5)?, rex_b), n));
    }
    if matches!(w.at(end - 5), Some(0x2d | 0x3d)) {
        let (start, _) = with_rex(end - 5);
        return Some((start, 0, w.i32_at(end - 4)? as i64 as uintb));
    }
    None
}

/// A register-to-register `mov` (32- or 64-bit) ending at `end`: its start,
/// source and destination.
fn match_reg_copy(w: &Window, end: isize) -> Option<(isize, u8, u8)> {
    let (op, modrm) = (w.at(end - 2)?, w.at(end - 1)?);
    if !matches!(op, 0x89 | 0x8b) || modrm >> 6 != 3 {
        return None;
    }
    let (start, rex) = match w.at(end - 3) {
        Some(rex) if rex & 0xf0 == 0x40 => (end - 3, rex),
        _ => (end - 2, 0),
    };
    let (r, m) = (reg(modrm >> 3, rex & 4 != 0), reg(modrm, rex & 1 != 0));
    Some(if op == 0x89 {
        (start, r, m)
    } else {
        (start, m, r)
    })
}

/// The `rawswitch` model: a table matched from its instructions.
#[derive(Debug, Clone, Default)]
pub struct JumpModelRaw {
    dests: Vec<uintb>,
    indop: Option<OpId>,
}

impl JumpModel for JumpModelRaw {
    fn is_override(&self) -> bool {
        false
    }

    fn get_table_size(&self) -> int4 {
        self.dests.len() as int4
    }

    fn recover_model(
        &mut self,
        fd: &mut Funcdata,
        indop: OpId,
        _matchsize: uint4,
        _maxtablesize: uint4,
    ) -> UnlaceResult<bool> {
        self.dests.clear();
        self.indop = Some(indop);
        Ok(raw_destinations(fd, indop).is_some_and(|d| {
            self.dests = d;
            true
        }))
    }

    fn build_addresses(
        &self,
        fd: &Funcdata,
        indop: OpId,
        addresstable: &mut Vec<Address>,
        _loadpoints: Option<&mut Vec<LoadTable>>,
        _loadcounts: Option<&mut Vec<int4>>,
    ) -> UnlaceResult<()> {
        addresstable.clear();
        let Some(spc) = fd
            .obank()
            .get(indop)
            .and_then(|o| o.get_addr().get_space().cloned())
        else {
            return Ok(());
        };
        for &d in &self.dests {
            addresstable.push(Address::new(Rc::clone(&spc), d));
        }
        Ok(())
    }

    fn find_unnormalized(
        &mut self,
        _fd: &mut Funcdata,
        _maxaddsub: uint4,
        _maxleftright: uint4,
        _maxext: uint4,
    ) -> UnlaceResult<()> {
        Ok(())
    }

    fn build_labels(
        &self,
        fd: &mut Funcdata,
        addresstable: &mut [Address],
        label: &mut Vec<uintb>,
        _orig: &dyn JumpModel,
    ) -> UnlaceResult<()> {
        match self.indop.and_then(|op| switch_index(&*fd, op)) {
            Some((_, offset, mask)) => {
                for i in 0..addresstable.len() {
                    label.push((i as uintb).wrapping_add(offset) & mask);
                }
            }
            None => label.extend(addresstable.iter().map(Address::get_offset)),
        }
        Ok(())
    }

    fn fold_in_normalization(
        &mut self,
        fd: &mut Funcdata,
        indop: OpId,
    ) -> UnlaceResult<Option<VarnodeId>> {
        let Some((switchvn, _, _)) = switch_index(fd, indop) else {
            return Ok(None);
        };
        fd.op_set_input(indop, switchvn, 0)?;
        Ok(Some(switchvn))
    }

    fn fold_in_guards(&mut self, _fd: &mut Funcdata, _jump: &mut JumpTable) -> UnlaceResult<bool> {
        Ok(false)
    }

    fn sanity_check(
        &mut self,
        fd: &mut Funcdata,
        _indop: OpId,
        addresstable: &mut Vec<Address>,
        _loadpoints: &mut Vec<LoadTable>,
        _loadcounts: Option<&Vec<int4>>,
    ) -> UnlaceResult<bool> {
        Ok(!addresstable.is_empty()
            && addresstable
                .iter()
                .all(|a| fd.get_arch().get_load_image_value(a, 1).is_ok()))
    }

    fn clone_box(&self) -> Box<dyn JumpModel> {
        Box::new(self.clone())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// The rows of the table the jump at `indop` dispatches through, when its
/// instructions match [`match_dispatch`] on an x86-64 image and every row lands
/// within [`MAX_SPAN`] of the jump.
fn raw_destinations(fd: &Funcdata, indop: OpId) -> Option<Vec<uintb>> {
    let arch = fd.get_arch();
    let at = fd.obank().get(indop)?.get_addr().clone();
    let spc = at.get_space().cloned()?;
    if spc.get_addr_size() != 8 || spc.is_big_endian() {
        return None;
    }
    let jmp = at.get_offset();
    const BACK: uintb = 64;
    let byte = |off: uintb| {
        arch.get_load_image_value(&Address::new(Rc::clone(&spc), off), 1)
            .ok()
            .map(|b| b as u8)
    };
    let mut bytes: Vec<u8> = (1..=BACK)
        .map_while(|back| byte(jmp.checked_sub(back)?))
        .collect();
    bytes.reverse();
    let back = bytes.len();
    bytes.extend((0..4).map_while(|i| byte(jmp.checked_add(i)?)));
    let found = (2..=4).find_map(|len| {
        let slice = bytes.get(..back + len)?;
        match_dispatch(slice, jmp, len)
    })?;
    let mut dests = Vec::with_capacity(found.rows as usize);
    for i in 0..found.rows {
        let row = Address::new(Rc::clone(&spc), found.table.checked_add(4 * i)?);
        let off = arch.get_load_image_value(&row, 4).ok()? as u32 as i32 as i64;
        let dest = (found.table as i64).wrapping_add(off) as uintb;
        let span = dest.abs_diff(jmp);
        if span > MAX_SPAN {
            return None;
        }
        dests.push(dest);
    }
    let distinct: std::collections::BTreeSet<_> = dests.iter().collect();
    (distinct.len() >= 2).then_some(dests)
}

/// The defining op of `vn`, when it is written.
fn def(fd: &Funcdata, vn: VarnodeId) -> Option<OpId> {
    fd.vbank().get(vn).filter(|v| v.is_written())?.get_def()
}

/// The non-constant inputs of `op`.
fn free_inputs(fd: &Funcdata, op: OpId) -> Vec<VarnodeId> {
    let Some(o) = fd.obank().get(op) else {
        return Vec::new();
    };
    (0..o.num_input())
        .filter_map(|i| o.get_in(i))
        .filter(|&vn| fd.vbank().get(vn).is_some_and(|v| !v.is_constant()))
        .collect()
}

/// The constant input `slot` of `op`.
fn const_in(fd: &Funcdata, op: OpId, slot: int4) -> Option<uintb> {
    let vn = fd.obank().get(op)?.get_in(slot)?;
    let v = fd.vbank().get(vn)?;
    v.is_constant().then(|| v.get_offset())
}

/// The pointer a LOAD in the destination expression `vn` reads through.
fn find_load(fd: &Funcdata, vn: VarnodeId, depth: u32) -> Option<VarnodeId> {
    let op = def(fd, vn)?;
    let o = fd.obank().get(op)?;
    match o.code() {
        OpCode::CPUI_LOAD => o.get_in(1),
        OpCode::CPUI_INT_ADD
        | OpCode::CPUI_INT_SEXT
        | OpCode::CPUI_INT_ZEXT
        | OpCode::CPUI_COPY
            if depth > 0 =>
        {
            free_inputs(fd, op)
                .into_iter()
                .find_map(|i| find_load(fd, i, depth - 1))
        }
        _ => None,
    }
}

/// The index scaled by 4 in the table pointer `vn`.
fn find_scaled(fd: &Funcdata, vn: VarnodeId, depth: u32) -> Option<VarnodeId> {
    let op = def(fd, vn)?;
    let o = fd.obank().get(op)?;
    match o.code() {
        OpCode::CPUI_INT_MULT if const_in(fd, op, 1) == Some(4) => free_inputs(fd, op).pop(),
        OpCode::CPUI_INT_LEFT if const_in(fd, op, 1) == Some(2) => free_inputs(fd, op).pop(),
        OpCode::CPUI_PTRADD if const_in(fd, op, 2) == Some(4) => {
            o.get_in(1).filter(|&i| free_inputs(fd, op).contains(&i))
        }
        OpCode::CPUI_INT_ADD | OpCode::CPUI_PTRSUB | OpCode::CPUI_COPY if depth > 0 => {
            free_inputs(fd, op)
                .into_iter()
                .find_map(|i| find_scaled(fd, i, depth - 1))
        }
        _ => None,
    }
}

/// The switch variable of the dispatch at `indop` in the current data flow:
/// the varnode the table row is read with, less any zero extension and any
/// constant added to it. Row `i` is taken when it holds `(i + offset) & mask`.
fn switch_index(fd: &Funcdata, indop: OpId) -> Option<(VarnodeId, uintb, uintb)> {
    let dest = fd.obank().get(indop)?.get_in(0)?;
    let ptr = find_load(fd, dest, 4)?;
    let mut idx = find_scaled(fd, ptr, 4)?;
    while let Some(op) = def(fd, idx).filter(|&op| {
        fd.obank()
            .get(op)
            .is_some_and(|o| o.code() == OpCode::CPUI_INT_ZEXT)
    }) {
        idx = fd.obank().get(op)?.get_in(0)?;
    }
    let mut offset: uintb = 0;
    if let Some(op) = def(fd, idx) {
        let code = fd.obank().get(op)?.code();
        let base = free_inputs(fd, op);
        if let ([base], Some(c)) = (base.as_slice(), const_in(fd, op, 1)) {
            match code {
                OpCode::CPUI_INT_ADD => {
                    offset = c.wrapping_neg();
                    idx = *base;
                }
                OpCode::CPUI_INT_SUB => {
                    offset = c;
                    idx = *base;
                }
                _ => {}
            }
        }
    }
    let v = fd.vbank().get(idx)?;
    if v.is_constant() {
        return None;
    }
    let mask = unlace_base::address::calc_mask(v.get_size());
    Some((idx, offset & mask, mask))
}

/// The `rawswitch` model of `table`'s jump at `indirect`, when the option is on.
pub fn recover(
    _table: &JumpTable,
    fd: &mut Funcdata,
    indirect: OpId,
    matchsize: uint4,
    maxtablesize: uint4,
) -> UnlaceResult<Option<Box<dyn JumpModel>>> {
    if !fd.get_arch().unlace_options.get::<RawSwitch>().0 {
        return Ok(None);
    }
    let mut model = JumpModelRaw::default();
    if model.recover_model(fd, indirect, matchsize, maxtablesize)? {
        return Ok(Some(Box::new(model)));
    }
    Ok(None)
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.rawswitch_recover = Some(recover);
}

/// (unlace) Parse `option rawswitch on|off`.
pub struct OptionRawSwitch;

impl OptionRawSwitch {
    /// The option name.
    pub const NAME: &'static str = "rawswitch";

    /// Parse and validate the value.
    pub fn apply(&self, p1: &str) -> UnlaceResult<(bool, String)> {
        let on = crate::options::on_or_off(p1)?;
        let state = if on { "on" } else { "off" };
        Ok((
            on,
            format!("Jump tables matched from their instructions turned {state}"),
        ))
    }
}

/// (unlace) Recover a jump table from its x86-64 instructions when the models
/// fail (option `rawswitch`, default on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawSwitch(pub bool);

impl crate::optionset::UnlaceOption for RawSwitch {
    const NAME: &'static str = "rawswitch";
    crate::unlace_option_id!();

    fn unset() -> Self {
        RawSwitch(false)
    }

    fn shipped() -> Self {
        RawSwitch(true)
    }

    fn parse(value: &str) -> UnlaceResult<(Self, String)> {
        let (on, msg) = OptionRawSwitch.apply(value)?;
        Ok((RawSwitch(on), msg))
    }
}

#[cfg(test)]
mod tests;
