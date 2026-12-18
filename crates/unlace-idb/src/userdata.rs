//! What an analyst records about a function and its data beyond names and prototypes:
//! the stack frame (an IDA 9 frame is a record type), register variables, typed and named
//! data items, IDA's operand representations, and Hex-Rays' per-function user data (variable
//! names and types, comments, number formats, call prototypes).
//!
//! The Hex-Rays blobs live on a node of their own, which the function's node names in its
//! altval 2 (plus one); each kind is one blob, the values of one tag (`v`, `c`, `f`, `d`)
//! in index order. Their layouts are libida's and hexx64's (9.x) serializers, read back the
//! way `.research/ida-internals/hxdecode.py` does.

use crate::database::{TypeInfo, Walk};
use crate::id0::{ARRAY_ALT_TAG, ARRAY_SUP_TAG};
use crate::typestring::FrameMember;
use crate::reader::{Reader, cstr};
use crate::{Error, Result};

const NSUP_FRAME: u64 = 0x10_a000;
const NSUP_REGVARS: u64 = 0x4000;
const NALT_HEXRAYS: u64 = 2;
const FF_NAME: u32 = 0x4000;
const FF_LABL: u32 = 0x8000;
const DT_TYPE: u32 = 0xf000_0000;
const XREF_USER: u8 = 0x20;
const FL_CF: u8 = 16;
const FL_CN: u8 = 17;

/// One byte the analyst patched (`$ patches`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Patch {
    pub address: u64,
    /// The byte the database holds now.
    pub value: u8,
}

/// A function's stack frame as IDA keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    /// Bytes of local variables (`frsize`).
    pub locals: u64,
    /// Bytes of saved registers (`frregs`).
    pub saved: u64,
    /// Bytes of stack arguments the function removes (`argsize`).
    pub purged: u64,
    /// The frame record's type string: IDA 9 lays the frame out as a record at stated
    /// offsets, the locals first, then the saved registers, the return address and the
    /// arguments. `None` for an older database, which keeps frames as structures.
    pub type_info: Option<TypeInfo>,
    /// The members of an IDA 8 or older frame structure, in the same frame-record
    /// offsets [`crate::frame_members`] gives an IDA 9 frame; empty for IDA 9.
    pub members: Vec<FrameMember>,
}

impl Frame {
    /// The offset from the stack pointer at entry of the byte at `offset` in the frame
    /// record: the return address (or, without one, the first argument) starts at the
    /// stack pointer at entry, right after the locals and the saved registers.
    pub fn entry_offset(&self, offset: u64) -> i64 {
        offset as i64 - (self.locals + self.saved) as i64
    }
}

/// A register renamed over a range of a function (`regvar_t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegVar {
    pub start: u64,
    pub end: u64,
    /// The register as the processor module spells it.
    pub register: String,
    pub name: String,
    pub comment: String,
}

/// A data item the analysis or the analyst named or typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataItem {
    pub address: u64,
    pub size: u64,
    /// The item's own kind (`Byte`, `Dword`, `Strlit`, `Struct`, ...).
    pub kind: &'static str,
    /// Its name, when it has one that is not a dummy (`dword_1234`).
    pub name: Option<String>,
    /// The name was given by a person or a loader, not generated (`aHello`).
    pub user_name: bool,
    /// The type IDA applied to it.
    pub type_info: Option<TypeInfo>,
}

/// How an instruction operand is shown, when IDA was told (`op_dec`, `op_chr`, ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperandForm {
    pub address: u64,
    pub operand: u8,
    /// `hex`, `dec`, `char`, `seg`, `off`, `bin`, `oct`, `enum`, `fop`, `stroff`, `stk`,
    /// `float` or `cust`.
    pub form: &'static str,
}

/// Where Hex-Rays keeps a variable (`vdloc_t`): a register number is a micro-register.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VarLocation {
    None,
    Stack(i64),
    Reg { reg: u32, off: u32 },
    Pair { lo: u32, hi: u32 },
    RegRel { reg: u32, off: i64 },
    Static(u64),
    Scattered(Vec<(VarLocation, u32, u32)>),
}

/// A Hex-Rays variable the analyst renamed, retyped or commented (`lvar_saved_info_t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserVariable {
    pub location: VarLocation,
    /// Where the variable is defined: the function's entry minus one for an argument.
    /// Hex-Rays records the definition by an instruction itself or one byte into it.
    pub definition: u64,
    /// The start of the instruction holding [`Self::definition`] (itself where the
    /// database has no item there).
    pub instruction: u64,
    pub name: String,
    /// Its type string, when one was set.
    pub type_bytes: Vec<u8>,
    pub comment: String,
    pub flags: u32,
}

/// A comment the analyst put in the Hex-Rays output (`user_cmts_t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserComment {
    pub address: u64,
    /// Where at that address the comment shows (`item_preciser_t`).
    pub position: u32,
    pub text: String,
}

/// A number format the analyst chose in the Hex-Rays output (`user_numforms_t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserNumber {
    pub address: u64,
    pub operand: u8,
    /// As [`OperandForm::form`].
    pub form: &'static str,
    /// The enum or structure an `enum`/`stroff` form names.
    pub type_name: Option<String>,
}

/// A call prototype the analyst gave one call (`udcall_t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserCall {
    pub address: u64,
    pub name: String,
    pub type_info: TypeInfo,
}

/// A function's Hex-Rays user data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HexRays {
    pub variables: Vec<UserVariable>,
    /// Added to an IDA frame offset (from the frame's lowest local) to get the stack
    /// offset of a variable's [`VarLocation::Stack`].
    pub stack_delta: i64,
    /// Variables the analyst merged (`lvar_mapping_t`): `(location, definition)` of
    /// the one mapped, then of the one it was mapped onto.
    pub maps: Vec<((VarLocation, u64), (VarLocation, u64))>,
    pub comments: Vec<UserComment>,
    pub numbers: Vec<UserNumber>,
    pub calls: Vec<UserCall>,
}

impl HexRays {
    pub fn is_empty(&self) -> bool {
        self.variables.is_empty()
            && self.maps.is_empty()
            && self.comments.is_empty()
            && self.numbers.is_empty()
            && self.calls.is_empty()
    }
}

/// The operand-type nibbles of IDA's flags (`FF_0*`/`FF_1*`), by value.
const FORMS: [&str; 14] = [
    "void", "hex", "dec", "char", "seg", "off", "bin", "oct", "enum", "fop", "stroff", "stk",
    "float", "cust",
];

/// The representation nibble of operand `n` in flags `flags` (operands past the first
/// two share the second's).
fn operand_form(flags: u64, n: u8) -> Option<&'static str> {
    let n = u32::from(n.min(7));
    let shift = 20 + 4 * (n + u32::from(n > 1));
    let nibble = ((flags >> shift) & 0xf) as usize;
    (nibble != 0).then(|| FORMS.get(nibble).copied()).flatten()
}

fn short<E>(_: E) -> Error {
    Error::Format("unexpected end of the record".into())
}

impl Walk<'_> {
    /// The frame of the function at `start`, from its `$ funcs` record's sizes and its
    /// frame blob.
    pub(crate) fn frame(
        &self,
        start: u64,
        id: u64,
        locals: u64,
        saved: u64,
        purged: u64,
    ) -> Frame {
        let blob: Vec<u8> = self
            .id0
            .continuous(self.node(start), ARRAY_SUP_TAG, NSUP_FRAME)
            .concat();
        let type_info = match blob.split_first() {
            Some((1, rest)) => {
                let mut r = Reader::new(rest);
                let type_bytes = take_cstr(&mut r).to_vec();
                let fields = take_cstr(&mut r).to_vec();
                (!type_bytes.is_empty()).then_some(TypeInfo { type_bytes, fields })
            }
            _ => None,
        };
        let members = if type_info.is_none() && id != 0 && id != self.w.max() {
            self.legacy_frame(id)
        } else {
            Vec::new()
        };
        Frame {
            locals,
            saved,
            purged,
            type_info,
            members,
        }
    }

    /// The netnode of a structure or member id, which the database stores relative to
    /// the first netnode IDA hands out (`0xff000000`, or `0xff00000000000000` in a 64-bit
    /// database).
    fn struct_node(&self, id: u64) -> u64 {
        let base = if self.w.wide {
            0xff00_0000_0000_0000
        } else {
            0xff00_0000
        };
        if id >= base { id } else { base | id }
    }

    /// The members of an IDA 8 or older frame, the structure whose id the function
    /// record holds (`func_t::frame`). Its node's `M` supvals from 0 list the members: a
    /// flags word and a count, then per member its node, its start as the distance
    /// from the previous member's end, its size (each an address-sized packed
    /// value), its flags and its properties. A member's node is named
    /// `$ F<function>.<name>` and keeps its type string like an address does; the
    /// return address and the saved registers are ` r` and ` s`. A member without a
    /// type string has only the width its flags give.
    fn legacy_frame(&self, id: u64) -> Vec<FrameMember> {
        let node = self.struct_node(id);
        let list: Vec<u8> = self.id0.continuous(node, b'M', 0).concat();
        let mut r = Reader::new(&list);
        let mut read = || -> Result<Vec<FrameMember>> {
            r.unpack_dd()?;
            let count = r.unpack_dd()?;
            let mut out = Vec::new();
            let mut end = 0u64;
            for _ in 0..count.min(1 << 16) {
                let member = r.unpack_usize(self.w)?;
                let offset = end.wrapping_add(r.unpack_usize(self.w)?);
                let size = r.unpack_usize(self.w)?;
                r.unpack_dd()?;
                r.unpack_dd()?;
                end = offset.wrapping_add(size);
                let member_node = self.struct_node(member);
                let full = self.id0.node_name(member_node).map(crate::reader::cstr);
                let name = full
                    .and_then(|n| n.iter().position(|b| *b == b'.').map(|dot| &n[dot + 1..]))
                    .map(|n| String::from_utf8_lossy(n).into_owned());
                let special = name.as_deref().is_none_or(|n| n.starts_with(' '));
                let typed = self.type_string(self.address(member_node));
                let (type_bytes, fields) = typed
                    .map(|t| (t.type_bytes, t.fields))
                    .unwrap_or_default();
                out.push(FrameMember {
                    name: name.filter(|_| !special),
                    offset,
                    special,
                    width_only: type_bytes.is_empty(),
                    type_bytes,
                    fields,
                    size: Some(size),
                });
            }
            Ok(out)
        };
        read().unwrap_or_default()
    }

    /// The `count` register variables of the function at `start`.
    pub(crate) fn regvars(&self, start: u64, count: u16) -> Result<Vec<RegVar>> {
        let blob: Vec<u8> = self
            .id0
            .continuous(self.node(start), ARRAY_SUP_TAG, NSUP_REGVARS)
            .concat();
        read_regvars(&blob, start, count, self.w)
    }

    /// Every data item that has a name that is not a dummy or a type of its own.
    pub(crate) fn data_items(&self) -> Vec<DataItem> {
        let mut out = Vec::new();
        for item in self.bytes.items() {
            if !item.flags.is_data() {
                continue;
            }
            let raw = item.flags.0;
            let named = raw & FF_NAME != 0;
            let type_info = self.type_string(item.address);
            if !named && type_info.is_none() {
                continue;
            }
            let name = if named {
                self.label(item.address)
            } else {
                None
            };
            out.push(DataItem {
                address: item.address,
                size: item.size,
                kind: data_kind(raw),
                user_name: name.is_some() && raw & FF_LABL == 0,
                name,
                type_info,
            });
        }
        out
    }

    /// Each call instruction with user code xrefs (`XREF_USER`) to call targets and no
    /// call xref IDA made itself: an indirect call the analyst resolved.
    pub(crate) fn user_calls(&self) -> Vec<(u64, Vec<u64>)> {
        use std::collections::{BTreeMap, BTreeSet};
        let mut user: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        let mut found: BTreeSet<u64> = BTreeSet::new();
        for entry in &self.id0.entries {
            let row = crate::records::netnode_row(self.w, entry);
            let (Some(node), Some(b'x'), Some(idx)) = (row.node, row.tag, row.idx) else {
                continue;
            };
            let Some(&kind) = entry.value.first() else {
                continue;
            };
            if !matches!(kind & 0x1f, FL_CF | FL_CN) {
                continue;
            }
            let from = self.address(node);
            if kind & XREF_USER != 0 {
                user.entry(from).or_default().push(self.address(idx));
            } else {
                found.insert(from);
            }
        }
        user.into_iter()
            .filter(|(from, _)| !found.contains(from))
            .collect()
    }

    /// The bytes `$ patches` lists (an altval per patched address, holding its
    /// original byte), each with the byte the database holds now.
    pub(crate) fn patches(&self) -> Vec<Patch> {
        let Some(node) = self.id0.node_by_name("$ patches") else {
            return Vec::new();
        };
        let mut out: Vec<Patch> = self
            .id0
            .sup_range(node, ARRAY_ALT_TAG)
            .filter_map(|(index, _)| {
                let address = self.address(index);
                let value = self.bytes.flags(address)?.value()?;
                Some(Patch { address, value })
            })
            .collect();
        out.sort_by_key(|p| p.address);
        out.dedup_by_key(|p| p.address);
        out
    }

    /// The operands of code items IDA was told how to show.
    pub(crate) fn operand_forms(&self) -> Vec<OperandForm> {
        let mut out = Vec::new();
        for (address, flags) in self.bytes.heads() {
            if !flags.is_code() {
                continue;
            }
            for operand in 0..2 {
                if let Some(form) = operand_form(u64::from(flags.0), operand) {
                    out.push(OperandForm {
                        address,
                        operand,
                        form,
                    });
                }
            }
        }
        out
    }

    /// The start of the item holding `address`: back over its tail bytes, at most
    /// the longest instruction.
    fn item_head(&self, address: u64) -> u64 {
        let mut head = address;
        while address - head < 16 && self.bytes.flags(head).is_some_and(|f| f.is_tail()) && head > 0
        {
            head -= 1;
        }
        if self.bytes.flags(head).is_some_and(|f| f.is_tail()) {
            address
        } else {
            head
        }
    }

    /// The Hex-Rays user data of the function at `start`; each blob that does not
    /// parse is left out and reported.
    pub(crate) fn hexrays(&self, start: u64) -> (HexRays, Vec<String>) {
        let mut hx = HexRays::default();
        let mut errors = Vec::new();
        let Some(node) = self
            .id0
            .sup(self.node(start), NALT_HEXRAYS, ARRAY_ALT_TAG)
            .and_then(|v| self.w.from_le(v))
            .map(|v| self.w.wrap(v.wrapping_sub(1)))
        else {
            return (hx, errors);
        };
        let blob = |tag: u8| -> Vec<u8> {
            self.id0
                .sup_range(node, tag)
                .flat_map(|(_, v)| v.iter().copied())
                .collect()
        };
        let wide = self.w.wide;
        let mut read = |tag: u8, what: &str, f: &mut dyn FnMut(&[u8]) -> Result<()>| {
            let bytes = blob(tag);
            if !bytes.is_empty()
                && let Err(e) = f(&bytes)
            {
                errors.push(format!("{start:#x}: Hex-Rays {what}: {e}"));
            }
        };
        read(b'v', "variables", &mut |b| {
            (hx.variables, hx.maps, hx.stack_delta) = read_variables(b, start, wide)?;
            Ok(())
        });
        for v in &mut hx.variables {
            v.instruction = self.item_head(v.definition);
        }
        read(b'c', "comments", &mut |b| {
            hx.comments = read_comments(b, start, wide)?;
            Ok(())
        });
        read(b'f', "number formats", &mut |b| {
            hx.numbers = read_numbers(b, start, wide)?;
            Ok(())
        });
        read(b'd', "call prototypes", &mut |b| {
            hx.calls = read_calls(b, wide)?;
            Ok(())
        });
        (hx, errors)
    }
}

fn take_cstr<'a>(r: &mut Reader<'a>) -> &'a [u8] {
    let rest = r.rest();
    let s = cstr(rest);
    let _ = r.take((s.len() + 1).min(rest.len()));
    s
}

fn data_kind(flags: u32) -> &'static str {
    match (flags & DT_TYPE) >> 28 {
        0x0 => "Byte",
        0x1 => "Word",
        0x2 => "Dword",
        0x3 => "Qword",
        0x4 => "Tbyte",
        0x5 => "Strlit",
        0x6 => "Struct",
        0x7 => "Oword",
        0x8 => "Float",
        0x9 => "Double",
        0xa => "Packreal",
        0xb => "Align",
        0xd => "Custom",
        0xe => "Yword",
        0xf => "Zword",
        _ => "Reserved",
    }
}

/// `count` register variables: per variable the range as offsets from the function's
/// entry, then the register, its name and a comment as `dd`-length strings.
pub(crate) fn read_regvars(
    blob: &[u8],
    start: u64,
    count: u16,
    w: crate::reader::Width,
) -> Result<Vec<RegVar>> {
    let mut r = Reader::new(blob);
    let mut out = Vec::new();
    for _ in 0..count {
        let first = w.wrap(start.wrapping_add(r.unpack_usize(w)?));
        let end = first
            .checked_add(r.unpack_usize(w)?)
            .filter(|e| *e <= w.max())
            .ok_or_else(|| Error::Format("a register variable past the address space".into()))?;
        let mut ds = || -> Result<String> {
            let len = r.unpack_dd()? as usize;
            Ok(String::from_utf8_lossy(r.take(len)?).into_owned())
        };
        let register = ds()?;
        let name = ds()?;
        let comment = ds()?;
        if register.is_empty() || name.is_empty() {
            return Err(Error::Format(
                "a register variable without a register or a name".into(),
            ));
        }
        out.push(RegVar {
            start: first,
            end,
            register,
            name,
            comment,
        });
    }
    Ok(out)
}

/// An address stored relative to the function's entry, plus one.
fn relative(r: &mut Reader, base: u64, wide: bool) -> Result<u64> {
    Ok(if wide {
        base.wrapping_add(r.unpack_dq()?).wrapping_sub(1)
    } else {
        (base as u32)
            .wrapping_add(r.unpack_dd()?)
            .wrapping_sub(1)
            .into()
    })
}

pub(crate) fn dt(r: &mut Reader) -> Result<u32> {
    let b = r.u8()?;
    let v = if b & 0x80 != 0 {
        u32::from(b & 0x7f) | (u32::from(r.u8()?) << 7)
    } else {
        u32::from(b)
    };
    v.checked_sub(1)
        .ok_or_else(|| Error::Format("a malformed dt value".into()))
}

pub(crate) fn de(r: &mut Reader) -> Result<u32> {
    let mut acc = 0u32;
    for _ in 0..5 {
        let b = r.u8()?;
        if b & 0x80 == 0 {
            return Ok((acc << 6) | u32::from(b & 0x3f));
        }
        acc = (acc << 7) | u32::from(b & 0x7f);
    }
    Err(Error::Format("an unterminated de value".into()))
}

/// One serialized location (the `argloc_t` encoding; see `unlace_til`'s reader).
pub(crate) fn read_location(r: &mut Reader, wide: bool, depth: usize) -> Result<VarLocation> {
    if depth > 4 {
        return Err(Error::Format("a location nested too deeply".into()));
    }
    let t = r.u8()?;
    if t != 0xff {
        return Ok(match t {
            0 => VarLocation::Stack(0),
            0x80 => VarLocation::None,
            0x81.. => {
                let hi = r.u8()?;
                VarLocation::Pair {
                    lo: u32::from(t & 0x7f) - 1,
                    hi: u32::from(hi).saturating_sub(1),
                }
            }
            _ => VarLocation::Reg {
                reg: u32::from(t) - 1,
                off: 0,
            },
        });
    }
    let typ = dt(r)?;
    let wide = typ & 0x20 != 0 || wide;
    let typ = typ & !0x20;
    let value = |r: &mut Reader| -> Result<u64> {
        let lo = u64::from(de(r)?);
        let hi = if wide { u64::from(de(r)?) } else { 0 };
        Ok(lo | (hi << 32))
    };
    Ok(match typ {
        0 => VarLocation::Stack(value(r)? as i64),
        2 => VarLocation::Reg {
            reg: dt(r)?,
            off: dt(r)?,
        },
        3 => VarLocation::Pair {
            lo: dt(r)?,
            hi: dt(r)?,
        },
        4 => {
            let reg = dt(r)?;
            VarLocation::RegRel {
                reg,
                off: value(r)? as i64,
            }
        }
        5 => VarLocation::Static(value(r)?),
        t if t & 0xc0 != 0 => {
            let small = t & 0x40 != 0 && t < 0x80;
            let n = if small { t & 0x3f } else { t & 0x7f };
            let mut parts = Vec::new();
            for _ in 0..n {
                let piece = read_location(r, wide, depth + 1)?;
                let off = dt(r)?;
                let size = if small { dt(r)? } else { de(r)? };
                parts.push((piece, off, size));
            }
            VarLocation::Scattered(parts)
        }
        other => {
            return Err(Error::Format(format!("unknown location type {other:#x}")));
        }
    })
}

/// The variables, the merges and the stack delta of an `lvar_uservec_t` (versions 121
/// and 122, the same layout): a header, then per variable its location and definition
/// address, name, type string, comment and flags, then the merged pairs of locations.
#[allow(clippy::type_complexity)]
fn read_variables(
    blob: &[u8],
    start: u64,
    wide: bool,
) -> Result<(
    Vec<UserVariable>,
    Vec<((VarLocation, u64), (VarLocation, u64))>,
    i64,
)> {
    let mut r = Reader::new(blob);
    let version = r.unpack_dd()?;
    if !(121..=122).contains(&version) {
        return Err(Error::Format(format!("version {version}, not 121 or 122")));
    }
    r.unpack_dd()?;
    r.unpack_dd()?;
    let count = r.unpack_dd()?;
    let stack_delta = i64::from(r.unpack_dd()? as i32);
    let mut out = Vec::new();
    for _ in 0..count.min(1 << 16) {
        let location = read_location(&mut r, wide, 0)?;
        let definition = relative(&mut r, start, wide)?;
        let name = String::from_utf8_lossy(take_cstr(&mut r)).into_owned();
        let type_bytes = take_cstr(&mut r).to_vec();
        let comment = String::from_utf8_lossy(take_cstr(&mut r)).into_owned();
        let flags = r.unpack_dd()?;
        out.push(UserVariable {
            location,
            definition,
            instruction: definition,
            name,
            type_bytes,
            comment,
            flags,
        });
    }
    let mut maps = Vec::new();
    if !r.is_empty() {
        let count = r.unpack_dd()?;
        for _ in 0..count.min(1 << 16) {
            let from = read_location(&mut r, wide, 0)?;
            let from_def = relative(&mut r, start, wide)?;
            let to = read_location(&mut r, wide, 0)?;
            let to_def = relative(&mut r, start, wide)?;
            maps.push(((from, from_def), (to, to_def)));
        }
    }
    Ok((out, maps, stack_delta))
}

/// `user_cmts_t`: a version byte, then per comment its address, position and text.
fn read_comments(blob: &[u8], start: u64, wide: bool) -> Result<Vec<UserComment>> {
    let mut r = Reader::new(blob);
    let version = r.u8()?;
    if version > 2 {
        return Err(Error::Format(format!("version {version}")));
    }
    let count = r.unpack_dd()?;
    let mut out = Vec::new();
    for _ in 0..count.min(1 << 20) {
        let address = relative(&mut r, start, wide)?;
        let mut position = r.unpack_dd()?;
        if version == 1 && position & 0x8000_0000 != 0 {
            position = (position & 0x3fff_ffff) | 0x4000_0000;
        }
        let text = String::from_utf8_lossy(take_cstr(&mut r)).into_owned();
        out.push(UserComment {
            address,
            position,
            text,
        });
    }
    Ok(out)
}

/// `user_numforms_t`: a version byte, then per operand its address, operand number
/// and flags, and the type an enum or structure-offset form names.
fn read_numbers(blob: &[u8], start: u64, wide: bool) -> Result<Vec<UserNumber>> {
    let mut r = Reader::new(blob);
    let version = r.u8()?;
    let count = r.unpack_dd()?;
    let mut out = Vec::new();
    for _ in 0..count.min(1 << 20) {
        let address = relative(&mut r, start, wide)?;
        let operand = r.u8()? & 7;
        let flags = if version == 1 {
            u64::from(r.unpack_dd()?)
        } else {
            r.unpack_dq()?
        };
        let form = operand_form(flags, operand).unwrap_or("void");
        let type_name = if matches!(form, "enum" | "stroff") {
            let name = String::from_utf8_lossy(take_cstr(&mut r)).into_owned();
            if form == "enum" {
                r.u8()?;
            }
            Some(name)
        } else {
            None
        };
        out.push(UserNumber {
            address,
            operand,
            form,
            type_name,
        });
    }
    Ok(out)
}

/// `udcall_map_t`: per call its absolute address, the name and type string and
/// fields of its prototype as `dd`-length strings.
fn read_calls(blob: &[u8], wide: bool) -> Result<Vec<UserCall>> {
    let mut r = Reader::new(blob);
    if r.unpack_dd()? != 1 {
        return Err(Error::Format("not version 1".into()));
    }
    let count = r.unpack_dd()?;
    let mut out = Vec::new();
    for _ in 0..count.min(1 << 20) {
        let address = if wide {
            r.unpack_dq()?
        } else {
            u64::from(r.unpack_dd()?)
        };
        let mut ds = || -> Result<Vec<u8>> {
            let len = r.unpack_dd()? as usize;
            Ok(r.take(len).map_err(short)?.to_vec())
        };
        let name = String::from_utf8_lossy(cstr(&ds()?)).into_owned();
        let type_bytes = cstr(&ds()?).to_vec();
        let fields = ds()?;
        out.push(UserCall {
            address,
            name,
            type_info: TypeInfo { type_bytes, fields },
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
