//! The argument locations of a function type string whose convention states every
//! one (`__usercall`, `__userpurge`), read without decoding the types around them.
//!
//! A type string (`typeinf.hpp`'s serialized `type_t`) puts a `__usercall` function's
//! return location after its return type and each argument's location after the
//! argument's type, in the `argloc_t` encoding Hex-Rays' variables use too
//! ([`crate::userdata`]). [`usercall`] walks the types only far enough to find where
//! each one ends, and returns the same function as a plain one (convention `__cdecl`,
//! or `...` for a variadic `__usercall`, the locations taken out), which any TIL
//! renderer spells, with the locations and the width of each value beside it: the
//! layout of the encoding is `unlace_til`'s reader's, which follows idb-rs's.

use crate::reader::Reader;
use crate::userdata::{VarLocation, de, dt, read_location};
use crate::{Error, Result};

const MAX_DEPTH: usize = 48;
const MAX_ARGS: u32 = 512;
const CC_VOIDARG: u8 = 0x2;
const CC_CDECL: u8 = 0x3;
const CC_ELLIPSIS: u8 = 0x4;

/// The sizes a type string leaves to the compiler (`int`, `bool`, an enum) and the
/// pointer size, from the database.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    pub int: u8,
    pub bool: u8,
    pub enumeration: u8,
    pub pointer: u8,
}

/// How wide a value is, as far as the type string alone says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Width {
    Bytes(u64),
    /// A named type (`DWORD`), or `#<ordinal>` of a local type, to look up.
    Named(String),
    Unknown,
}

/// A `__usercall` or `__userpurge` function type taken apart by [`usercall`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserCallType {
    /// `__usercall` or `__userpurge`.
    pub keyword: &'static str,
    /// The same function type with a plain convention and no locations.
    pub plain: Vec<u8>,
    /// The return value's location and width; `None` for a function returning `void`.
    pub ret: Option<(VarLocation, Width)>,
    /// Each argument's location and width, in order.
    pub args: Vec<(VarLocation, Width)>,
}

fn bad<T>(what: &str) -> Result<T> {
    Err(Error::Format(what.to_string()))
}

/// Offset of `r` in `bytes`.
fn at(bytes: &[u8], r: &Reader) -> usize {
    bytes.len() - r.rest().len()
}

fn peek(r: &Reader) -> Option<u8> {
    r.rest().first().copied()
}

/// A `dt` length, then that many bytes (fewer at the end of the data).
fn dt_bytes<'a>(r: &mut Reader<'a>) -> Result<&'a [u8]> {
    let n = dt(r)? as usize;
    let n = n.min(r.rest().len());
    r.take(n)
}

/// A `dt` count, or a `de` one after the `0x7FFE` escape; `None` for 0.
fn dt_de(r: &mut Reader) -> Result<Option<u32>> {
    match dt(r)? {
        0 => Ok(None),
        0x7ffe => de(r).map(Some),
        n => Ok(Some(n)),
    }
}

/// A `da` array descriptor.
fn da(r: &mut Reader) -> Result<()> {
    let mut b = 0;
    while peek(r).is_some_and(|t| t & 0x80 != 0) {
        r.u8()?;
        b += 1;
        if b >= 4 {
            r.u8()?;
            let mut a = 0;
            while peek(r).is_some_and(|y| y & 0x80 != 0) {
                r.u8()?;
                a += 1;
                if a >= 4 {
                    return Ok(());
                }
            }
            return Ok(());
        }
    }
    Ok(())
}

/// A type attribute's bits (the extended pairs skipped).
fn type_attribute(r: &mut Reader) -> Result<u16> {
    let Some(byte0) = peek(r) else {
        return Ok(0);
    };
    r.u8()?;
    let mut tattr: u16 = 0;
    if byte0 != 0xfe {
        tattr = ((u16::from(byte0) & 1) | ((u16::from(byte0) >> 3) & 6)) + 1;
    }
    if byte0 == 0xfe || tattr == 8 {
        let mut shift = 0u32;
        while let Some(next) = peek(r) {
            r.u8()?;
            if next == 0 {
                return bad("a zero byte in a type attribute");
            }
            tattr |= u16::from(next & 0x7f) << shift;
            if next & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift >= u16::BITS {
                return bad("an unterminated type attribute");
            }
        }
    }
    const TAH_HASATTRS: u16 = 0x0010;
    if tattr & TAH_HASATTRS != 0 {
        tattr &= !TAH_HASATTRS;
        let n = dt(r)?;
        for _ in 0..n.min(256) {
            dt_bytes(r)?;
            dt_bytes(r)?;
        }
    }
    Ok(tattr)
}

fn tah(r: &mut Reader) -> Result<Option<u16>> {
    match peek(r) {
        Some(0xfe) => type_attribute(r).map(Some),
        _ => Ok(None),
    }
}

fn sdacl(r: &mut Reader) -> Result<Option<u16>> {
    match peek(r) {
        Some(0xc0..=0xc1 | 0xd0..=0xd1 | 0xe0..=0xe1 | 0xf0..=0xf1) => type_attribute(r).map(Some),
        _ => Ok(None),
    }
}

fn ext_att(r: &mut Reader) -> Result<()> {
    let start = match dt(r)? {
        0x400 | 0x200 => return Ok(()),
        other => other,
    };
    for bit in 0..8 {
        if (start >> bit) & 1 != 0 {
            r.u8()?;
        }
    }
    Ok(())
}

fn spoiled(r: &mut Reader, n: u32) -> Result<()> {
    for _ in 0..n.min(256) {
        let b = r.u8()?;
        if b & 0x80 != 0 {
            if b == 0xff {
                dt(r)?;
            }
            r.u8()?;
        }
    }
    Ok(())
}

/// The calling-convention byte of a function type, past any spoiled-register and
/// attribute prefixes.
fn read_cc(r: &mut Reader) -> Result<u8> {
    let mut cc = r.u8()?;
    if cc & 0xf0 != 0xa0 {
        return Ok(cc);
    }
    let next = peek(r);
    if cc & 0x0f != 0x0f || next.is_some_and(|b| b & 0x80 == 0) {
        for _ in 0..64 {
            if cc & 0x0f == 0x0f {
                r.u8()?;
            } else {
                spoiled(r, u32::from(cc & 0x0f))?;
            }
            cc = r.u8()?;
            if cc & 0xf0 != 0xa0 {
                return Ok(cc);
            }
        }
        bad("an unterminated calling-convention prefix")
    } else {
        let byte2 = r.u8()?;
        de(r)?;
        if byte2 & 1 != 0 {
            let n = dt(r)?;
            spoiled(r, n)?;
        }
        r.u8()
    }
}

/// Step over one type, and say how wide it is when the type string alone tells.
fn skip(r: &mut Reader, sizes: Sizes, wide: bool, depth: usize) -> Result<Width> {
    if depth > MAX_DEPTH {
        return bad("a type nested too deeply");
    }
    let meta = r.u8()?;
    let base = meta & 0x0f;
    let flags = meta & 0x30;
    let bytes = |n: u8| {
        if n == 0 {
            Width::Unknown
        } else {
            Width::Bytes(u64::from(n))
        }
    };
    Ok(match base {
        0x00 => match flags {
            0x10 => Width::Bytes(2),
            0x20 => Width::Bytes(8),
            _ => Width::Unknown,
        },
        0x01..=0x09 => {
            tah(r)?;
            match (base, flags) {
                (0x01, 0x00) => Width::Bytes(0),
                (0x01, 0x10) => Width::Bytes(1),
                (0x01, 0x20) => Width::Bytes(4),
                (0x01, _) => Width::Bytes(16),
                (0x02, 0x30) => Width::Bytes(1),
                (_, 0x30) if base <= 0x07 => Width::Unknown,
                (0x02, _) => Width::Bytes(1),
                (0x03, _) => Width::Bytes(2),
                (0x04, _) => Width::Bytes(4),
                (0x05, _) => Width::Bytes(8),
                (0x06, _) => Width::Bytes(16),
                (0x07, _) => bytes(sizes.int),
                (0x08, 0x00) => bytes(sizes.bool),
                (0x08, 0x10) => Width::Bytes(1),
                (0x08, 0x20) => Width::Bytes(if sizes.pointer == 8 { 8 } else { 2 }),
                (0x08, _) => Width::Bytes(4),
                (_, 0x00) => Width::Bytes(4),
                (_, 0x10) => Width::Bytes(8),
                (_, 0x20) => Width::Unknown,
                _ => Width::Bytes(2),
            }
        }
        0x0a => {
            if flags == 0x30 {
                if r.u8()? == 0xff {
                    skip(r, sizes, wide, depth + 1)?;
                } else {
                    r.u8()?;
                }
            }
            const TAPTR_SHIFTED: u16 = 0x0080;
            let shifted = tah(r)?.is_some_and(|t| t & TAPTR_SHIFTED != 0);
            skip(r, sizes, wide, depth + 1)?;
            if shifted {
                skip(r, sizes, wide, depth + 1)?;
                de(r)?;
            }
            tah(r)?;
            if flags == 0x30 {
                Width::Unknown
            } else {
                bytes(sizes.pointer)
            }
        }
        0x0b => {
            if flags == 0x10 {
                dt(r)?;
            } else {
                da(r)?;
            }
            tah(r)?;
            skip(r, sizes, wide, depth + 1)?;
            Width::Unknown
        }
        0x0c => {
            function(r, sizes, wide, depth + 1)?;
            Width::Unknown
        }
        0x0d => match flags {
            0x30 => {
                let name = dt_bytes(r)?;
                tah(r)?;
                Width::Named(String::from_utf8_lossy(name).into_owned())
            }
            0x00 | 0x10 => {
                let Some(n) = dt_de(r)? else {
                    let name = reference(r)?;
                    return Ok(Width::Named(name));
                };
                const TAUDT_FIXED: u16 = 0x0400;
                const TAFLD_METHOD: u16 = 0x0200;
                let fixed = sdacl(r)?.unwrap_or(0) & TAUDT_FIXED != 0;
                for _ in 0..(n >> 3).min(1 << 14) {
                    skip(r, sizes, wide, depth + 1)?;
                    let mattr = sdacl(r)?.unwrap_or(0);
                    if fixed && mattr & TAFLD_METHOD == 0 {
                        ext_att(r)?;
                    }
                }
                if fixed {
                    ext_att(r)?;
                }
                Width::Unknown
            }
            _ => {
                let Some(count) = dt_de(r)? else {
                    let name = reference(r)?;
                    return Ok(Width::Named(name));
                };
                const TAENUM_64BIT: u16 = 0x0020;
                let is_64 = tah(r)?.unwrap_or(0) & TAENUM_64BIT != 0;
                let bte = r.u8()?;
                let value = |r: &mut Reader| -> Result<()> {
                    de(r)?;
                    if is_64 {
                        de(r)?;
                    }
                    Ok(())
                };
                if bte & 0x10 != 0 {
                    for _ in 0..count.min(1 << 14) {
                        let group = dt(r)?;
                        for _ in 0..group.max(1) {
                            value(r)?;
                        }
                    }
                } else {
                    for _ in 0..count.min(1 << 14) {
                        value(r)?;
                    }
                }
                match bte & 7 {
                    n @ 1..=4 => Width::Bytes(1 << (n - 1)),
                    _ => bytes(sizes.enumeration),
                }
            }
        },
        0x0e => {
            dt(r)?;
            tah(r)?;
            Width::Unknown
        }
        _ => return bad("a reserved type byte"),
    })
}

/// A reference to a named record or enum: `=` + a serialized type reference, or the
/// bare name; then its attributes.
fn reference(r: &mut Reader) -> Result<String> {
    let bytes = dt_bytes(r)?;
    let name = match bytes.strip_prefix(b"=") {
        Some(inner) => {
            let mut inner = Reader::new(inner);
            inner.u8()?;
            String::from_utf8_lossy(dt_bytes(&mut inner)?).into_owned()
        }
        None => String::from_utf8_lossy(bytes).into_owned(),
    };
    sdacl(r)?;
    Ok(name)
}

/// Step over a function type after its `0x0C` byte.
fn function(r: &mut Reader, sizes: Sizes, wide: bool, depth: usize) -> Result<()> {
    let cc = read_cc(r)? >> 4;
    let special = matches!(cc, 0xd..=0xf);
    let ret_void = peek(r).is_some_and(|b| b & 0x3f == 0x01);
    skip(r, sizes, wide, depth)?;
    if special && !ret_void {
        read_location(r, wide, 0)?;
    }
    if cc == CC_VOIDARG {
        return Ok(());
    }
    let n = dt(r)?;
    if n > MAX_ARGS {
        return bad("too many arguments");
    }
    for _ in 0..n {
        if peek(r) == Some(0xff) {
            r.u8()?;
            de(r)?;
        }
        skip(r, sizes, wide, depth)?;
        if special {
            read_location(r, wide, 0)?;
        }
    }
    Ok(())
}

/// `bytes` taken apart when it is a `__usercall` (with or without an ellipsis) or
/// `__userpurge` function type; `Ok(None)` for any other type. `wide` is a 64-bit
/// database's: its stack locations carry a high half.
pub fn usercall(bytes: &[u8], sizes: Sizes, wide: bool) -> Result<Option<UserCallType>> {
    let bytes = crate::reader::cstr(bytes);
    let mut r = Reader::new(bytes);
    if r.u8()? != 0x0c {
        return Ok(None);
    }
    let cc_byte = read_cc(&mut r)?;
    let keyword = match cc_byte >> 4 {
        0xd | 0xf => "__usercall",
        0xe => "__userpurge",
        _ => return Ok(None),
    };
    let plain_cc = if cc_byte >> 4 == 0xd {
        CC_ELLIPSIS
    } else {
        CC_CDECL
    };
    let mut plain = vec![0x0c, (plain_cc << 4) | (cc_byte & 0x0f)];
    let ret_start = at(bytes, &r);
    let ret_void = peek(&r).is_some_and(|b| b & 0x3f == 0x01);
    let ret_width = skip(&mut r, sizes, wide, 0)?;
    plain.extend_from_slice(&bytes[ret_start..at(bytes, &r)]);
    let ret = if ret_void {
        None
    } else {
        Some((read_location(&mut r, wide, 0)?, ret_width))
    };
    let count_start = at(bytes, &r);
    let n = dt(&mut r)?;
    if n > MAX_ARGS {
        return bad("too many arguments");
    }
    plain.extend_from_slice(&bytes[count_start..at(bytes, &r)]);
    let mut args = Vec::new();
    for _ in 0..n {
        let start = at(bytes, &r);
        if peek(&r) == Some(0xff) {
            r.u8()?;
            de(&mut r)?;
        }
        let width = skip(&mut r, sizes, wide, 0)?;
        plain.extend_from_slice(&bytes[start..at(bytes, &r)]);
        args.push((read_location(&mut r, wide, 0)?, width));
    }
    Ok(Some(UserCallType {
        keyword,
        plain,
        ret,
        args,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    const SIZES: Sizes = Sizes {
        int: 4,
        bool: 1,
        enumeration: 4,
        pointer: 8,
    };

    /// `__int64 __usercall f@<rax>(__int64 a@<rcx>, int b@<^8>, char c@<ch>)` as
    /// `cat-annotated.i64` stores it (with a spoiled/attribute prefix).
    #[test]
    fn a_usercall_comes_apart() {
        let u = usercall(&hex("0caf808840f0050104050207ff2148403216"), SIZES, true)
            .unwrap()
            .unwrap();
        assert_eq!(u.keyword, "__usercall");
        assert_eq!(u.plain, hex("0c300504050732"));
        assert_eq!(
            u.ret,
            Some((VarLocation::Reg { reg: 0, off: 0 }, Width::Bytes(8)))
        );
        assert_eq!(
            u.args,
            [
                (VarLocation::Reg { reg: 1, off: 0 }, Width::Bytes(8)),
                (VarLocation::Stack(8), Width::Bytes(4)),
                (VarLocation::Reg { reg: 21, off: 0 }, Width::Bytes(1)),
            ]
        );
    }

    /// `int __userpurge f@<eax>(int a@<edi>, int b)`, a pair and scattered pieces.
    #[test]
    fn userpurge_pairs_and_pieces() {
        let u = usercall(&hex("0ce007010307080780"), SIZES, true)
            .unwrap()
            .unwrap();
        assert_eq!(u.keyword, "__userpurge");
        assert_eq!(u.plain, hex("0c3007030707"));
        assert_eq!(u.args[1].0, VarLocation::None);
        let u = usercall(
            &hex("0cf00681030306880705ff8301090144ff2150400544"),
            SIZES,
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(u.ret.unwrap().0, VarLocation::Pair { lo: 0, hi: 2 });
        assert_eq!(u.args[0].0, VarLocation::Pair { lo: 7, hi: 6 });
        assert_eq!(
            u.args[1].0,
            VarLocation::Scattered(vec![
                (VarLocation::Reg { reg: 8, off: 0 }, 0, 4),
                (VarLocation::Stack(16), 4, 4),
            ])
        );
        assert_eq!(usercall(&hex("0c3007030707"), SIZES, true).unwrap(), None);
    }
}
