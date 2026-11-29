//! (unlace) Whole-object retyping, the pure part: the access map (Hex-Rays
//! `sub_27E790`), the type synthesis from accesses (`sub_27AE10`, `sub_278A80`,
//! `sub_278CA0`, `sub_2782C0`) and the widening decision (`sub_27BC20`).
//!
//! Everything here works on plain access records, not on the IR. The caller
//! supplies what the IR knows: the object's current size, how far the IR
//! bounds it, and whether a frame object is special. The IR-facing half
//! (collecting accesses from loads and stores, and reading the bounds from
//! the data items and frame) is a separate change.
//!
//! Deviations from the origin/master port: a struct's size is the end of its
//! last member, with no alignment padding, because the layout tables are not
//! in this module. Arrays of structs are accepted, as in the origin port.
//!
//! Nothing calls this module yet, so it is unwired and has no behavior change.

#![allow(dead_code)] // unwired until the collection step lands

use std::collections::{BTreeMap, BTreeSet};

/// The kind of a loaded or stored value, as far as retyping cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrimKind {
    Unknown,
    Ptr,
    /// A size-only integer (unlace's `UnsignedInt`): the width is known, the
    /// signedness is not.
    UnsignedInt,
    Int,
    Bool,
    /// Anything else: floats, characters and the rest.
    Other,
}

/// One recorded access to an object.
///
/// Ordered by offset first, so iterating an `ObjectAccesses` set walks the
/// object front to back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ObjectAccess {
    /// Byte offset of the access from the object start.
    pub offset: u64,
    /// Scale of the variable index in the address (`0` for a constant address).
    pub stride: u64,
    /// Access width in bytes.
    pub size: u64,
    /// Kind of the loaded or stored value.
    pub kind: PrimKind,
}

/// Every access recorded for one object.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectAccesses {
    pub accesses: BTreeSet<ObjectAccess>,
    /// Largest `offset + size` over every access seen, including accesses the
    /// recording rule did not keep.
    pub max_end: u64,
}

/// Accesses grouped by the object they touch. `K` names the object: a global
/// address, or a frame offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessMap<K: Ord> {
    objects: BTreeMap<K, ObjectAccesses>,
}

impl<K: Ord> Default for AccessMap<K> {
    fn default() -> Self {
        Self {
            objects: BTreeMap::new(),
        }
    }
}

impl<K: Ord> AccessMap<K> {
    /// Record one access (`sub_27E790`).
    ///
    /// The access is kept when it is the whole object at offset 0, or when it
    /// is aligned to its own size and any index steps over at least one whole
    /// element. The object's maximal end is updated either way.
    pub fn record(&mut self, object: K, access: ObjectAccess) {
        if access.size == 0 {
            return;
        }
        let entry = self.objects.entry(object).or_default();
        let whole = access.offset == 0 && access.stride == 0;
        let aligned = (access.stride == 0 || access.stride >= access.size)
            && access.offset.is_multiple_of(access.size);
        if whole || aligned {
            entry.accesses.insert(access);
        }
        entry.max_end = entry.max_end.max(access.offset.saturating_add(access.size));
    }

    pub fn get(&self, object: &K) -> Option<&ObjectAccesses> {
        self.objects.get(object)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &ObjectAccesses)> {
        self.objects.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

/// A synthesised type. `Gap` filler is an `Array` of one-byte unsigned
/// integers, as in the origin port (`_BYTE[n]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    Primitive {
        kind: PrimKind,
        size: u64,
    },
    Array {
        element: Box<Shape>,
        count: Option<u64>,
    },
    Struct {
        name: String,
        fields: Vec<Field>,
    },
}

/// One named member of a `Shape::Struct`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub offset: u64,
    pub shape: Shape,
}

impl Shape {
    /// The size in bytes; `None` when an array's length is unknown.
    pub fn size(&self) -> Option<u64> {
        match self {
            Shape::Primitive { size, .. } => Some(*size),
            Shape::Array { element, count } => element.size()?.checked_mul((*count)?),
            Shape::Struct { fields, .. } => {
                let mut end = 0u64;
                for field in fields {
                    let field_end = field.offset.checked_add(field.shape.size()?)?;
                    end = end.max(field_end);
                }
                Some(end)
            }
        }
    }
}

/// Build the type of an object `total` bytes long (`None`: length unknown)
/// from its accesses (`sub_27AE10`).
///
/// `force_array` keeps a one-element result an array; the widening step sets
/// it when an access goes through a variable index. `name` names the struct a
/// struct-shaped result gets.
pub fn synthesize(
    accesses: &BTreeSet<ObjectAccess>,
    total: Option<u64>,
    force_array: bool,
    name: &str,
) -> Option<Shape> {
    synthesize_with_period(accesses, total, force_array, name, 0)
}

fn synthesize_with_period(
    accesses: &BTreeSet<ObjectAccess>,
    total: Option<u64>,
    force_array: bool,
    name: &str,
    period: u64,
) -> Option<Shape> {
    if let Some((size, kind)) = uniform_element(accesses) {
        let count = total.map(|t| t / size);
        if count == Some(0) {
            return None;
        }
        if count != Some(1) || force_array {
            return Some(Shape::Array {
                element: Box::new(Shape::Primitive { kind, size }),
                count,
            });
        }
        return Some(Shape::Primitive { kind, size });
    }

    let period_of_strides = common_period(accesses)?;
    if period_of_strides == 0 {
        return plain_layout(accesses, name, period);
    }
    if period_of_strides == 1 {
        return None;
    }
    let folded: BTreeSet<ObjectAccess> = accesses
        .iter()
        .map(|a| ObjectAccess {
            offset: a.offset % period_of_strides,
            stride: a.stride % period_of_strides,
            ..*a
        })
        .collect();
    let element = synthesize_with_period(&folded, Some(0), false, name, period_of_strides)?;
    let count = total.map(|t| t / period_of_strides);
    if count != Some(1) || force_array {
        Some(Shape::Array {
            element: Box::new(element),
            count,
        })
    } else {
        Some(element)
    }
}

/// The single access size shared by every access when the accesses form a
/// uniform array.
pub fn element_size(accesses: &BTreeSet<ObjectAccess>) -> Option<u64> {
    uniform_element(accesses).map(|(size, _)| size)
}

/// `sub_278A80`: the single access size shared by every access, when every
/// offset and stride is a multiple of it, with the best kind seen at that size.
fn uniform_element(accesses: &BTreeSet<ObjectAccess>) -> Option<(u64, PrimKind)> {
    let mut size = None;
    let mut best: Option<(PrimKind, u64)> = None;
    for access in accesses {
        if !access.offset.is_multiple_of(access.size) || !access.stride.is_multiple_of(access.size)
        {
            return None;
        }
        if size.is_some_and(|s| s != access.size) {
            return None;
        }
        size = Some(access.size);
        best = Some(better(best, (access.kind, access.size)));
    }
    Some((size?, best?.0))
}

/// `sub_278CA0`: the smallest index stride larger than its access, when every
/// such stride is a multiple of it and no access is wider than it. `Some(0)`
/// when no access has such a stride; `None` when the strides disagree.
fn common_period(accesses: &BTreeSet<ObjectAccess>) -> Option<u64> {
    let mut period: Option<u64> = None;
    let mut widest = 0;
    for access in accesses {
        if access.stride > access.size {
            period = match period {
                None => Some(access.stride),
                Some(p) if access.stride < p => {
                    if !p.is_multiple_of(access.stride) {
                        return None;
                    }
                    Some(access.stride)
                }
                Some(p) => {
                    if !access.stride.is_multiple_of(p) {
                        return None;
                    }
                    Some(p)
                }
            };
        }
        widest = widest.max(access.size);
    }
    match period {
        None => Some(0),
        Some(p) if widest > p => None,
        Some(p) => Some(p),
    }
}

/// Plain struct layout. With a nonzero `period`, members must fit inside it
/// and the struct is padded to exactly `period` bytes.
fn plain_layout(accesses: &BTreeSet<ObjectAccess>, name: &str, period: u64) -> Option<Shape> {
    let mut members: Vec<(u64, Shape)> = Vec::new();
    let mut end = 0u64;
    let mut iter = accesses.iter().peekable();
    while let Some(first) = iter.next() {
        let offset = first.offset;
        let mut best = (first.kind, first.size);
        while let Some(next) = iter.next_if(|a| a.offset == offset) {
            best = better(Some(best), (next.kind, next.size));
        }
        let (kind, width) = best;
        if offset < end || (period != 0 && offset + width > period) {
            continue;
        }
        if kind == PrimKind::Unknown {
            return None;
        }
        if offset > end {
            members.push((end, gap(offset - end)));
        }
        members.push((offset, Shape::Primitive { kind, size: width }));
        end = offset + width;
    }
    if members.is_empty() {
        return None;
    }
    if period != 0 {
        if period < end {
            return None;
        }
        if end < period {
            members.push((end, gap(period - end)));
        }
    }
    // A lone member is never a struct: the origin port returns it only when it
    // is already a struct, and a member here is always a scalar or a gap.
    if members.len() == 1 {
        return None;
    }
    Some(Shape::Struct {
        name: name.to_string(),
        fields: members
            .into_iter()
            .enumerate()
            .map(|(i, (offset, shape))| Field {
                name: format!("fld_{i}"),
                offset,
                shape,
            })
            .collect(),
    })
}

/// `_BYTE[n]` filler for a hole of `n` bytes.
fn gap(n: u64) -> Shape {
    Shape::Array {
        element: Box::new(Shape::Primitive {
            kind: PrimKind::UnsignedInt,
            size: 1,
        }),
        count: Some(n),
    }
}

/// `sub_2782C0`: of the `(kind, size)` kept so far and a new candidate, the
/// one an object member should get. A known kind beats an unknown one, a
/// concrete kind beats a size-only one; otherwise a pointer is kept, and then
/// the wider access wins. Ties keep the current one.
fn better(current: Option<(PrimKind, u64)>, cand: (PrimKind, u64)) -> (PrimKind, u64) {
    let Some(current) = current else {
        return cand;
    };
    if current.0 == PrimKind::Unknown || cand.0 == PrimKind::Unknown {
        return if current.0 == PrimKind::Unknown {
            cand
        } else {
            current
        };
    }
    match (is_size_only(current.0), is_size_only(cand.0)) {
        (true, false) => cand,
        (false, true) => current,
        _ if current.0 == PrimKind::Ptr && cand.0 != PrimKind::Ptr => current,
        _ if cand.1 > current.1 => cand,
        _ => current,
    }
}

fn is_size_only(kind: PrimKind) -> bool {
    kind == PrimKind::UnsignedInt
}

/// Where an object lives, for the rules that only apply to frame objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Global,
    /// A frame object at this offset from the frame base.
    Frame {
        offset: i64,
    },
}

/// What the widening decision needs from the IR for one object.
pub struct WidenInput<'a> {
    pub accesses: &'a ObjectAccesses,
    pub placement: Placement,
    /// A saved-register slot, or any frame slot of a function whose locals
    /// come from debug info: these keep their declared layout.
    pub special: bool,
    /// How far the IR bounds the object (`None` when nothing does).
    pub room: Option<u64>,
    /// The size of the type the object has now.
    pub current: u64,
    /// Size of a data pointer in bytes.
    pub pointer_size: u64,
}

/// The widening decision (`sub_27BC20`): the type `input`'s object should get,
/// or `None` when it keeps its current one.
pub fn widen(input: &WidenInput<'_>, name: &str) -> Option<Shape> {
    let accesses = input.accesses;
    if accesses.accesses.is_empty() || input.special {
        return None;
    }
    let ext = accesses.max_end;
    // Smallest index stride that steps over the whole accessed extent.
    let min_stride = accesses
        .accesses
        .iter()
        .map(|a| a.stride)
        .filter(|&s| s >= ext.max(1))
        .min()
        .unwrap_or(0);
    let indexed = accesses.accesses.iter().any(|a| a.stride != 0);
    let cur = input.current;
    // Neither indexed past one period nor accessed past its end: keep the type.
    if min_stride == 0 && ext <= cur {
        return None;
    }

    let mut room = input.room;
    if room.is_none() && !indexed {
        room = Some(ext);
    }
    if let Some(es) = element_size(&accesses.accesses).filter(|&es| es > 1) {
        room = room.map(|r| es * (r / es));
    }
    if let Some(room) = room
        && (cur >= room || room < ext || room < min_stride)
    {
        return None;
    }

    let ty = synthesize(&accesses.accesses, room, true, name)?;
    accepted(input.placement, &ty, cur, ext, input.pointer_size).then_some(ty)
}

/// The acceptance step of `sub_27BC20`. Structs pass. Arrays pass unless they
/// look like a misread pair of scalars (two integers, or two size-only frame
/// slots), or their elements are data pointers. A scalar result tells nothing
/// the printer does not already print, so it is dropped.
fn accepted(placement: Placement, shape: &Shape, cur: u64, ext: u64, pointer_size: u64) -> bool {
    let total = shape.size();
    if total.is_some_and(|t| t < ext) {
        return false;
    }
    let Shape::Array { element, count } = shape else {
        return matches!(shape, Shape::Struct { .. });
    };
    let elem = match element.as_ref() {
        Shape::Primitive { kind, .. } => *kind,
        other => return matches!(other, Shape::Struct { .. }),
    };
    let align = pointer_size.max(1);
    // A frame slot that grows by less than one stack word to an aligned end
    // was a padded scalar slot all along.
    let padded_slot = match (placement, total) {
        (Placement::Frame { offset }, Some(total)) => {
            total > 1
                && total - cur.min(total) < align
                && offset.wrapping_add(total as i64).rem_euclid(align as i64) == 0
        }
        _ => false,
    };
    if padded_slot {
        return true;
    }
    let total_over_3 = total.is_some_and(|t| t > 3);
    if *count == Some(2) && total_over_3 {
        let typed_int = matches!(elem, PrimKind::Int | PrimKind::Bool);
        let size_only = is_size_only(elem);
        let is_frame = matches!(placement, Placement::Frame { .. });
        if typed_int || (size_only && is_frame) {
            return false;
        }
    }
    elem != PrimKind::Ptr
}

crate::unlace_flag!(
    /// (unlace `objwiden`) Retype a whole global or frame object from its
    /// recorded accesses (`p5_types/objectwiden.rs`). Default off: the rules
    /// exist but nothing feeds them yet, so this option changes no output.
    ObjectWiden,
    "objwiden",
    "whole-object retyping",
    unset: false,
    shipped: false
);

#[cfg(test)]
mod tests {
    use super::*;

    fn acc(offset: u64, stride: u64, size: u64, kind: PrimKind) -> ObjectAccess {
        ObjectAccess {
            offset,
            stride,
            size,
            kind,
        }
    }

    fn set(items: &[ObjectAccess]) -> BTreeSet<ObjectAccess> {
        items.iter().copied().collect()
    }

    #[test]
    fn uniform_accesses_make_an_array_of_their_size() {
        let s = set(&[
            acc(0, 0, 4, PrimKind::Int),
            acc(4, 0, 4, PrimKind::Int),
            acc(8, 0, 4, PrimKind::Int),
        ]);
        assert_eq!(
            synthesize(&s, Some(12), false, "s"),
            Some(Shape::Array {
                element: Box::new(Shape::Primitive {
                    kind: PrimKind::Int,
                    size: 4
                }),
                count: Some(3),
            })
        );
    }

    #[test]
    fn one_element_stays_scalar_unless_forced() {
        let s = set(&[acc(0, 0, 4, PrimKind::Int)]);
        assert_eq!(
            synthesize(&s, Some(4), false, "s"),
            Some(Shape::Primitive {
                kind: PrimKind::Int,
                size: 4
            })
        );
        assert_eq!(
            synthesize(&s, Some(4), true, "s"),
            Some(Shape::Array {
                element: Box::new(Shape::Primitive {
                    kind: PrimKind::Int,
                    size: 4
                }),
                count: Some(1),
            })
        );
    }

    #[test]
    fn plain_layout_fills_the_hole_with_byte_filler() {
        // A pointer at 0 (8 bytes), an int at 12: 4 bytes of filler at 8.
        let s = set(&[acc(0, 0, 8, PrimKind::Ptr), acc(12, 0, 4, PrimKind::Int)]);
        let shape = synthesize(&s, None, false, "s").expect("a struct");
        let Shape::Struct { name, fields } = shape else {
            panic!("expected a struct");
        };
        assert_eq!(name, "s");
        let layout: Vec<(String, u64)> =
            fields.iter().map(|f| (f.name.clone(), f.offset)).collect();
        assert_eq!(
            layout,
            vec![
                ("fld_0".to_string(), 0),
                ("fld_1".to_string(), 8),
                ("fld_2".to_string(), 12),
            ]
        );
        assert_eq!(fields[1].shape.size(), Some(4));
        assert_eq!(
            Shape::Struct {
                name: "s".into(),
                fields
            }
            .size(),
            Some(16)
        );
    }

    #[test]
    fn common_period_folds_into_an_array_of_structs() {
        // An 8-byte pointer at 0 and an int at 8 that repeats every 16 bytes.
        let s = set(&[acc(0, 0, 8, PrimKind::Ptr), acc(8, 16, 4, PrimKind::Int)]);
        let shape = synthesize(&s, Some(32), false, "s").expect("an array");
        let Shape::Array { element, count } = shape else {
            panic!("expected an array");
        };
        assert_eq!(count, Some(2));
        assert_eq!(element.size(), Some(16));
        assert!(matches!(*element, Shape::Struct { .. }));
    }

    #[test]
    fn better_prefers_a_concrete_kind_over_size_only() {
        assert_eq!(
            better(Some((PrimKind::UnsignedInt, 4)), (PrimKind::Int, 4)),
            (PrimKind::Int, 4)
        );
    }

    #[test]
    fn better_keeps_a_pointer_over_a_non_pointer() {
        assert_eq!(
            better(Some((PrimKind::Ptr, 8)), (PrimKind::Int, 8)),
            (PrimKind::Ptr, 8)
        );
    }

    #[test]
    fn access_map_drops_zero_width_and_keeps_aligned_whole_accesses() {
        let mut map: AccessMap<u64> = AccessMap::default();
        map.record(7, acc(0, 0, 0, PrimKind::Int));
        assert!(map.is_empty());
        map.record(7, acc(0, 0, 8, PrimKind::Ptr));
        map.record(7, acc(3, 0, 4, PrimKind::Int));
        let entry = map.get(&7).expect("object 7");
        assert_eq!(entry.accesses.len(), 1);
        assert_eq!(entry.max_end, 8);
    }

    #[test]
    fn widen_keeps_an_object_that_is_not_accessed_past_its_size() {
        let accesses = ObjectAccesses {
            accesses: set(&[acc(0, 0, 4, PrimKind::Int)]),
            max_end: 4,
        };
        let input = WidenInput {
            accesses: &accesses,
            placement: Placement::Global,
            special: false,
            room: Some(8),
            current: 4,
            pointer_size: 8,
        };
        assert_eq!(widen(&input, "obj"), None);
    }

    #[test]
    fn widen_leaves_special_frame_slots_alone() {
        let accesses = ObjectAccesses {
            accesses: set(&[acc(0, 0, 4, PrimKind::Int), acc(4, 0, 4, PrimKind::Int)]),
            max_end: 8,
        };
        let input = WidenInput {
            accesses: &accesses,
            placement: Placement::Frame { offset: -16 },
            special: true,
            room: Some(8),
            current: 4,
            pointer_size: 8,
        };
        assert_eq!(widen(&input, "obj"), None);
    }

    #[test]
    fn acceptance_rejects_a_misread_pair_of_integers() {
        // Two 4-byte ints making an 8-byte array of two: a misread pair.
        let pair = Shape::Array {
            element: Box::new(Shape::Primitive {
                kind: PrimKind::Int,
                size: 4,
            }),
            count: Some(2),
        };
        assert!(!accepted(Placement::Global, &pair, 0, 8, 8));
    }

    #[test]
    fn acceptance_rejects_an_array_of_pointers() {
        let ptrs = Shape::Array {
            element: Box::new(Shape::Primitive {
                kind: PrimKind::Ptr,
                size: 8,
            }),
            count: Some(4),
        };
        assert!(!accepted(Placement::Global, &ptrs, 0, 32, 8));
    }
}
