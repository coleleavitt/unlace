//! (unlace `sysv_eightbyte`) The System V AMD64 eightbyte classifier.
//!
//! A struct or union passed or returned by value is split into 8-byte eightbytes, and each
//! one is classed INTEGER, SSE, X87, X87UP, COMPLEX_X87, SSEUP, NO_CLASS or MEMORY. The class
//! decides which registers carry the eightbyte, or whether the whole aggregate goes on the
//! stack. The classifier is pure: it takes a field list and returns the classes,
//! and reads no binary, type or option. The `sysveightbyte` option wires it into the SysV x86-64 model, which places struct and union trials by these classes (see [`assign`]).
//!
//! Spec: System V Application Binary Interface, AMD64 Architecture Processor Supplement,
//! section 3.2.3 (the classification and its post-merger steps (a) to (d)). The rules the
//! classifier applies are the psABI ones, including the aggregate-level MEMORY rules for
//! unaligned fields and for an aggregate over two eightbytes that is not all SSE/SSEUP.

use std::rc::Rc;

use unlace_base::error::UnlaceResult;
use unlace_base::space::{AddrSpaceManager, spacetype};
use unlace_num::pcoderaw::VarnodeData;

use crate::dtype::{Datatype, TypeFactory, type_class, type_metatype};
use crate::fspec::{AssignActionResponse, ParamListStandard, ParameterPieces, ProtoModel};

/// Deepest array nesting the classifier follows; deeper input is passed in memory.
const MAX_NESTING: u32 = 32;

/// Class assigned to each 8-byte chunk during ABI classification.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EightbyteClass {
    /// Integer or pointer values: RDI, RSI, RDX, RCX, R8, R9 or the stack.
    Integer,
    /// SSE float values: XMM0 to XMM7 or the stack.
    Sse,
    /// Upper half of a 128-bit SSE vector.
    SseUp,
    /// x87 80-bit float (`long double`), low eightbyte.
    X87,
    /// Upper eightbyte of an x87 `long double`.
    X87Up,
    /// Complex x87 `long double`.
    ComplexX87,
    /// No data in this eightbyte (padding or a gap).
    NoClass,
    /// Passed on the stack.
    Memory,
}

impl EightbyteClass {
    /// The merge rule for two classes that share an eightbyte (psABI 3.2.3, step 4).
    pub fn merge(self, other: Self) -> Self {
        if self == other {
            return self;
        }
        if self == Self::NoClass {
            return other;
        }
        if other == Self::NoClass {
            return self;
        }
        if self == Self::Memory || other == Self::Memory {
            return Self::Memory;
        }
        if self == Self::Integer || other == Self::Integer {
            return Self::Integer;
        }
        let x87 = |c: Self| matches!(c, Self::X87 | Self::X87Up | Self::ComplexX87);
        if x87(self) || x87(other) {
            return Self::Memory;
        }
        Self::Sse
    }
}

/// A primitive field in an aggregate, used as classification input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// Integer or pointer of the given size in bytes (1, 2, 4, 8 or 16 for a scalar).
    Int(u32),
    /// 32-bit IEEE float.
    Float,
    /// 64-bit IEEE double.
    Double,
    /// 80-bit x87 `long double`, stored in 16 bytes.
    LongDouble,
    /// Complex `long double`, stored in 32 bytes.
    ComplexLongDouble,
    /// A 16-, 32- or 64-byte vector (`__m128`, `__m256`, `__m512`): SSE then SSEUP.
    Vector(u32),
    /// Array element type repeated `count` times.
    Array { element: Box<FieldKind>, count: u32 },
}

impl FieldKind {
    /// Storage size in bytes, saturating on overflow.
    pub fn size_in_bytes(&self) -> u64 {
        match self {
            Self::Int(s) => u64::from(*s),
            Self::Float => 4,
            Self::Double => 8,
            Self::LongDouble => 16,
            Self::ComplexLongDouble => 32,
            Self::Vector(bytes) => u64::from(*bytes),
            Self::Array { element, count } => {
                element.size_in_bytes().saturating_mul(u64::from(*count))
            }
        }
    }

    /// Natural alignment in bytes. A scalar whose size is not a power of two has alignment 1.
    pub fn align_in_bytes(&self) -> u64 {
        match self {
            Self::Int(s) if s.is_power_of_two() => u64::from(*s),
            Self::Int(_) => 1,
            Self::Float => 4,
            Self::Double => 8,
            Self::LongDouble | Self::ComplexLongDouble => 16,
            Self::Vector(bytes) => u64::from(*bytes),
            Self::Array { element, .. } => element.align_in_bytes(),
        }
    }
}

/// Number of eightbytes an aggregate of `total_size` bytes occupies (at least one).
fn eightbyte_count(total_size: u64) -> usize {
    usize::try_from(total_size.div_ceil(8).max(1)).unwrap_or(usize::MAX)
}

/// Classify an aggregate by walking its fields and assigning eightbytes.
///
/// `fields` is the list of `(offset_in_bytes, kind)`. An aggregate over 64 bytes, a field
/// that is not aligned to its natural alignment, a field that runs past `total_size` or
/// nests deeper than `MAX_NESTING` makes the whole aggregate MEMORY. The result has one
/// class per eightbyte.
pub fn classify_aggregate(fields: &[(u64, FieldKind)], total_size: u64) -> Vec<EightbyteClass> {
    let count = eightbyte_count(total_size);
    if total_size > 64 {
        return vec![EightbyteClass::Memory; count];
    }
    let mut classes = vec![EightbyteClass::NoClass; count];
    for (offset, kind) in fields {
        if classify_field_into(&mut classes, *offset, kind, 0).is_none() {
            return vec![EightbyteClass::Memory; count];
        }
    }

    // (a) One MEMORY eightbyte puts the whole aggregate in memory.
    if classes.contains(&EightbyteClass::Memory) {
        return vec![EightbyteClass::Memory; count];
    }
    // (b) An X87UP that is not preceded by an X87 puts the whole aggregate in memory.
    for i in 1..classes.len() {
        if classes[i] == EightbyteClass::X87Up && classes[i - 1] != EightbyteClass::X87 {
            return vec![EightbyteClass::Memory; count];
        }
    }
    // (c) Over two eightbytes, the first must be SSE and every later one SSEUP.
    if total_size > 16
        && (classes[0] != EightbyteClass::Sse
            || classes[1..].iter().any(|c| *c != EightbyteClass::SseUp))
    {
        return vec![EightbyteClass::Memory; count];
    }
    // (d) An SSEUP that does not follow an SSE or SSEUP becomes SSE.
    for i in 1..classes.len() {
        if classes[i] == EightbyteClass::SseUp
            && classes[i - 1] != EightbyteClass::Sse
            && classes[i - 1] != EightbyteClass::SseUp
        {
            classes[i] = EightbyteClass::Sse;
        }
    }

    classes
}

/// Merge `kind` into the eightbytes it covers. `None` means the field is malformed
/// (unaligned, past the end, or nested too deep) and the caller passes the aggregate in memory.
fn classify_field_into(
    classes: &mut [EightbyteClass],
    offset: u64,
    kind: &FieldKind,
    depth: u32,
) -> Option<()> {
    if depth > MAX_NESTING {
        return None;
    }
    let size = kind.size_in_bytes();
    let align = kind.align_in_bytes();
    if align != 0 && !offset.is_multiple_of(align) {
        return None;
    }
    let end = offset.checked_add(size)?;
    if end > (classes.len() as u64).saturating_mul(8) {
        return None;
    }
    let first = usize::try_from(offset / 8).ok()?;
    let last = usize::try_from(end.div_ceil(8)).ok()?;

    match kind {
        FieldKind::Int(_) => merge_range(classes, first, last, EightbyteClass::Integer),
        FieldKind::Float | FieldKind::Double => {
            merge_range(classes, first, last, EightbyteClass::Sse)
        }
        FieldKind::Vector(_) => {
            for chunk in first..last {
                let class = if chunk == first {
                    EightbyteClass::Sse
                } else {
                    EightbyteClass::SseUp
                };
                merge_range(classes, chunk, chunk + 1, class);
            }
        }
        FieldKind::LongDouble => {
            merge_range(classes, first, first + 1, EightbyteClass::X87);
            merge_range(classes, first + 1, first + 2, EightbyteClass::X87Up);
        }
        FieldKind::ComplexLongDouble => {
            merge_range(classes, first, last, EightbyteClass::ComplexX87)
        }
        FieldKind::Array { element, count } => {
            let elem_size = element.size_in_bytes();
            if elem_size == 0 {
                return Some(());
            }
            for i in 0..u64::from(*count) {
                classify_field_into(classes, offset + i * elem_size, element, depth + 1)?;
            }
        }
    }
    Some(())
}

/// Merge `class` into the chunks `first..last`; a chunk past the end is ignored.
fn merge_range(classes: &mut [EightbyteClass], first: usize, last: usize, class: EightbyteClass) {
    for chunk in first..last {
        if let Some(slot) = classes.get_mut(chunk) {
            *slot = slot.merge(class);
        }
    }
}

#[cfg(test)]
mod tests;

/// Most leaf fields an aggregate may flatten to; a larger one is left to the model's rules.
const MAX_LEAVES: usize = 64;

/// Flatten an aggregate into `(offset, kind)` leaves. `None` means a member this hook does not
/// classify (a leaf of unknown metatype, a nesting or leaf count past the limits), which leaves
/// the whole aggregate to the model's own rules.
fn flatten(dt: &Datatype, base: u64, out: &mut Vec<(u64, FieldKind)>, depth: u32) -> Option<()> {
    if depth > MAX_NESTING || out.len() > MAX_LEAVES {
        return None;
    }
    let size = u32::try_from(dt.get_size()).ok()?;
    match dt.get_metatype() {
        type_metatype::TYPE_STRUCT | type_metatype::TYPE_UNION => {
            for i in 0..dt.num_depend() {
                let field = dt.get_field(i)?;
                let offset = u64::try_from(field.offset).ok()?;
                flatten(&field.field_type, base.checked_add(offset)?, out, depth + 1)?;
            }
            Some(())
        }
        type_metatype::TYPE_ARRAY => {
            let element = dt.get_array_base()?;
            let count = u64::try_from(dt.num_elements()?).ok()?;
            let stride = u64::from(u32::try_from(element.get_size()).ok()?);
            for n in 0..count {
                flatten(
                    &element,
                    base.checked_add(n.checked_mul(stride)?)?,
                    out,
                    depth + 1,
                )?;
            }
            Some(())
        }
        type_metatype::TYPE_FLOAT => {
            let kind = match size {
                4 => FieldKind::Float,
                8 => FieldKind::Double,
                10 | 16 => FieldKind::LongDouble,
                _ => return None,
            };
            out.push((base, kind));
            Some(())
        }
        type_metatype::TYPE_INT
        | type_metatype::TYPE_UINT
        | type_metatype::TYPE_BOOL
        | type_metatype::TYPE_ENUM_INT
        | type_metatype::TYPE_ENUM_UINT
        | type_metatype::TYPE_PTR => {
            out.push((base, FieldKind::Int(size)));
            Some(())
        }
        _ => None,
    }
}

/// The eightbyte classes of a struct or union of 1 to 16 bytes. `None` for any other size or a
/// shape `flatten` does not handle: those keep the model's placement.
fn eightbyte_classes(dt: &Datatype) -> Option<Vec<EightbyteClass>> {
    let size = u64::try_from(dt.get_size()).ok()?;
    if size == 0 || size > 16 {
        return None;
    }
    let mut fields = Vec::new();
    flatten(dt, 0, &mut fields, 0)?;
    Some(classify_aggregate(&fields, size))
}

/// The `sysveightbyte` model: the SysV default model with its input and output lists marked, so
/// struct and union trials take the class-based placement in [`assign`].
pub fn model(model: &Rc<ProtoModel>, _manager: &AddrSpaceManager) -> Rc<ProtoModel> {
    if model.is_merged() || model.input().is_sysv_eightbyte() {
        return model.clone();
    }
    let mut result = (**model).clone();
    result.input_mut().mark_sysv_eightbyte();
    result.output_mut().mark_sysv_eightbyte();
    Rc::new(result)
}

/// One struct or union trial placed by its eightbyte classes: each eightbyte takes the next free
/// register of its class (INTEGER in the general registers, SSE in the vector registers) and the
/// pieces join into one storage address. `None` leaves the placement to the model's own rules:
/// a shape this hook does not classify, a MEMORY class, or registers that ran out (the default
/// rules then place the aggregate on the stack). `status` is updated only on success.
pub fn assign(
    list: &ParamListStandard,
    dt: &Rc<Datatype>,
    typefactory: &dyn TypeFactory,
    status: &mut [i32],
    res: &mut ParameterPieces,
    manager: &AddrSpaceManager,
) -> UnlaceResult<Option<AssignActionResponse>> {
    let Some(classes) = eightbyte_classes(dt) else {
        return Ok(None);
    };
    let size = dt.get_size() as u64;
    let int_piece = typefactory.get_base(8, type_metatype::TYPE_INT)?;
    let sse_piece = typefactory.get_base(8, type_metatype::TYPE_FLOAT)?;
    let mut pending = status.to_vec();
    let mut pieces: Vec<VarnodeData> = Vec::new();
    for (index, class) in classes.iter().enumerate() {
        let (resource, tp) = match class {
            EightbyteClass::Integer => (type_class::TYPECLASS_GENERAL, &int_piece),
            EightbyteClass::Sse => (type_class::TYPECLASS_FLOAT, &sse_piece),
            EightbyteClass::NoClass => continue,
            _ => return Ok(None),
        };
        let mut piece = ParameterPieces::default();
        if list.assign_address_fallback(resource, tp, true, &mut pending, &mut piece, manager)?
            != AssignActionResponse::success
        {
            return Ok(None);
        }
        let Some(space) = piece.addr.get_space() else {
            return Ok(None);
        };
        if space.get_type() == spacetype::IPTR_SPACEBASE {
            // The class ran out of registers and the fallback took a stack slot.
            return Ok(None);
        }
        let start = (index as u64) * 8;
        pieces.push(VarnodeData {
            space: Some(Rc::clone(space)),
            offset: piece.addr.get_offset(),
            size: (size - start).min(8) as u32,
        });
    }
    if pieces.is_empty() {
        return Ok(None);
    }
    // The pieces are in least-significant-first order (little-endian x86-64), which the
    // `false` flag reverses into the most-to-least order the join expects.
    res.assign_address_from_pieces(&mut pieces, false, manager)?;
    res.flags = 0;
    res.type_ = Some(Rc::clone(dt));
    status.copy_from_slice(&pending);
    Ok(Some(AssignActionResponse::success))
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.sysveightbyte_model = Some(model);
    hooks.sysveightbyte_assign = Some(assign);
}
