//! (unlace) A declaration that repeats a type the factory already holds.
//!
//! C allows a typedef to be repeated for the same type (C11 6.7p3) and a tag to
//! be defined again with the same members (C23 6.7.2.3p1). An IDA database's
//! local types repeat the platform library's (`struct stat`, `socklen_t`), so
//! the grammar takes a repeated definition that lays out as the existing type
//! does as a no-op, and [`difference`] names what differs otherwise.
//!
//! Two types lay out the same when, after typedefs and qualifiers, they are the
//! same kind (an enum counts as its integer, an undefined scalar as any scalar
//! of its size) and size, records have their members at the same offsets with
//! the same bitfield ranges and member types that lay out the same, arrays have
//! the same count of such elements, and pointers point at such types. Member
//! names are not compared: the existing type keeps its own. Two incomplete
//! records, or an incomplete and a complete one, are the same only by tag.

use std::collections::BTreeSet;

use unlace_decomp::dtype::{Datatype, DatatypeKind, TypeBitField, TypeField, type_metatype};

/// `None` when `new` lays out as `existing` does, else the first difference,
/// as `<where>: <new> here, <existing> in the existing type`.
pub(super) fn difference(existing: &Datatype, new: &Datatype) -> Option<String> {
    Compare::default().types(existing, new)
}

/// [`difference`] for a record body built in a scratch record, whose name is
/// not the one the declaration gave.
pub(super) fn body_difference(existing: &Datatype, built: &Datatype) -> Option<String> {
    Compare {
        scratch: Some(built as *const Datatype as usize),
        ..Compare::default()
    }
    .types(existing, built)
}

/// Deepest nesting followed; a comparison that reaches it calls the types equal.
const MAX_DEPTH: usize = 64;

#[derive(Default)]
struct Compare {
    /// Pairs already under comparison: a pointer cycle that comes back to one
    /// assumes it equal, as the comparison in progress decides it.
    open: BTreeSet<(usize, usize)>,
    depth: usize,
    /// The scratch record a body was built in, spelled without its name.
    scratch: Option<usize>,
}

impl Compare {
    fn types(&mut self, old: &Datatype, new: &Datatype) -> Option<String> {
        let (old, new) = (strip(old), strip(new));
        if std::ptr::eq(old, new) || self.depth >= MAX_DEPTH {
            return None;
        }
        let key = (
            old as *const Datatype as usize,
            new as *const Datatype as usize,
        );
        if !self.open.insert(key) {
            return None;
        }
        self.depth += 1;
        let found = self.shapes(old, new);
        self.depth -= 1;
        self.open.remove(&key);
        found
    }

    fn shapes(&mut self, old: &Datatype, new: &Datatype) -> Option<String> {
        let top = self.depth == 1;
        let scratch = self.scratch;
        let show = |t: &Datatype| {
            if !(top && is_record(t)) {
                return spell(t);
            }
            let mut shown = kind_word(t).to_string();
            if scratch != Some(t as *const Datatype as usize) && !t.get_name().is_empty() {
                shown = format!("{shown} {}", t.get_display_name());
            }
            if t.get_size() > 0 {
                shown = format!("{shown} of {} bytes", t.get_size());
            }
            if t.is_incomplete() {
                shown.push_str(" (incomplete, members unknown)");
            }
            shown
        };
        if is_record(old) && is_record(new) && (old.is_incomplete() || new.is_incomplete()) {
            return (old.get_name() != new.get_name())
                .then(|| differs("type", &show(new), &show(old)));
        }
        if !same_class(old, new) {
            return Some(differs("type", &show(new), &show(old)));
        }
        if old.get_size() != new.get_size() {
            let what = if is_record(new) { "size" } else { "type" };
            let (n, o) = if is_record(new) {
                (new.get_size().to_string(), old.get_size().to_string())
            } else {
                (show(new), show(old))
            };
            return Some(differs(what, &n, &o));
        }
        match (&old.kind, &new.kind) {
            (
                DatatypeKind::Struct {
                    field: of,
                    bitfield: ob,
                },
                DatatypeKind::Struct {
                    field: nf,
                    bitfield: nb,
                },
            ) => self.fields(of, nf).or_else(|| self.bitfields(ob, nb)),
            (DatatypeKind::Union { field: of }, DatatypeKind::Union { field: nf }) => {
                self.fields(of, nf)
            }
            (
                DatatypeKind::Array {
                    arrayof: oe,
                    arraysize: on,
                },
                DatatypeKind::Array {
                    arrayof: ne,
                    arraysize: nn,
                },
            ) => {
                if on != nn {
                    return Some(differs("elements", &nn.to_string(), &on.to_string()));
                }
                self.types(oe, ne).map(|d| format!("element {d}"))
            }
            (DatatypeKind::Pointer { .. }, DatatypeKind::Pointer { .. }) => {
                let (op, np) = (old.get_ptr_to()?, new.get_ptr_to()?);
                self.types(&op, &np).map(|d| format!("pointed-to {d}"))
            }
            _ => None,
        }
    }

    fn fields(&mut self, old: &[TypeField], new: &[TypeField]) -> Option<String> {
        if old.len() != new.len() {
            return Some(differs(
                "members",
                &new.len().to_string(),
                &old.len().to_string(),
            ));
        }
        for (i, (o, n)) in old.iter().zip(new).enumerate() {
            let member = member(i, &n.name);
            if o.offset != n.offset {
                return Some(differs(
                    &format!("{member} offset"),
                    &n.offset.to_string(),
                    &o.offset.to_string(),
                ));
            }
            if let Some(d) = self.types(&o.field_type, &n.field_type) {
                return Some(format!("{member} {d}"));
            }
        }
        None
    }

    fn bitfields(&mut self, old: &[TypeBitField], new: &[TypeBitField]) -> Option<String> {
        if old.len() != new.len() {
            return Some(differs(
                "bitfields",
                &new.len().to_string(),
                &old.len().to_string(),
            ));
        }
        let range = |b: &TypeBitField| {
            format!(
                "bits {}..{} of {} byte(s) at offset {}",
                b.least_sig_bit,
                b.least_sig_bit + b.num_bits,
                b.byte_size,
                b.byte_offset
            )
        };
        for (i, (o, n)) in old.iter().zip(new).enumerate() {
            let bitfield = format!("bitfield {i} ({})", n.name);
            if range(o) != range(n) {
                return Some(differs(&bitfield, &range(n), &range(o)));
            }
            if let Some(d) = self.types(&o.field_type, &n.field_type) {
                return Some(format!("{bitfield} {d}"));
            }
        }
        None
    }
}

fn differs(what: &str, new: &str, old: &str) -> String {
    format!("{what}: {new} here, {old} in the existing type")
}

fn member(index: usize, name: &str) -> String {
    if name.is_empty() {
        format!("member {index}")
    } else {
        format!("member {index} ({name})")
    }
}

/// The type under its typedefs and qualifiers.
fn strip(mut t: &Datatype) -> &Datatype {
    for _ in 0..MAX_DEPTH {
        match t.qualified_base.as_ref().or_else(|| t.get_typedef()) {
            Some(base) => t = base,
            None => break,
        }
    }
    t
}

fn is_record(t: &Datatype) -> bool {
    matches!(
        t.get_metatype(),
        type_metatype::TYPE_STRUCT | type_metatype::TYPE_UNION
    )
}

/// The kind of a type, an enum counting as its integer.
fn class(t: &Datatype) -> type_metatype {
    match t.get_metatype() {
        type_metatype::TYPE_ENUM_INT => type_metatype::TYPE_INT,
        type_metatype::TYPE_ENUM_UINT => type_metatype::TYPE_UINT,
        m => m,
    }
}

/// Do two types share a kind: the same one, or an undefined scalar and a scalar.
fn same_class(old: &Datatype, new: &Datatype) -> bool {
    use type_metatype::*;
    let scalar = |m| {
        matches!(
            m,
            TYPE_UNKNOWN | TYPE_INT | TYPE_UINT | TYPE_BOOL | TYPE_FLOAT
        )
    };
    let (o, n) = (class(old), class(new));
    o == n || ((o == TYPE_UNKNOWN || n == TYPE_UNKNOWN) && scalar(o) && scalar(n))
}

/// A type as the message names it: its name, else its shape.
fn spell(t: &Datatype) -> String {
    let name = t.get_display_name();
    if !name.is_empty() {
        return name.to_string();
    }
    match &t.kind {
        DatatypeKind::Pointer { .. } => match t.get_ptr_to() {
            Some(to) => format!("{} *", spell(&to)),
            None => "pointer".to_string(),
        },
        DatatypeKind::Array { arrayof, arraysize } => format!("{}[{arraysize}]", spell(arrayof)),
        _ => format!("{} of {} bytes", kind_word(t), t.get_size()),
    }
}

fn kind_word(t: &Datatype) -> &'static str {
    use type_metatype::*;
    match t.get_metatype() {
        TYPE_STRUCT => "struct",
        TYPE_UNION => "union",
        TYPE_PTR | TYPE_PTRREL => "pointer",
        TYPE_ARRAY => "array",
        TYPE_FLOAT => "float",
        TYPE_INT => "int",
        TYPE_UINT => "unsigned int",
        TYPE_BOOL => "bool",
        TYPE_CODE => "function",
        TYPE_VOID => "void",
        TYPE_ENUM_INT | TYPE_ENUM_UINT => "enum",
        TYPE_UNKNOWN => "undefined",
        _ => "type",
    }
}
