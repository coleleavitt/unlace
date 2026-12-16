//! (unlace `btftypes`) Type the eBPF map definitions from the object's `.BTF`
//! section. Each `.maps` datasec var becomes a typed data fact at its section
//! offset, carrying the struct the map was declared with (`type`, `key`,
//! `value`, `max_entries` as pointer-to-array fields), so the flow shows the
//! map's shape instead of an untyped blob.
//!
//! Default-OFF (`--option btf_types on`): it changes the output. The BTF
//! type records come from [`crate::loader::btf`], and a type this converter does
//! not handle (unions, bitfields, function types) declines just that map.
//!
//! Known limits: a struct that refers back to itself through a pointer keeps
//! the pointer on the first-built shell, because `set_fields_struct_raw` may
//! re-key the struct. Anonymous structs are named `btf_struct_<id>`.

use std::collections::HashMap;
use std::rc::Rc;

pub mod lines;

use object::{Object, ObjectSection};
use unlace_decomp::dtype::{Datatype, TypeFactory, TypeField, type_metatype};

use crate::loader::btf::{Btf, BtfKind};
use crate::pass::{AnalysisCtx, AnalysisOutput, AnalysisPass, Phase, TypedDataFact};

/// The option id, gated through `analysis_pass_enabled`.
pub const ID: &str = "btf_types";

/// The BTF datasec name prefix that holds eBPF map definitions.
const MAPS_SECTION: &str = ".maps";

pub struct BtfTypesPass;

impl AnalysisPass for BtfTypesPass {
    fn phase(&self) -> Phase {
        Phase::P1
    }

    fn id(&self) -> &'static str {
        ID
    }

    fn run(&self, ctx: &AnalysisCtx) -> AnalysisOutput {
        let mut out = AnalysisOutput::default();
        // The converter completes named structs in the shared type factory, so
        // the pass does nothing unless its option is on, rather than leaving
        // the commit gate to drop the facts after the types are built.
        if !ctx
            .arch
            .unlace_options
            .get::<unlace_decomp::analysisgates::BtfTypes>()
            .0
        {
            return out;
        }
        let Ok(Some(btf)) = crate::loader::btf::from_file(ctx.file) else {
            return out;
        };
        let word: u32 = if ctx.file.is_64() { 8 } else { 4 };
        let mut conv = Converter {
            btf: &btf,
            types: ctx.arch.types(),
            word,
            cache: HashMap::new(),
        };
        for ty in &btf.types {
            let BtfKind::Datasec { vars, .. } = &ty.kind else {
                continue;
            };
            let Some(sec_name) = btf.name(ty.name_off) else {
                continue;
            };
            if !sec_name.starts_with(MAPS_SECTION) {
                continue;
            }
            let Some(section) = ctx.file.section_by_name(sec_name) else {
                continue;
            };
            let base = section.address();
            for var in vars {
                let Some(var_ty) = btf.type_by_id(var.ty) else {
                    continue;
                };
                let BtfKind::Var { target, .. } = &var_ty.kind else {
                    continue;
                };
                let Some(name) = btf.name(var_ty.name_off) else {
                    continue;
                };
                let Some(type_) = conv.ty(*target) else {
                    continue;
                };
                out.typed_data.push(TypedDataFact {
                    addr: base + u64::from(var.offset),
                    name: name.to_owned(),
                    type_,
                });
            }
        }
        out
    }
}

/// Builds unlace data-types from BTF type ids. Results are cached by id, so a
/// type shared by several maps is interned once.
struct Converter<'a> {
    btf: &'a Btf,
    types: &'a dyn TypeFactory,
    word: u32,
    cache: HashMap<u32, Rc<Datatype>>,
}

impl Converter<'_> {
    /// The data-type of BTF type `id`; `None` when it has no unlace form.
    fn ty(&mut self, id: u32) -> Option<Rc<Datatype>> {
        if id == 0 {
            return self.types.get_base(1, type_metatype::TYPE_UNKNOWN).ok();
        }
        if let Some(hit) = self.cache.get(&id) {
            return Some(Rc::clone(hit));
        }
        let built = self.build(id)?;
        self.cache.insert(id, Rc::clone(&built));
        Some(built)
    }

    fn build(&mut self, id: u32) -> Option<Rc<Datatype>> {
        let btf = self.btf;
        let kind = &btf.type_by_id(id)?.kind;
        match kind {
            BtfKind::Int { size, encoding, .. } => {
                let m = if encoding & 4 != 0 {
                    type_metatype::TYPE_BOOL
                } else if encoding & 1 != 0 {
                    type_metatype::TYPE_INT
                } else {
                    type_metatype::TYPE_UINT
                };
                self.types.get_base(*size as i32, m).ok()
            }
            BtfKind::Float { size } => self
                .types
                .get_base(*size as i32, type_metatype::TYPE_FLOAT)
                .ok(),
            BtfKind::Ptr { target } => {
                let pointee = self.ty(*target)?;
                self.types
                    .get_type_pointer(self.word as i32, pointee, self.word)
                    .ok()
            }
            BtfKind::Array { elem, nelems, .. } => {
                let elem = self.ty(*elem)?;
                self.types.get_type_array(*nelems as i32, elem).ok()
            }
            BtfKind::Enum { size, values } | BtfKind::Enum64 { size, values } => {
                let signed = values.iter().any(|v| v.value < 0);
                let m = if signed {
                    type_metatype::TYPE_INT
                } else {
                    type_metatype::TYPE_UINT
                };
                self.types.get_base(*size as i32, m).ok()
            }
            BtfKind::Typedef { target }
            | BtfKind::Volatile { target }
            | BtfKind::Const { target }
            | BtfKind::Restrict { target }
            | BtfKind::TypeTag { target } => self.ty(*target),
            BtfKind::Struct { size, members } => {
                let name = btf
                    .name(btf.type_by_id(id)?.name_off)
                    .map_or_else(|| format!("btf_struct_{id}"), str::to_owned);
                let shell = self.types.get_type_struct(&name).ok()?;
                // Registered before the members, so a member that points back here
                // gets this shell instead of recursing.
                self.cache.insert(id, Rc::clone(&shell));
                let mut fields = Vec::with_capacity(members.len());
                for (i, m) in members.iter().enumerate() {
                    let declined = m.bitfield_size != 0 || m.bit_offset % 8 != 0;
                    let field_ty = if declined { None } else { self.ty(m.ty) };
                    let Some(field_ty) = field_ty else {
                        self.cache.remove(&id);
                        return None;
                    };
                    let field_name = btf.name(m.name_off).unwrap_or("");
                    fields.push(TypeField::new(
                        i as i32,
                        (m.bit_offset / 8) as i32,
                        field_name,
                        field_ty,
                    ));
                }
                let done = self.types.set_fields_struct_raw(
                    &shell,
                    fields,
                    Vec::new(),
                    *size as i32,
                    1,
                    0,
                );
                match done {
                    Ok(full) => Some(full),
                    Err(_) => {
                        self.cache.remove(&id);
                        None
                    }
                }
            }
            // Unions, function types, forward declarations and the datasec and
            // var records themselves have no typed form here.
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
