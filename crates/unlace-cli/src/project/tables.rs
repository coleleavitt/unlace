//! The analysis `project analyze` stores beside its decompiled functions, in the tables of
//! `unlace idb export-sqlite` (`unlace_project::analysis`). Every row comes from the program
//! the run already loaded and the code paths of the commands that print the same facts:
//! the inventory `unlace functions` lists, the strings `unlace strings` finds, and the
//! reference walk and data pointers `unlace xrefs` reads.

use std::collections::BTreeMap;

use object::Object;
use unlace_analysis::strings::stringinv::{self, Encoding, Termination};
use unlace_console::engine::{ConsoleProgram, EntrySelector};
use unlace_project::BinaryIdentity;
use unlace_project::analysis::{
    Analysis, Export, Function, Import, Name, Segment, StringItem, Xref,
};
use unlace_sleigh::loadimage::section_flags;

use crate::decompile_all::Args;
use crate::function_info::default_function_name;

/// Collect the analysis of `prog`, loaded from `args`, for the project bound to `identity`.
pub(crate) fn collect(prog: &ConsoleProgram, args: &Args, identity: &BinaryIdentity) -> Analysis {
    let entries = prog.function_entries_canonical();
    let mut analysis = Analysis::default();
    let mut by_name: BTreeMap<&str, u64> = BTreeMap::new();
    for e in &entries {
        let addr = e.addr.get_offset();
        let start = prog.output_code_offset(addr);
        let dummy = e.name == default_function_name(prog, addr);
        analysis.functions.push(Function {
            start,
            end: (e.size > 0).then(|| prog.output_code_end_offset(addr + e.size)),
            name: e.name.clone(),
            dummy_name: dummy,
        });
        if !dummy {
            analysis.names.push(Name {
                ea: start,
                name: e.name.clone(),
                is_public: e.binding.as_deref().map(|b| b == "global" || b == "weak"),
                is_weak: e.binding.as_deref().map(|b| b == "weak"),
            });
        }
        for name in std::iter::once(&e.name).chain(&e.aliases) {
            by_name.entry(name.as_str()).or_insert(start);
        }
    }
    for (name, ea, _) in prog.global_data_symbols() {
        analysis.names.push(Name {
            ea,
            name,
            is_public: None,
            is_weak: None,
        });
    }

    analysis.meta = vec![
        (
            "input_file".into(),
            identity.path.clone().unwrap_or_default(),
        ),
        ("input_file_sha256".into(), identity.sha256.clone()),
        ("processor".into(), prog.description().to_string()),
        (
            "producer".into(),
            format!(
                "unlace {}",
                option_env!("UNLACE_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
            ),
        ),
    ];
    if let Some(size) = identity.size {
        analysis
            .meta
            .push(("input_file_size".into(), size.to_string()));
    }
    let metadata = prog.image_metadata();
    if let Some(entry) = metadata.and_then(|m| m.entry) {
        analysis
            .meta
            .push(("entry_point".into(), format!("{entry:#x}")));
    }

    let raw = crate::image::RawFlags {
        on: args.raw_image,
        base: args.base,
        entries: args
            .entry_seeds
            .iter()
            .filter_map(|s| match s {
                EntrySelector::Numeric(a) => Some(*a),
                _ => None,
            })
            .collect(),
    };
    let bytes = raw
        .image(&args.binary, args.slice_pref(), args.target.as_deref())
        .ok();
    let file = bytes
        .as_deref()
        .and_then(|b| unlace_analysis::loadimage_object::parse_object(b).ok());
    let bitness = file
        .as_ref()
        .map(|f| if f.is_64() { "S64Bits" } else { "S32Bits" });
    if let Some(file) = &file {
        analysis
            .meta
            .push(("format".into(), format!("{:?}", file.format())));
    }

    analysis.segments = segments(prog, bitness);

    if let (Some(file), Some(bytes)) = (&file, bytes.as_deref()) {
        for import in file.imports().unwrap_or_default() {
            let name = String::from_utf8_lossy(import.name()).into_owned();
            let module = String::from_utf8_lossy(import.library()).into_owned();
            analysis.imports.push(Import {
                module: (!module.is_empty()).then_some(module),
                ea: by_name.get(name.as_str()).copied(),
                name,
            });
        }
        for export in file.exports().unwrap_or_default() {
            analysis.exports.push(Export {
                ea: export.address(),
                name: String::from_utf8_lossy(export.name()).into_owned(),
            });
        }
        if let Some(entry) = metadata.and_then(|m| m.entry)
            && !analysis.exports.iter().any(|x| x.ea == entry)
            && let Some(f) = analysis.functions.iter().find(|f| f.start == entry)
        {
            analysis.exports.push(Export {
                ea: entry,
                name: f.name.clone(),
            });
        }
        analysis.xrefs = xrefs(prog, file, bytes, &entries);
        analysis.strings = strings(args, bytes);
    }
    analysis
}

/// The loader's sections, or its segments when it publishes no sections.
fn segments(prog: &ConsoleProgram, bitness: Option<&'static str>) -> Vec<Segment> {
    let perm = |flags: u32| {
        let w = if flags & section_flags::READONLY != 0 {
            '-'
        } else {
            'w'
        };
        let x = if flags & section_flags::CODE != 0 {
            'x'
        } else {
            '-'
        };
        format!("r{w}{x}")
    };
    let sections = prog
        .image_metadata()
        .map(|m| m.sections.as_slice())
        .unwrap_or_default();
    if !sections.is_empty() {
        return sections
            .iter()
            .filter(|s| s.flags & section_flags::UNALLOC == 0)
            .map(|s| {
                let class = match s.kind.as_str() {
                    "Text" => "CODE".to_string(),
                    "Data" | "Tls" => "DATA".to_string(),
                    "ReadOnlyData" | "ReadOnlyString" | "ReadOnlyDataWithRel" => {
                        "CONST".to_string()
                    }
                    "UninitializedData" | "UninitializedTls" | "Common" => "BSS".to_string(),
                    other => other.to_ascii_uppercase(),
                };
                let kind = match class.as_str() {
                    "CODE" => "Code",
                    "DATA" | "CONST" => "Data",
                    "BSS" => "Bss",
                    _ => "Norm",
                };
                Segment {
                    start: s.vma,
                    end: s.vma.saturating_add(s.size),
                    name: s.name.clone(),
                    class,
                    perm: Some(perm(s.flags)),
                    bitness,
                    kind,
                }
            })
            .collect();
    }
    prog.segments()
        .into_iter()
        .enumerate()
        .map(|(i, (vma, size, flags))| {
            let code = flags & section_flags::CODE != 0;
            Segment {
                start: vma,
                end: vma.saturating_add(size),
                name: format!("segment{i}"),
                class: if code { "CODE" } else { "DATA" }.to_string(),
                perm: Some(perm(flags)),
                bitness,
                kind: if code { "Code" } else { "Data" },
            }
        })
        .collect()
}

/// Every reference edge of the walk `unlace xrefs` answers from, seeded the same way, and
/// the data-held pointers it reports as `pointer` rows.
fn xrefs(
    prog: &ConsoleProgram,
    file: &object::File,
    bytes: &[u8],
    entries: &[unlace_console::engine::FunctionEntry],
) -> Vec<Xref> {
    let inventory: Vec<u64> = entries.iter().map(|e| e.addr.get_offset()).collect();
    let seeds = unlace_analysis::listing::xrefs::discovery_seeds(
        file,
        &inventory,
        prog.arch()
            .unlace_options
            .get::<unlace_decomp::analysisgates::FuncstartPatterns>()
            .0,
    );
    let index =
        unlace_analysis::listing::xrefs::build(file, prog.arch(), prog.arch().translate(), &seeds);
    let mut rows: Vec<Xref> = index
        .refs()
        .iter()
        .map(|r| Xref {
            from: r.from,
            to: r.to,
            kind: r.kind.as_str(),
        })
        .collect();
    rows.extend(
        unlace_analysis::loader::dataptrs::data_pointers(file, bytes)
            .pointers
            .into_iter()
            .map(|p| Xref {
                from: p.slot,
                to: p.target,
                kind: "pointer",
            }),
    );
    rows
}

/// The inventory `unlace strings` prints (ASCII, at least 5 characters, any ending) plus
/// what its `--encoding utf16` adds.
fn strings(args: &Args, bytes: &[u8]) -> Vec<StringItem> {
    let query = stringinv::Query {
        min_len: 5,
        ascii: true,
        utf8: false,
        utf16: true,
        section: None,
        termination: Termination::Any,
    };
    crate::strings::with_inventory(bytes, &args.binary, &query, |_, inv| {
        Ok(inv
            .strings
            .into_iter()
            .map(|s| StringItem {
                ea: s.addr,
                len: u64::from(s.byte_len),
                width: if s.encoding == Encoding::Utf16 { 2 } else { 1 },
                terminated: s.nul_terminated,
                text: s.text,
                encoding: s.encoding.as_str(),
                section: s.section,
            })
            .collect())
    })
    .unwrap_or_default()
}
