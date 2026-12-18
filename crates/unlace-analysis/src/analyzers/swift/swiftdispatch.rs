//! (unlace `swiftdispatch`) Swift's dynamic dispatch tables as typed
//! layouts, so a call through one names the member it reaches.
//!
//! Swift calls a protocol requirement through a witness table and an
//! overridable class method through the class's vtable, and both are plain
//! arrays of function pointers at offsets the ABI fixes
//! (`swift/include/swift/ABI/Metadata.h`, `lib/IRGen/GenProto.cpp`,
//! `docs/ABI/TypeMetadata.rst`):
//!
//! - a witness table is the conformance descriptor, then one word per row of
//!   the protocol descriptor's requirement list
//!   (`WitnessTableFirstRequirementOffset` = 1), so requirement `k` is the
//!   word at `8 * (k + 1)`;
//! - a class's own vtable starts `VTableOffset` words past its metadata
//!   address point, one word per method descriptor, and a subclass keeps its
//!   superclass's slots where they are, overriding in place.
//!
//! Neither table carries a member's name; the image's symbols do. A
//! requirement is named by its method descriptor (`…Tq`, which a resilient
//! module exports) or by the witness thunk (`…TW`) any conformance's table
//! holds in its row; a vtable slot by its method descriptor, by the symbol
//! of the implementation the class itself puts there, or by the selector of
//! its `@objc` thunk. A row nothing names keeps its position
//! (`requirement_3`, `slot_12_getter`).
//!
//! The layouts are `Module.P.witness_table` (`conformance`, then the rows)
//! and `Module.C.metadata` (the class metadata header, then every slot of
//! the class and of its local superclasses). They type what the image
//! passes or stores a table in: the witness-table arguments a generic
//! function, a protocol extension member or a witness takes, the
//! `<T:P>.protocol_witness_table` records, the `isa` word of a class whose
//! layout `swifttypes` recovers, and the class's static metadata record. A
//! call through any of them then renders as `(*witness_A_Shape->area)(…)` or
//! `(*self->isa->speak)(self)`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use unlace_decomp::dtype::{Datatype, TypeField};

use super::Namer;
use super::descriptors::{ContextKind, Metadata, Target};
use super::swifttypes::{CLASS_HAS_RESILIENT_SUPERCLASS, Types};
use crate::demangle::swift::demangle_swift_name;
use crate::demangle::swift::demangle_swift_type;
use crate::demangle::swift::node::Kind;
use crate::demangle::swift::node::NodeRef;
use crate::demangle::swift::print::print_full;
use crate::pass::{AnalysisOutput, SymFact, TypedDataFact};
use unlace_decomp::swiftslots::{SlotRow, SwiftSlots};

/// What the image's symbols call each dispatch row.
#[derive(Default, Debug)]
pub struct Names {
    /// Protocol descriptor → the member each requirement row implements
    /// (`area()`, `sides.getter`), where a symbol names it.
    pub requirements: BTreeMap<u64, Vec<Option<String>>>,
    /// Vtable method descriptor row → its member.
    pub slots: HashMap<u64, String>,
}

/// The accessor tags the name-only demangling appends to a member.
const ACCESSORS: [&str; 10] = [
    "getter",
    "setter",
    "modify",
    "modify2",
    "read",
    "read2",
    "init",
    "unsafeAddressor",
    "unsafeMutableAddressor",
    "didSet",
];

/// The shown (name-only) names of every symbol, by address.
pub fn shown_symbols<'a>(
    symbols: impl Iterator<Item = (u64, &'a str)>,
) -> HashMap<u64, Vec<String>> {
    let mut out: HashMap<u64, Vec<String>> = HashMap::new();
    for (addr, raw) in symbols {
        if !raw.contains("$s") && !raw.contains("_T0") {
            continue;
        }
        if let Some(shown) = demangle_swift_name(raw) {
            let names = out.entry(addr).or_default();
            if !names.contains(&shown) {
                names.push(shown);
            }
        }
    }
    out
}

/// The member a name-only symbol name gives after `owner.` (`area()`,
/// `sides.getter`), when what follows is one member and nothing more.
fn member_after(shown: &str, owner: &str) -> Option<String> {
    let rest = shown.strip_prefix(owner)?.strip_prefix('.')?;
    is_member(rest).then(|| rest.to_string())
}

/// Whether `s` reads as one member: a name, its labels in parentheses, and
/// an accessor tag; not a closure, a specialization or an outlined copy.
fn is_member(s: &str) -> bool {
    let head = match s.rsplit_once('.') {
        Some((h, tag)) if ACCESSORS.contains(&tag) => h,
        _ => s,
    };
    let base = match head.find('(') {
        Some(i) if head.ends_with(')') => &head[..i],
        Some(_) => return false,
        None => head,
    };
    !base.is_empty()
        && (base.chars().all(|c| c.is_alphanumeric() || c == '_')
            || base.chars().all(|c| OPERATOR_CHARS.contains(c)))
}

const OPERATOR_CHARS: &str = "=<>!+-*/%&|^~?";

/// A member as a C identifier: its base name, each argument label after an
/// underscore, and its accessor tag (`scaled(by:)` → `scaled_by`,
/// `sides.getter` → `sides_getter`); an operator spells its characters
/// (`<=(_:_:)` → `op_lt_eq`).
pub fn member_ident(member: &str) -> Option<String> {
    let (head, tag) = match member.rsplit_once('.') {
        Some((h, tag)) if ACCESSORS.contains(&tag) => (h, Some(tag)),
        _ => (member, None),
    };
    let (base, labels) = match head.find('(') {
        Some(i) if head.ends_with(')') => (&head[..i], Some(&head[i + 1..head.len() - 1])),
        Some(_) => return None,
        None => (head, None),
    };
    if base.is_empty() {
        return None;
    }
    let mut out = if base.chars().all(|c| c.is_alphanumeric() || c == '_') {
        base.to_string()
    } else {
        let mut op = String::from("op");
        for c in base.chars() {
            op.push('_');
            op.push_str(match c {
                '=' => "eq",
                '<' => "lt",
                '>' => "gt",
                '!' => "not",
                '+' => "plus",
                '-' => "minus",
                '*' => "mul",
                '/' => "div",
                '%' => "mod",
                '&' => "and",
                '|' => "or",
                '^' => "xor",
                '~' => "tilde",
                '?' => "q",
                _ => return None,
            });
        }
        op
    };
    for label in labels.into_iter().flat_map(|l| l.split(':')) {
        if !label.is_empty() && label != "_" {
            if !label.chars().all(|c| c.is_alphanumeric() || c == '_') {
                return None;
            }
            out.push('_');
            out.push_str(label);
        }
    }
    if let Some(tag) = tag {
        out.push('_');
        out.push_str(tag);
    }
    Some(out)
}

/// The one member the names at `addr` agree on after `prefix.`.
fn agreed(shown: &HashMap<u64, Vec<String>>, addr: u64, prefix: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for s in shown.get(&addr)? {
        if let Some(m) = member_after(s, prefix) {
            match &found {
                Some(f) if *f != m => return None,
                _ => found = Some(m),
            }
        }
    }
    found
}

/// A method descriptor's member (`fx.Shape.area().method_descriptor` under
/// `fx.Shape` → `area()`).
fn descriptor_member(shown: &HashMap<u64, Vec<String>>, row: u64, owner: &str) -> Option<String> {
    let mut found = None;
    for s in shown.get(&row)? {
        if let Some(m) = s
            .strip_suffix(".method_descriptor")
            .and_then(|s| member_after(s, owner))
        {
            match &found {
                Some(f) if *f != m => return None,
                _ => found = Some(m),
            }
        }
    }
    found
}

/// Name every requirement row and vtable slot the image's symbols name.
pub fn names(md: &Metadata, namer: &Namer, shown: &HashMap<u64, Vec<String>>) -> Names {
    let mut out = Names::default();
    let mut protocols: Vec<_> = md
        .contexts
        .values()
        .filter(|c| c.kind == ContextKind::Protocol)
        .collect();
    protocols.sort_by_key(|c| c.addr);
    for proto in protocols {
        let Some(path) = namer.path(proto.addr, 0) else {
            continue;
        };
        let rows: Vec<Option<String>> = proto
            .requirements
            .iter()
            .map(|(row, _)| descriptor_member(shown, *row, &path))
            .collect();
        out.requirements.insert(proto.addr, rows);
    }
    for c in &md.conformances {
        let Target::Direct(p) = c.protocol else {
            continue;
        };
        let (Some(proto), Some((ty, proto_path))) =
            (md.contexts.get(&p), namer.conformance_parts(c))
        else {
            continue;
        };
        let prefix = format!("<{ty}:{proto_path}>");
        let Some(rows) = out.requirements.get_mut(&p) else {
            continue;
        };
        let mut found: Vec<(usize, u64)> = Vec::new();
        if c.witnesses.is_empty()
            && c.flags & (1 << 17) == 0
            && let Some(w) = c.witness_table
        {
            for k in 0..proto.requirements.len() {
                let slot = w.wrapping_add(md.ptr_size * (1 + k as u64));
                if let Some(&f) = md.words.get(&slot) {
                    found.push((k, f));
                }
            }
        }
        for (req, imp) in &c.witnesses {
            if let (Target::Direct(r), Some(f)) = (req, imp)
                && let Some(k) = proto.requirements.iter().position(|(a, _)| a == r)
            {
                found.push((k, *f));
            }
        }
        for (k, f) in found {
            if rows[k].is_none() && matches!(md.requirement_kind(proto.requirements[k].0), 1..=6) {
                rows[k] = agreed(shown, f, &prefix);
            }
        }
    }
    let mut classes: Vec<_> = md
        .contexts
        .values()
        .filter(|c| c.kind == ContextKind::Class)
        .collect();
    classes.sort_by_key(|c| c.addr);
    for class in classes {
        let Some(path) = namer.path(class.addr, 0) else {
            continue;
        };
        for e in &class.vtable {
            let member = descriptor_member(shown, e.addr, &path)
                .or_else(|| e.impl_addr.and_then(|f| agreed(shown, f, &path)))
                .or_else(|| {
                    e.impl_addr
                        .and_then(|f| namer.objc_members.get(e.addr, f).cloned())
                });
            if let Some(m) = member {
                out.slots.insert(e.addr, m);
            }
        }
    }
    out
}

/// A field name not yet taken: `name`, else `name_<n>`.
fn unique(used: &mut HashSet<String>, name: String, n: u64) -> String {
    if used.insert(name.clone()) {
        return name;
    }
    let alt = format!("{name}_{n}");
    used.insert(alt.clone());
    alt
}

impl Types<'_> {
    fn code_pointer(&self) -> Option<Rc<Datatype>> {
        let code = self.tf.get_type_code().ok()?;
        self.tf.get_type_pointer(self.ptr_size, code, 1).ok()
    }

    /// `Module.P.witness_table` for the local protocol at `proto`: the
    /// conformance descriptor, then each requirement row by the member it
    /// implements (a function pointer) or the kind of row it is.
    pub fn witness_table_type(&self, proto: u64) -> Option<Rc<Datatype>> {
        let names = self.dispatch.as_ref()?;
        let ctx = self.md.contexts.get(&proto)?;
        if ctx.kind != ContextKind::Protocol {
            return None;
        }
        let path = self.unique_protocol_path(proto)?;
        let name = format!("{path}.witness_table");
        if let Some(t) = self.tf.find_by_name(&name).ok().flatten() {
            return Some(t);
        }
        let ptr = self.void_ptr()?;
        let code = self.code_pointer()?;
        let rows = names.requirements.get(&proto);
        let mut used = HashSet::new();
        let mut fields = vec![(0i32, "conformance".to_string(), Rc::clone(&ptr))];
        used.insert("conformance".to_string());
        for (k, (row, _)) in ctx.requirements.iter().enumerate() {
            let at = i32::try_from(self.md.ptr_size * (1 + k as u64)).ok()?;
            let (field, t) = match self.md.requirement_kind(*row) {
                0 => (format!("base_protocol_{k}"), Rc::clone(&ptr)),
                1..=6 => (
                    rows.and_then(|r| r.get(k)?.as_deref())
                        .and_then(member_ident)
                        .unwrap_or_else(|| format!("requirement_{k}")),
                    Rc::clone(&code),
                ),
                7 => (format!("associated_type_{k}"), Rc::clone(&ptr)),
                8 => (format!("associated_conformance_{k}"), Rc::clone(&ptr)),
                _ => (format!("requirement_{k}"), Rc::clone(&ptr)),
            };
            fields.push((at, unique(&mut used, field, k as u64), t));
        }
        let size = i32::try_from(self.md.ptr_size * (1 + ctx.requirements.len() as u64)).ok()?;
        let fields: Vec<(i32, &str, Rc<Datatype>)> = fields
            .iter()
            .map(|(o, n, t)| (*o, n.as_str(), Rc::clone(t)))
            .collect();
        self.interned_struct(&name, &fields, size)
    }

    /// `Module.P.existential`, the container of an `any P` whose one
    /// protocol is local: three words of inline buffer, the dynamic type's
    /// metadata and the witness table; for a class-bound protocol the
    /// object reference and the witness table.
    pub fn existential_type(&self, list: &NodeRef) -> Option<Rc<Datatype>> {
        self.dispatch.as_ref()?;
        let [types] = list.children.as_slice() else {
            return None;
        };
        let [member] = types.children.as_slice() else {
            return None;
        };
        let path = print_full(member)?;
        let proto = *self.protocols_by_path.get(&path)?;
        let table = self.pointer_to(self.witness_table_type(proto)?)?;
        let name = format!("{path}.existential");
        let ptr = self.void_ptr()?;
        let w = self.ptr_size;
        if self.md.contexts.get(&proto)?.is_class_bound_protocol() {
            return self.interned_struct(
                &name,
                &[(0, "object", ptr), (w, "witness_table", table)],
                2 * w,
            );
        }
        let meta = self.pointer_to(self.metadata_struct()?)?;
        self.interned_struct(
            &name,
            &[
                (0, "buffer0", Rc::clone(&ptr)),
                (w, "buffer1", Rc::clone(&ptr)),
                (2 * w, "buffer2", ptr),
                (3 * w, "type", meta),
                (4 * w, "witness_table", table),
            ],
            5 * w,
        )
    }

    /// A pointer to the witness table layout of the local protocol spelled
    /// `path`.
    pub fn witness_table_pointer(&self, path: &str) -> Option<Rc<Datatype>> {
        let proto = *self.protocols_by_path.get(path)?;
        self.pointer_to(self.witness_table_type(proto)?)
    }

    /// `Module.C.metadata` for the class at `class`: the class metadata
    /// header, then every vtable slot of the class and of each local
    /// superclass whose metadata is static, named by its member. `None`
    /// under a resilient superclass, whose slot offsets the runtime decides.
    pub fn class_metadata_type(&self, class: u64) -> Option<Rc<Datatype>> {
        let names = self.dispatch.as_ref()?;
        let ctx = self.md.contexts.get(&class)?;
        if ctx.kind != ContextKind::Class || (ctx.flags >> 16) & CLASS_HAS_RESILIENT_SUPERCLASS != 0
        {
            return None;
        }
        let path = self.unique_path(class)?;
        let name = format!("{path}.metadata");
        if let Some(t) = self.tf.find_by_name(&name).ok().flatten() {
            return Some(t);
        }
        let header = self.class_metadata_struct()?;
        let header_end = header.get_size();
        let mut chain = vec![ctx];
        let mut at = class;
        while chain.len() < 32 {
            let Some(sup) = self.static_superclass(at) else {
                break;
            };
            let Some(s) = self.md.contexts.get(&sup) else {
                break;
            };
            if (s.flags >> 16) & CLASS_HAS_RESILIENT_SUPERCLASS != 0 {
                break;
            }
            chain.push(s);
            at = sup;
        }
        let code = self.code_pointer()?;
        let mut used: HashSet<String> = HashSet::new();
        let mut fields: Vec<(i32, String, Rc<Datatype>)> = Vec::new();
        let mut i = 0;
        while let Some(f) = header.get_field(i) {
            used.insert(f.name.clone());
            fields.push((f.offset, f.name.clone(), Rc::clone(&f.field_type)));
            i += 1;
        }
        let header_fields = fields.len();
        let mut taken: HashSet<i32> = HashSet::new();
        let mut end = header_end;
        for c in chain.iter().rev() {
            let Some(base) = c.vtable_offset else {
                continue;
            };
            for e in &c.vtable {
                let word = base as u64 + e.index as u64;
                let Some(off) = i32::try_from(word * self.md.ptr_size)
                    .ok()
                    .filter(|&o| o >= header_end && taken.insert(o))
                else {
                    continue;
                };
                let field = names
                    .slots
                    .get(&e.addr)
                    .and_then(|m| member_ident(m))
                    .unwrap_or_else(|| format!("slot_{word}_{}", e.kind.tag()));
                fields.push((off, unique(&mut used, field, word), Rc::clone(&code)));
                end = end.max(off + self.ptr_size);
            }
        }
        if fields.len() == header_fields {
            return None;
        }
        let size = self
            .metadata
            .get(&class)
            .and_then(|&meta| self.class_extent(meta))
            .filter(|&s| s >= end)
            .unwrap_or(end);
        fields.sort_by_key(|f| f.0);
        let fields: Vec<(i32, &str, Rc<Datatype>)> = fields
            .iter()
            .map(|(o, n, t)| (*o, n.as_str(), Rc::clone(t)))
            .collect();
        let shell = self.tf.get_type_struct(&name).ok()?;
        let fields: Vec<TypeField> = fields
            .iter()
            .enumerate()
            .map(|(k, (o, n, t))| TypeField::new(k as i32, *o, n.to_string(), Rc::clone(t)))
            .collect();
        self.tf
            .set_fields_struct_raw(&shell, fields, Vec::new(), size, 8, 0)
            .ok()
    }
}

/// Type each local conformance's witness table record with its protocol's
/// layout, in place of the untyped record symbol the namer made for it.
pub fn type_witness_tables(
    types: &Types,
    namer: &Namer,
    records: &mut Vec<SymFact>,
    out: &mut AnalysisOutput,
) {
    let mut typed: HashMap<u64, String> = HashMap::new();
    for c in &types.md.conformances {
        let (Some(w), Target::Direct(p)) = (c.witness_table, c.protocol) else {
            continue;
        };
        let Some((ty, proto)) = namer.conformance_parts(c) else {
            continue;
        };
        let Some(t) = types.witness_table_type(p) else {
            continue;
        };
        let name = format!("<{ty}:{proto}>.protocol_witness_table");
        if typed.insert(w, name.clone()).is_none() {
            out.swift_types.typed_data.push(TypedDataFact {
                addr: w,
                name,
                type_: t,
            });
        }
    }
    records.retain(|r| typed.get(&r.addr) != Some(&r.name));
}

/// What a class's superclass is.
enum Superclass {
    None,
    Local(u64),
    Imported,
    /// A local class the name does not single out.
    Unknown,
}

impl Types<'_> {
    /// The superclass the descriptor of the class at `class` names, through
    /// its mangled type (a generic superclass by its unbound class).
    fn superclass(&self, class: u64) -> Superclass {
        let Some(at) = self.md.contexts.get(&class).and_then(|c| c.superclass_type) else {
            return Superclass::None;
        };
        let Some(bytes) = self.reader.mangled_bytes(at) else {
            return Superclass::Unknown;
        };
        let resolver = |kind: u8, pos: usize, value: u64| self.resolve(at, kind, pos, value);
        let Some(node) = demangle_swift_type(&bytes, &resolver) else {
            return Superclass::Unknown;
        };
        let mut n = &node;
        while n.kind == Kind::Type {
            match n.first() {
                Some(c) => n = c,
                None => return Superclass::Unknown,
            }
        }
        let class_node = match n.kind {
            Kind::Class => Rc::clone(&node),
            Kind::BoundGenericClass => match n.first() {
                Some(c) => Rc::clone(c),
                None => return Superclass::Unknown,
            },
            _ => return Superclass::Unknown,
        };
        let Some(path) = print_full(&class_node) else {
            return Superclass::Unknown;
        };
        match self.nominal_at(&path) {
            Some(a) => Superclass::Local(a),
            None if self.is_ambiguous(&path) => Superclass::Unknown,
            None => Superclass::Imported,
        }
    }
}

/// The implementations each named dispatch row reaches: per witness-table
/// row every local conformance's witness (and the protocol's default where a
/// resilient conformance leaves the row out); per vtable slot of a class's
/// layout, the function the class itself dispatches to and every override
/// of the slot by a subclass. `executable`: the image is one, and closed
/// when no local class's superclass is unknown.
pub fn slot_rows(types: &Types, executable: bool) -> SwiftSlots {
    let md = types.md;
    let mut out = SwiftSlots::default();
    let mut protocols: Vec<_> = md
        .contexts
        .values()
        .filter(|c| c.kind == ContextKind::Protocol)
        .collect();
    protocols.sort_by_key(|c| c.addr);
    for proto in protocols {
        let (Some(t), Some(path)) = (
            types.witness_table_type(proto.addr),
            types.unique_protocol_path(proto.addr),
        ) else {
            continue;
        };
        let names = types
            .dispatch
            .as_ref()
            .and_then(|n| n.requirements.get(&proto.addr));
        let mut targets: Vec<Vec<u64>> = vec![Vec::new(); proto.requirements.len()];
        for c in md
            .conformances
            .iter()
            .filter(|c| c.protocol == Target::Direct(proto.addr))
        {
            if c.witnesses.is_empty()
                && c.flags & (1 << 17) == 0
                && let Some(w) = c.witness_table
            {
                for (k, row) in targets.iter_mut().enumerate() {
                    let slot = w.wrapping_add(md.ptr_size * (1 + k as u64));
                    if let Some(&f) = md.words.get(&slot) {
                        row.push(f);
                    }
                }
                continue;
            }
            for (k, (req, default)) in proto.requirements.iter().enumerate() {
                let given = c
                    .witnesses
                    .iter()
                    .find(|(r, _)| *r == Target::Direct(*req))
                    .and_then(|(_, f)| *f);
                if let Some(f) = given.or(*default) {
                    targets[k].push(f);
                }
            }
        }
        for (k, (row, _)) in proto.requirements.iter().enumerate() {
            if !matches!(md.requirement_kind(*row), 1..=6) {
                continue;
            }
            let member = names
                .and_then(|n| n.get(k)?.clone())
                .unwrap_or_else(|| format!("requirement#{k}"));
            let mut t_k = std::mem::take(&mut targets[k]);
            t_k.retain(|&f| types.namer.is_code(f));
            t_k.sort_unstable();
            t_k.dedup();
            let offset = (md.ptr_size * (1 + k as u64)) as i64;
            out.rows.insert(
                (t.get_name().to_string(), offset),
                SlotRow {
                    layout: t.get_name().to_string(),
                    offset,
                    member: format!("{path}.{member}"),
                    witness: true,
                    targets: t_k,
                },
            );
        }
    }

    let mut classes: Vec<u64> = md
        .contexts
        .values()
        .filter(|c| c.kind == ContextKind::Class)
        .map(|c| c.addr)
        .collect();
    classes.sort_unstable();
    let mut parent: HashMap<u64, u64> = HashMap::new();
    let mut complete = true;
    for &c in &classes {
        match types.superclass(c) {
            Superclass::Local(s) => {
                parent.insert(c, s);
            }
            Superclass::Unknown => complete = false,
            Superclass::None | Superclass::Imported => {}
        }
    }
    let ancestors = |c: u64| {
        let mut chain = vec![c];
        let mut at = c;
        while let Some(&s) = parent.get(&at) {
            if chain.len() > 32 || chain.contains(&s) {
                break;
            }
            chain.push(s);
            at = s;
        }
        chain
    };
    // Method descriptor → (overriding class, implementation).
    let mut overrides: HashMap<u64, Vec<(u64, u64)>> = HashMap::new();
    for &c in &classes {
        for o in &md.contexts[&c].overrides {
            if let (Target::Direct(m), Some(f)) = (o.method, o.impl_addr) {
                overrides.entry(m).or_default().push((c, f));
            }
        }
    }
    // The function class `c` dispatches the slot of `e` (declared by `x`) to.
    let seen_by = |c: u64, x: u64, e: &super::descriptors::VTableEntry| -> Option<u64> {
        for a in ancestors(c) {
            if let Some(&(_, f)) = overrides
                .get(&e.addr)
                .and_then(|v| v.iter().find(|(o, _)| *o == a))
            {
                return Some(f);
            }
            if a == x {
                return e.impl_addr;
            }
        }
        None
    };
    for &c in &classes {
        let Some(t) = types.class_metadata_type(c) else {
            continue;
        };
        let subclasses: Vec<u64> = classes
            .iter()
            .copied()
            .filter(|&s| s != c && ancestors(s).contains(&c))
            .collect();
        for x in ancestors(c) {
            let Some(xc) = md.contexts.get(&x) else {
                continue;
            };
            let (Some(base), Some(xpath)) = (xc.vtable_offset, types.unique_path(x)) else {
                continue;
            };
            for e in &xc.vtable {
                let offset = ((base as u64 + e.index as u64) * md.ptr_size) as i64;
                let key = (t.get_name().to_string(), offset);
                if out.rows.contains_key(&key) {
                    continue;
                }
                let mut targets: Vec<u64> = std::iter::once(c)
                    .chain(subclasses.iter().copied())
                    .filter_map(|s| seen_by(s, x, e))
                    .filter(|&f| types.namer.is_code(f))
                    .collect();
                targets.sort_unstable();
                targets.dedup();
                let member = types
                    .dispatch
                    .as_ref()
                    .and_then(|n| n.slots.get(&e.addr).cloned())
                    .unwrap_or_else(|| format!("vtable#{}.{}", e.index, e.kind.tag()));
                out.rows.insert(
                    key,
                    SlotRow {
                        layout: t.get_name().to_string(),
                        offset,
                        member: format!("{xpath}.{member}"),
                        witness: false,
                        targets,
                    },
                );
            }
        }
    }
    out.closed = executable && complete;
    out
}

#[cfg(test)]
mod tests;
