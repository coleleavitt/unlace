//! (unlace `gostackobjects`) The `FUNCDATA_StackObjects` table of a Go function: one
//! record per address-taken local or argument, with its frame offset, size and pointer
//! prefix.
//!
//! Layout on go1.18 and later (`runtime/symtab.go` `stackObjectRecord`, emitted by the
//! compiler's `emitStackObjects`; IDA's golang plugin `sub_22800` declares the same
//! record for these versions): a `uintptr` count, then per object `int32 off` (from
//! `varp` when negative, from `argp` otherwise), `int32 size`, `int32 ptrdata`
//! (negative when a GC program describes the type) and `uint32 gcdataoff` (an offset
//! from `moduledata.rodata`, resolved by the gopcln header clause). go1.16 and go1.17 store the pointer
//! map as an absolute pointer and are not read.
//!
//! Every length is checked against the image before it is read, and the count is
//! capped at [`MAX_OBJECTS`] so a corrupt word cannot allocate without bound.

use super::{End, ImageBytes, rd_ptr, rd_u32};

/// Bytes of one record on go1.18 and later.
const RECORD: usize = 16;
/// Objects read from one table: a bound against a corrupt count.
pub(super) const MAX_OBJECTS: usize = 4096;

/// One stack object: `off` is its frame offset, `size` its byte size, and `ptrdata`
/// the length of its pointer prefix (negative when a GC program describes the type).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StackObject {
    pub(super) off: i32,
    pub(super) size: i32,
    pub(super) ptrdata: i32,
    /// Offset of the object's GC bitmap from `moduledata.rodata`.
    pub(super) gcdataoff: u32,
}

/// The table at `at`: its count word, then the records. An empty table reads as none.
pub(super) fn read(img: &ImageBytes, at: u64, ptr_size: u8, end: End) -> Option<Vec<StackObject>> {
    let count = rd_ptr(img.read(at, usize::from(ptr_size))?, ptr_size, end);
    let count = usize::try_from(count).ok().filter(|&n| n <= MAX_OBJECTS)?;
    if count == 0 {
        return Some(Vec::new());
    }
    let body = img.read(
        at.checked_add(u64::from(ptr_size))?,
        count.checked_mul(RECORD)?,
    )?;
    parse(body, end)
}

/// The records in `body`, which must hold a whole number of them. A negative size
/// is not a frame object and rejects the table.
pub(super) fn parse(body: &[u8], end: End) -> Option<Vec<StackObject>> {
    if !body.len().is_multiple_of(RECORD) {
        return None;
    }
    body.as_chunks::<RECORD>()
        .0
        .iter()
        .map(|r| {
            let size = rd_u32(&r[4..], end) as i32;
            (size >= 0).then(|| StackObject {
                off: rd_u32(r, end) as i32,
                size,
                ptrdata: rd_u32(&r[8..], end) as i32,
                gcdataoff: rd_u32(&r[12..], end),
            })
        })
        .collect()
}

/// The most pointer words one object's bitmap is read for (a 512 KiB object
/// on a 64-bit target): a larger `ptrdata` is a corrupt record.
pub(super) const MAX_OBJECT_WORDS: usize = 1 << 16;

/// The word indices of the pointers in the `ptrdata`-byte prefix of a type, read from
/// the GC bitmap `bits` that starts at its `gcdataoff`: one bit per pointer-sized word,
/// least significant bit of each byte first. `ptrdata` zero is a pointer-free type and
/// a negative one (a GC program) is not read. `None` when the bitmap is too short or
/// spans more than [`MAX_OBJECT_WORDS`] words.
pub(super) fn pointer_words(bits: &[u8], ptrdata: i32, ptr_size: u8) -> Option<Vec<u32>> {
    if ptrdata < 0 || ptr_size == 0 {
        return None;
    }
    let words = usize::try_from(ptrdata)
        .ok()?
        .div_ceil(usize::from(ptr_size));
    if words > MAX_OBJECT_WORDS || bits.len() < words.div_ceil(8) {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..words {
        if (bits[i / 8] >> (i % 8)) & 1 == 1 {
            out.push(u32::try_from(i).ok()?);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
