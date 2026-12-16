//! `.BTF.ext` reader for eBPF objects: the side tables that sit next to `.BTF`.
//! Each table is a list of per-section groups keyed by a section name offset in
//! the BTF string table: BPF function info (which type each subprogram has),
//! line info (source position of each instruction), and CO-RE relocation
//! records (field accesses the loader must patch).
//!
//! Layout (kernel `include/uapi/linux/btf.h`, in the object's byte order): a 24-byte v1
//! header, extended to 32 bytes in v2 with the CO-RE table offset and length.
//! Each table starts at `hdr_len + off` and begins with a `rec_size` word. Records
//! may be longer than the fields this reader knows, so the stride is `rec_size`
//! and the extra tail of each record is skipped.
//!
//! Like `btf`, this module only parses bytes. Nothing consumes it yet.

use super::BTF_MAGIC;
use crate::loader::le::{read_u16, read_u32};
use object::{Object, ObjectSection};

const HEADER_V1_LEN: usize = 24;
const HEADER_V2_LEN: usize = 32;
const FUNC_INFO_LEN: usize = 8;
const LINE_INFO_LEN: usize = 16;
const CORE_RELO_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtError {
    /// Fewer bytes than a header, or a header field past the end of the input.
    Short,
    BadMagic(u16),
    UnsupportedVersion(u8),
    /// `hdr_len` is smaller than the 24-byte header.
    BadHeaderLen(u32),
    /// A table lies outside the input, or its offset overflows.
    SectionOutOfRange {
        which: &'static str,
    },
    /// The declared record size is smaller than the fields read, or not a multiple of 4.
    BadRecordSize {
        which: &'static str,
        rec_size: u32,
    },
    /// A group or record runs past the end of its table.
    Truncated {
        which: &'static str,
    },
    /// The `.BTF.ext` section data could not be read from the object file.
    Unreadable,
}

impl std::fmt::Display for ExtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Short => write!(f, "BTF.ext input is shorter than its header"),
            Self::BadMagic(m) => write!(f, "BTF.ext magic {m:#06x} is not 0xeb9f"),
            Self::UnsupportedVersion(v) => write!(f, "BTF.ext version {v} is not supported"),
            Self::BadHeaderLen(l) => write!(f, "BTF.ext header length {l} is shorter than 24"),
            Self::SectionOutOfRange { which } => {
                write!(f, "BTF.ext {which} table lies outside the input")
            }
            Self::BadRecordSize { which, rec_size } => {
                write!(f, "BTF.ext {which} record size {rec_size} is invalid")
            }
            Self::Truncated { which } => write!(f, "BTF.ext {which} table is truncated"),
            Self::Unreadable => write!(f, "BTF.ext section data could not be read"),
        }
    }
}

impl std::error::Error for ExtError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtHeader {
    pub version: u8,
    pub flags: u8,
    pub hdr_len: u32,
}

/// One per-section group: the name offset of the ELF section it applies to,
/// and its records in file order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InfoSection<T> {
    pub sec_name_off: u32,
    pub records: Vec<T>,
}

/// `bpf_func_info`: the instruction offset (bytes) of a subprogram and its BTF type id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FuncInfo {
    pub insn_off: u32,
    pub type_id: u32,
}

/// `bpf_line_info`: the instruction offset and its source position, as string
/// table offsets for the file and line text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineInfo {
    pub insn_off: u32,
    pub file_name_off: u32,
    pub line_off: u32,
    pub line_col: u32,
}

/// `bpf_core_relo`: an instruction whose field access is patched at load time.
/// `access_str_off` names the access string (for example `0:1`); `kind` is the
/// `bpf_core_relo_kind` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreRelo {
    pub insn_off: u32,
    pub type_id: u32,
    pub access_str_off: u32,
    pub kind: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtfExt {
    pub header: ExtHeader,
    pub func_info: Vec<InfoSection<FuncInfo>>,
    pub line_info: Vec<InfoSection<LineInfo>>,
    /// Empty for a v1 header, which predates the CO-RE table.
    pub core_relo: Vec<InfoSection<CoreRelo>>,
}

impl BtfExt {
    /// Parse a `.BTF.ext` blob in either byte order. Past the magic, version
    /// and flags, every field of the header and the tables is a 32-bit word.
    pub fn parse(bytes: &[u8]) -> Result<BtfExt, ExtError> {
        if super::is_big_endian(bytes) {
            let body = 4..bytes.len();
            return Self::parse_le(&super::swap_words(bytes, std::slice::from_ref(&body)));
        }
        Self::parse_le(bytes)
    }

    fn parse_le(bytes: &[u8]) -> Result<BtfExt, ExtError> {
        if bytes.len() < HEADER_V1_LEN {
            return Err(ExtError::Short);
        }
        let magic = read_u16(bytes, 0).ok_or(ExtError::Short)?;
        if magic != BTF_MAGIC {
            return Err(ExtError::BadMagic(magic));
        }
        let version = bytes[2];
        if version != 1 {
            return Err(ExtError::UnsupportedVersion(version));
        }
        let flags = bytes[3];
        let hdr_len = read_u32(bytes, 4).ok_or(ExtError::Short)?;
        if (hdr_len as usize) < HEADER_V1_LEN {
            return Err(ExtError::BadHeaderLen(hdr_len));
        }
        let hdr = hdr_len as usize;
        let func_off = read_u32(bytes, 8).ok_or(ExtError::Short)?;
        let func_len = read_u32(bytes, 12).ok_or(ExtError::Short)?;
        let line_off = read_u32(bytes, 16).ok_or(ExtError::Short)?;
        let line_len = read_u32(bytes, 20).ok_or(ExtError::Short)?;
        let (core_off, core_len) = if hdr >= HEADER_V2_LEN {
            (
                read_u32(bytes, 24).ok_or(ExtError::Short)?,
                read_u32(bytes, 28).ok_or(ExtError::Short)?,
            )
        } else {
            (0, 0)
        };

        let func_info = info_tables(
            bytes,
            hdr,
            (func_off, func_len),
            "func_info",
            FUNC_INFO_LEN,
            func_record,
        )?;
        let line_info = info_tables(
            bytes,
            hdr,
            (line_off, line_len),
            "line_info",
            LINE_INFO_LEN,
            line_record,
        )?;
        let core_relo = info_tables(
            bytes,
            hdr,
            (core_off, core_len),
            "core_relo",
            CORE_RELO_LEN,
            core_record,
        )?;

        Ok(BtfExt {
            header: ExtHeader {
                version,
                flags,
                hdr_len,
            },
            func_info,
            line_info,
            core_relo,
        })
    }
}

/// Read the `.BTF.ext` section of an object file. `Ok(None)` when the object has
/// no such section.
pub fn from_file(file: &object::File<'_>) -> Result<Option<BtfExt>, ExtError> {
    let Some(sec) = file.section_by_name(".BTF.ext") else {
        return Ok(None);
    };
    let data = sec.data().map_err(|_| ExtError::Unreadable)?;
    BtfExt::parse(data).map(Some)
}

fn func_record(r: &[u8]) -> Option<FuncInfo> {
    Some(FuncInfo {
        insn_off: read_u32(r, 0)?,
        type_id: read_u32(r, 4)?,
    })
}

fn line_record(r: &[u8]) -> Option<LineInfo> {
    Some(LineInfo {
        insn_off: read_u32(r, 0)?,
        file_name_off: read_u32(r, 4)?,
        line_off: read_u32(r, 8)?,
        line_col: read_u32(r, 12)?,
    })
}

fn core_record(r: &[u8]) -> Option<CoreRelo> {
    Some(CoreRelo {
        insn_off: read_u32(r, 0)?,
        type_id: read_u32(r, 4)?,
        access_str_off: read_u32(r, 8)?,
        kind: read_u32(r, 12)?,
    })
}

/// The table at `(off, len)` from the end of the header. A zero-length table is empty.
fn info_tables<T>(
    bytes: &[u8],
    hdr_len: usize,
    (off, len): (u32, u32),
    which: &'static str,
    min_rec: usize,
    decode: fn(&[u8]) -> Option<T>,
) -> Result<Vec<InfoSection<T>>, ExtError> {
    if len == 0 {
        return Ok(Vec::new());
    }
    let sec = table_bytes(bytes, hdr_len, off, len).ok_or(ExtError::SectionOutOfRange { which })?;
    let rec_size32 = read_u32(sec, 0).ok_or(ExtError::Truncated { which })?;
    let rec_size = rec_size32 as usize;
    if rec_size < min_rec || rec_size % 4 != 0 {
        return Err(ExtError::BadRecordSize {
            which,
            rec_size: rec_size32,
        });
    }

    let mut out = Vec::new();
    let mut at = 4usize;
    while at < sec.len() {
        let sec_name_off = read_u32(sec, at).ok_or(ExtError::Truncated { which })?;
        let num_info = read_u32(sec, at + 4).ok_or(ExtError::Truncated { which })? as usize;
        let start = at + 8;
        let body_len = num_info
            .checked_mul(rec_size)
            .ok_or(ExtError::Truncated { which })?;
        let end = start
            .checked_add(body_len)
            .ok_or(ExtError::Truncated { which })?;
        let body = sec.get(start..end).ok_or(ExtError::Truncated { which })?;

        let mut records = Vec::new();
        for rec in body.chunks_exact(rec_size) {
            records.push(decode(rec).ok_or(ExtError::Truncated { which })?);
        }
        out.push(InfoSection {
            sec_name_off,
            records,
        });
        at = end;
    }
    Ok(out)
}

fn table_bytes(bytes: &[u8], hdr_len: usize, off: u32, len: u32) -> Option<&[u8]> {
    let start = hdr_len.checked_add(off as usize)?;
    let end = start.checked_add(len as usize)?;
    bytes.get(start..end)
}

#[cfg(test)]
mod tests;
