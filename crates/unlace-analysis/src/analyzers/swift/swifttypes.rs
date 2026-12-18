//! (unlace `swifttypes`) Swift type layouts from static type metadata.
//!
//! A non-generic type whose metadata needs no runtime initialization has it
//! laid out statically, and its accessor is the one-line function that
//! returns the address (`adrp x0, …; add x0, x0, …; mov x1, #0; ret` on
//! arm64, `lea rax, [rip + …]; xor edx, edx; ret` on x86-64; a class with
//! Objective-C heritage tail-calls the runtime with the same address). From
//! the metadata: a struct's size and alignment (its value witness table, or
//! the builtin table an import names), its field offset vector
//! (32-bit entries); a class's instance size and alignment and its field
//! offset vector (pointer-sized entries). From the reflection field
//! descriptor: each stored property's name and mangled type, whose
//! symbolic references the descriptor table resolves. Together they give a
//! unlace struct per type — `Module.Point { long x; long y; }`, a class as the
//! object layout with a local superclass embedded as `super` — interned in
//! the type factory under the type's dotted name.
//!
//! A field type outside the mapping (an imported value type, a generic
//! instantiation without a known layout, an enum) is `undefined<n>` for the
//! bytes up to the next field: the layout is always right, the names are
//! always real, only the field's own type is withheld.
//!
//! What binds today: the typed metadata records and value witness tables,
//! the accessor prototypes (`swift.MetadataResponse f(void)`: a located
//! accessor writes its return register before it reads the request), the
//! `self` of a class's vtable getter (the `swiftself` register, x20 / r13,
//! which no calling-convention model describes, so it is pinned on the
//! function as a register-locked parameter) and the `self` of a local
//! protocol's witness getter (the address of the value in `swiftself`, or
//! the class reference itself under a class-bound protocol, with the type
//! metadata and witness table in the first two argument registers).

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use unlace_decomp::dtype::{Datatype, TypeFactory, TypeField, type_metatype};
use unlace_decomp::fspec::PrototypePieces;

use super::Namer;
use super::descriptors::{
    Context, ContextKind, FieldDescriptor, Metadata, MethodKind, Reader, Target,
};
use super::swiftwitness::{HAS_ENUM_WITNESSES, WITNESSES, witness_pointer};
use crate::demangle::swift::node::{Kind, Node, NodeRef};
use crate::demangle::swift::parse::mk_type;
use crate::demangle::swift::print::print_full;
use crate::demangle::swift::{demangle_swift_tree, demangle_swift_type};
use crate::objc::sections::MachoImage;
use crate::pass::{AnalysisOutput, ParamLockFact, TypedDataFact};

#[cfg(test)]
pub(super) mod tests;

/// The `swiftself` register and the first two argument registers.
pub struct Registers {
    pub self_reg: &'static str,
    pub error_reg: &'static str,
    /// The `swiftasync` register: an `async` function's task context.
    pub async_reg: &'static str,
    pub args: [&'static str; 2],
}

impl Registers {
    pub fn for_arch(arch: object::Architecture) -> Option<Registers> {
        Some(match arch {
            object::Architecture::Aarch64 => Registers {
                self_reg: "x20",
                error_reg: "x21",
                async_reg: "x22",
                args: ["x0", "x1"],
            },
            object::Architecture::X86_64 => Registers {
                self_reg: "R13",
                error_reg: "R12",
                async_reg: "R14",
                args: ["RDI", "RSI"],
            },
            _ => return None,
        })
    }
}

/// The metadata address a non-generic accessor returns, decoded from its
/// first instructions, or `None` for any other body (a cache lookup, a
/// runtime call with the pattern as argument).
pub fn locate_metadata(img: &MachoImage, arch: object::Architecture, accessor: u64) -> Option<u64> {
    match arch {
        object::Architecture::Aarch64 => locate_arm64(img, accessor),
        object::Architecture::X86_64 => locate_x86_64(img, accessor),
        _ => None,
    }
}

fn locate_arm64(img: &MachoImage, accessor: u64) -> Option<u64> {
    let bytes = [20usize, 16, 12]
        .iter()
        .find_map(|&n| img.read(accessor, n))?;
    let word = |i: usize| {
        bytes
            .get(i * 4..i * 4 + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let words: Vec<Option<u32>> = (0..5).map(word).collect();
    let mut i = 0;
    // `stp x29, x30, [sp, #-16]!; mov x29, sp` opens the accessor that
    // calls the runtime.
    if words[0] == Some(0xa9bf_7bfd) && words[1] == Some(0x9100_03fd) {
        i = 2;
    }
    let adrp = words[i]?;
    if adrp & 0x9f00_0000 == 0x1000_0000 && adrp & 31 == 0 && words[i + 1] == Some(0xd503_201f) {
        // `adr x0, …; nop`: the linker's relaxation of the `adrp`/`add` pair.
        let imm = ((((adrp >> 5) & 0x7_ffff) << 2) | ((adrp >> 29) & 3)) as i64;
        let imm = if imm & (1 << 20) != 0 {
            imm - (1 << 21)
        } else {
            imm
        };
        let next = words[i + 2]?;
        let plain = next == 0x5280_0001 || next == 0xd280_0001 || next == 0xd65f_03c0;
        let call = next & 0xfc00_0000 == 0x9400_0000 || next & 0xfc00_0000 == 0x1400_0000;
        return (plain || call).then_some((accessor + 4 * i as u64).wrapping_add(imm as u64));
    }
    if adrp & 0x9f00_0000 != 0x9000_0000 || adrp & 31 != 0 {
        return None;
    }
    let immlo = (adrp >> 29) & 3;
    let immhi = (adrp >> 5) & 0x7_ffff;
    let imm = ((immhi << 2) | immlo) as i64;
    let imm = if imm & (1 << 20) != 0 {
        imm - (1 << 21)
    } else {
        imm
    };
    let page = ((accessor + 4 * i as u64) & !0xfff).wrapping_add((imm * 4096) as u64);
    let add = words[i + 1]?;
    if add & 0xff80_0000 != 0x9100_0000 || add & 31 != 0 || (add >> 5) & 31 != 0 {
        return None;
    }
    let mut imm12 = ((add >> 10) & 0xfff) as u64;
    if (add >> 22) & 1 != 0 {
        imm12 <<= 12;
    }
    let next = words[i + 2]?;
    let plain = next == 0x5280_0001 || next == 0xd280_0001 || next == 0xd65f_03c0;
    let call = next & 0xfc00_0000 == 0x9400_0000 || next & 0xfc00_0000 == 0x1400_0000;
    (plain || call).then_some(page.wrapping_add(imm12))
}

fn locate_x86_64(img: &MachoImage, accessor: u64) -> Option<u64> {
    let bytes = [16usize, 12, 10]
        .iter()
        .find_map(|&n| img.read(accessor, n))?;
    let mut i = 0;
    if bytes.starts_with(&[0x55, 0x48, 0x89, 0xe5]) {
        i = 4;
    }
    if bytes.get(i..i + 3)? != [0x48, 0x8d, 0x05] {
        return None;
    }
    let disp = i32::from_le_bytes(bytes.get(i + 3..i + 7)?.try_into().ok()?);
    let next = accessor + (i + 7) as u64;
    let tail = bytes.get(i + 7..)?;
    let ok = tail.starts_with(&[0x31, 0xd2])
        || tail.starts_with(&[0xc3])
        || tail.starts_with(&[0xe8])
        || tail.starts_with(&[0xe9])
        || tail.starts_with(&[0xeb]);
    ok.then_some(next.wrapping_add(disp as i64 as u64))
}

/// `Class_HasResilientSuperclass` in a class descriptor's kind-specific
/// flags (`TypeContextDescriptorFlags`, the descriptor flags' upper half).
pub(super) const CLASS_HAS_RESILIENT_SUPERCLASS: u32 = 1 << 13;

/// Offsets in a value witness table: the size word after the eight
/// function pointers, and the flags word (bits 0-7 the alignment mask).
const VWT_SIZE: u64 = 64;
const VWT_FLAGS: u64 = 80;

/// How deep layouts built inside other layouts (a stored property's struct,
/// a superclass) nest, like a context's parent chain; a type deeper than
/// that keeps its bytes untyped.
const MAX_NESTING: usize = 32;

/// The size of the value a builtin value witness table an import names
/// describes (`$sBi64_WV`, `$sBoWV`, `$sytWV`).
fn builtin_witness_size(import: &str) -> Option<u32> {
    let body = import
        .trim_start_matches('_')
        .strip_prefix("$s")?
        .strip_suffix("WV")?;
    Some(match body {
        "Bi8_" | "Bi1_" => 1,
        "Bi16_" => 2,
        "Bi32_" | "Bf32_" => 4,
        "Bi64_" | "Bf64_" | "Bo" | "BO" | "Bb" | "Bp" => 8,
        "yt" => 0,
        _ => return None,
    })
}

pub struct Types<'a> {
    pub md: &'a Metadata,
    pub reader: &'a Reader<'a>,
    pub imports: &'a HashMap<u64, String>,
    pub namer: &'a Namer<'a>,
    pub tf: &'a dyn TypeFactory,
    pub arch: object::Architecture,
    /// Whether class metadata carries the Objective-C `cache` and `data`
    /// words (a Mach-O; an ELF has no Objective-C interop).
    pub objc_interop: bool,
    /// Context descriptor address → its static metadata address.
    pub metadata: HashMap<u64, u64>,
    by_metadata: HashMap<u64, u64>,
    fields_by_addr: HashMap<u64, &'a FieldDescriptor>,
    /// Dotted path → the one descriptor spelled that way; a path two
    /// descriptors share (private types of the same name in different
    /// files) names neither, so no layout is ever read through the wrong
    /// name.
    by_path: HashMap<String, u64>,
    ambiguous: HashSet<String>,
    built: RefCell<HashMap<u64, Option<Rc<Datatype>>>>,
    in_progress: RefCell<HashSet<u64>>,
    pub(super) ptr_size: i32,
    /// (unlace `swiftdispatch`) The dispatch rows' names; `None` leaves the
    /// witness tables and the `isa` word untyped.
    pub dispatch: Option<super::swiftdispatch::Names>,
    /// Dotted path → the one local protocol spelled that way.
    pub(super) protocols_by_path: HashMap<String, u64>,
}

/// What the pass did, for the report.
#[derive(Default, Debug)]
pub struct Stats {
    pub located: usize,
    pub structs: usize,
    pub classes: usize,
    pub enums: usize,
    pub fields: usize,
    pub typed_fields: usize,
    pub vtable_getters: usize,
    pub witness_getters: usize,
}

impl<'a> Types<'a> {
    pub fn new(
        md: &'a Metadata,
        reader: &'a Reader<'a>,
        imports: &'a HashMap<u64, String>,
        namer: &'a Namer<'a>,
        tf: &'a dyn TypeFactory,
        arch: object::Architecture,
        objc_interop: bool,
    ) -> Types<'a> {
        let fields_by_addr = md.fields.iter().map(|f| (f.addr, f)).collect();
        let mut by_path: HashMap<String, u64> = HashMap::new();
        let mut ambiguous = HashSet::new();
        for ctx in md.contexts.values() {
            if ctx.kind.is_nominal()
                && let Some(p) = namer.path(ctx.addr, 0)
                && by_path.insert(p.clone(), ctx.addr).is_some()
            {
                ambiguous.insert(p);
            }
        }
        for p in &ambiguous {
            by_path.remove(p);
        }
        let mut protocols_by_path: HashMap<String, u64> = HashMap::new();
        let mut ambiguous_protocols = BTreeSet::new();
        for ctx in md.contexts.values() {
            if ctx.kind == ContextKind::Protocol
                && let Some(p) = namer.path(ctx.addr, 0)
                && protocols_by_path.insert(p.clone(), ctx.addr).is_some()
            {
                ambiguous_protocols.insert(p);
            }
        }
        for p in &ambiguous_protocols {
            protocols_by_path.remove(p);
        }
        Types {
            md,
            reader,
            imports,
            namer,
            tf,
            arch,
            objc_interop,
            metadata: HashMap::new(),
            by_metadata: HashMap::new(),
            fields_by_addr,
            by_path,
            ambiguous,
            built: RefCell::new(HashMap::new()),
            in_progress: RefCell::new(HashSet::new()),
            ptr_size: md.ptr_size as i32,
            dispatch: None,
            protocols_by_path,
        }
    }

    /// The dotted path of the local protocol at `addr`, unless another
    /// protocol shares it.
    pub(super) fn unique_protocol_path(&self, addr: u64) -> Option<String> {
        let path = self.namer.path(addr, 0)?;
        (self.protocols_by_path.get(&path) == Some(&addr)).then_some(path)
    }

    /// The local class whose static metadata the static metadata of the
    /// class at `class` names as its superclass.
    pub(super) fn static_superclass(&self, class: u64) -> Option<u64> {
        let meta = *self.metadata.get(&class)?;
        let slot = meta.checked_add(self.md.ptr_size)?;
        if self.reader.bind_slots.contains(&slot) {
            return None;
        }
        let sup = self.word(slot).filter(|&p| p != 0)?;
        self.by_metadata.get(&sup).copied()
    }

    /// The bytes of class metadata from its address point to its end
    /// (`classSize - classAddressPoint`).
    pub(super) fn class_extent(&self, meta: u64) -> Option<i32> {
        let at = meta.checked_add(self.class_flags_offset() + 16)?;
        let size = self.img().read_u32(at)?;
        let point = self.img().read_u32(at.checked_add(4)?)?;
        i32::try_from(size.checked_sub(point)?)
            .ok()
            .filter(|&s| s > 0 && s <= 1 << 20)
    }

    fn img(&self) -> &'a MachoImage<'a> {
        self.reader.img
    }

    /// The byte offset of a class metadata's `flags` word: after `isa`,
    /// `superclass` and, with Objective-C interop, the two cache words and
    /// the `data` word.
    fn class_flags_offset(&self) -> u64 {
        class_flags_offset(self.md.ptr_size, self.objc_interop)
    }

    /// Find every statically laid-out type's metadata and check it points
    /// back at the descriptor. A generic type, one whose metadata needs
    /// runtime initialization, or a class with a resilient superclass, whose
    /// field offsets are only known once the runtime has sized the
    /// superclass, has none.
    pub fn locate_all(&mut self) {
        for ctx in self.md.contexts.values() {
            if let Some(meta) = static_metadata(
                self.img(),
                self.arch,
                self.md.ptr_size,
                self.objc_interop,
                ctx,
            ) {
                self.metadata.insert(ctx.addr, meta);
                self.by_metadata.insert(meta, ctx.addr);
            }
        }
    }

    /// The dotted path of the type at `addr`, unless another type shares it.
    pub(super) fn unique_path(&self, addr: u64) -> Option<String> {
        let path = self.namer.path(addr, 0)?;
        (!self.ambiguous.contains(&path)).then_some(path)
    }

    fn word(&self, at: u64) -> Option<u64> {
        self.img().read_ptr(at)
    }

    /// A struct's `(size, alignment)` from its value witness table.
    fn struct_extent(&self, meta: u64) -> Option<(u32, u32)> {
        let slot = meta.checked_sub(self.md.ptr_size)?;
        if self.reader.bind_slots.contains(&slot) {
            let size = builtin_witness_size(self.imports.get(&slot)?)?;
            return Some((size, size.max(1)));
        }
        let vwt = self.word(slot)?;
        let size = u32::try_from(self.word(vwt.checked_add(VWT_SIZE)?)?).ok()?;
        let flags = self.img().read_u32(vwt.checked_add(VWT_FLAGS)?)?;
        Some((size, (flags & 0xff) + 1))
    }

    /// The local value witness table of the struct or enum at `meta`.
    pub fn local_witness_table(&self, meta: u64) -> Option<u64> {
        let slot = meta.checked_sub(self.md.ptr_size)?;
        if self.reader.bind_slots.contains(&slot) {
            return None;
        }
        self.word(slot)
    }

    fn records(&self, ctx: &Context) -> Option<Vec<(String, Vec<u8>, u64)>> {
        let fd = self.fields_by_addr.get(&ctx.fields?)?;
        if ctx.kind != ContextKind::Enum && fd.records.len() != ctx.num_fields as usize {
            return None;
        }
        let mut out = Vec::new();
        for r in &fd.records {
            let name = r.name.clone()?;
            let (bytes, at) = match r.mangled_type_name {
                Some(at) => (self.reader.mangled_bytes(at)?, at),
                None => (Vec::new(), 0),
            };
            out.push((name, bytes, at));
        }
        Some(out)
    }

    /// The unlace struct of the nominal type at `addr` (built on first use),
    /// `None` when its layout is not static, or it is reached through
    /// [`MAX_NESTING`] layouts still being built.
    pub fn struct_type(&self, addr: u64) -> Option<Rc<Datatype>> {
        if let Some(t) = self.built.borrow().get(&addr) {
            return t.clone();
        }
        let depth = self.in_progress.borrow().len();
        if depth >= MAX_NESTING || !self.in_progress.borrow_mut().insert(addr) {
            return None;
        }
        let t = self.build(addr);
        self.in_progress.borrow_mut().remove(&addr);
        self.built.borrow_mut().insert(addr, t.clone());
        t
    }

    fn build(&self, addr: u64) -> Option<Rc<Datatype>> {
        let ctx = self.md.contexts.get(&addr)?;
        let meta = *self.metadata.get(&addr)?;
        let path = self.unique_path(addr)?;
        if ctx.kind == ContextKind::Enum {
            return self.build_enum(ctx, meta, &path);
        }
        let existing = self.tf.find_by_name(&path).ok().flatten();
        let shell = match existing {
            Some(t) if t.get_metatype() == type_metatype::TYPE_STRUCT && t.get_size() == 0 => t,
            Some(_) => return None,
            None => self.tf.get_type_struct(&path).ok()?,
        };
        match ctx.kind {
            ContextKind::Struct => self.build_struct(ctx, meta, &shell),
            ContextKind::Class => self.build_class(ctx, meta, &shell),
            _ => None,
        }
    }

    /// A payload-less enum as a C enum: its cases, in declaration order, at
    /// the values the runtime gives them (0, 1, …), at the width its value
    /// witness table states (one byte up to 256 cases). The values are codes,
    /// never or-ed together, so a value no case has prints as a number.
    fn build_enum(&self, ctx: &Context, meta: u64, path: &str) -> Option<Rc<Datatype>> {
        if ctx.num_payload_cases != 0 || ctx.num_empty_cases == 0 {
            return None;
        }
        let (size, _) = self.struct_extent(meta)?;
        if !matches!(size, 1 | 2 | 4) {
            return None;
        }
        let records = self.records(ctx)?;
        if records.len() != ctx.num_empty_cases as usize {
            return None;
        }
        if self.tf.find_by_name(path).ok().flatten().is_some() {
            return None;
        }
        let en = self
            .tf
            .get_type_enum_sized(path, size as i32, type_metatype::TYPE_ENUM_UINT)
            .ok()?;
        let values: std::collections::BTreeMap<u64, String> = records
            .iter()
            .enumerate()
            .map(|(i, (name, _, _))| (i as u64, name.clone()))
            .collect();
        self.tf.unlace_set_enum_codes(&en, values).ok()
    }

    fn build_struct(&self, ctx: &Context, meta: u64, shell: &Rc<Datatype>) -> Option<Rc<Datatype>> {
        let (size, align) = self.struct_extent(meta)?;
        if size == 0 || size > 1 << 20 {
            return None;
        }
        let records = self.records(ctx)?;
        let offsets = field_offsets(self.img(), self.md.ptr_size, ctx, meta)?;
        let fields = self.fields(&records, &offsets, size)?;
        self.tf
            .set_fields_struct_raw(
                shell,
                fields,
                Vec::new(),
                size as i32,
                align.min(16) as i32,
                0,
            )
            .ok()
    }

    fn build_class(&self, ctx: &Context, meta: u64, shell: &Rc<Datatype>) -> Option<Rc<Datatype>> {
        let flags = meta.checked_add(self.class_flags_offset())?;
        let size = self.img().read_u32(flags.checked_add(8)?)?;
        let align = (self.img().read_u32(flags.checked_add(12)?)? & 0xffff) + 1;
        if size == 0 || size > 1 << 20 {
            return None;
        }
        let records = self.records(ctx)?;
        let offsets = field_offsets(self.img(), self.md.ptr_size, ctx, meta)?;
        let mut fields = self.superclass_field(ctx.addr, meta);
        let header_end = fields
            .iter()
            .map(|f| (f.offset + f.field_type.get_size()) as u32)
            .max()
            .unwrap_or(0);
        let own = self.fields(&records, &offsets, size)?;
        fields.extend(own.into_iter().filter(|f| f.offset as u32 >= header_end));
        self.tf
            .set_fields_struct_raw(
                shell,
                fields,
                Vec::new(),
                size as i32,
                align.min(16) as i32,
                0,
            )
            .ok()
    }

    /// A local superclass with a static layout embedded as `super` at 0;
    /// otherwise the `isa` word (`Module.C.metadata *` under
    /// `swiftdispatch`, every instance's metadata being the class's or a
    /// subclass's), and for a Swift-native root (no superclass, or the
    /// runtime's `SwiftObject`) the reference counts after it.
    fn superclass_field(&self, class: u64, meta: u64) -> Vec<TypeField> {
        let Some(slot) = meta.checked_add(self.md.ptr_size) else {
            return Vec::new();
        };
        let bound = self.reader.bind_slots.contains(&slot);
        let sup_meta = self.word(slot).filter(|&p| p != 0 && !bound);
        let local = sup_meta.and_then(|m| self.by_metadata.get(&m).copied());
        if let Some(sup) = local
            .and_then(|a| self.struct_type(a))
            .filter(|t| t.get_size() > 0)
        {
            return vec![TypeField::new(0, 0, "super".to_string(), sup)];
        }
        let Some(ptr) = self
            .class_metadata_type(class)
            .and_then(|t| self.pointer_to(t))
            .or_else(|| self.void_ptr())
        else {
            return Vec::new();
        };
        let mut header = vec![TypeField::new(0, 0, "isa".to_string(), ptr)];
        let swift_root = sup_meta.is_none()
            && (!bound
                || self
                    .imports
                    .get(&slot)
                    .is_some_and(|n| n.ends_with("_TtCs12_SwiftObject")));
        if swift_root && let Ok(word) = self.tf.get_base(8, type_metatype::TYPE_UINT) {
            header.push(TypeField::new(1, 8, "refcounts".to_string(), word));
        }
        header
    }

    pub(super) fn void_ptr(&self) -> Option<Rc<Datatype>> {
        let void = self.tf.get_type_void().ok()?;
        self.tf.get_type_pointer(self.ptr_size, void, 1).ok()
    }

    fn unknown(&self, n: u32) -> Option<Rc<Datatype>> {
        match n {
            0 => None,
            1 | 2 | 4 | 8 => self.tf.get_base(n as i32, type_metatype::TYPE_UNKNOWN).ok(),
            n => {
                let byte = self.tf.get_base(1, type_metatype::TYPE_UNKNOWN).ok()?;
                self.tf.get_type_array(n as i32, byte).ok()
            }
        }
    }

    /// The typed fields of a layout: each stored property at its offset,
    /// typed from its mangled name or as the bytes up to the next field.
    fn fields(
        &self,
        records: &[(String, Vec<u8>, u64)],
        offsets: &[u32],
        size: u32,
    ) -> Option<Vec<TypeField>> {
        let mut order: Vec<usize> = (0..records.len()).collect();
        order.sort_by_key(|&i| offsets[i]);
        let mut fields = Vec::new();
        let mut prev_end = 0u32;
        for (k, &i) in order.iter().enumerate() {
            let offset = offsets[i];
            let next = order.get(k + 1).map_or(size, |&j| offsets[j]);
            if offset > size || next < offset {
                return None;
            }
            let hint = next - offset;
            let (name, mangled, at) = &records[i];
            let ty = self
                .field_type(mangled, *at, hint)
                .or_else(|| self.unknown(hint));
            let Some(ty) = ty else { continue };
            let end = offset + ty.get_size() as u32;
            if offset < prev_end || end > size {
                return None;
            }
            prev_end = end;
            fields.push(TypeField::new(i as i32, offset as i32, name.clone(), ty));
        }
        Some(fields)
    }

    fn symbolic(&self) -> Symbolic<'a> {
        Symbolic {
            md: self.md,
            reader: self.reader,
            imports: self.imports,
            abi_names: false,
        }
    }

    /// The node a symbolic reference in a mangled name at `base` stands for.
    pub(super) fn resolve(&self, base: u64, kind: u8, at: usize, value: u64) -> Option<NodeRef> {
        self.symbolic().resolve(base, kind, at, value)
    }

    /// The demangler tree of a local context ([`Symbolic::context_node`]).
    pub(super) fn context_node(&self, addr: u64, depth: usize) -> Option<NodeRef> {
        self.symbolic().context_node(addr, depth)
    }

    fn field_type(&self, mangled: &[u8], at: u64, hint: u32) -> Option<Rc<Datatype>> {
        if mangled.is_empty() {
            return None;
        }
        let resolver = |kind: u8, pos: usize, value: u64| self.resolve(at, kind, pos, value);
        let node = demangle_swift_type(mangled, &resolver)?;
        self.unlace_type(&node, hint, 0)
    }

    /// The unlace type of a demangled Swift type, sized `hint` bytes in its
    /// container, or `None` for one outside the mapping (or wrapped in more
    /// than [`MAX_NESTING`] optionals).
    pub(super) fn unlace_type(
        &self,
        node: &NodeRef,
        hint: u32,
        depth: usize,
    ) -> Option<Rc<Datatype>> {
        if depth > MAX_NESTING {
            return None;
        }
        let inner = if node.kind == Kind::Type {
            node.first()?
        } else {
            node
        };
        let tf = self.tf;
        match inner.kind {
            Kind::Structure | Kind::Class | Kind::Enum => {
                let full = print_full(node)?;
                if let Some(t) = self.known_type(&full, hint) {
                    return Some(t);
                }
                // A Clang-imported type (`__C.CGSize`, `__C.NSString`) is the
                // C type of that name when the image has one (DWARF, the
                // Objective-C pass), inline for a struct, through a pointer
                // for a class.
                if let Some(c_name) = full.strip_prefix("__C.")
                    && let Some(t) = tf
                        .find_by_name(c_name)
                        .ok()
                        .flatten()
                        .filter(|t| t.get_size() > 0)
                {
                    return if inner.kind == Kind::Class {
                        tf.get_type_pointer(self.ptr_size, t, 1).ok()
                    } else {
                        (t.get_size() as u32 <= hint).then_some(t)
                    };
                }
                if inner.kind == Kind::Class {
                    let st = match self.by_path.get(&full) {
                        Some(&addr) => self
                            .struct_type(addr)
                            .or_else(|| tf.get_type_struct(&full).ok())?,
                        None => tf.get_type_struct(&full).ok()?,
                    };
                    return tf.get_type_pointer(self.ptr_size, st, 1).ok();
                }
                let addr = *self.by_path.get(&full)?;
                let t = self.struct_type(addr)?;
                (t.get_size() as u32 <= hint).then_some(t)
            }
            Kind::BoundGenericEnum => {
                let base = print_full(inner.first()?)?;
                if base != "Swift.Optional" {
                    return None;
                }
                let arg = inner.child(1)?.first()?;
                let t = self.unlace_type(arg, hint, depth + 1)?;
                // `nil` lives in a spare bit pattern of the payload (a null
                // pointer, a Bool past 1, ...), so the optional is the payload.
                if has_spare_bits(&t, 0) {
                    return (t.get_size() as u32 <= hint).then_some(t);
                }
                // A payload with no spare bit (an integer, a double, a
                // struct of them) carries a tag byte after it: `nil` is tag 1.
                let payload = t.get_size() as u32;
                if !matches!(
                    t.get_metatype(),
                    type_metatype::TYPE_INT
                        | type_metatype::TYPE_UINT
                        | type_metatype::TYPE_FLOAT
                        | type_metatype::TYPE_STRUCT
                ) || payload == 0
                    || payload + 1 > hint
                {
                    return None;
                }
                let full = print_full(node)?.replace(' ', "");
                let tag = self
                    .tf
                    .get_base_named(1, type_metatype::TYPE_UINT, "uint1")
                    .ok()?;
                let align = t.get_alignment().max(1);
                self.interned_struct_aligned(
                    &full,
                    &[(0, "value", t), (payload as i32, "is_nil", tag)],
                    (payload + 1) as i32,
                    align,
                )
            }
            Kind::BoundGenericStructure => {
                let base = print_full(inner.first()?)?;
                match base.as_str() {
                    "Swift.Array" | "Swift.Dictionary" | "Swift.Set" | "Swift.ContiguousArray" => {
                        let full = print_full(node)?.replace(' ', "");
                        (hint >= 8).then(|| self.storage_struct(&full)).flatten()
                    }
                    "Swift.UnsafePointer"
                    | "Swift.UnsafeMutablePointer"
                    | "Swift.Unmanaged"
                    | "Swift.AutoreleasingUnsafeMutablePointer" => {
                        (hint >= 8).then(|| self.void_ptr()).flatten()
                    }
                    _ => None,
                }
            }
            Kind::BoundGenericClass => {
                let full = print_full(node)?.replace(' ', "");
                let st = tf.get_type_struct(&full).ok()?;
                tf.get_type_pointer(self.ptr_size, st, 1).ok()
            }
            Kind::FunctionType | Kind::NoEscapeFunctionType => {
                (hint >= 16).then(|| self.closure_struct()).flatten()
            }
            Kind::ProtocolList => self
                .existential_type(inner)
                .filter(|t| t.get_size() as u32 <= hint),
            Kind::Metatype => (hint >= 8).then(|| self.void_ptr()).flatten(),
            // A value of a generic parameter's type is passed by address.
            Kind::DependentGenericParamType | Kind::DependentMemberType => {
                (hint >= 8).then(|| self.void_ptr()).flatten()
            }
            // An `inout` argument is the address of the value.
            Kind::InOut => {
                let t = self.unlace_type(inner.first()?, u32::MAX, depth + 1)?;
                (hint >= 8)
                    .then(|| tf.get_type_pointer(self.ptr_size, t, 1).ok())
                    .flatten()
            }
            // A tuple is laid out like a struct of its elements, each at its
            // natural alignment, named `_0`, `_1`, … (the empty tuple is no
            // type at all).
            Kind::Tuple => {
                if inner.children.is_empty() {
                    return None;
                }
                let full = print_full(node)?.replace(' ', "");
                if let Some(t) = self.tf.find_by_name(&full).ok().flatten() {
                    return (t.get_size() as u32 <= hint).then_some(t);
                }
                let mut fields: Vec<(i32, String, Rc<Datatype>)> = Vec::new();
                let mut end = 0u32;
                let mut align = 1u32;
                for (i, e) in inner.children.iter().enumerate() {
                    let ty = e.children.iter().find(|c| c.kind == Kind::Type)?;
                    let t = self.unlace_type(ty, hint, depth + 1)?;
                    let size = t.get_size() as u32;
                    let a = match t.get_metatype() {
                        type_metatype::TYPE_STRUCT => (t.get_alignment().max(1) as u32).min(16),
                        _ => size.clamp(1, 8),
                    };
                    let off = end.div_ceil(a) * a;
                    fields.push((off as i32, format!("_{i}"), t));
                    end = off + size;
                    align = align.max(a);
                }
                let size = end.div_ceil(align) * align;
                if size > hint {
                    return None;
                }
                let shell = self.tf.get_type_struct(&full).ok()?;
                let fields: Vec<TypeField> = fields
                    .into_iter()
                    .enumerate()
                    .map(|(i, (off, n, t))| TypeField::new(i as i32, off, n, t))
                    .collect();
                self.tf
                    .set_fields_struct_raw(&shell, fields, Vec::new(), size as i32, align as i32, 0)
                    .ok()
            }
            _ => None,
        }
    }

    fn known_type(&self, full: &str, hint: u32) -> Option<Rc<Datatype>> {
        use type_metatype::{TYPE_BOOL, TYPE_FLOAT, TYPE_INT, TYPE_UINT};
        let (size, meta) = match full {
            "Swift.Int" | "Swift.Int64" => (8, TYPE_INT),
            "Swift.UInt" | "Swift.UInt64" => (8, TYPE_UINT),
            "Swift.Int32" => (4, TYPE_INT),
            "Swift.UInt32" => (4, TYPE_UINT),
            "Swift.Int16" => (2, TYPE_INT),
            "Swift.UInt16" => (2, TYPE_UINT),
            "Swift.Int8" => (1, TYPE_INT),
            "Swift.UInt8" => (1, TYPE_UINT),
            "Swift.Double" | "CoreGraphics.CGFloat" => (8, TYPE_FLOAT),
            "Swift.Float" => (4, TYPE_FLOAT),
            "Swift.Bool" => (1, TYPE_BOOL),
            "Swift.String" | "Swift.Character" => {
                return (hint >= 16).then(|| self.string_struct(full)).flatten();
            }
            "Swift.UnsafeRawPointer"
            | "Swift.UnsafeMutableRawPointer"
            | "Swift.OpaquePointer"
            | "Swift.ObjectIdentifier"
            | "Swift.AnyObject" => return (hint >= 8).then(|| self.void_ptr()).flatten(),
            _ => return None,
        };
        if size > hint {
            return None;
        }
        self.base(size, meta)
    }

    /// A sized integer or float; the 1-byte integers by their core names,
    /// which an unnamed match would otherwise shadow.
    fn base(&self, size: u32, meta: type_metatype) -> Option<Rc<Datatype>> {
        match (size, meta) {
            (1, type_metatype::TYPE_INT) => self.tf.get_base_named(1, meta, "int1").ok(),
            (1, type_metatype::TYPE_UINT) => self.tf.get_base_named(1, meta, "uint1").ok(),
            _ => self.tf.get_base(size as i32, meta).ok(),
        }
    }

    pub(super) fn interned_struct(
        &self,
        name: &str,
        fields: &[(i32, &str, Rc<Datatype>)],
        size: i32,
    ) -> Option<Rc<Datatype>> {
        self.interned_struct_aligned(name, fields, size, 8)
    }

    fn interned_struct_aligned(
        &self,
        name: &str,
        fields: &[(i32, &str, Rc<Datatype>)],
        size: i32,
        align: i32,
    ) -> Option<Rc<Datatype>> {
        if let Some(t) = self.tf.find_by_name(name).ok().flatten() {
            return Some(t);
        }
        let shell = self.tf.get_type_struct(name).ok()?;
        let fields: Vec<TypeField> = fields
            .iter()
            .enumerate()
            .map(|(i, (off, n, t))| TypeField::new(i as i32, *off, n.to_string(), Rc::clone(t)))
            .collect();
        self.tf
            .set_fields_struct_raw(&shell, fields, Vec::new(), size, align, 0)
            .ok()
    }

    /// `Swift.String` / `Swift.Character`: the count-and-flags word and the
    /// string object (a tagged pointer or a small-string payload).
    fn string_struct(&self, name: &str) -> Option<Rc<Datatype>> {
        let word = self.tf.get_base(8, type_metatype::TYPE_UINT).ok()?;
        let ptr = self.void_ptr()?;
        self.interned_struct(
            name,
            &[(0, "_countAndFlagsBits", word), (8, "_object", ptr)],
            16,
        )
    }

    /// A collection's single storage word (`Swift.Array<Swift.String>`).
    fn storage_struct(&self, name: &str) -> Option<Rc<Datatype>> {
        let ptr = self.void_ptr()?;
        self.interned_struct(name, &[(0, "_storage", ptr)], 8)
    }

    /// `swift.closure`: the function and its context.
    fn closure_struct(&self) -> Option<Rc<Datatype>> {
        let ptr = self.void_ptr()?;
        self.interned_struct(
            "swift.closure",
            &[(0, "function", Rc::clone(&ptr)), (8, "context", ptr)],
            16,
        )
    }

    /// `swift.type_metadata`: the kind word and the descriptor of a struct
    /// or enum.
    pub fn metadata_struct(&self) -> Option<Rc<Datatype>> {
        let word = self.tf.get_base(8, type_metatype::TYPE_UINT).ok()?;
        let ptr = self.void_ptr()?;
        self.interned_struct(
            "swift.type_metadata",
            &[(0, "kind", word), (8, "nominal_type_descriptor", ptr)],
            16,
        )
    }

    /// `swift.class_metadata`: `isa`, `superclass`, with Objective-C
    /// interop the cache and `data` words, then the instance extent, the
    /// descriptor and the ivar destroyer.
    pub fn class_metadata_struct(&self) -> Option<Rc<Datatype>> {
        let ptr = self.void_ptr()?;
        let u32t = self.tf.get_base(4, type_metatype::TYPE_UINT).ok()?;
        let u16t = self.tf.get_base(2, type_metatype::TYPE_UINT).ok()?;
        let mut fields: Vec<(i32, &str, Rc<Datatype>)> = vec![
            (0, "isa", Rc::clone(&ptr)),
            (8, "superclass", Rc::clone(&ptr)),
        ];
        if self.objc_interop {
            fields.push((16, "cache0", Rc::clone(&ptr)));
            fields.push((24, "cache1", Rc::clone(&ptr)));
            fields.push((32, "data", Rc::clone(&ptr)));
        }
        let f = self.class_flags_offset() as i32;
        fields.extend([
            (f, "flags", Rc::clone(&u32t)),
            (f + 4, "instanceAddressPoint", Rc::clone(&u32t)),
            (f + 8, "instanceSize", Rc::clone(&u32t)),
            (f + 12, "instanceAlignMask", Rc::clone(&u16t)),
            (f + 14, "reserved", u16t),
            (f + 16, "classSize", Rc::clone(&u32t)),
            (f + 20, "classAddressPoint", u32t),
            (f + 24, "nominal_type_descriptor", Rc::clone(&ptr)),
            (f + 32, "ivarDestroyer", ptr),
        ]);
        self.interned_struct("swift.class_metadata", &fields, f + 40)
    }

    /// `swift.MetadataResponse`: the metadata and its state, what an
    /// accessor returns in `x0:x1`.
    pub fn metadata_response_struct(&self) -> Option<Rc<Datatype>> {
        let meta = self.metadata_struct()?;
        let ptr = self.tf.get_type_pointer(self.ptr_size, meta, 1).ok()?;
        let word = self.tf.get_base(8, type_metatype::TYPE_UINT).ok()?;
        self.interned_struct(
            "swift.MetadataResponse",
            &[(0, "metadata", ptr), (8, "state", word)],
            16,
        )
    }

    /// `swift.AsyncContext`: the parent context and the function that
    /// resumes it; a function's own frame follows.
    pub fn async_context_struct(&self) -> Option<Rc<Datatype>> {
        let ptr = self.void_ptr()?;
        self.interned_struct(
            "swift.AsyncContext",
            &[(0, "parent", Rc::clone(&ptr)), (8, "resume_parent", ptr)],
            16,
        )
    }

    /// The layout of the table at `table`: `swift.enum_value_witness_table`
    /// when its flags say it has the enum witnesses.
    pub fn table_struct_at(&self, table: u64) -> Option<Rc<Datatype>> {
        let flags = self.reader.img.read_u32(table.checked_add(80)?)?;
        if flags & HAS_ENUM_WITNESSES != 0 {
            self.enum_witness_table_struct()
        } else {
            self.witness_table_struct()
        }
    }

    /// `swift.enum_value_witness_table`: the value witness table, then the
    /// three enum witnesses.
    pub fn enum_witness_table_struct(&self) -> Option<Rc<Datatype>> {
        let fields = self.witness_table_fields(WITNESSES.len())?;
        self.interned_struct("swift.enum_value_witness_table", &fields, 112)
    }

    /// `swift.value_witness_table`.
    pub fn witness_table_struct(&self) -> Option<Rc<Datatype>> {
        let fields = self.witness_table_fields(8)?;
        self.interned_struct("swift.value_witness_table", &fields, 88)
    }

    /// The layout words and the first `witnesses` functions of a table,
    /// each function slot a pointer of the witness's signature.
    fn witness_table_fields(
        &self,
        witnesses: usize,
    ) -> Option<Vec<(i32, &'static str, Rc<Datatype>)>> {
        let ptr = self.void_ptr()?;
        let word = self.tf.get_base(8, type_metatype::TYPE_UINT).ok()?;
        let u32t = self.tf.get_base(4, type_metatype::TYPE_UINT).ok()?;
        let meta = self.metadata_struct().and_then(|t| self.pointer_to(t))?;
        let mut fields: Vec<(i32, &'static str, Rc<Datatype>)> = WITNESSES[..witnesses]
            .iter()
            .enumerate()
            .map(|(i, (n, off))| {
                let f = witness_pointer(self.tf, i, &meta).unwrap_or_else(|| Rc::clone(&ptr));
                (*off as i32, *n, f)
            })
            .collect();
        fields.push((64, "size", Rc::clone(&word)));
        fields.push((72, "stride", word));
        fields.push((80, "flags", Rc::clone(&u32t)));
        fields.push((84, "extraInhabitantCount", u32t));
        fields.sort_by_key(|f| f.0);
        Some(fields)
    }

    /// Build every static layout, type the metadata records, the accessors
    /// and the getters' `self`.
    pub fn emit(&self, regs: Option<&Registers>, out: &mut AnalysisOutput) -> Stats {
        let mut stats = Stats {
            located: self.metadata.len(),
            ..Stats::default()
        };
        let mut addrs: Vec<u64> = self.metadata.keys().copied().collect();
        addrs.sort_unstable();
        let metadata_t = self.metadata_struct();
        let class_metadata_t = self.class_metadata_struct();
        let response_t = self.metadata_response_struct();
        for addr in addrs {
            let Some(ctx) = self.md.contexts.get(&addr) else {
                continue;
            };
            let meta = self.metadata[&addr];
            let Some(path) = self.unique_path(addr) else {
                continue;
            };
            if let Some(t) = self.struct_type(addr) {
                match ctx.kind {
                    ContextKind::Struct => stats.structs += 1,
                    ContextKind::Class => stats.classes += 1,
                    ContextKind::Enum => stats.enums += 1,
                    _ => {}
                }
                let mut i = 0;
                while let Some(f) = t.get_field(i) {
                    if f.name != "super" && f.name != "isa" && f.name != "refcounts" {
                        stats.fields += 1;
                        if f.field_type.get_metatype() != type_metatype::TYPE_UNKNOWN
                            && f.field_type.get_metatype() != type_metatype::TYPE_ARRAY
                        {
                            stats.typed_fields += 1;
                        }
                    }
                    i += 1;
                }
            }
            let (record_t, name) = match ctx.kind {
                ContextKind::Class => (class_metadata_t.clone(), "class_metadata"),
                _ => (metadata_t.clone(), "type_metadata"),
            };
            let own = match ctx.kind {
                ContextKind::Class => self.class_metadata_type(addr),
                _ => None,
            };
            if let Some(t) = own.or_else(|| record_t.clone()) {
                out.swift_types.typed_data.push(TypedDataFact {
                    addr: meta,
                    name: format!("{path}.{name}"),
                    type_: t,
                });
            }
            if ctx.kind != ContextKind::Class
                && let Some((w, t)) = self
                    .local_witness_table(meta)
                    .and_then(|w| Some((w, self.table_struct_at(w)?)))
            {
                out.swift_types.typed_data.push(TypedDataFact {
                    addr: w,
                    name: format!("{path}.value_witness_table"),
                    type_: t,
                });
            }
            // An accessor returns a `MetadataResponse`: the metadata and its
            // state, two words. The bodies `locate_metadata` admits compute the
            // address into the return register and never read the request.
            if let (Some(_), Some(_), Some(ret)) = (ctx.accessor, record_t, response_t.clone()) {
                out.swift_types.prototypes.push(PrototypePieces {
                    name: format!("{path}.type_metadata_accessor"),
                    outtype: Some(ret),
                    intypes: Vec::new(),
                    innames: Vec::new(),
                    first_var_arg_slot: -1,
                    output_storage: None,
                    input_storage: Vec::new(),
                    unlace_library_names: None,
                });
            }
        }
        if let Some(regs) = regs {
            (stats.vtable_getters, stats.witness_getters) = self.lock_getters(regs, out);
        }
        stats
    }

    /// `self` of every class vtable getter, and of every local protocol's
    /// witness getter.
    fn lock_getters(&self, regs: &Registers, out: &mut AnalysisOutput) -> (usize, usize) {
        let mut vtable = 0;
        let mut witness = 0;
        let mut contexts: Vec<&Context> = self.md.contexts.values().collect();
        contexts.sort_by_key(|c| c.addr);
        for ctx in contexts {
            if ctx.kind != ContextKind::Class {
                continue;
            }
            let Some(path) = self.unique_path(ctx.addr) else {
                continue;
            };
            let Some(self_t) = self.self_pointer(ctx.addr, &path) else {
                continue;
            };
            for e in &ctx.vtable {
                let Some(f) = e.impl_addr else { continue };
                if e.kind != MethodKind::Getter
                    || !e.instance
                    || !self.namer.is_code(f)
                    || self.namer.ambiguous_self(f)
                {
                    continue;
                }
                out.swift_types.param_locks.push(ParamLockFact {
                    func_addr: f,
                    index: 0,
                    name: "self".to_string(),
                    reg: regs.self_reg,
                    type_: Rc::clone(&self_t),
                });
                vtable += 1;
            }
        }
        let metadata_ptr = self
            .metadata_struct()
            .and_then(|t| self.tf.get_type_pointer(self.ptr_size, t, 1).ok());
        for c in &self.md.conformances {
            let Target::Direct(p) = c.protocol else {
                continue;
            };
            let Some(proto) = self.md.contexts.get(&p) else {
                continue;
            };
            let (Some(w), super::descriptors::TypeRef::Descriptor(Target::Direct(t))) =
                (c.witness_table, c.type_ref)
            else {
                continue;
            };
            let Some(path) = self.unique_path(t) else {
                continue;
            };
            let Some(self_t) = self.witness_self(t, &path, proto.is_class_bound_protocol()) else {
                continue;
            };
            if !c.witnesses.is_empty() || c.flags & (1 << 17) != 0 {
                continue;
            }
            for (k, (req, _)) in proto.requirements.iter().enumerate() {
                let flags = self.md.requirement_flags.get(req).copied().unwrap_or(0xff);
                if flags & 0xf != 3 || flags & 0x10 == 0 {
                    continue;
                }
                let slot = w.wrapping_add(self.md.ptr_size * (1 + k as u64));
                let Some(&f) = self.md.words.get(&slot) else {
                    continue;
                };
                if !self.namer.is_code(f) || self.namer.ambiguous_self(f) {
                    continue;
                }
                let (Some(mp), Some(vp)) = (metadata_ptr.clone(), self.void_ptr()) else {
                    continue;
                };
                for fact in [
                    ParamLockFact {
                        func_addr: f,
                        index: 0,
                        name: "Self".to_string(),
                        reg: regs.args[0],
                        type_: mp,
                    },
                    ParamLockFact {
                        func_addr: f,
                        index: 1,
                        name: "witness_table".to_string(),
                        reg: regs.args[1],
                        type_: vp,
                    },
                    ParamLockFact {
                        func_addr: f,
                        index: 2,
                        name: "self".to_string(),
                        reg: regs.self_reg,
                        type_: Rc::clone(&self_t),
                    },
                ] {
                    out.swift_types.param_locks.push(fact);
                }
                witness += 1;
            }
        }
        (vtable, witness)
    }

    /// The descriptor of the one type spelled `path`.
    pub(super) fn nominal_at(&self, path: &str) -> Option<u64> {
        self.by_path.get(path).copied()
    }

    /// Whether two local types are spelled `path`.
    pub(super) fn is_ambiguous(&self, path: &str) -> bool {
        self.ambiguous.contains(path)
    }

    /// The `self` a protocol witness of the type at `addr` receives: the
    /// address of the value (`T *` for a struct, `Class **` for a class),
    /// or the class reference itself under a class-bound protocol.
    pub(super) fn witness_self(
        &self,
        addr: u64,
        path: &str,
        class_bound: bool,
    ) -> Option<Rc<Datatype>> {
        let t = self.self_pointer(addr, path)?;
        match self.md.contexts.get(&addr)?.kind {
            ContextKind::Class if !class_bound => self.pointer_to(t),
            _ => Some(t),
        }
    }

    /// A pointer to `t`.
    pub(super) fn pointer_to(&self, t: Rc<Datatype>) -> Option<Rc<Datatype>> {
        self.tf.get_type_pointer(self.ptr_size, t, 1).ok()
    }

    /// The dotted path and type of the global variable a `$s…vp` storage
    /// symbol names (`Module.name`), when its type maps.
    pub fn global_variable(&self, symbol: &str) -> Option<(String, Rc<Datatype>)> {
        let tree = demangle_swift_tree(symbol)?;
        let [entity] = tree.children.as_slice() else {
            return None;
        };
        if entity.kind != Kind::Variable {
            return None;
        }
        let ty = entity.child_of_kind(Kind::Type)?;
        let t = self.unlace_type(ty, u32::MAX, 0)?;
        let name = crate::demangle::swift::name::print_name(&tree)?;
        Some((name, t))
    }

    /// `Type *`: the pointer a class or struct `self` is passed as, and a
    /// payload-less enum's (its C enum); an enum with a payload has none.
    pub(super) fn self_pointer(&self, addr: u64, path: &str) -> Option<Rc<Datatype>> {
        if self.md.contexts.get(&addr)?.kind == ContextKind::Enum {
            let en = self.struct_type(addr).filter(|t| t.is_enum_type())?;
            return self.tf.get_type_pointer(self.ptr_size, en, 1).ok();
        }
        let st = self
            .struct_type(addr)
            .or_else(|| self.tf.find_by_name(path).ok().flatten())
            .or_else(|| self.tf.get_type_struct(path).ok())?;
        if st.get_metatype() != type_metatype::TYPE_STRUCT {
            return None;
        }
        self.tf.get_type_pointer(self.ptr_size, st, 1).ok()
    }
}

/// The symbolic references of the image's mangled type names, resolved to
/// the demangler nodes of the contexts they name.
#[derive(Clone, Copy)]
pub struct Symbolic<'a> {
    pub md: &'a Metadata,
    pub reader: &'a Reader<'a>,
    pub imports: &'a HashMap<u64, String>,
    /// Spell an imported type by its ABI name (`__C.UIActivityType`)
    /// rather than its Swift name (`__C.ActivityType`).
    pub abi_names: bool,
}

impl Symbolic<'_> {
    /// The node a symbolic reference in a mangled name at `base` stands for.
    pub fn resolve(&self, base: u64, kind: u8, at: usize, value: u64) -> Option<NodeRef> {
        let here = base.wrapping_add(at as u64);
        let offset = value as u32 as i32 as i64 as u64;
        match kind {
            0x01 => self.context_node(here.wrapping_add(offset), 0),
            0x02 => {
                let slot = here.wrapping_add(offset);
                if self.reader.bind_slots.contains(&slot) {
                    return imported_node(self.imports.get(&slot)?);
                }
                let target = self.reader.img.read_ptr(slot)?;
                self.context_node(target, 0)
            }
            _ => None,
        }
    }

    /// The demangler tree of a local context: `Type(Structure(Module,
    /// Identifier))` for a nominal type, a `Module` node for a module.
    pub fn context_node(&self, addr: u64, depth: usize) -> Option<NodeRef> {
        if depth > 32 {
            return None;
        }
        let ctx = self.md.contexts.get(&addr)?;
        let parent = || -> Option<NodeRef> {
            match ctx.parent? {
                Target::Direct(p) => self.context_node(p, depth + 1),
                Target::Slot(slot) => imported_node(self.imports.get(&slot)?),
            }
        };
        match ctx.kind {
            ContextKind::Module => Some(Node::text(Kind::Module, ctx.name.clone()?)),
            ContextKind::Anonymous => parent(),
            ContextKind::Extension => {
                demangle_swift_type(ctx.name.as_ref()?.as_bytes(), &|_, _, _| None)
            }
            ContextKind::Class
            | ContextKind::Struct
            | ContextKind::Enum
            | ContextKind::Protocol => {
                let kind = match ctx.kind {
                    ContextKind::Class => Kind::Class,
                    ContextKind::Struct => Kind::Structure,
                    ContextKind::Enum => Kind::Enum,
                    _ => Kind::Protocol,
                };
                let name = match (&ctx.abi_name, self.abi_names) {
                    (Some(abi), true) => abi.clone(),
                    _ => ctx.name.clone().filter(|n| !n.is_empty())?,
                };
                let p = parent()?;
                let p = if p.kind == Kind::Type {
                    Rc::clone(p.first()?)
                } else {
                    p
                };
                Some(mk_type(Node::with(
                    kind,
                    vec![p, Node::text(Kind::Identifier, name)],
                )))
            }
            _ => None,
        }
    }

    /// The demangled spelling of the mangled type name at `at`
    /// (`Swift.Optional<Swift.String>`, `reflfix.Expr`).
    pub fn type_name(&self, at: u64) -> Option<String> {
        let bytes = self.reader.mangled_bytes(at)?;
        if bytes.is_empty() {
            return None;
        }
        let resolver = |kind: u8, pos: usize, value: u64| self.resolve(at, kind, pos, value);
        print_full(&demangle_swift_type(&bytes, &resolver)?)
    }
}

/// The static metadata of the nominal type `ctx` (non-generic, with no
/// runtime initialization, and for a class no resilient superclass) when its
/// accessor returns it and the record points back at the descriptor.
pub fn static_metadata(
    img: &MachoImage,
    arch: object::Architecture,
    ptr_size: u64,
    objc_interop: bool,
    ctx: &Context,
) -> Option<u64> {
    let specific = ctx.flags >> 16;
    if !ctx.kind.is_nominal()
        || ctx.flags & 0x80 != 0
        || specific & 3 != 0
        || (ctx.kind == ContextKind::Class && specific & CLASS_HAS_RESILIENT_SUPERCLASS != 0)
    {
        return None;
    }
    let meta = locate_metadata(img, arch, ctx.accessor?)?;
    let descriptor_slot = match ctx.kind {
        ContextKind::Class => meta.checked_add(class_flags_offset(ptr_size, objc_interop) + 24),
        _ => meta.checked_add(ptr_size),
    }?;
    let kind_ok = match ctx.kind {
        ContextKind::Class => true,
        _ => matches!(img.read_ptr(meta), Some(0x200..=0x202)),
    };
    (kind_ok && img.read_ptr(descriptor_slot) == Some(ctx.addr)).then_some(meta)
}

/// The byte offset of a class metadata's `flags` word: after `isa`,
/// `superclass` and, with Objective-C interop, the two cache words and the
/// `data` word.
fn class_flags_offset(ptr_size: u64, objc_interop: bool) -> u64 {
    let words = if objc_interop { 5 } else { 2 };
    words * ptr_size
}

/// The stored-property offsets of the struct or class `ctx` whose static
/// metadata is at `meta`, from its field offset vector (32-bit entries for a
/// struct, pointer-sized for a class).
pub fn field_offsets(
    img: &MachoImage,
    ptr_size: u64,
    ctx: &Context,
    meta: u64,
) -> Option<Vec<u32>> {
    let vector = meta.checked_add(ctx.field_offset_vector as u64 * ptr_size)?;
    let mut offsets = Vec::new();
    for i in 0..ctx.num_fields as u64 {
        let v = match ctx.kind {
            ContextKind::Struct => img.read_u32(vector.checked_add(4 * i)?)?,
            ContextKind::Class => {
                u32::try_from(img.read_ptr(vector.checked_add(ptr_size * i)?)?).ok()?
            }
            _ => return None,
        };
        offsets.push(v);
    }
    Some(offsets)
}

/// Whether a value of `t` leaves bit patterns unused that Swift's `Optional`
/// spends on `nil` (extra inhabitants): a pointer, a Bool, or a struct with
/// such a field anywhere inside it.
fn has_spare_bits(t: &Datatype, depth: usize) -> bool {
    match t.get_metatype() {
        type_metatype::TYPE_PTR | type_metatype::TYPE_BOOL => true,
        type_metatype::TYPE_STRUCT if depth < MAX_NESTING => (0..t.num_depend())
            .filter_map(|i| t.get_depend(i))
            .any(|f| has_spare_bits(&f, depth + 1)),
        _ => false,
    }
}

/// The type (or module) node an imported descriptor symbol names
/// (`$s7SwiftUI4ViewPMp`, `$s10Foundation4DateVMn`, `$s7SwiftUIMXM`).
pub(super) fn imported_node(import: &str) -> Option<NodeRef> {
    let tree =
        demangle_swift_tree(import).or_else(|| demangle_swift_tree(&format!("_{import}")))?;
    let top = tree.first()?;
    match top.kind {
        Kind::NominalTypeDescriptor | Kind::ProtocolDescriptor => Some(Rc::clone(top.first()?)),
        Kind::ModuleDescriptor => Some(Rc::clone(top.first()?)),
        _ => None,
    }
}
