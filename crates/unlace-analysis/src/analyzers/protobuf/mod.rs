//! (unlace `proto`) Protocol Buffers schemas embedded in a binary.
//!
//! Most protobuf runtimes keep each `.proto` file's `FileDescriptorProto`
//! serialized in the image: C++ (`descriptor_table_protodef_*`), Go
//! (`file_*_proto_rawDesc`), Python (`AddSerializedFile`, raw in a `.pyc`,
//! escaped in a `_pb2.py`: [`scan_python_source`]). [`scan_descriptors`] finds them
//! by their first field, the file name (tag `0x0a`, a string ending in
//! `.proto`), and keeps one only when the bytes after it decode as
//! `descriptor.proto` says ([`descriptor`]); [`render`] prints it back as
//! `.proto` text. [`scan_gzipped_descriptors`] finds the gzipped form
//! golang/protobuf before 1.4 and gogo/protobuf register.
//!
//! Runtimes that keep no descriptor still keep names:
//!
//! - SwiftProtobuf 1.30+ stores each message's and enum's number/name table
//!   as a `_NameMap(bytecode:)` program ([`swift`]); older SwiftProtobuf
//!   builds the table in code, which is not read here.
//! - Objective-C (`GPBMessageFieldDescription` arrays, [`gpb`]) keeps each
//!   field's ivar name, number, data type and label.
//! - gRPC stubs keep each method's `/package.Service/Method` path ([`grpc`]).
//!
//! Every scan is bounds-checked and linear in the input; nothing here is an
//! analysis pass, so the decompiler's output does not change.

pub mod descriptor;
pub mod gpb;
pub mod grpc;
pub mod render;
pub mod swift;
pub mod wire;

use memchr::memmem;

pub use descriptor::FileDesc;

/// One serialized `FileDescriptorProto` found in a byte region.
#[derive(Debug, Clone)]
pub struct DescriptorBlob {
    /// Offset of the blob's first byte (the `0x0a` tag) in the region.
    pub offset: usize,
    /// Bytes the blob spans.
    pub len: usize,
    /// Whether the blob is a gzip member holding the descriptor.
    pub gzip: bool,
    pub file: FileDesc,
}

/// The longest name a candidate `.proto` path may have.
const MAX_NAME: usize = 1024;

/// Every serialized `FileDescriptorProto` in `data`, in address order, none
/// overlapping.
pub fn scan_descriptors(data: &[u8]) -> Vec<DescriptorBlob> {
    let mut out: Vec<DescriptorBlob> = Vec::new();
    let mut covered = 0usize;
    for hit in memmem::find_iter(data, b".proto") {
        let name_end = hit + ".proto".len();
        if name_end <= covered {
            continue;
        }
        let mut first = hit;
        while first > 0 && name_end - first < MAX_NAME && data[first - 1].is_ascii_graphic() {
            first -= 1;
        }
        for start in first..hit {
            let Some(tag) = tag_before(data, start, name_end - start) else {
                continue;
            };
            if tag < covered {
                continue;
            }
            if let Some((file, len)) = descriptor::decode_file_prefix(&data[tag..]) {
                covered = tag + len;
                out.push(DescriptorBlob {
                    offset: tag,
                    len,
                    gzip: false,
                    file,
                });
                break;
            }
        }
    }
    out
}

/// The longest descriptor a gzip member is inflated to.
const MAX_INFLATED: usize = 16 << 20;

/// Every gzip member in `data` that inflates to exactly one
/// `FileDescriptorProto`: golang/protobuf before 1.4 and gogo/protobuf
/// register each file's descriptor gzipped (`fileDescriptor_<hash>`).
pub fn scan_gzipped_descriptors(data: &[u8]) -> Vec<DescriptorBlob> {
    let mut out = Vec::new();
    let mut next = 0usize;
    for at in memmem::find_iter(data, b"\x1f\x8b\x08") {
        if at < next {
            continue;
        }
        if let Some((file, len)) = gunzip_descriptor(&data[at..]) {
            next = at + len;
            out.push(DescriptorBlob {
                offset: at,
                len,
                gzip: true,
                file,
            });
        }
    }
    out
}

/// The deflate stream's offset after a gzip member's header.
fn gzip_body(member: &[u8]) -> Option<usize> {
    let flags = *member.get(3)?;
    if flags & 0xe0 != 0 {
        return None;
    }
    let mut p = 10;
    if flags & 4 != 0 {
        let n = u16::from_le_bytes([*member.get(p)?, *member.get(p + 1)?]) as usize;
        p += 2 + n;
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            p += member.get(p..)?.iter().position(|&b| b == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        p += 2;
    }
    (p <= member.len()).then_some(p)
}

/// Inflate the gzip member at `member[0]` and decode it as a descriptor,
/// giving up as soon as the first inflated bytes are not a `.proto` name.
fn gunzip_descriptor(member: &[u8]) -> Option<(FileDesc, usize)> {
    use flate2::{Decompress, FlushDecompress, Status};
    let body = gzip_body(member)?;
    let mut inflate = Decompress::new(false);
    let mut out: Vec<u8> = Vec::with_capacity(256);
    let mut checked = false;
    loop {
        let consumed = inflate.total_in() as usize;
        let produced = out.len();
        if out.capacity() - out.len() < 256 {
            out.reserve(out.len().max(256));
        }
        let status = inflate
            .decompress_vec(&member[body + consumed..], &mut out, FlushDecompress::None)
            .ok()?;
        if !checked && out.len() >= 2 {
            if out[0] != 0x0a {
                return None;
            }
            let mut r = wire::Reader::new(&out[1..]);
            let n = usize::try_from(r.varint()?).ok()?;
            if n > MAX_NAME {
                return None;
            }
            let name_end = 1 + r.pos() + n;
            if out.len() >= name_end {
                let name = std::str::from_utf8(&out[1 + r.pos()..name_end]).ok()?;
                if !descriptor::is_proto_path(name) {
                    return None;
                }
                checked = true;
            }
        }
        match status {
            Status::StreamEnd => break,
            Status::Ok | Status::BufError => {
                if inflate.total_in() as usize == consumed && out.len() == produced {
                    return None;
                }
            }
        }
        if out.len() > MAX_INFLATED {
            return None;
        }
    }
    let trailer = body + inflate.total_in() as usize;
    let tail = member.get(trailer..trailer + 8)?;
    let mut crc = flate2::Crc::new();
    crc.update(&out);
    if u32::from_le_bytes(tail[..4].try_into().ok()?) != crc.sum()
        || u32::from_le_bytes(tail[4..].try_into().ok()?) != out.len() as u32
    {
        return None;
    }
    Some((descriptor::decode_file(&out)?, trailer + 8))
}

/// Where the `0x0a <varint len>` header of a `len`-byte name starting at
/// `start` begins, if those bytes are there.
fn tag_before(data: &[u8], start: usize, len: usize) -> Option<usize> {
    let mut header = vec![0x0a];
    wire::put_varint(&mut header, len as u64);
    let tag = start.checked_sub(header.len())?;
    (data[tag..start] == header[..]).then_some(tag)
}

/// The descriptors of a Python module's source: each `AddSerializedFile(b'…')`
/// literal, unescaped. Offsets are those of the literal's opening quote.
pub fn scan_python_source(text: &[u8]) -> Vec<DescriptorBlob> {
    let mut out = Vec::new();
    for hit in memmem::find_iter(text, b"AddSerializedFile(b") {
        let open = hit + "AddSerializedFile(b".len();
        let Some(&quote) = text.get(open) else {
            continue;
        };
        if quote != b'\'' && quote != b'"' {
            continue;
        }
        let Some(bytes) = unescape_python(&text[open + 1..], quote) else {
            continue;
        };
        if let Some(file) = descriptor::decode_file(&bytes) {
            out.push(DescriptorBlob {
                offset: open,
                len: bytes.len(),
                gzip: false,
                file,
            });
        }
    }
    out
}

fn unescape_python(text: &[u8], quote: u8) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        let c = *text.get(i)?;
        i += 1;
        if c == quote {
            return Some(out);
        }
        if c != b'\\' {
            out.push(c);
            continue;
        }
        let e = *text.get(i)?;
        i += 1;
        match e {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'\\' | b'\'' | b'"' => out.push(e),
            b'x' => {
                let hex = std::str::from_utf8(text.get(i..i + 2)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            b'0'..=b'7' => {
                let mut v = u32::from(e - b'0');
                for _ in 0..2 {
                    match text.get(i) {
                        Some(&d @ b'0'..=b'7') => {
                            v = v * 8 + u32::from(d - b'0');
                            i += 1;
                        }
                        _ => break,
                    }
                }
                out.push(u8::try_from(v).ok()?);
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests;
