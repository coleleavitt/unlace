//! (unlace `partialaccess`) Print a partial access of a variable that no member
//! names as C instead of Ghidra's `name._<off>_<size>_`.
//!
//! `PrintC::pushPartialSymbol` (printc.cc:2106-2117) renders the bytes of a
//! variable that no field covers as an artificial member, `v1._4_2_` for the two
//! bytes at offset 4. That is not C: no compiler accepts it and a reader has to
//! know the convention. With the option on, an access of a width C has a scalar
//! for prints as the pointer access it is, the spelling unlace already uses for
//! the same bytes reached through a pointer:
//!
//! * `((T *)&v1)[k]` when the offset is a multiple of the width (`k` = offset /
//!   width), which is IDA's `WORDn`/`BYTEn` reading;
//! * `*(T *)&v1` at offset 0;
//! * `*(T *)((char *)&v1 + off)` for an unaligned offset;
//! * `*(T *)&buf[off]`, and `*(T *)buf` at offset 0, when the bytes are taken
//!   out of a byte array, whose subscripts already count bytes;
//! * `((char *)&v1)[off]` where the caller takes the address of a position
//!   inside the variable rather than reading bytes.
//!
//! `T` is the accessed value's own type when it is a scalar of exactly the
//! access width, else the unknown type of that width -- or a float of that width
//! when an unknown-typed access carries a float value (a float operation wrote
//! or reads it, or it copies one), since an integer `T` would make C convert
//! the value where the binary moves its bits. A 16-byte access on a 64-bit
//! target reads through `unsigned __int128`, the GCC and Clang 16-byte integer,
//! unless the value is a vector (`__m128`, `__m256i`), which reads through its
//! own type: an intrinsic taking `__m128` does not accept the integer.
//! The member path in front of the token is kept
//! (`((unsigned int *)&v1.flagfield)[1]`), every form is an lvalue so a partial
//! store prints the same way, and the offset is the byte offset into the
//! variable's storage, as it is for the token it replaces, so the reading is the
//! target's memory order on every architecture.
//!
//! C has no scalar of 3, 5, 6, 7 or 9 to 15 bytes. A plain store or copy of such
//! a width prints as `memset`/`memcpy` of exactly its bytes (the statement form
//! lives in the printer); a read of 3, 5, 6 or 7 bytes out of a scalar prints as
//! the `SUB<in><out>(v, k)` intrinsic the surrounding output already uses for a
//! truncation, with `k` the byte offset counted from the value's low end. Any
//! other read of such a width (bytes of an array or a struct) on a
//! little-endian space prints as `*(T *)memcpy(&(T){0}, &v, size)`, with
//! `(char *)&v + off` at a non-zero offset: the bytes copied into the low end
//! of a zeroed `T`, the smallest unsigned scalar that holds them (`unsigned
//! int`, `unsigned long long`, or `unsigned __int128` on a 64-bit target). A
//! float value, a volatile access, a big-endian space, a 9- to 15-byte read on
//! a 32-bit target and any other store keep Ghidra's token, which no compiler
//! accepts, rather than a spelling that would compile to another value.

use std::rc::Rc;

use unlace_base::types::{int4, int8};

use crate::architecture::Architecture;
use crate::context::{OpId, VarnodeId};
use crate::dtype::{Datatype, type_metatype};
use crate::funcdata::Funcdata;

/// Which pointer form an access takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// `((T *)&v)[k]`.
    Index(int8),
    /// `*(T *)&v`.
    Base,
    /// `*(T *)((char *)&v + off)`.
    Bytes(int8),
    /// `*(T *)&v[k]`, in a byte array.
    Element(int8),
    /// `*(T *)v`, the start of a byte array.
    Decay,
}

/// What an access reads through.
pub enum Pointee {
    /// `T *` for a type the factory holds.
    Typed(Rc<Datatype>),
    /// `unsigned __int128 *`, which the factory has no type for.
    Int128 { volatile: bool },
}

/// The planned rendering of one partial access.
pub enum Piece {
    /// A pointer access; `bytes` is `char *`, for [`Form::Bytes`].
    Pointer {
        form: Form,
        pointee: Pointee,
        bytes: Option<Rc<Datatype>>,
    },
    /// `SUB<in><out>(v, value_offset)`.
    Sub { name: String, value_offset: int8 },
    /// `*(T *)memcpy(&(T){0}, <bytes>, size)`: a read of a width C has no
    /// scalar for, zero-padded into the smallest unsigned `T` that holds it;
    /// `<bytes>` is `&v` at offset 0, `(char *)&v + offset` otherwise.
    Load {
        value: &'static str,
        offset: int8,
        size: int4,
    },
}

/// The unsigned C type a `size`-byte value of a width C has no scalar for is
/// zero-padded into (3, 5, 6, 7, and 9 to 15 bytes), or `None` when the width
/// is a scalar one or the target has no such type.
pub fn padded_value_type(size: int4, ptr_size: int4) -> Option<&'static str> {
    match size {
        3 => Some("unsigned int"),
        5..=7 => Some("unsigned long long"),
        9..=15 if ptr_size == 8 => Some("unsigned __int128"),
        _ => None,
    }
}

/// Is `size` the width of a C scalar the factory spells?
pub fn is_scalar_width(size: int4) -> bool {
    matches!(size, 1 | 2 | 4 | 8)
}

/// A scalar value type spelled at exactly `size` bytes: the only kind a
/// dereference can assign or compare as a whole (an array or an aggregate of
/// the access width would print `*(char (*)[16])&v = 0`).
#[doc(hidden)]
pub fn readable(ct: &Datatype, size: int4) -> bool {
    ct.get_size() == size
        && (matches!(size, 1 | 2 | 4 | 8) || ct.get_metatype() == type_metatype::TYPE_FLOAT)
        && matches!(
            ct.get_metatype(),
            type_metatype::TYPE_INT
                | type_metatype::TYPE_UINT
                | type_metatype::TYPE_BOOL
                | type_metatype::TYPE_FLOAT
                | type_metatype::TYPE_PTR
                | type_metatype::TYPE_UNKNOWN
        )
}

pub(crate) use crate::ptrfromuse::carries_float;

impl Piece {
    /// Plan the access of `size` bytes at `off` inside `container`, the type the
    /// walk took the artificial member out of; `vn` is the accessed Varnode and
    /// `op` the operation printing it; `position` is the address-of-a-position
    /// case. `None` keeps Ghidra's token.
    #[allow(clippy::too_many_arguments)]
    pub fn plan(
        fd: &Funcdata,
        arch: &Architecture,
        vn: VarnodeId,
        op: OpId,
        off: int8,
        size: int4,
        position: bool,
        container: Option<&Datatype>,
    ) -> Option<Piece> {
        let types = arch.types();
        let ptr_size = types.get_size_of_pointer();
        let char_t = types.get_type_char(1).ok()?;
        let char_ptr = types.get_type_pointer(ptr_size, char_t, 1).ok()?;
        if position {
            return Some(Piece::Pointer {
                form: Form::Index(off),
                pointee: Pointee::Typed(char_ptr),
                bytes: None,
            });
        }
        let own = fd
            .vbank()
            .get(vn)
            .map(|v| Rc::clone(v.get_type()))
            .filter(|t| {
                // (unlace `vectorvote`) A vector value (`__m128`) reads through its own
                // type: an intrinsic does not take `unsigned __int128`.
                (t.get_size() == size && crate::vectorvote::is_named_opaque(t))
                    || (readable(t, size)
                        && (t.get_metatype() != type_metatype::TYPE_UNKNOWN
                            || !carries_float(fd, vn, op)))
            });
        let volatile = fd
            .vbank()
            .get(vn)
            .is_some_and(|v| v.is_annotation() && v.is_volatile());
        let pointee = match own {
            Some(t) => Pointee::Typed(types.get_type_pointer(ptr_size, t, 1).ok()?),
            None if matches!(size, 4 | 8) && carries_float(fd, vn, op) => {
                let t = types.get_base(size, type_metatype::TYPE_FLOAT).ok()?;
                Pointee::Typed(types.get_type_pointer(ptr_size, t, 1).ok()?)
            }
            None if is_scalar_width(size) => {
                let t = types.get_base(size, type_metatype::TYPE_UNKNOWN).ok()?;
                Pointee::Typed(types.get_type_pointer(ptr_size, t, 1).ok()?)
            }
            None if size == 16 && ptr_size == 8 => Pointee::Int128 { volatile },
            None if volatile => return None,
            None => {
                return Self::sub(fd, vn, op, off, size, container)
                    .or_else(|| Self::load(fd, vn, op, off, size, ptr_size));
            }
        };
        let pointee = match pointee {
            Pointee::Typed(ptr) if volatile => {
                let target = types
                    .get_qualified_type(ptr.get_ptr_to()?, crate::typequal::VOLATILE)
                    .ok()?;
                Pointee::Typed(types.get_type_pointer(ptr_size, target, 1).ok()?)
            }
            other => other,
        };
        let bytes_array = container.is_some_and(|c| {
            c.get_metatype() == type_metatype::TYPE_ARRAY
                && c.get_array_base().is_some_and(|e| e.get_size() == 1)
        });
        let form = if bytes_array && off == 0 {
            Form::Decay
        } else if bytes_array {
            Form::Element(off)
        } else if off == 0 {
            Form::Base
        } else if off % size as int8 == 0 {
            Form::Index(off / size as int8)
        } else {
            Form::Bytes(off)
        };
        let bytes = matches!(form, Form::Bytes(_)).then_some(char_ptr);
        Some(Piece::Pointer {
            form,
            pointee,
            bytes,
        })
    }

    /// A 3-, 5-, 6- or 7-byte read out of a scalar as the `SUB` intrinsic, its
    /// offset counted from the value's low end: the memory offset on a
    /// little-endian space, the bytes after the access on a big-endian one.
    fn sub(
        fd: &Funcdata,
        vn: VarnodeId,
        op: OpId,
        off: int8,
        size: int4,
        container: Option<&Datatype>,
    ) -> Option<Piece> {
        let v = fd.vbank().get(vn)?;
        let c = container?;
        let scalar = matches!(
            c.get_metatype(),
            type_metatype::TYPE_INT
                | type_metatype::TYPE_UINT
                | type_metatype::TYPE_UNKNOWN
                | type_metatype::TYPE_PTR
        );
        if v.get_def() == Some(op) || !matches!(size, 3 | 5 | 6 | 7) || !scalar || c.get_size() > 8
        {
            return None;
        }
        let big = v.get_addr().get_space().is_some_and(|s| s.is_big_endian());
        let value_offset = if big {
            c.get_size() as int8 - off - size as int8
        } else {
            off
        };
        (value_offset >= 0).then(|| Piece::Sub {
            name: format!("SUB{}{}", c.get_size(), size),
            value_offset,
        })
    }

    /// A read of 3, 5, 6, 7 or 9 to 15 bytes the `SUB` intrinsic cannot name
    /// (bytes of an array or a struct), copied into a zeroed scalar. Only on a
    /// little-endian space, where the copied bytes are the value's low end; a
    /// write keeps the token (the statement form lives in the printer).
    fn load(
        fd: &Funcdata,
        vn: VarnodeId,
        op: OpId,
        off: int8,
        size: int4,
        ptr_size: int4,
    ) -> Option<Piece> {
        let v = fd.vbank().get(vn)?;
        let big = v.get_addr().get_space().is_none_or(|s| s.is_big_endian());
        let float =
            v.get_type().get_metatype() == type_metatype::TYPE_FLOAT || carries_float(fd, vn, op);
        if v.get_def() == Some(op) || big || float || off < 0 {
            return None;
        }
        Some(Piece::Load {
            value: padded_value_type(size, ptr_size)?,
            offset: off,
            size,
        })
    }
}
