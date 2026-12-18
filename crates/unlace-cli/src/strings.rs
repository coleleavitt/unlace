//! `unlace strings` — the string inventory.
//!
//! ```text
//!   unlace strings <binary> [--json] [--min-length N] [--filter REGEX]
//!                         [--encoding ascii|utf8|utf16|all] [--termination nul|any]
//!                         [--section NAME] [--no-xrefs] [--stack]
//!                         [--mode MODE] [--option N V].. [--isa auto|arm|thumb] [--slice ARCH] [--target T]
//!                         [--sleighpath D]
//!   unlace strings <binary> --decoded [--json] [--function NAME|0xADDR].. [--max-steps N]
//!                         [--run-steps N] [--max-tag N] [--include-static]
//! ```
//!
//! This is the CLI face of the analyzer tier's **existing** string detection: the
//! rows come from [`unlace_analysis::strings::stringinv`], whose ASCII half is
//! the very `StringLiteralPass` scan the engine already runs at load to plant the
//! `char[N]` literals `unlace decompile` prints. Nothing is re-detected here and
//! nothing is committed, so no emitted C changes.
//!
//! What makes it worth running instead of `strings(1)` is the last two columns.
//! `strings(1)` answers "what text is in this file"; the question an analyst
//! actually has is "**which function uses this string**", and unlace can answer it
//! because it already has the reference edges — the same
//! [`unlace_analysis::listing::xrefs`] index behind `unlace xrefs`. Every row carries
//! how many references land anywhere in the literal's extent and the functions
//! they come from, so the triage hop (find the prompt → open its checker) is one
//! command instead of `strings | xxd | grep`.
//!
//! `--encoding utf16` is the second thing `strings(1)` needs a second invocation
//! for and the decompiler needs outright: a UTF-16LE literal read at 1-byte width
//! ends at the NUL after its first character, which is why `LoadLibraryW` renders
//! with a one-character argument.

//! `--encoding utf8` is the other reading of the 1-byte width. The matcher's
//! recognizer is ASCII, so any byte `>= 0x80` ends a run and a literal that opens
//! with a non-ASCII character is reported starting after its last multi-byte
//! sequence — a `_φ( °-°)/ so what was the magical keycombination? ` prompt at
//! 0x2000 came back as `)/ so what was the magical keycombination? ` at 0x200c,
//! with zero references and no owning function, while `unlace xrefs --to 0x2000`
//! answered one. Only the reported address was wrong; decoding the sequences puts
//! the row back on the address the image refers to and the existing reference
//! walk fills the last two columns. It is a superset of the ASCII reading rather
//! than a rival to it, so `all` takes it in place of that reading and a row with
//! no multi-byte content is still reported as `ascii`.
//!
//! `--termination` is the third. The markup pass takes only NUL-ended runs
//! because it plants a `char[N]`, and reporting only those made the inventory
//! answer **zero** on a length-prefixed name table
//! (`\x0cout.js\x06std\x12_0x8ec6b3`, the shape a bundled JS or bytecode payload
//! carries) that `strings(1)` reads in full. The default is therefore `any`,
//! `strings(1)`'s own rule over unlace's address set; `nul` restores the
//! pass-faithful view, and every row says which ending it had.

//! `--decoded` answers a different question, the strings the program computes
//! rather than holds, by emulation (`decoded.rs`).

mod decoded;
mod filter;
mod stack;

use filter::Regex;

use std::collections::BTreeMap;

use unlace_analysis::strings::stringinv::{self, FoundString, Termination};

use crate::args::take_value as take;
use crate::decompile_all::{Args, DriverDefaults, load_program, mode_options_for_binary};
use crate::function_info::{function_json, function_name, owning_function};
use crate::jsonfmt::{Json, dumps_indent2};

/// The parsed command line.
pub(crate) struct StringsArgs {
    binary: String,
    json: bool,
    min_length: usize,
    /// The compiled `--filter`, with the pattern it came from (the JSON echoes it).
    filter: Option<(String, Regex)>,
    ascii: bool,
    utf8: bool,
    utf16: bool,
    encoding_label: String,
    section: Option<String>,
    termination: Termination,
    no_xrefs: bool,
    /// Also report the strings functions build with constant stores.
    stack: bool,
    options: Vec<(String, String)>,
    mode: Option<String>,
    slice: Option<String>,
    target: Option<String>,
    sleighpath: Option<String>,
    isa: Option<unlace_console::engine::ArmIsa>,
    raw: crate::image::RawFlags,
    /// `--decoded`: report the strings emulation recovers instead of the inventory.
    decoded_on: bool,
    decoded: decoded::DecodedArgs,
}

/// A row, ready to render: the recovered literal plus who reaches it.
struct Row {
    found: FoundString,
    /// `static` for a literal in the image, `stack` or `stored` for one a
    /// function builds in place (`--stack`).
    kind: &'static str,
    /// The wire name of the encoding (`found.encoding` cannot say `utf32`).
    encoding: &'static str,
    xrefs_count: usize,
    /// The functions the references come from, `(entry, name)`, address-ordered.
    functions: Vec<(u64, String)>,
}

/// `unlace strings` entry point. Wire as `"strings" => strings::run(rest)`.
pub fn run(argv: &[String]) -> i32 {
    let args = match parse_args(argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            usage();
            return 2;
        }
    };
    match query(&args) {
        Ok(text) => crate::output::emit_with_status(&text, 0),
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

/// Scan, attribute, filter, render — the whole command in one pass.
pub(crate) fn query(args: &StringsArgs) -> Result<String, String> {
    let bytes = args.raw.image(
        &args.binary,
        unlace_analysis::loader::macho_fat::slice_pref(
            args.slice.as_deref(),
            args.target.as_deref(),
        ),
        args.target.as_deref(),
    )?;
    let options =
        mode_options_for_binary(args.mode.as_deref(), &args.binary, args.options.clone())?;
    let _load = crate::loadtime::load_options(&options, args.slice.as_deref(), 1, false).enter();
    if args.decoded_on {
        // The static inventory at its widest, so a decoder that only copies a
        // literal is told apart from one that computes a new string.
        let all = stringinv::Query {
            min_len: 4,
            ascii: true,
            utf8: true,
            utf16: false,
            section: None,
            termination: Termination::Any,
        };
        return with_inventory(&bytes, &args.binary, &all, |file, inv| {
            let texts = inv.strings.into_iter().map(|s| s.text).collect();
            decoded::answer(args, options, file, texts)
        });
    }
    let query = stringinv::Query {
        min_len: args.min_length,
        ascii: args.ascii,
        utf8: args.utf8,
        utf16: args.utf16,
        section: args.section.clone(),
        termination: args.termination,
    };
    with_inventory(&bytes, &args.binary, &query, |file, inv| {
        answer(args, options, file, inv)
    })
}

/// The string inventory of the image `bytes`, scanned where the loader maps it (the
/// relocation-rebased view when there is one), handed to `then` with the object view it
/// was read from.
pub(crate) fn with_inventory<R>(
    bytes: &[u8],
    binary: &str,
    query: &stringinv::Query,
    then: impl FnOnce(&object::File, stringinv::Inventory) -> Result<R, String>,
) -> Result<R, String> {
    let raw = unlace_analysis::loadimage_object::parse_object(bytes)
        .map_err(|e| format!("could not parse {binary}: {e}"))?;
    let view = unlace_analysis::loader::relocrebase::rebased_view(&raw, bytes);
    let (file, scanned) = unlace_analysis::loader::relocrebase::select(raw, bytes, &view);
    let inv = match view
        .as_ref()
        .filter(|v| v.bytes.as_ptr() == scanned.as_ptr())
    {
        Some(view) => stringinv::inventory_in_image(&file, query, &view.ranges),
        None => stringinv::inventory(&file, query),
    };
    then(&file, inv)
}

fn answer(
    args: &StringsArgs,
    options: Vec<(String, String)>,
    file: &object::File,
    inv: stringinv::Inventory,
) -> Result<String, String> {
    if let Some(want) = &args.section
        && !inv
            .regions
            .iter()
            .any(|n| n == want || n.strip_prefix('.') == Some(want.as_str()))
    {
        let mut have: Vec<&str> = inv.regions.iter().map(String::as_str).collect();
        have.dedup();
        let have = if have.is_empty() {
            "the image has no scannable sections".to_string()
        } else {
            format!("have: {}", have.join(", "))
        };
        return Err(format!("no section named {want:?} ({have})"));
    }

    let mut truncated_filter = false;
    let found: Vec<FoundString> = inv
        .strings
        .into_iter()
        .filter(|s| match &args.filter {
            Some((_, re)) => {
                let (hit, gave_up) = re.is_match(&s.text);
                truncated_filter |= gave_up;
                hit
            }
            None => true,
        })
        .collect();

    // The reference edges are the expensive half, so they are skipped when the
    // caller opted out and when nothing survived the filter.
    let rows = if args.no_xrefs || found.is_empty() {
        found
            .into_iter()
            .map(|found| Row {
                kind: "static",
                encoding: found.encoding.as_str(),
                found,
                xrefs_count: 0,
                functions: Vec::new(),
            })
            .collect()
    } else {
        attribute(args, options.clone(), file, found)?
    };
    let mut rows = rows;
    if args.stack {
        rows.extend(built_rows(args, options, &mut truncated_filter)?);
    }

    if truncated_filter {
        eprintln!(
            "warning: --filter hit its backtracking budget on at least one candidate; \
             those rows are reported as non-matching"
        );
    }
    Ok(if args.json {
        format!(
            "{}\n",
            dumps_indent2(&result_json(args, inv.from_segments, &rows))
        )
    } else {
        render_text(args, inv.from_segments, &rows)
    })
}

/// Attach the reference edges: load the program once (the same in-process seam
/// `xrefs` and `decompile-all` use), index every reference, and answer "who
/// reaches this literal" per row.
fn attribute(
    args: &StringsArgs,
    options: Vec<(String, String)>,
    file: &object::File,
    found: Vec<FoundString>,
) -> Result<Vec<Row>, String> {
    let prog = load_program(&load_args(args, options), DriverDefaults::Inventory)?;
    // The inventory, read ONCE. `ConsoleProgram::find_entry_at` rebuilds and
    // linearly scans this whole vector per call, which is a rounding error while
    // no string has an owner and 0.85 s of a 2.5 s answer on an ARM image where
    // 1,792 of them do.
    let inventory: BTreeMap<u64, String> = prog
        .function_entries_canonical()
        .into_iter()
        .map(|e| (e.addr.get_offset(), e.name))
        .collect();
    let seeds: Vec<u64> = inventory.keys().copied().collect();
    let index =
        unlace_analysis::listing::xrefs::build(file, prog.arch(), prog.arch().translate(), &seeds);

    // A name is looked up once per referencing function, not once per row: a
    // prompt string referenced from twenty sites resolves one entry.
    let mut names: BTreeMap<u64, String> = BTreeMap::new();
    Ok(found
        .into_iter()
        .map(|found| {
            let mut xrefs_count = 0usize;
            let mut functions: Vec<(u64, String)> = Vec::new();
            // A reference may land anywhere in the literal, not only on its first
            // byte — `lea rax,[fmt+4]` is still a use of `fmt`.
            for vma in found.addr..found.addr.saturating_add(u64::from(found.byte_len)) {
                for r in index.refs_to(vma) {
                    xrefs_count += 1;
                    let Some(entry) = owning_function(&prog, &index, r.from) else {
                        continue;
                    };
                    if functions.iter().any(|(e, _)| *e == entry) {
                        continue;
                    }
                    let name = names
                        .entry(entry)
                        .or_insert_with(|| function_name(&prog, &inventory, entry))
                        .clone();
                    functions.push((entry, name));
                }
            }
            functions.sort();
            Row {
                kind: "static",
                encoding: found.encoding.as_str(),
                found,
                xrefs_count,
                functions,
            }
        })
        .collect())
}

/// The strings functions build in place, as rows: `--min-length`, `--filter`,
/// `--encoding` and `--section` select among them as among the literals.
fn built_rows(
    args: &StringsArgs,
    options: Vec<(String, String)>,
    truncated_filter: &mut bool,
) -> Result<Vec<Row>, String> {
    if args.section.is_some() {
        return Ok(Vec::new());
    }
    let built = stack::built_strings(load_args(args, options))?;
    Ok(built
        .into_iter()
        .filter(|b| b.char_len >= args.min_length)
        .filter(|b| match b.width {
            1 => args.ascii && (args.utf8 || b.text.is_ascii()),
            2 => args.utf16,
            _ => args.ascii && args.utf8 && args.utf16,
        })
        .filter(|b| match &args.filter {
            Some((_, re)) => {
                let (hit, gave_up) = re.is_match(&b.text);
                *truncated_filter |= gave_up;
                hit
            }
            None => true,
        })
        .map(|b| Row {
            kind: b.kind,
            encoding: b.encoding,
            found: FoundString {
                addr: b.addr,
                text: b.text,
                char_len: b.char_len,
                byte_len: b.byte_len,
                nul_terminated: b.nul_terminated,
                encoding: match b.width {
                    1 if b.encoding == "ascii" => stringinv::Encoding::Ascii,
                    1 => stringinv::Encoding::Utf8,
                    _ => stringinv::Encoding::Utf16,
                },
                section: None,
            },
            xrefs_count: 1,
            functions: vec![b.function],
        })
        .collect())
}

/// The program-load arguments every reference or decompile walk of `args` shares.
fn load_args(args: &StringsArgs, options: Vec<(String, String)>) -> Args {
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
    load
}

// --- rendering ---------------------------------------------------------------

/// Render `text` on one line: the recognizer admits TAB/CR/LF, which would break
/// both the tab-separated rows and any line-oriented reader downstream.
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn optional_str(value: Option<&str>) -> Json {
    value.map_or(Json::Null, |s| Json::Str(s.to_string()))
}

/// Build the `strings --json` document.
fn result_json(args: &StringsArgs, from_segments: bool, rows: &[Row]) -> Json {
    let strings = Json::Array(
        rows.iter()
            .map(|row| {
                let mut fields = vec![
                    ("address".into(), Json::Number(row.found.addr.to_string())),
                    (
                        "address_hex".into(),
                        Json::Str(format!("0x{:x}", row.found.addr)),
                    ),
                    ("text".into(), Json::Str(row.found.text.clone())),
                    (
                        "length".into(),
                        Json::Number(row.found.char_len.to_string()),
                    ),
                    (
                        "byte_length".into(),
                        Json::Number(row.found.byte_len.to_string()),
                    ),
                    (
                        "nul_terminated".into(),
                        Json::Bool(row.found.nul_terminated),
                    ),
                    ("encoding".into(), Json::Str(row.encoding.to_string())),
                    ("section".into(), optional_str(row.found.section.as_deref())),
                    (
                        "xrefs_count".into(),
                        Json::Number(row.xrefs_count.to_string()),
                    ),
                    (
                        "functions".into(),
                        Json::Array(
                            row.functions
                                .iter()
                                .map(|(addr, name)| function_json(name, *addr))
                                .collect(),
                        ),
                    ),
                ];
                if args.stack {
                    fields.insert(2, ("kind".into(), Json::Str(row.kind.to_string())));
                }
                Json::Object(fields)
            })
            .collect(),
    );
    Json::Object(vec![
        ("binary".into(), Json::Str(args.binary.clone())),
        ("encoding".into(), Json::Str(args.encoding_label.clone())),
        (
            "min_length".into(),
            Json::Number(args.min_length.to_string()),
        ),
        (
            "filter".into(),
            optional_str(args.filter.as_ref().map(|(p, _)| p.as_str())),
        ),
        ("section".into(), optional_str(args.section.as_deref())),
        (
            "termination".into(),
            Json::Str(termination_label(args.termination).to_string()),
        ),
        (
            "scanned".into(),
            Json::Str(scanned_label(from_segments).to_string()),
        ),
        ("xrefs".into(), Json::Bool(!args.no_xrefs)),
        ("stack".into(), Json::Bool(args.stack)),
        ("count".into(), Json::Number(rows.len().to_string())),
        ("strings".into(), strings),
    ])
}

/// Which run endings the scan accepted — the other answer to "why is this empty".
fn termination_label(termination: Termination) -> &'static str {
    match termination {
        Termination::Nul => "nul",
        Termination::Any => "any",
    }
}

/// Which address set the scan covered — the answer to "why is this empty".
fn scanned_label(from_segments: bool) -> &'static str {
    if from_segments {
        "segments"
    } else {
        "sections"
    }
}

/// The human surface: a `#` header naming the query, then one tab-separated row
/// per string — address, encoding, length, section, reference count, referencing
/// functions, text. The text is last because it is the only unbounded column.
fn render_text(args: &StringsArgs, from_segments: bool, rows: &[Row]) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let plural = if rows.len() == 1 { "string" } else { "strings" };
    let _ = writeln!(
        out,
        "# {} {plural} in {} ({}, min length {}, termination {}, scanned by {})",
        rows.len(),
        args.binary,
        args.encoding_label,
        args.min_length,
        termination_label(args.termination),
        scanned_label(from_segments)
    );
    for row in rows {
        let functions = if row.functions.is_empty() {
            "-".to_string()
        } else {
            row.functions
                .iter()
                .map(|(_, n)| n.as_str())
                .collect::<Vec<_>>()
                .join(",")
        };
        let kind = if args.stack {
            format!("{}\t", row.kind)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "0x{:x}\t{kind}{}\t{}\t{}\t{}\t{}\t{}",
            row.found.addr,
            row.encoding,
            row.found.char_len,
            row.found.section.as_deref().unwrap_or("-"),
            row.xrefs_count,
            functions,
            escape_text(&row.found.text)
        );
    }
    out
}

// --- argument parsing --------------------------------------------------------

pub(crate) fn parse_args(argv: &[String]) -> Result<StringsArgs, String> {
    let mut binary: Option<String> = None;
    let mut json = false;
    let mut min_length: Option<usize> = None;
    let mut filter: Option<(String, Regex)> = None;
    let mut encoding = "ascii".to_string();
    let mut section: Option<String> = None;
    let mut termination = Termination::Any;
    let mut no_xrefs = false;
    let mut stack = false;
    let mut options: Vec<(String, String)> = Vec::new();
    let mut mode: Option<String> = None;
    let mut slice: Option<String> = None;
    let mut target: Option<String> = None;
    let mut sleighpath: Option<String> = None;
    let mut isa = None;
    let mut decoded_on = false;
    let mut decoded = decoded::DecodedArgs::default();
    let number = |argv: &[String], i: &mut usize, flag: &str| -> Result<u64, String> {
        let v = take(argv, i, flag)?;
        v.parse()
            .map_err(|_| format!("{flag} wants a number, not {v:?}"))
    };

    let mut i = 0;
    let mut raw = crate::image::RawFlags::default();
    while i < argv.len() {
        let a = argv[i].as_str();
        if raw.take(argv, &mut i)? {
            i += 1;
            continue;
        }
        match a {
            "--json" => json = true,
            "--min-length" => {
                let v = take(argv, &mut i, "--min-length")?;
                let n: usize = v
                    .parse()
                    .map_err(|_| format!("--min-length wants a number, not {v:?}"))?;
                if n == 0 {
                    return Err("--min-length must be at least 1".into());
                }
                min_length = Some(n);
            }
            "--filter" => {
                // Compiled here, not at query time: a pattern the matcher cannot
                // parse is a malformed command line (exit 2), not a failed query.
                let pattern = take(argv, &mut i, "--filter")?;
                let re = Regex::compile(&pattern).map_err(|e| format!("--filter: {e}"))?;
                filter = Some((pattern, re));
            }
            "--encoding" => encoding = take(argv, &mut i, "--encoding")?.to_ascii_lowercase(),
            "--section" => section = Some(take(argv, &mut i, "--section")?),
            "--termination" => {
                let v = take(argv, &mut i, "--termination")?.to_ascii_lowercase();
                termination = match v.as_str() {
                    "any" => Termination::Any,
                    "nul" | "null" => Termination::Nul,
                    other => return Err(format!("unknown --termination {other:?} (nul, any)")),
                };
            }
            "--no-xrefs" => no_xrefs = true,
            "--decoded" => decoded_on = true,
            "--function" => decoded.functions.push(take(argv, &mut i, "--function")?),
            "--max-steps" => decoded.total_steps = Some(number(argv, &mut i, "--max-steps")?),
            "--run-steps" => decoded.run_steps = Some(number(argv, &mut i, "--run-steps")?),
            "--max-tag" => decoded.max_tag = Some(number(argv, &mut i, "--max-tag")?),
            "--include-static" => decoded.include_static = true,
            "--stack" => stack = true,
            "--option" => options.push(crate::args::take_option(argv, &mut i)?),
            "--mode" => mode = Some(take(argv, &mut i, "--mode")?),
            "--isa" => isa = unlace_console::engine::ArmIsa::parse(&take(argv, &mut i, "--isa")?)?,
            "--slice" => slice = Some(take(argv, &mut i, "--slice")?),
            "--target" => target = Some(take(argv, &mut i, "--target")?),
            "--sleighpath" => sleighpath = Some(take(argv, &mut i, "--sleighpath")?),
            "-h" | "--help" => {
                usage();
                std::process::exit(0);
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => {
                if binary.is_none() {
                    binary = Some(a.to_string());
                } else {
                    return Err(format!("unexpected argument {a:?}"));
                }
            }
        }
        i += 1;
    }

    let binary = binary.ok_or("strings requires <binary>")?;
    // `--isa` only reaches the reference walk, which `--no-xrefs` skips: refuse
    // the pair rather than accept a decode-mode selection that cannot apply.
    if no_xrefs && isa.is_some() {
        return Err("--isa has no effect with --no-xrefs (no code is decoded)".into());
    }
    // `utf8` implies the 1-byte width, because the UTF-8 reading IS that width
    // with multi-byte sequences decoded — an ASCII-only literal is a UTF-8 one.
    let (ascii, utf8, utf16) = match encoding.as_str() {
        "ascii" => (true, false, false),
        "utf8" => (true, true, false),
        "utf16" => (false, false, true),
        "all" => (true, true, true),
        other => {
            return Err(format!(
                "unknown --encoding {other:?} (ascii, utf8, utf16, all)"
            ));
        }
    };
    let decoded_only = !decoded.functions.is_empty()
        || decoded.total_steps.is_some()
        || decoded.run_steps.is_some()
        || decoded.max_tag.is_some()
        || decoded.include_static;
    if decoded_on && stack {
        return Err("--decoded and --stack are separate reports; pick one".into());
    }
    if decoded_only && !decoded_on {
        return Err(
            "--function, --max-steps, --run-steps, --max-tag and --include-static need --decoded"
                .into(),
        );
    }
    raw.check(target.as_deref())?;
    if raw.on && slice.is_some() {
        return Err("--slice does not apply to --raw-image input".into());
    }
    Ok(StringsArgs {
        binary,
        json,
        // The analyzer's own `MinStringLen.LEN_5`, so an unflagged run reports
        // exactly the inventory the engine marked up.
        min_length: min_length.unwrap_or(5),
        filter,
        ascii,
        utf8,
        utf16,
        encoding_label: encoding,
        section,
        termination,
        no_xrefs,
        stack,
        options,
        mode,
        slice,
        target,
        sleighpath,
        isa,
        raw,
        decoded_on,
        decoded,
    })
}

fn usage() {
    eprintln!(
        "usage: unlace strings <binary> [--json] [--min-length N] [--filter REGEX] \\\n\
         \x20                    [--encoding ascii|utf8|utf16|all] [--termination nul|any] \\\n\
         \x20                    [--section NAME] [--no-xrefs] [--stack] \\\n\
         \x20                    [--mode auto|reliable|aggressive|fast] [--option N V].. \\\n\
         \x20                    [--isa auto|arm|thumb] [--slice ARCH] [--target T] [--sleighpath D] \\\n\
         \x20                   [--raw-image --target T --base VMA --entry VMA]\n\
         \x20      unlace strings <binary> --decoded [--json] [--min-length N] [--filter REGEX] \\\n\
         \x20                    [--function NAME|0xADDR].. [--max-steps N] [--run-steps N] \\\n\
         \x20                    [--max-tag N] [--include-static]\n\
         \n\
         Lists the text the analyzer tier's own matcher finds, each with the\n\
         functions that reference it.  Defaults: ascii, minimum length 5,\n\
         termination any.\n\
         \n\
         --encoding utf16 reads 2-byte little-endian units; a wide Windows literal\n\
         is a one-character string at 1-byte width.\n\
         --encoding utf8 decodes multi-byte sequences at the 1-byte width, so a\n\
         literal opening with a non-ASCII character keeps its true start address\n\
         (and therefore its references) instead of being reported from the byte\n\
         after its last sequence.  `all` uses it in place of the ascii reading;\n\
         a row with no multi-byte content is still reported as ascii.\n\
         --termination nul takes only NUL-ended runs -- exactly the char[N]\n\
         literals the engine marks up.  The default `any` also reports a run\n\
         closed by any other byte, which is what recovers a length-prefixed name\n\
         table; every row carries nul_terminated so the two stay distinguishable.\n\
         --filter takes a POSIX-flavored regex (literals . * + ? | () [] {{n,m}}\n\
         ^ $ \\\\d \\\\w \\\\s and their negations, plus a leading (?i)), matched anywhere\n\
         in the text.\n\
         --no-xrefs skips the reference walk (xrefs_count 0, no functions).\n\
         --stack also decompiles every function with the `stackstring` option and\n\
         reports the strings they build with constant stores (FLOSS's stack\n\
         strings): kind `stack` for a frame buffer, `stored` for memory through\n\
         a pointer, `global` for a global array, at the address of the first\n\
         store, with the function that\n\
         builds it.  Every row then carries a kind column (`static` for a literal\n\
         in the image); --section leaves the built strings out.\n\
         \n\
         --json emits {{binary,encoding,min_length,termination,count,strings:[{{address,\n\
         address_hex,text,length,byte_length,nul_terminated,encoding,section,xrefs_count,\n\
         functions}}]}}; without it, one tab-separated row each.\n\
         \n\
         --decoded emulates the program's p-code to recover strings it computes at\n\
         run time: values functions return (run once per selector value, e.g. a\n\
         Swift enum tag) and bytes decoding loops write, with each string's\n\
         function, selector values, call sites and storage.  --function limits the\n\
         scan to the named functions; --max-steps bounds the whole\n\
         scan (default 50000000 instructions), --run-steps one run (20000),\n\
         --max-tag the selector values tried (255).  Strings already in the image\n\
         are left out unless --include-static."
    );
}

#[cfg(test)]
mod tests;
