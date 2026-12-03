//! C declarations for named calls with complete locked prototypes.
use crate::calltargettype::FuncdataCalltargettypeExt;
use crate::dtype::{Datatype, DatatypeKind, type_metatype};
use crate::printc::ArchPrintExt;
use crate::{architecture::Architecture, funcdata::Funcdata};
use std::{collections::BTreeSet, rc::Rc};
use unlace_num::opcodes::OpCode;

#[derive(Default)]
pub struct Declarations {
    pub declarations: Vec<String>,
    pub callwide_prototypes: Vec<crate::callwide::ExportPrototype>,
}

pub fn declarations(arch: &Architecture, fd: &Funcdata) -> Result<Declarations, String> {
    let mut declarations = BTreeSet::new();
    let mut callwide_prototypes = Vec::new();
    if let Some(contract) = crate::callwide::definition_prototype(fd, fd.get_display_name())? {
        callwide_prototypes.push(contract);
    }
    let rt = crate::printc::RealTypeCtx::from_arch(arch, arch.print().out_lang());
    for index in 0..fd.num_calls() {
        let call = fd.get_call_specs(index);
        let Some(op) = fd.obank().get(call.get_op()) else {
            continue;
        };
        if op.is_dead() || op.code() != OpCode::CPUI_CALL {
            continue;
        }
        let name = call.fspec_printed_name(arch.unlace_name_style());
        let wide = crate::callwide::call_prototype(fd, call, &name)?;
        let proto = call.proto();
        // A callee the image defines without a symbol prints under the name
        // unlace made up for it (`sub_11b0`), which no header declares. Its
        // prototype is the one recovered at this call, which is exactly what
        // the body passes, so it is declared even when nothing locked it.
        let entry = call.get_entry_address();
        let unnamed = name == crate::database::unlace_function_name(entry)
            || name == crate::database::ghidra_function_name(entry);
        let locked = proto.has_store() && proto.is_input_locked() && proto.is_output_locked();
        if wide.is_none() && !locked && !unnamed {
            continue;
        }
        let mut bytes = name.bytes();
        if !bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            if wide.is_some() {
                return Err(format!(
                    "callwide: cannot declare the printed call target {name}"
                ));
            }
            continue;
        }
        let has_wide_contract = wide.is_some();
        let mut snapshot = if let Some((snapshot, contract)) = wide {
            callwide_prototypes.push(contract);
            snapshot
        } else if !locked {
            let Some(snapshot) = call_site_prototype(arch, fd, op, proto, &name) else {
                continue;
            };
            snapshot
        } else {
            let mut snapshot = crate::fspec::FuncProto::new();
            snapshot.copy(proto);
            snapshot
        };
        if !has_wide_contract && locked {
            let parked = fd.get_arch().callee_proto_pieces(call.get_entry_address());
            match parked.filter(|pieces| pieces.first_var_arg_slot >= 0) {
                Some(pieces) => {
                    if snapshot
                        .set_pieces(&pieces, None, arch.types(), arch.manage())
                        .is_err()
                    {
                        continue;
                    }
                }
                _ => {
                    if call.format_arity().is_some() {
                        continue;
                    }
                }
            }
        }
        if snapshot.get_output_type().is_some_and(|t| {
            matches!(
                t.get_metatype(),
                type_metatype::TYPE_ARRAY | type_metatype::TYPE_CODE
            )
        }) {
            continue;
        }
        let mut code = Datatype::new(1, type_metatype::TYPE_CODE);
        code.kind = DatatypeKind::Code {
            proto: Some(Rc::new(snapshot)),
        };
        declarations.insert(format!(
            "{};",
            crate::printc::declaration_text(&Rc::new(code), &name, rt.clone())
        ));
    }
    Ok(Declarations {
        declarations: declarations.into_iter().collect(),
        callwide_prototypes,
    })
}

/// The prototype a call site gives an unlocked callee: one parameter per
/// argument the `CALL` passes and its result's type (`void` without one), each
/// with the type the argument or result has here.
fn call_site_prototype(
    arch: &Architecture,
    fd: &Funcdata,
    op: &crate::op::PcodeOp,
    proto: &crate::fspec::FuncProto,
    name: &str,
) -> Option<crate::fspec::FuncProto> {
    let type_of = |vn| fd.vbank().get(vn).map(|v| v.get_type().clone());
    let intypes = (1..op.num_input())
        .map(|i| type_of(op.get_in(i)?))
        .collect::<Option<Vec<_>>>()?;
    let outtype = match op.get_out() {
        Some(out) => type_of(out)?,
        None => arch.types().get_type_void().ok()?,
    };
    let pieces = crate::fspec::PrototypePieces {
        name: name.to_string(),
        outtype: Some(outtype),
        innames: vec![String::new(); intypes.len()],
        intypes,
        first_var_arg_slot: -1,
        ..Default::default()
    };
    let mut snapshot = crate::fspec::FuncProto::new();
    snapshot.copy(proto);
    snapshot
        .set_pieces(&pieces, None, arch.types(), arch.manage())
        .ok()?;
    Some(snapshot)
}

/// The C library functions the printer itself spells as calls, with the
/// declaration the project header gives each: an idiom the body prints as a
/// call (a zero fill as `memset`, a piece copy as `memcpy`) or a builtin user
/// op (`abs`, `labs`, `strlen`, `strcpy`). None of them is a `CALL` with a
/// prototype, so [`declarations`] does not see them. `__SIZE_TYPE__` is the
/// compiler's own `size_t`, so the declaration matches the builtin on any data
/// model.
const PRINTED_LIBRARY_CALLS: [(&str, &str); 6] = [
    ("abs", "int abs(int);"),
    ("labs", "long labs(long);"),
    (
        "memcpy",
        "void *memcpy(void *, const void *, __SIZE_TYPE__);",
    ),
    ("memset", "void *memset(void *, int, __SIZE_TYPE__);"),
    ("strcpy", "char *strcpy(char *, const char *);"),
    ("strlen", "__SIZE_TYPE__ strlen(const char *);"),
];

/// Whether `declaration` is one [`printed_library_calls`] gives: a header that
/// also has the binary's own declaration of the name keeps that one.
pub fn is_printed_library_declaration(declaration: &str) -> bool {
    PRINTED_LIBRARY_CALLS
        .iter()
        .any(|(_, text)| *text == declaration.trim())
}

/// The `(name, declaration)` of each C library function
/// [`PRINTED_LIBRARY_CALLS`] lists that `code` (a printed C body) calls,
/// outside string and character literals and comments. Without a declaration
/// the recompiled body calls an undeclared function.
pub fn printed_library_calls(code: &str) -> Vec<(&'static str, &'static str)> {
    let called = called_identifiers(code);
    PRINTED_LIBRARY_CALLS
        .iter()
        .filter(|(name, _)| called.contains(name))
        .copied()
        .collect()
}

/// The `(name, declaration)` of each user op (a SLEIGH `pcodeop` such as
/// `pavgb`, `cpuid` or `fsin`) that `code`, the printed C body of `fd`, calls
/// under its own name: no header declares one, so without a declaration the
/// recompiled body calls an undeclared function. An op the printer renames
/// (an `_mm_*` intrinsic, a system call) is not called under its own name, so
/// it is not declared, and neither is one of unlace's own builtins (ids from
/// `BUILTIN_STRINGDATA` up), which the recompile prelude defines. Each
/// parameter and the result is the unsigned integer (`long double` for 10
/// bytes) of the operand's size; an op with an operand of another size, with
/// no operand at all, or whose name a library could declare (`_`-prefixed, or
/// a [`PRINTED_LIBRARY_CALLS`] name) is left out.
pub fn userop_declarations(
    arch: &Architecture,
    fd: &Funcdata,
    code: &str,
) -> Vec<(String, String)> {
    let called = called_identifiers(code);
    let scalar = |size: i32| match size {
        1 => Some("unsigned char"),
        2 => Some("unsigned short"),
        4 => Some("unsigned int"),
        8 => Some("unsigned long long"),
        10 => Some("long double"),
        16 => Some("unsigned __int128"),
        _ => None,
    };
    let size_of = |vn| fd.vbank().get(vn).map_or(0, |v| v.get_size());
    let mut out: Vec<(String, String)> = Vec::new();
    for id in fd.obank().iter_code(OpCode::CPUI_CALLOTHER) {
        let Some(op) = fd.obank().get(id).filter(|o| !o.is_dead()) else {
            continue;
        };
        let Some(index) = op
            .get_in(0)
            .and_then(|v| fd.vbank().get(v))
            .and_then(|v| u32::try_from(v.get_offset()).ok())
            .filter(|&i| i < crate::userop::BUILTIN_STRINGDATA)
        else {
            continue;
        };
        let Some(userop) = arch.userops.get_op(index) else {
            continue;
        };
        if userop.get_display() != 0 {
            continue;
        }
        let Ok(name) = std::str::from_utf8(userop.get_name()) else {
            continue;
        };
        let mut bytes = name.bytes();
        if !bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
            || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !called.contains(name)
            || PRINTED_LIBRARY_CALLS.iter().any(|(n, _)| *n == name)
            || out.iter().any(|(n, _)| n == name)
        {
            continue;
        }
        let params = (1..op.num_input())
            .map(|i| scalar(size_of(op.get_in(i)?)))
            .collect::<Option<Vec<_>>>();
        let result = match op.get_out() {
            Some(vn) => scalar(size_of(vn)),
            None => Some("void"),
        };
        let (Some(params), Some(result)) = (params, result) else {
            continue;
        };
        if params.is_empty() && op.get_out().is_none() {
            continue;
        }
        let params = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        out.push((name.to_string(), format!("{result} {name}({params});")));
    }
    out
}

#[cfg(test)]
mod tests;

/// Every identifier `code` follows with `(`, skipping literals and comments.
fn called_identifiers(code: &str) -> BTreeSet<&str> {
    let bytes = code.as_bytes();
    let mut called = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i += 1;
            while i < bytes.len() && bytes[i] != b {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
        } else if code[i..].starts_with("//") {
            i = code[i..].find('\n').map_or(bytes.len(), |n| i + n);
        } else if code[i..].starts_with("/*") {
            i = code[i + 2..].find("*/").map_or(bytes.len(), |n| i + n + 4);
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let after = code[i..].trim_start_matches([' ', '\t']);
            if after.starts_with('(') {
                called.insert(&code[start..i]);
            }
        } else if b.is_ascii_digit() {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    called
}

/// Project-only dependencies; ordinary per-function type inventories stay local.
pub fn type_definitions(arch: &Architecture, fd: &Funcdata) -> Vec<crate::funcreport::TypeInfo> {
    if !arch.print().options.struct_defs() || arch.print().out_lang() != crate::lang::OutLang::C {
        return Vec::new();
    }
    let rt = crate::printc::RealTypeCtx::from_arch(arch, arch.print().out_lang());
    let types = crate::structdefs::referenced_call_types(fd);
    crate::structdefs::dedup_by_name(&types)
        .iter()
        .map(|ty| crate::funcreport::TypeInfo {
            name: ty.get_name().to_string(),
            definition: crate::structdefs::definition_text(ty, rt.clone()),
            size: ty.get_size() as i64,
        })
        .collect()
}

/// The calls through fields of synthesized records `fd` makes, as the project
/// header declares them.
pub fn field_declarations(
    arch: &Architecture,
    fd: &Funcdata,
) -> Vec<crate::calltargettype::FieldDecl> {
    let rt = crate::printc::RealTypeCtx::from_arch(arch, arch.print().out_lang());
    fd.unlace_field_calls()
        .iter()
        .map(|call| crate::calltargettype::FieldDecl {
            record: call.record.clone(),
            field: call.field.clone(),
            declaration: call
                .ty
                .as_ref()
                .map(|ty| crate::printc::declaration_text(ty, &call.field, rt.clone())),
        })
        .collect()
}
