//! Equal-width aggregate CAST operations transfer object representations.
use crate::context::{OpId, VarnodeId};
use crate::dtype::{Datatype, DatatypeKind, type_metatype};
use crate::funcdata::Funcdata;
use crate::funcdata_facing::FuncdataFacingExt;
use std::rc::Rc;
use unlace_num::opcodes::OpCode;

#[doc(hidden)]
pub struct Transfer {
    pub input: VarnodeId,
    pub source: Rc<Datatype>,
    pub target: Rc<Datatype>,
}

#[doc(hidden)]
pub fn storage_transfer(fd: &Funcdata, op: OpId) -> Option<Transfer> {
    let operation = fd.obank().get(op)?;
    if operation.code() != OpCode::CPUI_CAST {
        return None;
    }
    let input = operation.get_in(0)?;
    let output = operation.get_out()?;
    let size = fd.vbank().get(input)?.get_size();
    if size <= 0 || fd.vbank().get(output)?.get_size() != size {
        return None;
    }
    let aggregate = |ty: &Datatype| {
        matches!(
            ty.get_metatype(),
            type_metatype::TYPE_STRUCT | type_metatype::TYPE_UNION
        )
    };
    if !aggregate(&fd.vn_type_read_facing(input, op)) && !aggregate(&fd.vn_type_def_facing(output))
    {
        return None;
    }
    let target = fd
        .vbank()
        .get(output)
        .filter(|value| !value.is_implied())
        .and_then(|_| {
            crate::stackviews::access_type(fd, output, op, -1)
                .or_else(|| crate::bitcast::declared_member_type(fd, output))
        })
        .unwrap_or_else(|| fd.vn_type_def_facing(output));
    let source = crate::stackviews::access_type(fd, input, op, operation.get_slot(input))
        .or_else(|| crate::bitcast::declared_member_type(fd, input))
        .unwrap_or_else(|| fd.vn_type_read_facing(input, op));
    if fd.vbank().get(input)?.is_constant()
        && matches!(
            source.get_metatype(),
            type_metatype::TYPE_STRUCT | type_metatype::TYPE_UNION
        )
    {
        return None;
    }
    let supported = |ty: &Datatype| {
        let scalar = matches!(
            ty.get_metatype(),
            type_metatype::TYPE_INT
                | type_metatype::TYPE_UINT
                | type_metatype::TYPE_FLOAT
                | type_metatype::TYPE_UNKNOWN
        );
        ty.get_size() == size
            && (raw_bits(ty)
                || !ty.is_incomplete() && padding_free(ty, 0) && (aggregate(ty) || scalar))
    };
    if !(aggregate(&source) || aggregate(&target)) || !supported(&source) || !supported(&target) {
        return None;
    }
    Some(Transfer {
        input,
        source,
        target,
    })
}

/// Is `ty` sixteen raw bytes, an array of `undefined1`: the factory's type for a
/// 16-byte integer form (`ZEXT816(0)`), whose value is an `unsigned __int128`.
#[doc(hidden)]
pub fn raw_bits(ty: &Datatype) -> bool {
    ty.get_size() == 16
        && matches!(&ty.kind, DatatypeKind::Array { arrayof, .. }
            if arrayof.get_size() == 1 && arrayof.get_metatype() == type_metatype::TYPE_UNKNOWN)
}

/// Value initialization must not discard padding subsequently read as bits.
fn padding_free(ty: &Datatype, depth: usize) -> bool {
    if depth > 32 || ty.is_incomplete() || ty.get_size() <= 0 {
        return false;
    }
    match &ty.kind {
        DatatypeKind::Struct { field, bitfield } => {
            if !bitfield.is_empty() {
                return false;
            }
            let mut end = 0;
            for item in field {
                if item.offset != end || !padding_free(&item.field_type, depth + 1) {
                    return false;
                }
                let Some(next) = end.checked_add(item.field_type.get_size()) else {
                    return false;
                };
                end = next;
            }
            end == ty.get_size()
        }
        DatatypeKind::Union { field } => {
            !field.is_empty()
                && field.iter().all(|item| {
                    item.offset == 0
                        && item.field_type.get_size() == ty.get_size()
                        && padding_free(&item.field_type, depth + 1)
                })
        }
        DatatypeKind::Base | DatatypeKind::Unknown => {
            matches!(
                ty.get_metatype(),
                type_metatype::TYPE_INT | type_metatype::TYPE_UINT | type_metatype::TYPE_UNKNOWN
            ) && matches!(ty.get_size(), 1 | 2 | 4 | 8)
                || ty.get_metatype() == type_metatype::TYPE_FLOAT && matches!(ty.get_size(), 4 | 8)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
