//! C declarations for the functions a body names: its call targets and the
//! functions it takes as values.
use crate::calltargettype::FuncdataCalltargettypeExt;
use crate::dtype::{Datatype, DatatypeKind, type_metatype};
use crate::printc::ArchPrintExt;
use crate::{architecture::Architecture, funcdata::Funcdata};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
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
    let live_call = |index| {
        let call = fd.get_call_specs(index);
        let op = fd.obank().get(call.get_op())?;
        (!op.is_dead() && op.code() == OpCode::CPUI_CALL).then_some((call, op))
    };
    let mut sites: BTreeMap<String, Vec<&crate::op::PcodeOp>> = BTreeMap::new();
    for (call, op) in (0..fd.num_calls()).filter_map(live_call) {
        let name = call.fspec_printed_name(arch.unlace_name_style());
        sites.entry(name).or_default().push(op);
    }
    for index in 0..fd.num_calls() {
        let Some((call, op)) = live_call(index) else {
            continue;
        };
        let name = call.fspec_printed_name(arch.unlace_name_style());
        let wide = crate::callwide::call_prototype(fd, call, &name)?;
        let proto = call.proto();
        if std::env::var_os("W2DBG").is_some() { eprintln!("[w2dbg] call {name} wide={} locked={} out={:?}", wide.is_some(), proto.has_store() && proto.is_input_locked() && proto.is_output_locked(), sites[&name].iter().map(|o| o.get_out().map(|v| fd.vbank().get(v).map(|x| x.get_size()))).collect::<Vec<_>>()); }
        // A callee the image defines without a symbol prints under the name
        // unlace made up for it (`sub_11b0`), which no header declares. Its
        // prototype is the one its calls here recover, so it is declared even
        // when nothing locked it.
        let entry = call.get_entry_address();
        let unnamed = name == crate::database::unlace_function_name(entry)
            || name == crate::database::ghidra_function_name(entry);
        let locked = proto.has_store() && proto.is_input_locked() && proto.is_output_locked();
        if wide.is_none() && !locked && !unnamed {
            // A named callee nothing declared (an import no table knows, or a
            // function this body was decompiled without) is still called by
            // that name. Its parameters are unknown, and other call sites may
            // pass other arguments, so it is declared with a list that takes
            // whatever each call passes: `T name(UNLACE_ANY_ARGS);`.
            if is_identifier(&name)
                && let Some(text) = unprototyped_declaration(arch, fd, op, proto, &name, &rt)
            {
                declarations.insert(text);
            }
            continue;
        }
        if !is_identifier(&name) {
            if wide.is_some() {
                return Err(format!(
                    "callwide: cannot declare the printed call target {name}"
                ));
            }
            continue;
        }
        let has_wide_contract = wide.is_some();
        let array_out = if has_wide_contract || locked {
            None
        } else {
            sites[&name]
                .iter()
                .find_map(|op| op.get_out())
                .and_then(|out| fd.vbank().get(out))
                .and_then(|v| array_result_size(v.get_type()))
        };
        let mut snapshot = if let Some((snapshot, contract)) = wide {
            callwide_prototypes.push(contract);
            snapshot
        } else if !locked {
            let Some(snapshot) = call_site_prototype(arch, fd, &sites[&name], proto, &name) else {
                if std::env::var_os("W2DBG").is_some() { eprintln!("[w2dbg] call_site_prototype None for {name}"); }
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
        if std::env::var_os("W2DBG").is_some() { eprintln!("[w2dbg] out type {name}: {:?} size={:?}", snapshot.get_output_type().map(|t| t.get_metatype()), snapshot.get_output_type().map(|t| t.get_size())); }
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
        let mut text = format!(
            "{};",
            crate::printc::declaration_text(&Rc::new(code), &name, rt.clone())
        );
        if let Some(size) = array_out
            && let Some(rest) = text.strip_prefix("void ")
        {
            text = format!("undefined{size} {rest}");
        }
        declarations.insert(text);
    }
    // A function the body names as a value (`qsort(a, n, 0xc, sub_1190)`)
    // prints under its global Symbol's name, which no header declares either.
    for (name, ty) in function_values(fd) {
        if sites.contains_key(&name) || !is_identifier(&name) {
            continue;
        }
        if let Some(text) = function_value_declaration(arch, fd, &ty, &name, &rt) {
            declarations.insert(text);
        }
    }
    // (unlace `importdata`) A data import the body reads through its slot
    // (`fputs(p,stderr)`) or hands on by address (`&stderr`) is another
    // image's object, which no header declares: declared at the one type the
    // body gives it, as the call targets are.
    for (name, types) in arch.print().import_data_references() {
        if sites.contains_key(name) || !is_identifier(name) {
            continue;
        }
        let texts: BTreeSet<String> = types
            .iter()
            .filter(|t| {
                t.get_size() > 0
                    && !matches!(
                        t.get_metatype(),
                        type_metatype::TYPE_CODE | type_metatype::TYPE_VOID
                    )
            })
            .map(|t| format!("{};", crate::printc::declaration_text(t, name, rt.clone())))
            .collect();
        if let [text] = texts.into_iter().collect::<Vec<_>>().as_slice() {
            declarations.insert(text.clone());
        }
    }
    Ok(Declarations {
        declarations: declarations.into_iter().collect(),
        callwide_prototypes,
    })
}

/// The byte size of a result no C declaration can return: a call that leaves a
/// 9..16-byte value in `rdx:rax` (a 16-byte structure of integers,
/// `unsigned __int128`) types its output as a byte array. The callee's own
/// definition prints `undefined16 name(...)`; a callee outside the export had no
/// declaration at all, an implicit one its caller cannot compile against. Such a
/// declaration is spelled with `undefined<N>`, the typedef the header gives that
/// definition.
fn array_result_size(ty: &Datatype) -> Option<i32> {
    (ty.get_metatype() == type_metatype::TYPE_ARRAY && (9..=16).contains(&ty.get_size()))
        .then(|| ty.get_size())
}

/// The prototype the calls `sites` of one unlocked callee give it, the same
/// for each so the header has one declaration: a parameter per argument the
/// first of the calls passing the most passes, and the result of the first call
/// that has one (`void` without one), each with the type it has at that call.
fn call_site_prototype(
    arch: &Architecture,
    fd: &Funcdata,
    sites: &[&crate::op::PcodeOp],
    proto: &crate::fspec::FuncProto,
    name: &str,
) -> Option<crate::fspec::FuncProto> {
    let type_of = |vn| fd.vbank().get(vn).map(|v| v.get_type().clone());
    let widest = sites
        .iter()
        .copied()
        .reduce(|a, b| if b.num_input() > a.num_input() { b } else { a })?;
    let intypes = (1..widest.num_input())
        .map(|i| type_of(widest.get_in(i)?))
        .collect::<Option<Vec<_>>>()?;
    let outtype = match sites.iter().find_map(|op| op.get_out()) {
        Some(out) => {
            let ty = type_of(out)?;
            if array_result_size(&ty).is_some() {
                arch.types().get_type_void().ok()?
            } else {
                ty
            }
        }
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
    if let Err(e) = snapshot.set_pieces(&pieces, None, arch.types(), arch.manage()) {
        if std::env::var_os("W2DBG").is_some() { eprintln!("[w2dbg] set_pieces err {name}: {e:?}"); }
        return None;
    }
    Some(snapshot)
}

/// Whether `name` is a C identifier a declaration can name.
fn is_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The parameter list of a callee whose parameters are unknown: a macro the
/// recompile prelude defines (`decompile_drive.rs (RECOMPILE_ANY_ARGS)`) as
/// nothing before C23 and as `...` from C23 on, where `()` means `(void)`.
pub const ANY_ARGS: &str = "UNLACE_ANY_ARGS";

/// The declaration, `T name(UNLACE_ANY_ARGS);`, of a callee whose parameters
/// nothing declares: `T` is the type the call's result has here (`void`
/// without one). The list ([`ANY_ARGS`]) takes any arguments under every C
/// standard, so every call compiles against it with the arguments it passes.
fn unprototyped_declaration(
    arch: &Architecture,
    fd: &Funcdata,
    op: &crate::op::PcodeOp,
    proto: &crate::fspec::FuncProto,
    name: &str,
    rt: &crate::printc::RealTypeCtx,
) -> Option<String> {
    let outtype = match op.get_out() {
        Some(out) => fd.vbank().get(out)?.get_type().clone(),
        None => arch.types().get_type_void().ok()?,
    };
    any_args_declaration(arch, proto, outtype, name, rt)
}

/// `T name(UNLACE_ANY_ARGS);`, with `proto` the model the declaration is built
/// on.
fn any_args_declaration(
    arch: &Architecture,
    proto: &crate::fspec::FuncProto,
    outtype: Rc<Datatype>,
    name: &str,
    rt: &crate::printc::RealTypeCtx,
) -> Option<String> {
    if matches!(
        outtype.get_metatype(),
        type_metatype::TYPE_ARRAY | type_metatype::TYPE_CODE
    ) {
        return None;
    }
    let pieces = crate::fspec::PrototypePieces {
        name: name.to_string(),
        outtype: Some(outtype),
        first_var_arg_slot: -1,
        ..Default::default()
    };
    let mut snapshot = crate::fspec::FuncProto::new();
    snapshot.copy(proto);
    snapshot
        .set_pieces(&pieces, None, arch.types(), arch.manage())
        .ok()?;
    let mut code = Datatype::new(1, type_metatype::TYPE_CODE);
    code.kind = DatatypeKind::Code {
        proto: Some(Rc::new(snapshot)),
    };
    let text = crate::printc::declaration_text(&Rc::new(code), name, rt.clone());
    // The speller writes an empty parameter list as `(void)`, a prototype
    // taking none; the declaration takes any arguments instead.
    let prototyped = format!("{name}(void)");
    text.contains(&prototyped).then(|| {
        format!(
            "{};",
            text.replacen(&prototyped, &format!("{name}({ANY_ARGS})"), 1)
        )
    })
}

/// The functions `fd` names as values, by printed name, each with its Symbol's
/// code type: a `PTRSUB(spacebase, entry)` whose offset is linked to the start
/// (or the whole) of a function Symbol, which the printer spells as the bare
/// name.
fn function_values(fd: &Funcdata) -> BTreeMap<String, Rc<Datatype>> {
    let mut out: BTreeMap<String, Rc<Datatype>> = BTreeMap::new();
    for id in fd.obank().iter_alive() {
        let Some(op) = fd.obank().get(id) else {
            continue;
        };
        if op.code() != OpCode::CPUI_PTRSUB {
            continue;
        }
        let (Some(base), Some(offset)) = (
            op.get_in(0).and_then(|v| fd.vbank().get(v)),
            op.get_in(1).and_then(|v| fd.vbank().get(v)),
        ) else {
            continue;
        };
        if !base
            .get_type()
            .get_ptr_to()
            .is_some_and(|to| to.get_metatype() == type_metatype::TYPE_SPACEBASE)
        {
            continue;
        }
        let Some(high) = offset.get_high().and_then(|h| fd.high_bank().get(h)) else {
            continue;
        };
        let (Some(name), Some(ty)) = (high.unlace_name(), high.unlace_symbol_type()) else {
            continue;
        };
        // A `-1` offset is the whole-symbol cover, printed as the bare name too.
        if ty.get_metatype() != type_metatype::TYPE_CODE || high.unlace_symbol_offset() > 0 {
            continue;
        }
        let used_as = op.get_out().and_then(|out| value_code_type(fd, out));
        let ty = match (prototyped(ty), used_as) {
            (true, _) | (false, None) => ty.clone(),
            (false, Some(used_as)) => used_as,
        };
        match out.get(name) {
            Some(known) if prototyped(known) => {}
            _ => {
                out.insert(name.to_string(), ty);
            }
        }
    }
    out
}

/// Whether `ty` is a code type with a complete locked prototype.
fn prototyped(ty: &Datatype) -> bool {
    ty.get_code_prototype().is_some_and(|proto| {
        proto.has_store() && proto.is_input_locked() && proto.is_output_locked()
    })
}

/// The prototyped code type the function value `vn` is used as: the type
/// `vn` itself has, or the parameter a call it is passed to declares for it
/// (`qsort`'s `int (*)(const void *, const void *)`).
fn value_code_type(fd: &Funcdata, vn: crate::context::VarnodeId) -> Option<Rc<Datatype>> {
    let code = |ty: &Rc<Datatype>| {
        (ty.get_metatype() == type_metatype::TYPE_PTR)
            .then(|| ty.get_ptr_to())
            .flatten()
            .filter(|to| to.get_metatype() == type_metatype::TYPE_CODE && prototyped(to))
    };
    let v = fd.vbank().get(vn)?;
    if let Some(ty) = code(v.get_type()) {
        return Some(ty);
    }
    v.descend_iter().find_map(|reader| {
        let op = fd.obank().get(reader)?;
        if op.code() != OpCode::CPUI_CALL {
            return None;
        }
        let slot = (1..op.num_input()).find(|&i| op.get_in(i) == Some(vn))? as i32;
        let call = fd.get_call_specs(fd.get_call_specs_index(reader)?);
        let proto = call.proto();
        if !proto.is_input_locked() || proto.num_params() < slot {
            return None;
        }
        code(proto.get_param(slot - 1)?.get_type()?)
    })
}

/// The declaration of a function `fd` names only as a value. It is declared
/// with its Symbol's prototype when that is locked, or else with the
/// prototype of the function-pointer slot the value is passed to, so the
/// argument has the slot's own type. Otherwise nothing states the parameters
/// or the result, and it is declared as C declares a function it has not
/// seen, `int name(UNLACE_ANY_ARGS);`, which passes to a callee declared with
/// any arguments.
fn function_value_declaration(
    arch: &Architecture,
    fd: &Funcdata,
    ty: &Rc<Datatype>,
    name: &str,
    rt: &crate::printc::RealTypeCtx,
) -> Option<String> {
    if prototyped(ty) {
        return Some(format!(
            "{};",
            crate::printc::declaration_text(ty, name, rt.clone())
        ));
    }
    let int = arch.types().get_base(4, type_metatype::TYPE_INT).ok()?;
    any_args_declaration(arch, fd.get_func_proto(), int, name, rt)
}

/// Whether `declaration` (as [`declarations`] gives it) declares `name` with
/// unknown parameters ([`ANY_ARGS`]).
pub fn is_unprototyped_declaration(declaration: &str, name: &str) -> bool {
    declaration.contains(&format!("{name}({ANY_ARGS})"))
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
