//! Android boot image (`boot.img`, AOSP header versions 0-2): the kernel is
//! mapped as the module at its `kernel_addr`, entered at its first byte. The
//! language comes from the kernel's own header: an arm64 `Image` (`ARM\x64` at
//! 0x38) or an ARM `zImage` (0x016f2818 at 0x24). The ramdisk is named as an
//! unmapped range, and the kernel command line at 0x40 is kept as text; neither
//! is decoded. The second-stage loader is not mapped and is named in the notes.
//! Header fields are read as little-endian; every offset and size is checked
//! before use.

use object::SectionKind;
use unlace_base::error::UnlaceResult;

use super::{Bytes, MAX_MODULE, RetroImage, RetroRange, RetroSection, invalid};

const FORMAT: &str = "Android boot image";
const MAGIC: &[u8] = b"ANDROID!";
const HEADER_SIZE: u64 = 0x660;
/// The kernel command line: a 512-byte, NUL-terminated field at 0x40.
const COMMAND_LINE_AT: u64 = 0x40;
const COMMAND_LINE_SIZE: u64 = 512;
pub const LANGUAGE_ARM64: &str = "AARCH64:LE:64:v8A";
pub const LANGUAGE_ARM32: &str = "ARM:LE:32:v7";

pub fn probe(prefix: &[u8]) -> bool {
    prefix.starts_with(MAGIC)
}

fn kernel_language(kernel: &[u8]) -> Option<&'static str> {
    if kernel.get(0x38..0x3c) == Some(&b"ARM\x64"[..]) {
        return Some(LANGUAGE_ARM64);
    }
    if (Bytes {
        data: kernel,
        big: false,
    })
    .u32(0x24)
        == Some(0x016f_2818)
    {
        return Some(LANGUAGE_ARM32);
    }
    None
}

fn align_up(value: u64, align: u64) -> Option<u64> {
    value.checked_add(align - 1).map(|v| v & !(align - 1))
}

/// The kernel command line as text. Only printable text is kept: an empty
/// field, invalid UTF-8 or a control byte yields nothing.
fn command_line(file: Bytes<'_>) -> Option<String> {
    let raw = file.slice(COMMAND_LINE_AT, COMMAND_LINE_SIZE)?;
    let len = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
    let text = std::str::from_utf8(&raw[..len]).ok()?;
    (!text.is_empty() && text.chars().all(|c| !c.is_control())).then(|| text.to_owned())
}

pub fn parse(filename: &str, bytes: &[u8]) -> UnlaceResult<RetroImage> {
    let bad = |detail: &str| invalid(filename, FORMAT, detail);
    if !probe(bytes) {
        return Err(bad("missing the ANDROID! magic"));
    }
    if (bytes.len() as u64) < HEADER_SIZE {
        return Err(bad("shorter than the 0x660-byte header"));
    }
    let file = Bytes {
        data: bytes,
        big: false,
    };
    let field = |at| {
        file.u32(at)
            .map(u64::from)
            .ok_or_else(|| bad("truncated header"))
    };
    let kernel_size = field(0x008)?;
    let kernel_addr = field(0x00c)?;
    let ramdisk_size = field(0x010)?;
    let ramdisk_addr = field(0x014)?;
    let second_size = field(0x018)?;
    let page_size = field(0x024)?;
    if page_size == 0 || !page_size.is_power_of_two() {
        return Err(bad("page size is not a power of two"));
    }
    let kernel_offset =
        align_up(HEADER_SIZE, page_size).ok_or_else(|| bad("page size overflows the header"))?;
    if kernel_size == 0 || kernel_size > MAX_MODULE {
        return Err(bad("kernel size is empty or larger than the module limit"));
    }
    let kernel_end = kernel_offset
        .checked_add(kernel_size)
        .ok_or_else(|| bad("kernel size overflows"))?;
    if kernel_end > bytes.len() as u64 {
        return Err(bad("kernel runs past the end of the file"));
    }
    let mut unmapped = Vec::new();
    if ramdisk_size > 0 {
        let ramdisk_offset =
            align_up(kernel_end, page_size).ok_or_else(|| bad("ramdisk offset overflows"))?;
        let ramdisk_end = ramdisk_offset
            .checked_add(ramdisk_size)
            .ok_or_else(|| bad("ramdisk size overflows"))?;
        if ramdisk_end > bytes.len() as u64 {
            return Err(bad("ramdisk runs past the end of the file"));
        }
        unmapped.push(RetroRange {
            name: ".ramdisk".into(),
            address: ramdisk_addr,
            size: ramdisk_size,
            file_range: Some((ramdisk_offset, ramdisk_size)),
        });
    }
    if kernel_addr + kernel_size > 1 << 32 {
        return Err(bad("kernel does not fit the 32-bit address space"));
    }
    let kernel = file
        .slice(kernel_offset, kernel_size)
        .ok_or_else(|| bad("truncated kernel"))?;
    let language = kernel_language(kernel)
        .ok_or_else(|| bad("kernel is neither an arm64 Image nor an ARM zImage"))?;
    let mut notes = Vec::new();
    if second_size > 0 {
        notes.push(format!(
            "the second-stage loader ({second_size:#x} bytes) is not mapped"
        ));
    }
    Ok(RetroImage {
        format: FORMAT,
        language,
        base: kernel_addr,
        module: kernel.to_vec(),
        entry: kernel_addr,
        sections: vec![RetroSection {
            name: ".kernel".into(),
            offset: 0,
            size: kernel_size,
            kind: SectionKind::Text,
            file_range: Some((kernel_offset, kernel_size)),
        }],
        symbols: Vec::new(),
        tracked: Vec::new(),
        unmapped,
        command_line: command_line(file),
        notes,
    })
}

#[cfg(test)]
mod tests;
