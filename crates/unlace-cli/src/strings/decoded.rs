//! `unlace strings --decoded` — the strings a program computes at run time.
//!
//! The rows come from [`unlace_analysis::strings::emustrings`], which emulates
//! candidate functions on unlace's own p-code ([`unlace_analysis::strings::pcodeemu`]):
//! functions whose result is a string (run once per value of a selector argument such
//! as a Swift enum tag) and functions with a decoding loop together with their
//! callers. This file wires the loaded program into that machine: the calling
//! convention of the architecture, which call targets are imports (answered by a
//! model or treated as unknown), and the static inventory a copy is told apart by.

use std::collections::BTreeMap;

use object::{Object, ObjectSection, SectionKind};
use unlace_analysis::strings::emustrings::{self, Found, Limits, Program, Report};
use unlace_analysis::strings::pcodeemu::{CallConv, Image, Machine, Model, model_for};
use unlace_decomp::fasthash::FxHashSet;

use crate::decompile_all::{Args, DriverDefaults, load_program};
use crate::function_info::{function_json, function_name};
use crate::jsonfmt::{Json, dumps_indent2};

use super::StringsArgs;

/// The `--decoded` bounds a command line can set.
#[derive(Clone, Debug, Default)]
pub(crate) struct DecodedArgs {
    pub(crate) functions: Vec<String>,
    pub(crate) total_steps: Option<u64>,
    pub(crate) run_steps: Option<u64>,
    pub(crate) max_tag: Option<u64>,
    pub(crate) include_static: bool,
}

/// Sections whose functions are import stubs, never followed.
fn is_stub_section(name: &str) -> bool {
    matches!(
        name,
        ".plt"
            | ".plt.sec"
            | ".plt.got"
            | ".iplt"
            | "__stubs"
            | "__auth_stubs"
            | "__picsymbolstub4"
    ) || name.starts_with("__symbol_stub")
}

/// The calling convention of `file`'s architecture, by register name.
fn calling_convention(
    file: &object::File,
    m: &dyn Fn(&str) -> Option<unlace_analysis::strings::pcodeemu::Vn>,
) -> Result<CallConv, String> {
    use object::Architecture as A;
    let names = |list: &[&str]| -> Result<Vec<_>, String> {
        list.iter()
            .map(|n| m(n).ok_or_else(|| format!("the language has no register {n}")))
            .collect()
    };
    let reg = |n: &str| m(n).ok_or_else(|| format!("the language has no register {n}"));
    let be = !file.is_little_endian();
    let conv = match file.architecture() {
        A::X86_64 if file.format() == object::BinaryFormat::Pe => CallConv {
            sp: reg("RSP")?,
            args: names(&["RCX", "RDX", "R8", "R9"])?,
            rets: names(&["RAX", "RDX"])?,
            link: None,
            tls: m("GS_OFFSET"),
            pushes_return: true,
            ptr: 8,
            big_endian: be,
            insn_align: 0,
        },
        A::X86_64 => CallConv {
            sp: reg("RSP")?,
            args: names(&["RDI", "RSI", "RDX", "RCX", "R8", "R9"])?,
            rets: names(&["RAX", "RDX"])?,
            link: None,
            tls: m("FS_OFFSET"),
            pushes_return: true,
            ptr: 8,
            big_endian: be,
            insn_align: 0,
        },
        A::I386 => CallConv {
            sp: reg("ESP")?,
            args: Vec::new(),
            rets: names(&["EAX", "EDX"])?,
            link: None,
            tls: m("GS_OFFSET"),
            pushes_return: true,
            ptr: 4,
            big_endian: be,
            insn_align: 0,
        },
        A::Aarch64 => CallConv {
            sp: reg("sp")?,
            args: names(&["x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7"])?,
            rets: names(&["x0", "x1"])?,
            link: m("x30"),
            tls: None,
            pushes_return: false,
            ptr: 8,
            big_endian: be,
            insn_align: 4,
        },
        A::Arm => CallConv {
            sp: reg("sp")?,
            args: names(&["r0", "r1", "r2", "r3"])?,
            rets: names(&["r0", "r1"])?,
            link: m("lr"),
            tls: None,
            pushes_return: false,
            ptr: 4,
            big_endian: be,
            insn_align: 0,
        },
        A::Riscv64 | A::Riscv32 => CallConv {
            sp: reg("sp")?,
            args: names(&["a0", "a1", "a2", "a3", "a4", "a5", "a6", "a7"])?,
            rets: names(&["a0", "a1"])?,
            link: m("ra"),
            tls: None,
            pushes_return: false,
            ptr: if file.is_64() { 8 } else { 4 },
            big_endian: be,
            insn_align: 0,
        },
        other => {
            return Err(format!(
                "--decoded does not support {other:?} yet (x86, x86-64, AArch64, ARM, RISC-V)"
            ));
        }
    };
    Ok(conv)
}

/// Resolve `--function` selectors (names or `0x` addresses) against the inventory.
fn resolve(selectors: &[String], inventory: &BTreeMap<u64, String>) -> Result<Vec<u64>, String> {
    let mut out = Vec::new();
    for s in selectors {
        if let Some(hex) = s.strip_prefix("0x") {
            let a = u64::from_str_radix(hex, 16).map_err(|_| format!("bad address {s:?}"))?;
            out.push(a);
            continue;
        }
        let hits: Vec<u64> = inventory
            .iter()
            .filter(|(_, n)| *n == s)
            .map(|(a, _)| *a)
            .collect();
        if hits.is_empty() {
            return Err(format!("no function named {s:?}"));
        }
        out.extend(hits);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

pub(crate) fn answer(
    args: &StringsArgs,
    options: Vec<(String, String)>,
    file: &object::File,
    static_texts: FxHashSet<String>,
) -> Result<String, String> {
    let d = &args.decoded;
    let mut load = Args {
        binary: args.binary.clone(),
        json: args.json,
        names: None,
        addrs: Vec::new(),
        no_vars: true,
        max_fn_seconds: 0,
        options,
        func_decls: Vec::new(),
        assertions: Vec::new(),
        assert_strict: false,
        slice: args.slice.clone(),
        target: args.target.clone(),
        sleighpath: args.sleighpath.clone(),
        isa: args.isa,
        raw_image: false,
        base: None,
        ..Args::serial()
    };
    args.raw.apply(&mut load);
    let prog = load_program(&load, DriverDefaults::Inventory)?;
    let entries = prog.function_entries_canonical();
    let inventory: BTreeMap<u64, String> = entries
        .iter()
        .map(|e| (e.addr.get_offset(), e.name.clone()))
        .collect();

    let stub_ranges: Vec<(u64, u64)> = file
        .sections()
        .filter(|s| s.name().is_ok_and(is_stub_section))
        .map(|s| (s.address(), s.address() + s.size()))
        .collect();
    let code_ranges: Vec<(u64, u64)> = file
        .sections()
        .filter(|s| s.kind() == SectionKind::Text)
        .map(|s| (s.address(), s.address() + s.size()))
        .filter(|r| !stub_ranges.contains(r))
        .collect();
    let in_ranges = |r: &[(u64, u64)], a: u64| r.iter().any(|&(lo, hi)| (lo..hi).contains(&a));

    let translate = prog.arch().translate();
    let mgr = translate.manager();
    let data = mgr
        .get_default_data_space()
        .cloned()
        .ok_or("the program has no data space")?;
    let lookup = |n: &str| Machine::register(translate, mgr, n);
    let conv = calling_convention(file, &lookup)?;
    let image = Image::new(translate.loader_rc(), data);
    let mut m = Machine::new(translate, mgr, image, conv)?;

    let mut models: BTreeMap<u64, Model> = BTreeMap::new();
    for e in &entries {
        let a = e.addr.get_offset();
        let model = std::iter::once(&e.name)
            .chain(e.aliases.iter())
            .find_map(|n| model_for(n));
        match model {
            Some(model) => {
                models.insert(a, model);
            }
            None if in_ranges(&stub_ranges, a) => {
                models.insert(a, Model::External);
            }
            None => {}
        }
    }
    m.models = models;
    let follow_ranges = code_ranges.clone();
    m.followable = Box::new(move |a| follow_ranges.iter().any(|&(lo, hi)| (lo..hi).contains(&a)));

    let functions: Vec<u64> = inventory
        .keys()
        .copied()
        .filter(|&a| in_ranges(&code_ranges, a) && !m.models.contains_key(&a))
        .collect();
    let only = resolve(&d.functions, &inventory)?;
    let limits = Limits {
        min_len: args.min_length,
        steps_per_run: d.run_steps.unwrap_or(Limits::default().steps_per_run),
        total_steps: d.total_steps.unwrap_or(Limits::default().total_steps),
        max_tag: d.max_tag.unwrap_or(Limits::default().max_tag),
        ..Limits::default()
    };
    let program = Program {
        functions: &functions,
        static_texts: &static_texts,
        only: &only,
    };
    let mut report = emustrings::recover(&mut m, &program, &limits);
    if !d.include_static {
        report.found.retain(|f| !f.static_text);
    }
    if let Some((_, re)) = &args.filter {
        report.found.retain(|f| re.is_match(&f.text).0);
    }
    let mut names: BTreeMap<u64, String> = BTreeMap::new();
    let mut name = |a: u64| {
        names
            .entry(a)
            .or_insert_with(|| function_name(&prog, &inventory, a))
            .clone()
    };
    Ok(if args.json {
        format!(
            "{}\n",
            dumps_indent2(&report_json(args, &report, &mut name))
        )
    } else {
        render_text(args, &report, &mut name)
    })
}

fn hex_list(v: &[u64]) -> String {
    if v.is_empty() {
        return "-".into();
    }
    v.iter()
        .map(|a| format!("0x{a:x}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// A selector list, with runs of consecutive values written `a-b`.
fn args_text(v: &[u64]) -> String {
    if v.is_empty() {
        return "-".into();
    }
    let mut parts = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let mut j = i;
        while j + 1 < v.len() && v[j + 1] == v[j] + 1 {
            j += 1;
        }
        parts.push(if j > i {
            format!("{}-{}", v[i], v[j])
        } else {
            v[i].to_string()
        });
        i = j + 1;
    }
    parts.join(",")
}

fn counts(report: &Report) -> (usize, usize) {
    let returned = report
        .found
        .iter()
        .filter(|f| f.kind == emustrings::FoundKind::Returned)
        .count();
    (returned, report.found.len() - returned)
}

/// One tab-separated row per string: kind, function, argument values, call sites,
/// storage, representation, text.
fn render_text(args: &StringsArgs, report: &Report, name: &mut dyn FnMut(u64) -> String) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let (returned, decoded) = counts(report);
    let _ = writeln!(
        out,
        "# {} computed strings in {} ({returned} returned, {decoded} decoded; {} functions, \
         {} decoders, {} runs, {} steps{})",
        report.found.len(),
        args.binary,
        report.functions,
        report.decoders.len(),
        report.runs,
        report.steps,
        if report.exhausted {
            ", step budget exhausted"
        } else {
            ""
        }
    );
    for f in &report.found {
        let _ = writeln!(
            out,
            "{}\t{}@0x{:x}\t{}\t{}\t{}\t{}\t{}",
            f.kind.as_str(),
            name(f.function),
            f.function,
            args_text(&f.args),
            hex_list(&f.sites),
            f.storage(),
            f.repr,
            super::escape_text(&f.text)
        );
    }
    out
}

fn found_json(f: &Found, name: &mut dyn FnMut(u64) -> String) -> Json {
    let nums = |v: &[u64]| Json::Array(v.iter().map(|a| Json::Number(a.to_string())).collect());
    Json::Object(vec![
        ("kind".into(), Json::Str(f.kind.as_str().into())),
        ("text".into(), Json::Str(f.text.clone())),
        (
            "function".into(),
            function_json(&name(f.function), f.function),
        ),
        ("args".into(), nums(&f.args)),
        (
            "roots".into(),
            Json::Array(
                f.roots
                    .iter()
                    .map(|&r| function_json(&name(r), r))
                    .collect(),
            ),
        ),
        (
            "call_sites".into(),
            Json::Array(
                f.sites
                    .iter()
                    .map(|a| Json::Str(format!("0x{a:x}")))
                    .collect(),
            ),
        ),
        (
            "location".into(),
            f.location
                .map_or(Json::Null, |a| Json::Str(format!("0x{a:x}"))),
        ),
        ("storage".into(), Json::Str(f.storage().into())),
        ("representation".into(), Json::Str(f.repr.into())),
        ("static".into(), Json::Bool(f.static_text)),
    ])
}

fn report_json(args: &StringsArgs, report: &Report, name: &mut dyn FnMut(u64) -> String) -> Json {
    let (returned, decoded) = counts(report);
    Json::Object(vec![
        ("binary".into(), Json::Str(args.binary.clone())),
        ("count".into(), Json::Number(report.found.len().to_string())),
        ("returned".into(), Json::Number(returned.to_string())),
        ("decoded".into(), Json::Number(decoded.to_string())),
        (
            "functions".into(),
            Json::Number(report.functions.to_string()),
        ),
        (
            "decoders".into(),
            Json::Array(
                report
                    .decoders
                    .iter()
                    .map(|&d| function_json(&name(d), d))
                    .collect(),
            ),
        ),
        ("runs".into(), Json::Number(report.runs.to_string())),
        ("steps".into(), Json::Number(report.steps.to_string())),
        ("exhausted".into(), Json::Bool(report.exhausted)),
        (
            "strings".into(),
            Json::Array(report.found.iter().map(|f| found_json(f, name)).collect()),
        ),
    ])
}

#[cfg(test)]
mod tests;
