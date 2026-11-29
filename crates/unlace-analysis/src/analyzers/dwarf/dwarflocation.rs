//! Location expressions: fixed frame and member offsets, and a general
//! classification of one whole expression into the forms a local can take.
//! The classifier is groundwork for issue #1304; nothing consumes it yet, so
//! dead-code lints are allowed for the module.

#![allow(dead_code)]

use gimli::{EndianSlice, LittleEndian, Reader};

pub(super) fn member_offset(bytes: &[u8]) -> Option<i64> {
    let mut expression = EndianSlice::new(bytes, LittleEndian);
    if expression.read_u8().ok()? != gimli::DW_OP_plus_uconst.0 {
        return None;
    }
    let offset = i64::try_from(expression.read_uleb128().ok()?).ok()?;
    expression.is_empty().then_some(offset)
}

pub(super) fn frame_offset(bytes: &[u8]) -> Option<i64> {
    let mut expression = EndianSlice::new(bytes, LittleEndian);
    if expression.read_u8().ok()? != gimli::DW_OP_fbreg.0 {
        return None;
    }
    let mut offset = expression.read_sleb128().ok()?;
    while !expression.is_empty() {
        if expression.read_u8().ok()? != gimli::DW_OP_plus_uconst.0 {
            return None;
        }
        let displacement = expression.read_uleb128().ok()?;
        offset = i64::try_from(i128::from(offset) + i128::from(displacement)).ok()?;
    }
    Some(offset)
}

/// What a whole DWARF location expression describes. Displacements by
/// `DW_OP_plus_uconst` are folded into the preceding base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    /// `DW_OP_fbreg`: memory at the frame base plus an offset.
    Frame(i64),
    /// `DW_OP_bregN` / `DW_OP_bregx`: memory at a register plus an offset.
    Breg { reg: u16, offset: i64 },
    /// `DW_OP_call_frame_cfa`: memory at the CFA plus an offset.
    Cfa(i64),
    /// `DW_OP_regN` / `DW_OP_regx`: the value is held in a register.
    Register(u16),
    /// A computed value (`DW_OP_stack_value`); the object has no storage.
    StackValue,
    /// `DW_OP_implicit_value`: the value's bytes are stated inline.
    ImplicitValue(Vec<u8>),
    /// `DW_OP_entry_value` (or GNU 0xf3) with its subexpression, optionally
    /// followed by `DW_OP_stack_value`.
    EntryValue(Vec<u8>),
    /// `DW_OP_implicit_pointer` (or GNU 0xf2): a pointer to another DIE's value.
    ImplicitPointer { die: u64, offset: i64 },
    /// `DW_OP_piece` / `DW_OP_bit_piece`: each piece's location (`None` when the
    /// piece is empty, i.e. optimized out) and its size in bits.
    Pieces(Vec<(Option<Location>, u64)>),
}

fn encoding(offset_size: u8) -> gimli::Encoding {
    gimli::Encoding {
        address_size: 8,
        format: if offset_size == 8 {
            gimli::Format::Dwarf64
        } else {
            gimli::Format::Dwarf32
        },
        version: 5,
    }
}

fn displaced(base: i64, value: u64) -> Option<i64> {
    i64::try_from(i128::from(base) + i128::from(value)).ok()
}

/// Classifies `bytes` as one of the [`Location`] forms, or `None` when the
/// expression is malformed or computes an address some other way.
pub fn classify(bytes: &[u8], offset_size: u8) -> Option<Location> {
    use gimli::Operation as Op;
    let encoding = encoding(offset_size);
    let mut expression = EndianSlice::new(bytes, LittleEndian);
    let mut pieces = Vec::new();
    let mut current: Option<Location> = None;
    let mut saw_piece = false;
    // Set while an arbitrary DWARF stack computation is in progress; only a
    // trailing `DW_OP_stack_value` turns it into a describable location.
    let mut computed = false;
    while !expression.is_empty() {
        let op = Op::parse(&mut expression, encoding).ok()?;
        if computed {
            match op {
                Op::StackValue => {
                    computed = false;
                    current = Some(Location::StackValue);
                }
                Op::Piece { .. } => return None,
                _ => {}
            }
            continue;
        }
        current = match (op, current) {
            (Op::Nop, cur) => cur,
            (Op::Piece { size_in_bits, .. }, cur) => {
                pieces.push((cur, size_in_bits));
                saw_piece = true;
                None
            }
            (Op::StackValue, Some(Location::EntryValue(e))) => Some(Location::EntryValue(e)),
            (_, Some(Location::EntryValue(_))) => {
                computed = true;
                None
            }
            (_, Some(Location::Register(_)))
            | (_, Some(Location::StackValue))
            | (_, Some(Location::ImplicitValue(_)))
            | (_, Some(Location::ImplicitPointer { .. })) => return None,
            (Op::FrameOffset { offset }, None) => Some(Location::Frame(offset)),
            (
                Op::RegisterOffset {
                    register,
                    offset,
                    base_type,
                },
                None,
            ) if base_type.0 == 0 => Some(Location::Breg {
                reg: register.0,
                offset,
            }),
            (Op::CallFrameCFA, None) => Some(Location::Cfa(0)),
            (Op::Register { register }, None) => Some(Location::Register(register.0)),
            (Op::ImplicitValue { data }, None) => Some(Location::ImplicitValue(data.to_vec())),
            (Op::EntryValue { expression }, None) => {
                Some(Location::EntryValue(expression.to_vec()))
            }
            (Op::ImplicitPointer { value, byte_offset }, None) => Some(Location::ImplicitPointer {
                die: u64::try_from(value.0).ok()?,
                offset: byte_offset,
            }),
            (Op::StackValue, Some(_)) => Some(Location::StackValue),
            (Op::PlusConstant { value }, Some(Location::Frame(o))) => {
                Some(Location::Frame(displaced(o, value)?))
            }
            (Op::PlusConstant { value }, Some(Location::Cfa(o))) => {
                Some(Location::Cfa(displaced(o, value)?))
            }
            (Op::PlusConstant { value }, Some(Location::Breg { reg, offset })) => {
                Some(Location::Breg {
                    reg,
                    offset: displaced(offset, value)?,
                })
            }
            _ => {
                computed = true;
                None
            }
        };
    }
    if computed {
        return None;
    }
    if saw_piece {
        current.is_none().then_some(Location::Pieces(pieces))
    } else {
        current
    }
}

/// The register a value is held in, for `DW_OP_bregN 0; DW_OP_stack_value`: the value
/// is that register's own content. `None` for any other form, a non-zero displacement, or
/// trailing operators.
pub fn register_value(bytes: &[u8], offset_size: u8) -> Option<u16> {
    use gimli::Operation as Op;
    let encoding = encoding(offset_size);
    let mut expression = EndianSlice::new(bytes, LittleEndian);
    let Op::RegisterOffset {
        register,
        offset: 0,
        base_type,
    } = Op::parse(&mut expression, encoding).ok()?
    else {
        return None;
    };
    if base_type.0 != 0 {
        return None;
    }
    if !matches!(Op::parse(&mut expression, encoding).ok()?, Op::StackValue) {
        return None;
    }
    expression.is_empty().then_some(register.0)
}

/// The stack offset of a memory `location`, given the frame base's stack
/// offset (`base`), the register the frame base is held in (`base_reg`) and
/// the CFA's stack offset (`cfa`). Register-relative locations qualify only
/// when the register is the frame-base register.
pub fn stack_offset(
    location: &Location,
    base: Option<i64>,
    base_reg: Option<u16>,
    cfa: i64,
) -> Option<i64> {
    match *location {
        Location::Frame(o) => base?.checked_add(o),
        Location::Breg { reg, offset } if base_reg == Some(reg) => base?.checked_add(offset),
        Location::Cfa(o) => cfa.checked_add(o),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
