//! SwiftProtobuf `_NameMap(bytecode:)` programs (SwiftProtobuf 1.30+).
//!
//! protoc-gen-swift writes each message's and enum's `_protobuf_nameMap` as a
//! `StaticString` program (`Sources/SwiftProtobuf/NameMap.swift`,
//! `BytecodeReader.swift`):
//!
//! - integers use a UTF-8-safe varint: bit 7 always clear, bit 6 the
//!   continuation flag, six payload bits per byte, low bits first;
//! - the first integer is the program format, `0`;
//! - each instruction is an opcode integer and its operands. Opcodes 1–10 come
//!   in pairs, a `…Next` form whose number is the previous one plus one and a
//!   `…Delta` form that first reads an `Int32` delta: `same` (one name),
//!   `standard` (one name, JSON name derived), `unique` (proto name, JSON
//!   name), `group` (the group's type name), `alias` (name, then a count and
//!   that many alias names). 11 is a reserved name, 12 a reserved range
//!   (lower bound, then its width). Names are NUL-terminated.
//!
//! The literal's own terminating NUL reads as opcode 0, which no program
//! uses, so it marks the end. A candidate is kept only when every instruction
//! decodes and every name is an identifier.

use super::descriptor::is_identifier;

/// One numbered name of a recovered map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameEntry {
    pub number: i32,
    pub name: String,
    /// The JSON name when it is spelled out rather than derived.
    pub json_name: Option<String>,
    pub aliases: Vec<String>,
    pub group: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapKind {
    Message,
    Enum,
}

impl MapKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MapKind::Message => "message",
            MapKind::Enum => "enum",
        }
    }
}

/// One `_NameMap` program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameMap {
    /// Offset of the format byte in the region.
    pub offset: usize,
    /// Bytes from the format byte through the last name's NUL.
    pub len: usize,
    pub kind: MapKind,
    pub entries: Vec<NameEntry>,
    pub reserved_names: Vec<String>,
    /// Half-open `[lo, hi)` reserved number ranges.
    pub reserved_ranges: Vec<(i32, i32)>,
}

struct Cursor<'d> {
    data: &'d [u8],
    pos: usize,
}

impl Cursor<'_> {
    fn uint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = *self.data.get(self.pos)?;
            self.pos += 1;
            if byte & 0x80 != 0 || shift >= 64 {
                return None;
            }
            value |= u64::from(byte & 0x3f) << shift;
            if byte & 0x40 == 0 {
                return Some(value);
            }
            shift += 6;
        }
    }

    fn int32(&mut self) -> Option<i32> {
        let v = self.uint()?;
        Some(u32::try_from(v).ok()? as i32)
    }

    fn name(&mut self) -> Option<String> {
        let rest = self.data.get(self.pos..)?;
        let len = rest.iter().take(256).position(|&b| b == 0)?;
        let s = std::str::from_utf8(&rest[..len]).ok()?;
        if !is_identifier(s) {
            return None;
        }
        self.pos += len + 1;
        Some(s.to_string())
    }
}

/// Decode the program whose format byte is `data[at]`.
pub fn decode(data: &[u8], at: usize) -> Option<NameMap> {
    let mut c = Cursor { data, pos: at };
    if c.uint()? != 0 {
        return None;
    }
    let mut map = NameMap {
        offset: at,
        len: 0,
        kind: MapKind::Message,
        entries: Vec::new(),
        reserved_names: Vec::new(),
        reserved_ranges: Vec::new(),
    };
    let mut previous: i32 = 0;
    loop {
        let end = c.pos;
        let op = c.uint()?;
        if op == 0 {
            map.len = end - at;
            break;
        }
        if op > 12 {
            return None;
        }
        if op <= 10 {
            previous = if op % 2 == 0 {
                previous.wrapping_add(c.int32()?)
            } else {
                previous.wrapping_add(1)
            };
            let name = c.name()?;
            let mut entry = NameEntry {
                number: previous,
                name,
                json_name: None,
                aliases: Vec::new(),
                group: false,
            };
            match op {
                5 | 6 => entry.json_name = Some(c.name()?),
                7 | 8 => entry.group = true,
                9 | 10 => {
                    let count = c.uint()?;
                    if count > 64 {
                        return None;
                    }
                    for _ in 0..count {
                        entry.aliases.push(c.name()?);
                    }
                }
                _ => {}
            }
            map.entries.push(entry);
        } else if op == 11 {
            map.reserved_names.push(c.name()?);
        } else {
            let lo = c.int32()?;
            let hi = lo.checked_add(c.int32()?)?;
            map.reserved_ranges.push((lo, hi));
        }
    }
    if map.entries.is_empty() && map.reserved_names.is_empty() {
        return None;
    }
    let enum_like = map
        .entries
        .iter()
        .any(|e| e.number <= 0 || !e.aliases.is_empty())
        || map
            .entries
            .iter()
            .all(|e| !e.name.bytes().any(|b| b.is_ascii_lowercase()));
    if enum_like {
        map.kind = MapKind::Enum;
    }
    Some(map)
}

/// Whether `image` carries SwiftProtobuf's bytecode name maps: it defines
/// or imports `_NameMap.init(bytecode: StaticString)`, or holds the
/// `BytecodeReader.swift` path SwiftProtobuf's traps name. An image without
/// either has no programs to find, so callers skip [`scan`], which would
/// otherwise read short runs of other data as one-entry maps.
pub fn image_uses_bytecode(image: &[u8]) -> bool {
    memchr::memmem::find(image, b"bytecodeACs12StaticStringV_tcfC").is_some()
        || memchr::memmem::find(image, b"SwiftProtobuf/BytecodeReader.swift").is_some()
}

/// Every name-map program in `data`. A program starts right after a NUL (the
/// previous literal's terminator, or padding) with its own format byte `0`
/// and a first opcode 1–12.
pub fn scan(data: &[u8]) -> Vec<NameMap> {
    let mut out: Vec<NameMap> = Vec::new();
    let mut next = 0usize;
    for at in memchr::memchr_iter(0, data) {
        if at < next {
            continue;
        }
        let Some(&op) = data.get(at + 1) else { break };
        if !(1..=12).contains(&op) || (at > 0 && data[at - 1] != 0) {
            continue;
        }
        if let Some(map) = decode(data, at) {
            next = at + map.len;
            out.push(map);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_with_every_opcode_decodes() {
        let mut p = vec![0u8, 0];
        p.extend_from_slice(b"\x01id\0");
        p.extend_from_slice(b"\x04\x02user_name\0");
        p.extend_from_slice(b"\x05displayName\0dn\0");
        p.extend_from_slice(b"\x07Result\0");
        p.extend_from_slice(b"\x0bold_field\0");
        p.extend_from_slice(b"\x0c\x14\x05");
        p.push(0);
        let maps = scan(&p);
        assert_eq!(maps.len(), 1);
        let m = &maps[0];
        assert_eq!(m.offset, 1);
        assert_eq!(m.kind, MapKind::Message);
        let got: Vec<(i32, &str)> = m
            .entries
            .iter()
            .map(|e| (e.number, e.name.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (1, "id"),
                (3, "user_name"),
                (4, "displayName"),
                (5, "Result")
            ]
        );
        assert_eq!(m.entries[2].json_name.as_deref(), Some("dn"));
        assert!(m.entries[3].group);
        assert_eq!(m.reserved_names, ["old_field"]);
        assert_eq!(m.reserved_ranges, [(20, 25)]);
    }

    #[test]
    fn an_enum_starting_at_zero_with_aliases() {
        let p = b"\0\0\x02\0UNKNOWN\0\x09STARTED\0\x01RUNNING\0\x01SUCCESS\0\0";
        let m = &scan(p)[0];
        assert_eq!(m.kind, MapKind::Enum);
        assert_eq!(m.entries[0].number, 0);
        assert_eq!(m.entries[1].aliases, ["RUNNING"]);
        assert_eq!(m.entries[2].number, 2);
    }

    #[test]
    fn multi_byte_deltas_and_garbage() {
        let p = b"\0\0\x02\x60\x01big\0\0";
        assert_eq!(scan(p)[0].entries[0].number, 0x60 & 0x3f | (1 << 6));
        assert!(scan(b"\0\0\x01not an ident\0\0").is_empty());
        assert!(scan(b"\0\0\x0dx\0\0").is_empty());
        assert!(scan(b"\0\0\x01unterminated").is_empty());
    }
}
