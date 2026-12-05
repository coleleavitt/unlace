//! (unlace `dexmodel`) The DEX `LoadImage`: each DEX file mapped whole, read-only.
//!
//! Ghidra's `DexLoader` maps the file as one `.dex` block at offset 0 and
//! copies each method's instructions to a second block; unlace decodes the
//! instructions where they are, so the one mapping is the whole image. An APK is
//! a zip of `classes.dex`, `classes2.dex`, ...: its DEX files are mapped one
//! after another, each at a 64 KiB boundary. The method tables and constant
//! pools live in [`unlace_decomp::dex::DexModel`].

use std::rc::Rc;

use unlace_base::address::{Address, RangeList};
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::space::AddrSpace;
use unlace_decomp::dex::DexModel;
use unlace_sleigh::loadimage::{LoadImage, LoadImageSection, section_flags};

/// The language a DEX file decodes with unless the caller names another.
pub const DEX_LANGUAGE: &str = "Dalvik:LE:32:DEX_Android12";

pub use unlace_decomp::dex::format::is_dex;

/// Alignment of each DEX file's mapping after the first.
const DEX_ALIGN: u64 = 0x1_0000;

/// Largest DEX file unlace inflates out of an APK.
const MAX_DEX_SIZE: usize = 1 << 30;

/// The language an ODEX file decodes with: its instructions may be the
/// optimized (quickened) forms only the ODEX spec decodes.
pub const ODEX_LANGUAGE: &str = "Dalvik:LE:32:ODEX_KitKat";

/// Is `bytes` an optimized DEX (`dey\n` and a three-digit version), which wraps
/// one DEX file?
pub fn is_odex(bytes: &[u8]) -> bool {
    bytes.len() >= 40
        && bytes.starts_with(b"dey\n")
        && bytes[4..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == 0
}

/// Is `bytes` a VDEX (`vdex` and a three-digit version, Android 8 and later)?
/// Versions 006, 010, 019, 021 and 027 load; any other is refused by name by
/// [`vdex_dex_files`] rather than misread as another container.
pub fn is_vdex(bytes: &[u8]) -> bool {
    bytes.len() >= 12
        && bytes.starts_with(b"vdex")
        && bytes[4..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == 0
}

/// Is `bytes` any DEX input unlace loads: a DEX or compact DEX file, an ODEX,
/// a VDEX, an OAT file that embeds its DEX files, or an APK?
pub fn is_dex_image(bytes: &[u8]) -> bool {
    is_dex(bytes) || is_odex(bytes) || is_vdex(bytes) || is_oat(bytes) || is_apk(bytes)
}

/// The `oatdata` region of an OAT file: an ELF whose `oatdata` symbol starts
/// with the `oat\n` magic and a three-digit version.
fn oat_data(bytes: &[u8]) -> Option<&[u8]> {
    use object::{Object, ObjectSymbol};
    if !bytes.starts_with(b"\x7fELF") {
        return None;
    }
    let file = object::File::parse(bytes).ok()?;
    let symbol = file.dynamic_symbols().find(|s| s.name() == Ok("oatdata"))?;
    let section = file.section_by_index(symbol.section_index()?).ok()?;
    use object::ObjectSection;
    let (sec_off, sec_len) = section.file_range()?;
    let start = usize::try_from(sec_off + (symbol.address() - section.address())).ok()?;
    let end = usize::try_from(sec_off + sec_len).ok()?;
    let data = bytes.get(start..end)?;
    (data.len() >= 8
        && data.starts_with(b"oat\n")
        && data[4..7].iter().all(u8::is_ascii_digit)
        && data[7] == 0)
        .then_some(data)
}

/// Is `bytes` an OAT file that embeds DEX files (Android 7 and earlier; later
/// releases keep them in the VDEX)?
pub fn is_oat(bytes: &[u8]) -> bool {
    oat_data(bytes).is_some_and(|data| !oat_dex_files(data).is_empty())
}

/// The DEX files an OAT's `oatdata` embeds. The `OatDexFile` records that
/// locate them differ in every OAT version, so the files are found by their
/// own headers: a DEX magic on a 4-byte boundary whose header size, endian tag
/// and file size hold up.
fn oat_dex_files(data: &[u8]) -> Vec<Vec<u8>> {
    let mut files = Vec::new();
    let mut at = 8;
    while at + 0x70 <= data.len() {
        let here = &data[at..];
        let sized = le32(here, 0x20)
            .map(|s| s as usize)
            .filter(|&s| s >= 0x70 && s <= here.len());
        let valid =
            is_dex(here) && le32(here, 0x24) == Some(0x70) && le32(here, 0x28) == Some(0x1234_5678);
        match sized.filter(|_| valid) {
            Some(size) => {
                files.push(here[..size].to_vec());
                at += (size + 3) & !3;
            }
            None => at += 4,
        }
    }
    files
}

/// The language `bytes` decodes with.
pub fn dex_language(bytes: &[u8]) -> &'static str {
    if is_odex(bytes) {
        ODEX_LANGUAGE
    } else {
        DEX_LANGUAGE
    }
}

/// The DEX file an ODEX wraps (`DexOptHeader.dexOffset`, `dexLength`).
fn odex_dex_file(bytes: &[u8]) -> UnlaceResult<Vec<u8>> {
    let offset = le32(bytes, 8).ok_or_else(|| bad_odex("truncated header"))? as usize;
    let length = le32(bytes, 12).ok_or_else(|| bad_odex("truncated header"))? as usize;
    bytes
        .get(
            offset
                ..offset
                    .checked_add(length)
                    .ok_or_else(|| bad_odex("bad DEX extent"))?,
        )
        .map(<[u8]>::to_vec)
        .ok_or_else(|| bad_odex("DEX extent past the end of the file"))
}

fn bad_odex(what: &str) -> UnlaceError {
    UnlaceError::lowlevel(format!("malformed ODEX: {what}"))
}

/// The VDEX versions whose DEX files load, with the layout each uses:
///
/// * `006` (Android 8.0) and `010` (8.1): a 24-byte header (magic, version, the
///   DEX file count, the DEX, verifier-deps and quickening byte sizes), the
///   per-file checksums, then the DEX files back to back (4-byte aligned from `010`).
/// * `019` (Android 9, 10) and `021` (Android 10, 11): a verifier-deps header (20 bytes;
///   28 from `021`, which adds the boot-classpath and class-loader-context
///   sizes), the checksums, and, when the DEX section version is `002`, a
///   12-byte DEX section header (DEX, shared-data and quickening sizes) ahead of
///   the files. Each file is preceded by a 4-byte quickening-table offset.
/// * `027` (Android 12 and later): a section table ([`vdex_sectioned`]).
///
/// The sizes and offsets are `art/runtime/vdex_file.h` at the matching release.
/// The quickened bytecode of the first three layouts is not decoded back to its
/// plain form: a quickened opcode reads as an unused one.
fn vdex_dex_files(bytes: &[u8]) -> UnlaceResult<Vec<Vec<u8>>> {
    let version = bytes.get(4..7).unwrap_or_default();
    match version {
        b"006" => vdex_legacy(bytes, false),
        b"010" => vdex_legacy(bytes, true),
        b"019" => vdex_dex_section(bytes, 20),
        b"021" => vdex_dex_section(bytes, 28),
        b"027" => vdex_sectioned(bytes),
        _ => Err(UnlaceError::lowlevel(format!(
            "Unsupported VDEX version {}",
            String::from_utf8_lossy(version)
        ))),
    }
}

fn bad_vdex(what: &str) -> UnlaceError {
    UnlaceError::lowlevel(format!("malformed VDEX: {what}"))
}

/// The DEX file at `at` in a VDEX DEX region that ends at `end`: its own size from
/// its header, and where the next file starts (4-byte aligned). The file must
/// carry a DEX or compact DEX magic and lie inside the region.
fn vdex_dex_at(bytes: &[u8], at: usize, end: usize) -> UnlaceResult<(usize, usize)> {
    let file_size = le32(bytes, at.saturating_add(0x20))
        .ok_or_else(|| bad_vdex("truncated DEX header"))? as usize;
    if file_size < 0x70 || at.checked_add(file_size).is_none_or(|stop| stop > end) {
        return Err(bad_vdex("DEX file past the section end"));
    }
    if !is_dex(&bytes[at..]) {
        return Err(bad_vdex("DEX section entry without a DEX magic"));
    }
    Ok((file_size, (at + file_size + 3) & !3))
}

/// Versions `006` and `010`: the DEX files follow the checksums, one region of
/// `dex_size` bytes.
fn vdex_legacy(bytes: &[u8], aligned: bool) -> UnlaceResult<Vec<Vec<u8>>> {
    let field = |at: usize| le32(bytes, at).ok_or_else(|| bad_vdex("truncated header"));
    let count = field(8)? as usize;
    let dex_size = field(12)? as usize;
    let start = count
        .checked_mul(4)
        .and_then(|checksums| checksums.checked_add(24))
        .ok_or_else(|| bad_vdex("checksum array past the end"))?;
    if count == 0 || dex_size == 0 {
        return Err(bad_vdex("no DEX section: the DEX files are in the APK"));
    }
    let end = start
        .checked_add(dex_size)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| bad_vdex("DEX section past the end"))?;
    let mut files = Vec::with_capacity(count.min(bytes.len() / 0x70));
    let mut at = start;
    for _ in 0..count {
        let (file_size, next) = vdex_dex_at(bytes, at, end)?;
        files.push(bytes[at..at + file_size].to_vec());
        at = if aligned { next } else { at + file_size };
    }
    Ok(files)
}

/// Versions `019` and `021`: a DEX section header after the checksums, and each
/// DEX file after a 4-byte quickening-table offset. A compact DEX file's data may
/// lie in the shared-data region after the files, so each file runs to the end
/// of the section.
fn vdex_dex_section(bytes: &[u8], header_len: usize) -> UnlaceResult<Vec<Vec<u8>>> {
    let field = |at: usize| le32(bytes, at).ok_or_else(|| bad_vdex("truncated header"));
    let section_version = bytes.get(8..11).unwrap_or_default();
    match section_version {
        b"002" => {}
        b"000" => return Err(bad_vdex("no DEX section: the DEX files are in the APK")),
        other => {
            return Err(UnlaceError::lowlevel(format!(
                "Unsupported VDEX {} DEX section version",
                String::from_utf8_lossy(other)
            )));
        }
    }
    let count = field(12)? as usize;
    let header = count
        .checked_mul(4)
        .and_then(|checksums| checksums.checked_add(header_len))
        .ok_or_else(|| bad_vdex("checksum array past the end"))?;
    let dex_size = field(header)? as usize;
    let shared_size = field(header + 4)? as usize;
    let start = header + 12;
    let dex_end = start
        .checked_add(dex_size)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| bad_vdex("DEX section past the end"))?;
    let end = dex_end
        .checked_add(shared_size)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| bad_vdex("shared data past the end"))?;
    if count == 0 || dex_size == 0 {
        return Err(bad_vdex("no DEX section: the DEX files are in the APK"));
    }
    let mut files = Vec::with_capacity(count.min(bytes.len() / 0x70));
    let mut cursor = start;
    for _ in 0..count {
        let at = cursor
            .checked_add(4)
            .ok_or_else(|| bad_vdex("DEX file past the section end"))?;
        let (_, next) = vdex_dex_at(bytes, at, dex_end)?;
        files.push(bytes[at..end].to_vec());
        cursor = next;
    }
    Ok(files)
}

/// Version `027`: the header lists its sections. A compact DEX file's data may
/// lie in a section shared after the last file, so each runs to the section's end.
fn vdex_sectioned(bytes: &[u8]) -> UnlaceResult<Vec<Vec<u8>>> {
    let sections = le32(bytes, 8).ok_or_else(|| bad_vdex("truncated header"))? as usize;
    let section = |kind: u32| -> UnlaceResult<Option<(usize, usize)>> {
        for k in 0..sections.min(16) {
            let at = 12 + 12 * k;
            if le32(bytes, at).ok_or_else(|| bad_vdex("truncated section table"))? == kind {
                let offset = le32(bytes, at + 4)
                    .ok_or_else(|| bad_vdex("truncated section table"))?
                    as usize;
                let size = le32(bytes, at + 8).ok_or_else(|| bad_vdex("truncated section table"))?
                    as usize;
                return Ok(Some((offset, size)));
            }
        }
        Ok(None)
    };
    let count = section(0)?.map_or(0, |(_, size)| size / 4);
    let Some((start, size)) = section(1)?.filter(|&(_, size)| size > 0) else {
        return Err(bad_vdex("no DEX section: the DEX files are in the APK"));
    };
    let end = start
        .checked_add(size)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| bad_vdex("DEX section past the end"))?;
    let mut files = Vec::with_capacity(count);
    let mut at = start;
    for _ in 0..count {
        let (_, next) = vdex_dex_at(bytes, at, end)?;
        files.push(bytes[at..end].to_vec());
        at = next;
    }
    Ok(files)
}

/// Is `bytes` a zip whose root holds a `classes.dex`?
pub fn is_apk(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") && apk_dex_names(bytes).is_ok_and(|names| !names.is_empty())
}

/// Parse a DEX file, or every `classes*.dex` of an APK, mapping them in
/// order from address 0.
pub fn load_dex_models(bytes: Vec<u8>) -> UnlaceResult<Vec<Rc<DexModel>>> {
    let files = if is_dex(&bytes) {
        vec![bytes]
    } else if is_odex(&bytes) {
        vec![odex_dex_file(&bytes)?]
    } else if is_vdex(&bytes) {
        vdex_dex_files(&bytes)?
    } else if let Some(data) = oat_data(&bytes) {
        let files = oat_dex_files(data);
        if files.is_empty() {
            return Err(UnlaceError::lowlevel(
                "Could not locate DEX file inside the OAT file",
            ));
        }
        files
    } else {
        apk_dex_files(&bytes)?
    };
    if files.is_empty() {
        return Err(UnlaceError::lowlevel("no DEX file in the input"));
    }
    let mut models = Vec::with_capacity(files.len());
    let mut base: u64 = 0;
    for file in files {
        let len = file.len() as u64;
        models.push(Rc::new(DexModel::parse(file, base)?));
        base = (base + len).div_ceil(DEX_ALIGN) * DEX_ALIGN;
        if base > u64::from(u32::MAX) {
            return Err(UnlaceError::lowlevel(
                "DEX files do not fit in the 32-bit address space",
            ));
        }
    }
    Ok(models)
}

struct ZipEntry {
    name: String,
    method: u16,
    compressed: usize,
    size: usize,
    local: usize,
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    bytes
        .get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn bad_zip(what: &str) -> UnlaceError {
    UnlaceError::lowlevel(format!("malformed APK: {what}"))
}

/// The `classes.dex`, `classes2.dex`, ... index from an entry name.
fn dex_number(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("classes")?.strip_suffix(".dex")?;
    match digits {
        "" => Some(1),
        _ if digits.starts_with('0') => None,
        _ => digits.parse().ok().filter(|&n| n >= 2),
    }
}

/// The zip central directory's `classes*.dex` entries, in load order.
fn apk_dex_names(bytes: &[u8]) -> UnlaceResult<Vec<(u32, ZipEntry)>> {
    let floor = bytes.len().saturating_sub(22 + 0xffff);
    let eocd = (floor..=bytes.len().saturating_sub(22))
        .rev()
        .find(|&at| le32(bytes, at) == Some(0x0605_4b50))
        .ok_or_else(|| bad_zip("no end of central directory"))?;
    let count = le16(bytes, eocd + 10).ok_or_else(|| bad_zip("truncated directory"))?;
    let mut at = le32(bytes, eocd + 16).ok_or_else(|| bad_zip("truncated directory"))? as usize;
    let mut entries = Vec::new();
    for _ in 0..count {
        if le32(bytes, at) != Some(0x0201_4b50) {
            return Err(bad_zip("bad central directory entry"));
        }
        let field =
            |off: usize| le32(bytes, at + off).ok_or_else(|| bad_zip("truncated directory"));
        let short =
            |off: usize| le16(bytes, at + off).ok_or_else(|| bad_zip("truncated directory"));
        let (name_len, extra_len, comment_len) = (
            short(28)? as usize,
            short(30)? as usize,
            short(32)? as usize,
        );
        let name = bytes
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| bad_zip("truncated name"))?;
        let entry = ZipEntry {
            name: String::from_utf8_lossy(name).into_owned(),
            method: short(10)?,
            compressed: field(20)? as usize,
            size: field(24)? as usize,
            local: field(42)? as usize,
        };
        if let Some(number) = dex_number(&entry.name) {
            entries.push((number, entry));
        }
        at += 46 + name_len + extra_len + comment_len;
    }
    entries.sort_by_key(|(number, _)| *number);
    Ok(entries)
}

/// Inflate an APK's `classes*.dex` files, in load order.
pub fn apk_dex_files(bytes: &[u8]) -> UnlaceResult<Vec<Vec<u8>>> {
    let mut files = Vec::new();
    for (_, entry) in apk_dex_names(bytes)? {
        if entry.size > MAX_DEX_SIZE || entry.compressed == u32::MAX as usize {
            return Err(bad_zip(&format!("{} is too large", entry.name)));
        }
        if le32(bytes, entry.local) != Some(0x0403_4b50) {
            return Err(bad_zip("bad local header"));
        }
        let name_len = le16(bytes, entry.local + 26)
            .ok_or_else(|| bad_zip("truncated local header"))? as usize;
        let extra_len = le16(bytes, entry.local + 28)
            .ok_or_else(|| bad_zip("truncated local header"))? as usize;
        let start = entry.local + 30 + name_len + extra_len;
        let data = bytes
            .get(start..start + entry.compressed)
            .ok_or_else(|| bad_zip("truncated entry"))?;
        let file = match entry.method {
            0 => data.to_vec(),
            8 => {
                let mut out = Vec::with_capacity(entry.size);
                std::io::Read::read_to_end(&mut flate2::read::DeflateDecoder::new(data), &mut out)
                    .map_err(|e| bad_zip(&format!("{}: {e}", entry.name)))?;
                out
            }
            other => {
                return Err(bad_zip(&format!(
                    "{} uses compression method {other}",
                    entry.name
                )));
            }
        };
        if file.len() != entry.size {
            return Err(bad_zip(&format!(
                "{} inflates to the wrong size",
                entry.name
            )));
        }
        files.push(file);
    }
    if files.is_empty() {
        return Err(bad_zip("no classes.dex"));
    }
    Ok(files)
}

/// DEX files mapped in the attached space.
pub struct DexLoadImage {
    filename: String,
    models: Vec<Rc<DexModel>>,
    space: Option<Rc<AddrSpace>>,
    section_cursor: std::cell::Cell<usize>,
    language: &'static str,
}

impl DexLoadImage {
    pub fn new(filename: &str, models: Vec<Rc<DexModel>>) -> DexLoadImage {
        DexLoadImage {
            filename: filename.to_string(),
            models,
            space: None,
            section_cursor: std::cell::Cell::new(0),
            language: DEX_LANGUAGE,
        }
    }

    /// Decode with `language` (an ODEX's) rather than [`DEX_LANGUAGE`].
    pub fn with_language(mut self, language: &'static str) -> DexLoadImage {
        self.language = language;
        self
    }

    /// The default code space the image maps into.
    pub fn attach_to_space(&mut self, space: Rc<AddrSpace>) {
        self.space = Some(space);
    }

    fn mappings(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.models
            .iter()
            .map(|m| (m.base, m.file.bytes().len() as u64))
    }
}

impl LoadImage for DexLoadImage {
    fn get_file_name(&self) -> &str {
        &self.filename
    }

    fn load_fill(&mut self, ptr: &mut [u8], addr: &Address) -> UnlaceResult<()> {
        let start = addr.get_offset();
        let attached = match (addr.get_space(), self.space.as_ref()) {
            (Some(space), Some(own)) => Rc::ptr_eq(space, own),
            _ => false,
        };
        let model = self
            .models
            .iter()
            .find(|m| m.contains(start))
            .filter(|_| attached);
        let Some(model) = model else {
            return Err(UnlaceError::data_unavail(format!(
                "Unable to load {} bytes at {}:0x{start:x}",
                ptr.len(),
                addr.get_shortcut()
            )));
        };
        let bytes = model.file.bytes();
        let off = (start - model.base) as usize;
        let count = ptr.len().min(bytes.len() - off);
        ptr[..count].copy_from_slice(&bytes[off..off + count]);
        ptr[count..].fill(0);
        Ok(())
    }

    fn open_section_info(&self) {
        self.section_cursor.set(0);
    }

    fn get_next_section(&self, record: &mut LoadImageSection) -> bool {
        let index = self.section_cursor.get();
        let (Some(space), Some((base, len))) = (self.space.as_ref(), self.mappings().nth(index))
        else {
            return false;
        };
        record.address = Address::new(Rc::clone(space), base);
        record.size = len;
        record.flags = section_flags::CODE | section_flags::READONLY;
        self.section_cursor.set(index + 1);
        index + 1 < self.models.len()
    }

    fn get_segments(&self) -> Vec<(u64, u64, u32)> {
        self.mappings()
            .map(|(base, len)| (base, len, section_flags::CODE | section_flags::READONLY))
            .collect()
    }

    fn get_readonly(&self, list: &mut RangeList) {
        if let Some(space) = self.space.as_ref() {
            for (base, len) in self.mappings() {
                list.insert_range(Rc::clone(space), base, base + len.saturating_sub(1));
            }
        }
    }

    fn get_arch_type(&self) -> Vec<u8> {
        self.language.as_bytes().to_vec()
    }

    fn adjust_vma(&mut self, _adjust: i64) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello() -> Vec<u8> {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/stages/fixtures/dex/hello.dex"
        ))
        .to_vec()
    }

    /// A zip of `entries` (`name`, `method`, `data`), with the central directory
    /// listing them in the order given.
    fn zip(entries: &[(&str, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, method, data) in entries {
            let stored = if *method == 8 {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                std::io::Write::write_all(&mut encoder, data).unwrap();
                encoder.finish().unwrap()
            } else {
                data.clone()
            };
            let local = out.len() as u32;
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&stored);
            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(stored.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&local.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    #[test]
    fn an_apk_maps_its_dex_files_in_classes_order() {
        let apk = zip(&[
            ("classes2.dex", 0, hello()),
            ("res/raw/classes.dex.txt", 0, b"not code".to_vec()),
            ("classes.dex", 8, hello()),
        ]);
        assert!(is_apk(&apk));
        let models = load_dex_models(apk).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].base, 0);
        assert_eq!(models[1].base, 0x1_0000);
        let first = models[0].functions();
        let second = models[1].functions();
        assert_eq!(second[0].addr, first[0].addr + 0x1_0000);
    }

    #[test]
    fn a_zip_without_classes_dex_is_not_an_apk() {
        assert!(!is_apk(&zip(&[("classes.jar", 0, hello())])));
        assert!(load_dex_models(zip(&[("classes.dex", 0, b"dex\n035\0".to_vec())])).is_err());
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/../../tests/stages/fixtures/dex/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    /// A VDEX of `version` whose checksum and DEX sections hold `dex`.
    fn vdex(version: &[u8; 3], dex: &[u8]) -> Vec<u8> {
        let mut out = b"vdex".to_vec();
        out.extend_from_slice(version);
        out.push(0);
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&36u32.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(dex.len() as u32).to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(dex);
        out
    }

    #[test]
    fn a_vdex_of_another_version_is_refused_by_name() {
        for version in [b"004", b"028"] {
            let bytes = vdex(version, &hello());
            assert!(is_vdex(&bytes));
            let err = load_dex_models(bytes).err().unwrap().to_string();
            assert!(
                err.contains(&format!(
                    "Unsupported VDEX version {}",
                    String::from_utf8_lossy(version)
                )),
                "{err}"
            );
        }
    }

    /// `dex` padded to the 4-byte boundary the next file would start on.
    fn padded(dex: &[u8]) -> Vec<u8> {
        let mut out = dex.to_vec();
        out.resize(out.len().div_ceil(4) * 4, 0);
        out
    }

    /// A version 006 or 010 VDEX of `files`: the 24-byte header (count, DEX size,
    /// verifier-deps size, quickening size), one checksum each, then the files.
    fn vdex_legacy(version: &[u8; 3], files: &[Vec<u8>], align: bool) -> Vec<u8> {
        let mut region = Vec::new();
        for file in files {
            if align {
                region.extend_from_slice(&padded(file));
            } else {
                region.extend_from_slice(file);
            }
        }
        let mut out = b"vdex".to_vec();
        out.extend_from_slice(version);
        out.push(0);
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        out.extend_from_slice(&(region.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x30u32.to_le_bytes());
        out.extend_from_slice(&0x10u32.to_le_bytes());
        out.extend(files.iter().flat_map(|_| 0xabcd_ef01u32.to_le_bytes()));
        out.extend_from_slice(&region);
        out.extend_from_slice(&[0x55; 0x40]);
        out
    }

    /// A version 019 or 021 VDEX: the verifier-deps header (the 021 one has the
    /// boot-classpath and class-loader-context sizes too), the checksums, a DEX
    /// section header and the files, each behind a quickening-table offset, then
    /// `shared` data.
    fn vdex_section(
        version: &[u8; 3],
        section_version: &[u8; 3],
        files: &[Vec<u8>],
        shared: &[u8],
    ) -> Vec<u8> {
        let mut region = Vec::new();
        for file in files {
            region.extend_from_slice(&0x1234u32.to_le_bytes());
            region.extend_from_slice(&padded(file));
        }
        let mut out = b"vdex".to_vec();
        out.extend_from_slice(version);
        out.push(0);
        out.extend_from_slice(section_version);
        out.push(0);
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x20u32.to_le_bytes());
        if version == b"021" {
            out.extend_from_slice(&0x18u32.to_le_bytes());
            out.extend_from_slice(&0x08u32.to_le_bytes());
        }
        out.extend(files.iter().flat_map(|_| 0xabcd_ef01u32.to_le_bytes()));
        out.extend_from_slice(&(region.len() as u32).to_le_bytes());
        out.extend_from_slice(&(shared.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x10u32.to_le_bytes());
        out.extend_from_slice(&region);
        out.extend_from_slice(shared);
        out.extend_from_slice(&[0x55; 0x40]);
        out
    }

    #[test]
    fn a_legacy_vdex_yields_its_dex_files() {
        let hello = hello();
        for (version, align) in [(b"006", false), (b"010", true)] {
            let bytes = vdex_legacy(version, &[hello.clone(), hello.clone()], align);
            assert!(is_dex_image(&bytes));
            let models = load_dex_models(bytes).unwrap();
            assert_eq!(models.len(), 2, "{version:?}");
            for model in &models {
                assert_eq!(model.file.bytes(), &hello[..], "{version:?}");
            }
            assert_eq!(models[1].base, 0x1_0000);
        }
    }

    #[test]
    fn a_sectioned_vdex_yields_its_dex_files_past_the_quickening_offsets() {
        let hello = hello();
        let shared = [0xee; 16];
        for version in [b"019", b"021"] {
            let bytes = vdex_section(version, b"002", &[hello.clone(), hello.clone()], &shared);
            let models = load_dex_models(bytes).unwrap();
            assert_eq!(models.len(), 2, "{version:?}");
            for model in &models {
                let file = model.file.bytes();
                assert_eq!(&file[..hello.len()], &hello[..], "{version:?}");
                assert!(file.ends_with(&shared), "a file runs to the section's end");
            }
            let first = models[0].file.bytes().len();
            let second = models[1].file.bytes().len();
            assert_eq!(first, second + 4 + padded(&hello).len());
        }
    }

    #[test]
    fn a_vdex_without_a_dex_section_or_with_an_unknown_one_is_refused() {
        let hello = hello();
        let empty = vdex_section(b"021", b"000", &[hello.clone()], &[]);
        let err = load_dex_models(empty).err().unwrap().to_string();
        assert!(err.contains("no DEX section"), "{err}");
        let future = vdex_section(b"019", b"009", &[hello], &[]);
        let err = load_dex_models(future).err().unwrap().to_string();
        assert!(
            err.contains("Unsupported VDEX 009 DEX section version"),
            "{err}"
        );
    }

    #[test]
    fn a_truncated_legacy_or_sectioned_vdex_is_an_error_not_a_panic() {
        let hello = hello();
        let legacy = vdex_legacy(b"010", &[hello.clone()], true);
        let sectioned = vdex_section(b"021", b"002", &[hello], &[]);
        for bytes in [legacy, sectioned] {
            for cut in (0..bytes.len().min(0x200)).step_by(7) {
                let _ = load_dex_models(bytes[..cut].to_vec());
            }
        }
        let mut bytes = vdex_legacy(b"006", &[hello.clone()], false);
        bytes[8..12].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
        assert!(load_dex_models(bytes).is_err());
    }

    #[test]
    fn a_vdex_entry_without_a_dex_magic_is_refused() {
        assert!(load_dex_models(vdex(b"027", &hello())).is_ok());
        assert!(load_dex_models(vdex(b"027", &[0u8; 0x80])).is_err());
    }

    #[test]
    fn containers_yield_their_dex_files() {
        let hello = hello();
        for name in ["hello.odex", "hello.vdex", "hello.oat"] {
            let bytes = fixture(name);
            assert!(is_dex_image(&bytes), "{name}");
            let models = load_dex_models(bytes).unwrap();
            assert_eq!(models.len(), 1, "{name}");
            assert_eq!(&models[0].file.bytes()[..hello.len()], &hello[..], "{name}");
        }
        assert_eq!(dex_language(&fixture("hello.odex")), ODEX_LANGUAGE);
        assert!(!is_oat(
            &std::fs::read("/proc/self/exe").unwrap_or_default()
        ));
    }
}
