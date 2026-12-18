//! Objective-C protobuf (`GPBMessage`) field tables.
//!
//! protoc's Objective-C generator gives each message a static array of
//! `GPBMessageFieldDescription` (`objectivec/GPBDescriptor_PackagePrivate.h`),
//! 32 bytes on a 64-bit target:
//!
//! | offset | field |
//! |---|---|
//! | 0 | `const char *name` (the ivar name) |
//! | 8 | `dataTypeSpecific`: the message `Class`, its name as a C string in older code, or the enum's descriptor function |
//! | 16 | `uint32_t number` |
//! | 20 | `int32_t hasIndex` |
//! | 24 | `uint32_t offset` |
//! | 28 | `uint16_t flags` (bit 0 required, bit 1 repeated, bits 8–11 the map key type) |
//! | 30 | `uint8_t dataType` (`GPBDataType`, 0–17) |
//!
//! A message with non-zero defaults uses `GPBMessageFieldDescriptionWithDefault`,
//! an 8-byte default value before each record (40 bytes). A run of records
//! is kept when it has at least two records, their field numbers ascend (the
//! generator sorts them), and every one has a name pointer to an identifier
//! of two or more characters, no flag outside the known ones (and `packed`
//! only with `repeated`), a zero pad
//! byte, a zero `dataTypeSpecific` word for a scalar type, and a pointer
//! there for a message or group. A one-field message is therefore not
//! reported.

use super::descriptor::is_identifier;
use super::wire::MAX_FIELD;

/// The reads the table walk needs from a loaded image.
pub trait Image {
    /// `n` bytes at `va`, if mapped.
    fn read(&self, va: u64, n: usize) -> Option<&[u8]>;
    /// The pointer stored in the slot at `va`, resolved through the image's
    /// fixups; `None` when the slot holds no pointer.
    fn ptr(&self, va: u64) -> Option<u64>;
    /// The symbol a bind slot at `va` imports.
    fn bind_name(&self, va: u64) -> Option<String>;
}

impl Image for crate::objc::sections::MachoImage<'_> {
    fn read(&self, va: u64, n: usize) -> Option<&[u8]> {
        crate::objc::sections::MachoImage::read(self, va, n)
    }
    fn ptr(&self, va: u64) -> Option<u64> {
        self.rebase_ptr(va)
    }
    fn bind_name(&self, va: u64) -> Option<String> {
        crate::objc::sections::MachoImage::bind_name(self, va).map(str::to_string)
    }
}

pub const DATA_TYPES: [&str; 18] = [
    "bool", "fixed32", "sfixed32", "float", "fixed64", "sfixed64", "double", "int32", "int64",
    "sint32", "sint64", "uint32", "uint64", "bytes", "string", "message", "group", "enum",
];

const MESSAGE: u8 = 15;
const GROUP: u8 = 16;
const ENUM: u8 = 17;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpbField {
    pub name: String,
    pub number: u32,
    pub data_type: u8,
    pub required: bool,
    pub repeated: bool,
    /// The map key's `GPBDataType` name for a map field.
    pub map_key: Option<&'static str>,
    /// The message class a message or group field holds.
    pub class_name: Option<String>,
    /// The enum descriptor function an enum field names.
    pub enum_fn: Option<u64>,
}

impl GpbField {
    pub fn type_name(&self) -> &'static str {
        DATA_TYPES[usize::from(self.data_type)]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpbTable {
    pub addr: u64,
    /// 32, or 40 with per-field defaults.
    pub stride: u64,
    pub fields: Vec<GpbField>,
}

impl GpbTable {
    pub fn len(&self) -> u64 {
        self.stride * self.fields.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or_default())
}

/// The C string at `va`, if it is an identifier.
fn ident_at(img: &dyn Image, va: u64) -> Option<String> {
    if let Some(b) = img.read(va, 256)
        && let Some(len) = b.iter().position(|&c| c == 0)
    {
        let s = std::str::from_utf8(&b[..len]).ok()?;
        return is_identifier(s).then(|| s.to_string());
    }
    let mut out = Vec::new();
    for i in 0..256u64 {
        let c = *img.read(va + i, 1)?.first()?;
        if c == 0 {
            let s = String::from_utf8(out).ok()?;
            return is_identifier(&s).then_some(s);
        }
        out.push(c);
    }
    None
}

/// The name of the class whose `class_t` is at `cls`: `ro = data & ~7`,
/// `ro->name` at +24.
fn class_name(img: &dyn Image, cls: u64) -> Option<String> {
    let ro = img.ptr(cls + 32)? & !7;
    ident_at(img, img.ptr(ro + 24)?)
}

fn record(img: &dyn Image, va: u64) -> Option<GpbField> {
    let b = img.read(va, 32)?;
    let number = u32_at(b, 16);
    let has_index = u32_at(b, 20) as i32;
    let flags = u16_at(b, 28);
    let data_type = b[30];
    if number == 0
        || number > MAX_FIELD
        || data_type > ENUM
        || b[31] != 0
        || flags & !0x1fff != 0
        || (flags & 4 != 0 && flags & 2 == 0)
        || !(has_index == i32::MAX || (-4096..65536).contains(&has_index))
        || u32_at(b, 24) >= 1 << 20
    {
        return None;
    }
    let name = ident_at(img, img.ptr(va)?).filter(|n| n.len() >= 2)?;
    let specific = &b[8..16];
    let (mut class, mut enum_fn) = (None, None);
    match data_type {
        MESSAGE | GROUP => {
            if let Some(target) = img.ptr(va + 8) {
                class = ident_at(img, target).or_else(|| class_name(img, target));
            } else {
                class = Some(
                    img.bind_name(va + 8)?
                        .trim_start_matches("_OBJC_CLASS_$_")
                        .to_string(),
                );
            }
        }
        ENUM => enum_fn = img.ptr(va + 8),
        _ if specific.iter().any(|&x| x != 0) => return None,
        _ => {}
    }
    let key = (flags >> 8) & 0xf;
    let map_key = match key {
        0 => None,
        1 => Some("int32"),
        2 => Some("int64"),
        3 => Some("uint32"),
        4 => Some("uint64"),
        5 => Some("sint32"),
        6 => Some("sint64"),
        7 => Some("fixed32"),
        8 => Some("fixed64"),
        9 => Some("sfixed32"),
        10 => Some("sfixed64"),
        11 => Some("bool"),
        12 => Some("string"),
        _ => return None,
    };
    Some(GpbField {
        name,
        number,
        data_type,
        required: flags & 1 != 0,
        repeated: flags & 2 != 0,
        map_key,
        class_name: class,
        enum_fn,
    })
}

fn run(img: &dyn Image, start: u64, stride: u64, core: u64, end: u64) -> Vec<GpbField> {
    let mut fields: Vec<GpbField> = Vec::new();
    let mut va = start;
    while va + stride <= end {
        let Some(f) = record(img, va + core) else {
            break;
        };
        if fields.last().is_some_and(|g| g.number >= f.number) {
            break;
        }
        fields.push(f);
        va += stride;
    }
    fields
}

/// Every field table in the region `[vma, vma + len)`.
pub fn scan(img: &dyn Image, vma: u64, len: u64) -> Vec<GpbTable> {
    let mut out = Vec::new();
    let end = vma + len;
    let mut va = vma.next_multiple_of(8);
    while va + 32 <= end {
        let plain = run(img, va, 32, 0, end);
        let with_default = run(img, va, 40, 8, end);
        let longest_plain = plain.len().max(run(img, va + 8, 32, 0, end).len());
        let (stride, fields) = if with_default.len() > longest_plain {
            (40, with_default)
        } else {
            (32, plain)
        };
        if fields.len() < 2 {
            va += 8;
            continue;
        }
        let table = GpbTable {
            addr: va,
            stride,
            fields,
        };
        va += table.len();
        out.push(table);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Flat {
        base: u64,
        bytes: Vec<u8>,
    }

    impl Image for Flat {
        fn read(&self, va: u64, n: usize) -> Option<&[u8]> {
            let off = usize::try_from(va.checked_sub(self.base)?).ok()?;
            self.bytes.get(off..off + n)
        }
        fn ptr(&self, va: u64) -> Option<u64> {
            let v = u64::from_le_bytes(self.read(va, 8)?.try_into().ok()?);
            (v != 0).then_some(v)
        }
        fn bind_name(&self, _: u64) -> Option<String> {
            None
        }
    }

    fn rec(name: u64, specific: u64, number: u32, flags: u16, ty: u8) -> Vec<u8> {
        let mut r = Vec::new();
        r.extend_from_slice(&name.to_le_bytes());
        r.extend_from_slice(&specific.to_le_bytes());
        r.extend_from_slice(&number.to_le_bytes());
        r.extend_from_slice(&0i32.to_le_bytes());
        r.extend_from_slice(&8u32.to_le_bytes());
        r.extend_from_slice(&flags.to_le_bytes());
        r.push(ty);
        r.push(0);
        r
    }

    #[test]
    fn a_table_of_scalar_message_and_map_fields() {
        let base = 0x1000u64;
        let mut bytes = vec![0u8; 8];
        let strings = 0x1000 + 8 + 3 * 32;
        bytes.extend(rec(strings, 0, 1, 0, 14));
        bytes.extend(rec(strings + 6, strings + 12, 2, 2, 15));
        bytes.extend(rec(strings + 18, 0, 3, (12 << 8) | 2, 7));
        bytes.extend_from_slice(b"title\0items\0Child\0stock\0");
        let img = Flat { base, bytes };
        let tables = scan(&img, base, img.bytes.len() as u64);
        assert_eq!(tables.len(), 1);
        let t = &tables[0];
        assert_eq!(t.addr, 0x1008);
        let names: Vec<_> = t
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.number, f.type_name()))
            .collect();
        assert_eq!(
            names,
            [
                ("title", 1, "string"),
                ("items", 2, "message"),
                ("stock", 3, "int32")
            ]
        );
        assert_eq!(t.fields[1].class_name.as_deref(), Some("Child"));
        assert!(t.fields[1].repeated);
        assert_eq!(t.fields[2].map_key, Some("string"));
    }

    #[test]
    fn a_scalar_with_a_stray_pointer_is_refused() {
        let base = 0x1000u64;
        let mut bytes = rec(0x1000 + 64, 0, 1, 0, 7);
        bytes.extend(rec(0x1000 + 64, 0x1234, 2, 0, 7));
        bytes.extend_from_slice(b"count\0");
        let img = Flat { base, bytes };
        assert!(scan(&img, base, img.bytes.len() as u64).is_empty());
    }

    #[test]
    fn descending_field_numbers_are_not_a_table() {
        let base = 0x1000u64;
        let mut bytes = rec(0x1000 + 64, 0, 2, 0, 7);
        bytes.extend(rec(0x1000 + 64, 0, 1, 0, 7));
        bytes.extend_from_slice(b"count\0");
        let img = Flat { base, bytes };
        assert!(scan(&img, base, img.bytes.len() as u64).is_empty());
    }
}
