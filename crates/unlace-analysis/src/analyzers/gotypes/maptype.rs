//! Map descriptors as a struct view: the key, element and bucket-or-group
//! `_type`s, the hasher, and the slot sizes that map values and their runtime
//! calls are typed from. Both ABI records are read: the old buckets record
//! (`abi.OldMapType`, go1.21 to go1.23) and the swiss-table record
//! (`abi.SwissMapType`, the default from go1.24). The record follows the
//! `_type` base and its size is `GoImage::map_record`.
//!
//! Not wired into typing yet. The reader and its layout tests land first; the
//! map runtime calls are typed from it in a later step.

use super::layout::GoImage;
use super::{GoType, KIND_MAP};

/// The layout-specific slot fields of a map descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MapSlots {
    /// The old bucket record: `KeySize` and `ValueSize` bytes, and the
    /// `BucketSize` of one bucket.
    Buckets {
        key_size: u8,
        value_size: u8,
        bucket_size: u16,
    },
    /// The swiss record: `GroupSize`, `SlotSize` and the element's offset
    /// inside a key/element slot.
    Swiss {
        group_size: u64,
        slot_size: u64,
        elem_off: u64,
    },
}

/// A decoded map descriptor. `key`, `elem` and `container` are the VMAs of the
/// `_type` records they name (the container is the old `Bucket` or the swiss
/// `Group`). `hasher` is the word of the hash function value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MapDescriptor {
    pub key: u64,
    pub elem: u64,
    pub container: u64,
    pub hasher: u64,
    pub slots: MapSlots,
    pub flags: u32,
}

/// Decode the map descriptor of `t` in the layout `img.swiss_maps` selects.
/// Returns `None` for a non-map kind, a record that runs past the image, or a
/// zero key, element or container pointer.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn map_descriptor(img: &GoImage, t: &GoType) -> Option<MapDescriptor> {
    if t.kind != KIND_MAP {
        return None;
    }
    let w = img.word_size as usize;
    let base = t.vma.checked_add(img.type_base())?;
    let rec = img.read(base, img.map_record() as usize)?;
    let word_at = |i: usize| rec.get(i * w..(i + 1) * w).and_then(|b| img.decode_word(b));
    let key = word_at(0)?;
    let elem = word_at(1)?;
    let container = word_at(2)?;
    let hasher = word_at(3)?;
    if key == 0 || elem == 0 || container == 0 {
        return None;
    }
    let (slots, flags_at) = if img.swiss_maps {
        let slots = MapSlots::Swiss {
            group_size: word_at(4)?,
            slot_size: word_at(5)?,
            elem_off: word_at(6)?,
        };
        (slots, 7 * w)
    } else {
        let at = 4 * w;
        let slots = MapSlots::Buckets {
            key_size: *rec.get(at)?,
            value_size: *rec.get(at + 1)?,
            bucket_size: u16::from_le_bytes(rec.get(at + 2..at + 4)?.try_into().ok()?),
        };
        (slots, at + 4)
    };
    let flags = u32::from_le_bytes(rec.get(flags_at..flags_at + 4)?.try_into().ok()?);
    Some(MapDescriptor {
        key,
        elem,
        container,
        hasher,
        slots,
        flags,
    })
}

#[cfg(test)]
mod tests {
    use super::super::descriptor_stride;
    use super::super::layout::GoImage;
    use super::super::{GoType, KIND_INT, KIND_MAP};
    use super::{MapDescriptor, MapSlots, map_descriptor};

    fn map_type(vma: u64) -> GoType {
        GoType {
            vma,
            size: 8,
            kind: KIND_MAP,
            tflag: 0,
            name: "map[string]int".to_string(),
        }
    }

    fn put(bytes: &mut [u8], at: usize, v: u64) {
        bytes[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// A 64-bit swiss map at 0x1000: 48 bytes of `_type` base, then the
    /// 64-byte record (Key, Elem, Group, Hasher, GroupSize, SlotSize, ElemOff,
    /// Flags as a u32, padded to a word).
    fn swiss_bytes() -> Vec<u8> {
        let mut b = vec![0u8; 48 + 64];
        put(&mut b, 48, 0x2000);
        put(&mut b, 56, 0x2100);
        put(&mut b, 64, 0x2200);
        put(&mut b, 72, 0x3000);
        put(&mut b, 80, 136);
        put(&mut b, 88, 24);
        put(&mut b, 96, 8);
        b[104..108].copy_from_slice(&0x11u32.to_le_bytes());
        b
    }

    /// A 64-bit old buckets map at 0x1000: 48 bytes of base, then the 40-byte
    /// record (Key, Elem, Bucket, Hasher, KeySize, ValueSize, BucketSize,
    /// Flags).
    fn old_bytes() -> Vec<u8> {
        let mut b = vec![0u8; 48 + 40];
        put(&mut b, 48, 0x2000);
        put(&mut b, 56, 0x2100);
        put(&mut b, 64, 0x2200);
        put(&mut b, 72, 0x3000);
        b[80] = 8;
        b[81] = 16;
        b[82..84].copy_from_slice(&264u16.to_le_bytes());
        b[84..88].copy_from_slice(&4u32.to_le_bytes());
        b
    }

    #[test]
    fn swiss_record_reads_every_field_at_its_abi_offset() {
        let bytes = swiss_bytes();
        let mut img = GoImage::from_spans(vec![(0x1000u64, bytes.as_slice())]);
        img.swiss_maps = true;
        assert_eq!(
            map_descriptor(&img, &map_type(0x1000)),
            Some(MapDescriptor {
                key: 0x2000,
                elem: 0x2100,
                container: 0x2200,
                hasher: 0x3000,
                slots: MapSlots::Swiss {
                    group_size: 136,
                    slot_size: 24,
                    elem_off: 8,
                },
                flags: 0x11,
            })
        );
    }

    #[test]
    fn old_record_reads_the_bucket_layout() {
        let bytes = old_bytes();
        let img = GoImage::from_spans(vec![(0x1000u64, bytes.as_slice())]);
        assert!(!img.swiss_maps);
        assert_eq!(
            map_descriptor(&img, &map_type(0x1000)),
            Some(MapDescriptor {
                key: 0x2000,
                elem: 0x2100,
                container: 0x2200,
                hasher: 0x3000,
                slots: MapSlots::Buckets {
                    key_size: 8,
                    value_size: 16,
                    bucket_size: 264,
                },
                flags: 4,
            })
        );
    }

    #[test]
    fn refuses_non_maps_zero_pointers_and_truncated_records() {
        let mut bytes = swiss_bytes();
        let mut img = GoImage::from_spans(vec![(0x1000u64, bytes.as_slice())]);
        img.swiss_maps = true;
        let int_t = GoType {
            kind: KIND_INT,
            ..map_type(0x1000)
        };
        assert_eq!(map_descriptor(&img, &int_t), None, "not a map kind");

        put(&mut bytes, 48, 0);
        let img = {
            let mut i = GoImage::from_spans(vec![(0x1000u64, bytes.as_slice())]);
            i.swiss_maps = true;
            i
        };
        assert_eq!(map_descriptor(&img, &map_type(0x1000)), None, "zero key");

        let short = swiss_bytes();
        let mut img = GoImage::from_spans(vec![(0x1000u64, &short[..100])]);
        img.swiss_maps = true;
        assert_eq!(
            map_descriptor(&img, &map_type(0x1000)),
            None,
            "the 112-byte record runs past the image"
        );
    }

    #[test]
    fn stride_is_the_type_base_plus_the_map_record() {
        let mut img = GoImage::from_spans(Vec::new());
        img.word_size = 8;
        img.swiss_maps = true;
        assert_eq!(
            descriptor_stride(&img, &map_type(0x1000)),
            Some(112),
            "64-bit swiss: 48 + 64"
        );
        img.swiss_maps = false;
        assert_eq!(
            descriptor_stride(&img, &map_type(0x1000)),
            Some(88),
            "64-bit old buckets: 48 + 40"
        );
        img.word_size = 4;
        img.swiss_maps = true;
        assert_eq!(
            descriptor_stride(&img, &map_type(0x1000)),
            Some(64),
            "32-bit swiss: 32 + 32"
        );
        img.swiss_maps = false;
        assert_eq!(
            descriptor_stride(&img, &map_type(0x1000)),
            Some(56),
            "32-bit old buckets: 32 + 24"
        );
    }
}
