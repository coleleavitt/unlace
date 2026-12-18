//! (unlace `swift` listing) The Swift types an image declares, read from its
//! reflection metadata alone: each nominal type's kind and dotted name, a
//! struct's or class's stored properties (name, `let`/`var`, demangled type,
//! and the byte offset when the type's metadata is laid out statically), an
//! enum's cases in tag order (payload cases first, as the runtime numbers
//! them, each with its payload type), the protocols the image says it
//! conforms to, and, for a type with a nested `CodingKeys` enum, its JSON
//! keys. Nothing here needs the decompiler: `unlace swift` prints it and the
//! enum case names feed the switch labels.

use std::collections::HashMap;

use object::read::Object;

use super::descriptors::{
    Context, ContextKind, ELF_SECTIONS, FIELD_INDIRECT_CASE, FIELD_VAR, MACHO_SECTIONS, Metadata,
    Reader, Target, TypeRef,
};
use super::swifttypes::{Symbolic, field_offsets, static_metadata};
use super::{ImageParts, image_parts, import_name};
use crate::objc::sections::MachoImage;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// The demangled type, `None` when a symbolic reference does not resolve.
    pub type_name: Option<String>,
    pub mutable: bool,
    pub offset: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Case {
    /// The value the runtime gives the case (payload cases first).
    pub tag: u32,
    pub name: String,
    /// The payload type of a payload case (a tuple for several values).
    pub payload: Option<String>,
    pub indirect: bool,
}

/// A type's `CodingKeys`: the enum and its case names, which are the JSON
/// keys unless the enum declares a raw type and a case states its own raw
/// value (`case alpha = "a_l_p_h_a"`), which the metadata does not record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodingKeys {
    pub enum_name: String,
    pub keys: Vec<String>,
    pub raw_values: bool,
}

#[derive(Clone, Debug)]
pub struct Type {
    pub descriptor: u64,
    pub kind: ContextKind,
    /// The dotted name; an imported type's by its ABI name.
    pub name: String,
    /// An imported type's Swift name when its ABI name differs.
    pub swift_name: Option<String>,
    pub generic: bool,
    pub superclass: Option<String>,
    pub metadata: Option<u64>,
    pub fields: Vec<Field>,
    pub cases: Vec<Case>,
    pub protocols: Vec<String>,
    pub coding_keys: Option<CodingKeys>,
}

impl Type {
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            ContextKind::Class => "class",
            ContextKind::Struct => "struct",
            ContextKind::Enum => "enum",
            _ => "type",
        }
    }
}

#[derive(Default, Debug)]
pub struct Catalog {
    pub types: Vec<Type>,
    /// Conformances whose conforming type is not a local descriptor (an
    /// imported type or an Objective-C class extended here).
    pub foreign_conformances: Vec<(String, String)>,
}

/// The catalog of a Mach-O or ELF image, `None` for any other format or an
/// image without the reflection sections.
pub fn catalog(file: &object::File, bytes: &[u8]) -> Option<Catalog> {
    let names = match file.format() {
        object::BinaryFormat::MachO => &MACHO_SECTIONS,
        object::BinaryFormat::Elf => &ELF_SECTIONS,
        _ => return None,
    };
    if std::iter::once(names.types).chain(names.types2).all(|s| {
        crate::objc::sections::sections_named(file, s)
            .next()
            .is_none()
    }) {
        return None;
    }
    let ImageParts {
        fixups,
        imports,
        bind_slots,
        ..
    } = image_parts(file, bytes);
    let img = MachoImage::with_fixups(file, fixups);
    let reader = Reader {
        img: &img,
        bind_slots: &bind_slots,
    };
    let md = reader.read_all(file, names, bytes.len());
    let objc_interop = file.format() == object::BinaryFormat::MachO;
    Some(build(
        &md,
        &reader,
        &imports,
        file.architecture(),
        objc_interop,
    ))
}

/// The catalog of already-read metadata.
pub fn build(
    md: &Metadata,
    reader: &Reader,
    imports: &HashMap<u64, String>,
    arch: object::Architecture,
    objc_interop: bool,
) -> Catalog {
    let sym = Symbolic {
        md,
        reader,
        imports,
        abi_names: true,
    };
    let fields_by_addr: HashMap<u64, &super::descriptors::FieldDescriptor> =
        md.fields.iter().map(|f| (f.addr, f)).collect();
    let mut paths: HashMap<u64, Option<String>> = HashMap::new();
    let mut protocols: HashMap<u64, Vec<String>> = HashMap::new();
    let mut foreign = Vec::new();
    for c in &md.conformances {
        let Some(proto) = target_path(&sym, imports, &mut paths, c.protocol, "protocol_descriptor")
        else {
            continue;
        };
        match c.type_ref {
            TypeRef::Descriptor(Target::Direct(t)) if md.contexts.contains_key(&t) => {
                protocols.entry(t).or_default().push(proto)
            }
            TypeRef::Descriptor(t) => {
                if let Some(ty) =
                    target_path(&sym, imports, &mut paths, t, "nominal_type_descriptor")
                {
                    foreign.push((ty, proto));
                }
            }
            TypeRef::ObjCClassName(at) => {
                if let Some(name) = reader.mangled_name(at) {
                    foreign.push((name, proto));
                }
            }
            TypeRef::ObjCClass(_) => {}
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut types = Vec::new();
    for &addr in &md.types {
        if !seen.insert(addr) {
            continue;
        }
        let Some(ctx) = md.contexts.get(&addr).filter(|c| c.kind.is_nominal()) else {
            continue;
        };
        let Some(name) = path(&sym, imports, &mut paths, addr) else {
            continue;
        };
        let metadata = static_metadata(reader.img, arch, md.ptr_size, objc_interop, ctx);
        let offsets = metadata.and_then(|m| field_offsets(reader.img, md.ptr_size, ctx, m));
        let records = ctx
            .fields
            .and_then(|f| fields_by_addr.get(&f))
            .map(|fd| fd.records.as_slice())
            .unwrap_or_default();
        let mut fields = Vec::new();
        let mut cases = Vec::new();
        for (i, r) in records.iter().enumerate() {
            let Some(rname) = r.name.clone() else {
                continue;
            };
            let type_name = r.mangled_type_name.and_then(|at| sym.type_name(at));
            if ctx.kind == ContextKind::Enum {
                cases.push(Case {
                    tag: i as u32,
                    name: rname,
                    payload: type_name,
                    indirect: r.flags & FIELD_INDIRECT_CASE != 0,
                });
            } else {
                fields.push(Field {
                    name: rname,
                    type_name,
                    mutable: r.flags & FIELD_VAR != 0,
                    offset: offsets
                        .as_ref()
                        .filter(|o| o.len() == records.len())
                        .map(|o| o[i]),
                });
            }
        }
        let mut protos = protocols.remove(&addr).unwrap_or_default();
        protos.sort();
        protos.dedup();
        types.push(Type {
            descriptor: addr,
            kind: ctx.kind,
            name,
            swift_name: ctx.abi_name.as_ref().and(ctx.name.clone()),
            generic: ctx.flags & 0x80 != 0,
            superclass: ctx.superclass_type.and_then(|at| sym.type_name(at)),
            metadata,
            fields,
            cases,
            protocols: protos,
            coding_keys: None,
        });
    }
    attach_coding_keys(md, &mut types);
    Catalog {
        types,
        foreign_conformances: foreign,
    }
}

/// Give each type whose nested enum is named `CodingKeys` that enum's case
/// names as its keys.
fn attach_coding_keys(md: &Metadata, types: &mut [Type]) {
    let index: HashMap<u64, usize> = types
        .iter()
        .enumerate()
        .map(|(i, t)| (t.descriptor, i))
        .collect();
    let mut found = Vec::new();
    for t in types.iter() {
        if t.kind != ContextKind::Enum
            || md.contexts[&t.descriptor].name.as_deref() != Some("CodingKeys")
        {
            continue;
        }
        let Some(owner) = owner(md, &md.contexts[&t.descriptor]) else {
            continue;
        };
        let Some(&i) = index.get(&owner) else {
            continue;
        };
        found.push((
            i,
            CodingKeys {
                enum_name: t.name.clone(),
                keys: t.cases.iter().map(|c| c.name.clone()).collect(),
                raw_values: t.protocols.iter().any(|p| p == "Swift.RawRepresentable"),
            },
        ));
    }
    for (i, keys) in found {
        types[i].coding_keys = Some(keys);
    }
}

/// The nominal type a context is nested in, through anonymous contexts.
fn owner(md: &Metadata, ctx: &Context) -> Option<u64> {
    let mut at = ctx.parent?;
    for _ in 0..32 {
        let Target::Direct(p) = at else {
            return None;
        };
        let parent = md.contexts.get(&p)?;
        match parent.kind {
            k if k.is_nominal() => return Some(p),
            ContextKind::Anonymous => at = parent.parent?,
            _ => return None,
        }
    }
    None
}

/// The dotted path of a local context, memoized.
fn path(
    sym: &Symbolic,
    imports: &HashMap<u64, String>,
    memo: &mut HashMap<u64, Option<String>>,
    addr: u64,
) -> Option<String> {
    let md = sym.md;
    let mut chain = Vec::new();
    let mut at = Some(Target::Direct(addr));
    let mut prefix: Option<String> = None;
    while let Some(t) = at {
        if chain.len() > 32 {
            return None;
        }
        match t {
            Target::Direct(p) => {
                if let Some(known) = memo.get(&p) {
                    prefix = Some(known.clone()?);
                    break;
                }
                let ctx = md.contexts.get(&p)?;
                chain.push(p);
                at = match ctx.kind {
                    ContextKind::Module | ContextKind::Extension => None,
                    _ => ctx.parent,
                };
            }
            Target::Slot(slot) => {
                prefix = Some(
                    import_name(imports, slot, "module_descriptor")
                        .or_else(|| import_name(imports, slot, "nominal_type_descriptor"))?,
                );
                break;
            }
        }
    }
    let mut cur = prefix;
    for &p in chain.iter().rev() {
        let ctx = &md.contexts[&p];
        let next = match ctx.kind {
            ContextKind::Module => ctx.name.clone(),
            ContextKind::Extension => ctx
                .name
                .as_ref()
                .and_then(|m| crate::demangle::swift::demangle_swift_name(&format!("$s{m}")))
                .or_else(|| sym.type_name(ctx.extended?)),
            ContextKind::Anonymous => cur.clone(),
            ContextKind::Class
            | ContextKind::Struct
            | ContextKind::Enum
            | ContextKind::Protocol => {
                let own = ctx.abi_name.as_deref().or(ctx.name.as_deref());
                match (&cur, own.filter(|n| !n.is_empty())) {
                    (Some(c), Some(n)) => Some(format!("{c}.{n}")),
                    _ => None,
                }
            }
            _ => None,
        };
        memo.insert(p, next.clone());
        cur = next;
    }
    cur
}

fn target_path(
    sym: &Symbolic,
    imports: &HashMap<u64, String>,
    memo: &mut HashMap<u64, Option<String>>,
    t: Target,
    tag: &str,
) -> Option<String> {
    match t {
        Target::Direct(p) => path(sym, imports, memo, p),
        Target::Slot(slot) => import_name(imports, slot, tag),
    }
}
