//! (unlace, original `pdb_types.rs` `ipi_type_hash`, `unify_pdb_type_sets`, `hash_type`)
//! Structural shape hash for PDB UDTs, and the first-wins canonical name per shape.
//!
//! TPI indexes and unique names are module-local, so two DLL PDBs that declare the same
//! structure can name it differently. The shape hash serializes a lowered [`Datatype`]
//! instead: the struct's own name is left out, field names, offsets, bitfield bit
//! positions, aggregate and pointer sizes and nested field shapes are kept, and
//! recursion is depth-bounded. Equal hashes mean the same layout.
//!
//! This module is the pure half of the cross-module unification; [`super::pdbtypes`]
//! applies it to sibling modules under the default-off `pdbunify` option.

use std::collections::BTreeMap;
use std::rc::Rc;

use unlace_decomp::dtype::{Datatype, DatatypeKind, TypeField};

/// Recursion bound for nested field shapes, as the original `hash_type` depth.
const MAX_DEPTH: u8 = 32;

/// FNV-1a over bytes, the same stable hash the original used, so a shape hash does not
/// depend on the process hasher seed.
struct StableHasher(u64);

impl StableHasher {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn new() -> Self {
        Self(Self::OFFSET)
    }
    fn byte(&mut self, b: u8) {
        self.0 ^= u64::from(b);
        self.0 = self.0.wrapping_mul(Self::PRIME);
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
        self.byte(0xff);
    }
    fn u8(&mut self, v: u8) {
        self.byte(v);
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        self.u64(s.len() as u64);
        self.bytes(s.as_bytes());
    }
    fn finish(self) -> u64 {
        self.0
    }
}

/// The structural hash of a lowered type. A struct's own name is not part of it.
pub fn shape_hash(ty: &Datatype) -> u64 {
    let mut h = StableHasher::new();
    hash_datatype(ty, &mut h, MAX_DEPTH);
    h.finish()
}

fn hash_datatype(ty: &Datatype, h: &mut StableHasher, depth: u8) {
    if depth == 0 {
        h.u8(0xfe);
        return;
    }
    match &ty.kind {
        DatatypeKind::Struct { field, bitfield } => {
            h.u8(0x04);
            h.u32(ty.get_size() as u32);
            h.u64(field.len() as u64);
            for f in field {
                h.str(&f.name);
                h.u32(f.offset as u32);
                hash_datatype(&f.field_type, h, depth - 1);
            }
            h.u64(bitfield.len() as u64);
            for b in bitfield {
                h.str(&b.name);
                h.u32(b.byte_offset as u32);
                h.u32(b.least_sig_bit as u32);
                h.u32(b.num_bits as u32);
                hash_datatype(&b.field_type, h, depth - 1);
            }
        }
        DatatypeKind::Union { field } => {
            h.u8(0x0b);
            h.u32(ty.get_size() as u32);
            h.u64(field.len() as u64);
            for f in field {
                h.str(&f.name);
                h.u32(f.offset as u32);
                hash_datatype(&f.field_type, h, depth - 1);
            }
        }
        DatatypeKind::Pointer { .. } => {
            h.u8(0x02);
            h.u32(ty.get_size() as u32);
            match ty.get_depend(0) {
                Some(target) => hash_datatype(&target, h, depth - 1),
                None => h.u8(0xfd),
            }
        }
        DatatypeKind::Array { arrayof, arraysize } => {
            h.u8(0x03);
            h.u32(*arraysize as u32);
            hash_datatype(arrayof, h, depth - 1);
        }
        DatatypeKind::Enum { namemap } => {
            h.u8(0x0d);
            h.u64(namemap.len() as u64);
            for (value, name) in namemap {
                h.u64(*value);
                h.str(name);
            }
        }
        _ => {
            h.u8(0x01);
            h.str(&format!("{:?}", ty.get_metatype()));
            h.u32(ty.get_size() as u32);
            h.str(ty.get_name());
        }
    }
}

/// One struct whose shape matched an earlier struct under a different name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeAlias {
    /// Index of the module (in the order given) that declared the alias.
    pub module_index: usize,
    /// The name the module used.
    pub original_name: String,
    /// The first name seen for this shape.
    pub canonical_name: String,
    /// The shape hash both names share.
    pub hash: u64,
}

/// Canonical struct name per shape hash. The first occurrence wins.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ShapeCanon {
    by_hash: BTreeMap<u64, String>,
}

impl ShapeCanon {
    /// The canonical name for `ty`'s shape, registering `ty`'s name if the shape is new.
    pub fn canonical_name(&mut self, ty: &Datatype) -> String {
        self.by_hash
            .entry(shape_hash(ty))
            .or_insert_with(|| ty.get_name().to_string())
            .clone()
    }
}

/// Unify the struct sets of several modules in order: each struct whose name differs from
/// the canonical name of its shape becomes an alias. Each entry is `(module_index, struct)`.
pub fn unify_struct_shapes<'a>(
    structs: impl IntoIterator<Item = (usize, &'a Datatype)>,
) -> Vec<ShapeAlias> {
    let mut canon = ShapeCanon::default();
    let mut aliases = Vec::new();
    for (module_index, ty) in structs {
        let hash = shape_hash(ty);
        let canonical_name = canon.canonical_name(ty);
        if canonical_name != ty.get_name() {
            aliases.push(ShapeAlias {
                module_index,
                original_name: ty.get_name().to_string(),
                canonical_name,
                hash,
            });
        }
    }
    aliases
}

/// Canonical struct name per shape hash over `structs`, the first name seen winning.
/// Unnamed structs are skipped: they have no name to share.
pub fn canonical_shape_names<'a>(
    structs: impl IntoIterator<Item = &'a Datatype>,
) -> BTreeMap<u64, String> {
    let mut canon = ShapeCanon::default();
    for ty in structs {
        if matches!(ty.kind, DatatypeKind::Struct { .. }) && !ty.get_name().is_empty() {
            canon.canonical_name(ty);
        }
    }
    canon.by_hash
}

/// `ty` with every struct whose shape hash is in `canon` renamed to that entry, at any
/// depth. Only names move: the result has the same `shape_hash` as `ty`.
pub fn rename_struct_shapes(ty: &Rc<Datatype>, canon: &BTreeMap<u64, String>) -> Rc<Datatype> {
    rename_datatype(ty, canon, MAX_DEPTH)
}

fn rename_datatype(ty: &Rc<Datatype>, canon: &BTreeMap<u64, String>, depth: u8) -> Rc<Datatype> {
    if depth == 0 {
        return Rc::clone(ty);
    }
    let kind = match &ty.kind {
        DatatypeKind::Struct { field, bitfield } => DatatypeKind::Struct {
            field: rename_fields(field, canon, depth - 1),
            bitfield: bitfield
                .iter()
                .map(|b| {
                    let mut renamed = b.clone();
                    renamed.field_type = rename_datatype(&b.field_type, canon, depth - 1);
                    renamed
                })
                .collect(),
        },
        DatatypeKind::Union { field } => DatatypeKind::Union {
            field: rename_fields(field, canon, depth - 1),
        },
        DatatypeKind::Pointer {
            ptrto,
            spaceid,
            truncate,
            wordsize,
        } => DatatypeKind::Pointer {
            ptrto: rename_datatype(ptrto, canon, depth - 1),
            spaceid: spaceid.clone(),
            truncate: truncate
                .as_ref()
                .map(|t| rename_datatype(t, canon, depth - 1)),
            wordsize: *wordsize,
        },
        DatatypeKind::Array { arrayof, arraysize } => DatatypeKind::Array {
            arrayof: rename_datatype(arrayof, canon, depth - 1),
            arraysize: *arraysize,
        },
        _ => return Rc::clone(ty),
    };
    let mut out = (**ty).clone();
    out.kind = kind;
    if matches!(ty.kind, DatatypeKind::Struct { .. }) {
        if let Some(name) = canon.get(&shape_hash(ty)) {
            out.name = name.clone();
            out.display_name = name.clone();
        }
    }
    Rc::new(out)
}

fn rename_fields(field: &[TypeField], canon: &BTreeMap<u64, String>, depth: u8) -> Vec<TypeField> {
    field
        .iter()
        .map(|f| {
            TypeField::new(
                f.ident,
                f.offset,
                f.name.clone(),
                rename_datatype(&f.field_type, canon, depth),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use unlace_decomp::dtype::{Datatype, DatatypeKind, TypeField, type_metatype};

    use super::*;

    /// A named scalar of `size` bytes, as the lowering of a primitive TPI record.
    fn prim(name: &str, size: i32) -> Rc<Datatype> {
        let mut ty = Datatype::new_with_align(size, size, type_metatype::TYPE_INT);
        ty.name = name.to_string();
        Rc::new(ty)
    }

    fn int4() -> Rc<Datatype> {
        prim("int", 4)
    }

    /// A struct named `name` whose fields are `(field name, offset, field type)`.
    fn strct(name: &str, fields: &[(&str, i32, Rc<Datatype>)]) -> Datatype {
        let mut ty = Datatype::new_with_align(0, 1, type_metatype::TYPE_STRUCT);
        ty.name = name.to_string();
        ty.kind = DatatypeKind::Struct {
            field: fields
                .iter()
                .map(|(fname, off, ft)| TypeField::new(0, *off, *fname, Rc::clone(ft)))
                .collect(),
            bitfield: Vec::new(),
        };
        ty
    }

    #[test]
    fn struct_name_is_not_part_of_the_shape() {
        let a = strct("Alpha", &[("x", 0, int4()), ("y", 4, int4())]);
        let b = strct("Beta", &[("x", 0, int4()), ("y", 4, int4())]);
        assert_eq!(shape_hash(&a), shape_hash(&b));
    }

    #[test]
    fn field_name_offset_and_type_are_part_of_the_shape() {
        let base = strct("S", &[("x", 0, int4()), ("y", 4, int4())]);
        let renamed = strct("S", &[("x", 0, int4()), ("z", 4, int4())]);
        let moved = strct("S", &[("x", 0, int4()), ("y", 8, int4())]);
        let retyped = strct("S", &[("x", 0, int4()), ("y", 4, prim("short", 2))]);
        let h = shape_hash(&base);
        assert_ne!(h, shape_hash(&renamed));
        assert_ne!(h, shape_hash(&moved));
        assert_ne!(h, shape_hash(&retyped));
    }

    #[test]
    fn aggregate_size_and_pointer_width_are_part_of_the_shape() {
        let sized = |size: i32| {
            let mut ty = strct("S", &[("x", 0, int4())]);
            ty.size = size;
            ty
        };
        assert_ne!(shape_hash(&sized(4)), shape_hash(&sized(8)));
        let pointer = |width: i32| {
            let mut p = Datatype::new_with_align(width, width, type_metatype::TYPE_PTR);
            p.kind = DatatypeKind::Pointer {
                ptrto: int4(),
                spaceid: None,
                truncate: None,
                wordsize: 1,
            };
            strct("P", &[("p", 0, Rc::new(p))])
        };
        assert_ne!(shape_hash(&pointer(4)), shape_hash(&pointer(8)));
    }

    #[test]
    fn field_order_is_part_of_the_shape() {
        let ab = strct("S", &[("a", 0, int4()), ("b", 4, int4())]);
        let ba = strct("S", &[("b", 4, int4()), ("a", 0, int4())]);
        assert_ne!(shape_hash(&ab), shape_hash(&ba));
    }

    #[test]
    fn canon_keeps_the_first_name_for_a_shape() {
        let first = strct("First", &[("x", 0, int4())]);
        let second = strct("Second", &[("x", 0, int4())]);
        let mut canon = ShapeCanon::default();
        assert_eq!(canon.canonical_name(&first), "First");
        assert_eq!(canon.canonical_name(&second), "First");
    }

    #[test]
    fn unify_reports_later_same_shape_names_as_aliases() {
        let m0 = strct("Vec3_m0", &[("x", 0, int4()), ("y", 4, int4())]);
        let m1 = strct("Vec3_m1", &[("x", 0, int4()), ("y", 4, int4())]);
        let other = strct("Pair", &[("x", 0, int4())]);
        let aliases = unify_struct_shapes([(0, &m0), (1, &m1), (1, &other)]);
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].module_index, 1);
        assert_eq!(aliases[0].original_name, "Vec3_m1");
        assert_eq!(aliases[0].canonical_name, "Vec3_m0");
        assert_eq!(aliases[0].hash, shape_hash(&m0));
    }

    #[test]
    fn rename_reaches_nested_structs_and_keeps_the_hash() {
        let inner = Rc::new(strct("Inner_m1", &[("x", 0, int4())]));
        let outer = strct("Outer_m1", &[("p", 0, int4()), ("in", 4, inner)]);
        let mut canon = BTreeMap::new();
        canon.insert(
            shape_hash(&strct("Inner_m0", &[("x", 0, int4())])),
            "Inner_m0".to_string(),
        );
        let outer = Rc::new(outer);
        let renamed = rename_struct_shapes(&outer, &canon);
        assert_eq!(renamed.get_name(), "Outer_m1");
        assert_eq!(shape_hash(&renamed), shape_hash(&outer));
        match &renamed.kind {
            DatatypeKind::Struct { field, .. } => {
                assert_eq!(field[1].field_type.get_name(), "Inner_m0")
            }
            _ => panic!("renamed type is not a struct"),
        }
    }

    #[test]
    fn rename_with_no_matching_shape_is_identity_on_names() {
        let a = Rc::new(strct("Lonely", &[("x", 0, int4())]));
        let renamed = rename_struct_shapes(&a, &BTreeMap::new());
        assert_eq!(renamed.get_name(), "Lonely");
    }

    #[test]
    fn same_name_same_shape_is_not_an_alias() {
        let a = strct("Dup", &[("x", 0, int4())]);
        let b = strct("Dup", &[("x", 0, int4())]);
        assert!(unify_struct_shapes([(0, &a), (1, &b)]).is_empty());
    }
}
