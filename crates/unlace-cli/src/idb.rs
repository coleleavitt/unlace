//! IDA databases (`.idb`, `.i64`) as a source of knowledge and of bytes.
//!
//! `unlace idb info|list|import` read one with `unlace-idb`, whose type strings unlace's TIL
//! reader (`unlace_til`) renders as C; [`knowledge`] turns its
//! functions, names, prototypes, local types and comments into `--assert`
//! directives, so a project file, a direct decompile of the database and the
//! `unlace` crate's `from_idb` all reach the engine through the existing
//! `function` / `prototype` / `typedef` / `comment` path. A type C cannot spell
//! (a register-located `__usercall` signature) is left out.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use unlace_analysis::protos::til;
use unlace_idb::{CommentKind, Database, Function, Load, LocalType};
use unlace_project::{BinaryIdentity, Project};

use crate::args::take_value;

pub(crate) mod export_sqlite;
mod standard;
#[cfg(test)]
mod tests;

const USAGE: &str = "usage: unlace idb <info|list|import|export-sqlite> <db.i64|db.idb> ...\n\
\n\
  unlace idb info <db> [--json]\n\
      processor, the SLEIGH target it maps to, bitness, input file hashes, segments, counts\n\
  unlace idb list <db> [functions|segments|names|comments|types|entries] [--json|--jsonl]\n\
      one kind of record (functions by default)\n\
  unlace idb import <db> [--project FILE | --binary BIN] [--no-types] [--no-comments] [--force] [--json]\n\
      store the database's functions, names, prototypes, local types and comments in a\n\
      project file: FILE (existing), else <BIN>.unlace bound to BIN, else <db>.unlace bound\n\
      to the database itself (for 'unlace decompile <db> --project <db>.unlace')\n\
  unlace idb export-sqlite <db> <out.sqlite> [--force] [--pseudocode-dir DIR | --pseudocode-project FILE]\n\
      [--json|--jsonl]\n\
      write the database to SQLite in idb-rs's export-sqlite schema: meta, segments,\n\
      functions, function_chunks, function_regvars, names, comments, imports, exports,\n\
      heads, strings, xrefs, netnodes, the local types (tils, til_*), pseudocode (from a\n\
      Hex-Rays dump DIR of '// name @ 0xEA' .c files, or unlace's own output from the latest\n\
      'project analyze' run in FILE) and export_errors; prints rows per table\n\
\n\
  decompile, functions and map also take a database in place of a binary: when the file the\n\
  database was made from sits beside it (same SHA-256), that file is decompiled with the\n\
  database's knowledge; --raw-database loads the database's own segments instead.\n\
\n\
  --json roots: info {path,processor,target,address_bits,bitness,big_endian,version,file_format,\n\
  compiler,input,image_base,segments,counts,errors}; list {kind,records}; import {project,binary,\n\
  stored,counts,skipped}; export-sqlite {path,output,tables,errors}. --jsonl prints one record\n\
  per line.";

/// Does the file at `path` start like an IDA database?
pub(crate) fn is_database_file(path: &str) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && Database::is_database(&magic)
}

/// The database at `path` with its bytes, read once per process: a direct load parses it
/// for its arguments, its name lookups and its segments.
fn cached(path: &str) -> Result<std::sync::Arc<Database>, String> {
    cached_with(path, true)
}

/// [`cached`], with the segments' bytes only when `memory` is set (a database read
/// with them also answers for one read without).
fn cached_with(path: &str, memory: bool) -> Result<std::sync::Arc<Database>, String> {
    use std::sync::{Arc, Mutex, OnceLock};
    type Read = BTreeMap<(String, bool), Arc<Database>>;
    static CACHE: OnceLock<Mutex<Read>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    let hit = |c: &Read| {
        c.get(&(path.to_string(), true))
            .or_else(|| {
                (!memory)
                    .then(|| c.get(&(path.to_string(), false)))
                    .flatten()
            })
            .cloned()
    };
    if let Some(db) = cache.lock().ok().and_then(|c| hit(&c)) {
        return Ok(db);
    }
    let db = Arc::new(open(path, memory)?);
    if let Ok(mut c) = cache.lock() {
        c.insert((path.to_string(), memory), Arc::clone(&db));
    }
    Ok(db)
}

/// The entry of the function called `name`: its IDA name, else that name spelled as a C
/// identifier when exactly one function's name spells that way.
fn find_function(db: &Database, path: &str, name: &str) -> Result<u64, String> {
    if let Some(f) = db.functions.iter().find(|f| f.name == name) {
        return Ok(f.start);
    }
    let spelled: Vec<&Function> = db
        .functions
        .iter()
        .filter(|f| c_identifier(&f.name) == name)
        .collect();
    match spelled.as_slice() {
        [f] => Ok(f.start),
        [] => Err(format!(
            "{path}: the database has no function named {name:?}"
        )),
        many => Err(format!(
            "{path}: {name:?} is the C spelling of {} functions ({}); name one by its IDA name",
            many.len(),
            many.iter()
                .map(|f| format!("{:?} at {:#x}", f.name, f.start))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// `decompile <db> <name>`: the function's entry as the `0x` address a raw load selects by.
pub(crate) fn function_address(path: &str, name: &str) -> Result<String, String> {
    let db = cached(path)?;
    find_function(&db, path, name).map(hex)
}

/// Rewrite the arguments of a command given a database in place of a binary into a raw
/// load of its segments: `--raw-image --target --base`, `--entry` per function (not for
/// `decompile` and `map`, which select one), `--functions` names as `--addr`es, and the knowledge
/// as `--assert @FILE` (a temporary file pushed onto `temp`). Arguments that already say
/// `--raw-image` (a `--jobs` worker's) are left alone.
pub(crate) fn prepare_args(
    sub: &str,
    args: &mut Vec<String>,
    temp: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let Some(path) = args.first().cloned() else {
        return Ok(());
    };
    if args.iter().any(|a| a == "--raw-image") {
        return Ok(());
    }
    let raw_database = match args.iter().position(|a| a == "--raw-database") {
        Some(i) => {
            args.remove(i);
            true
        }
        None => false,
    };
    let selection = Selection {
        types: true,
        comments: false,
    };
    let meta = cached_with(&path, false)?;
    let binary = (!raw_database && !project_bound_to(args, &path))
        .then(|| beside_binary(&meta, &path))
        .flatten()
        .filter(|b| std::fs::read(b).is_ok_and(|bytes| loads_alike(&meta, &bytes)));
    if let Some(binary) = binary {
        let k = for_binary(&meta, knowledge(&meta, selection));
        args[0] = binary.display().to_string();
        respell_selectors(&meta, sub, args);
        push_knowledge(&path, &k, args, temp)?;
        eprintln!(
            "[unlace idb] {path}: decompiling {} (the file the database was made from, same \
             SHA-256) with the database's {} directives; --raw-database loads the database's \
             segments instead",
            binary.display(),
            k.directives.len()
        );
        return Ok(());
    }
    let db = cached(&path)?;
    if matches!(sub, "decompile" | "map")
        && let Some(note) = args.get(1).and_then(|a| interior_note(&db, a))
    {
        eprintln!("{note}");
    }
    let value = |args: &[String], flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let target = match value(args.as_slice(), "--target") {
        Some(target) => target,
        None => {
            let target = sleigh_target(&db.info.processor, db.info.bitness, db.info.big_endian)
                .ok_or_else(|| {
                    format!(
                        "{path}: unlace has no SLEIGH target for IDA processor {:?}; pass --target",
                        db.info.processor
                    )
                })?;
            args.extend(["--target".to_string(), target.clone()]);
            target
        }
    };
    let base = db
        .memory
        .first()
        .map(|run| run.start)
        .or_else(|| db.segments.first().map(|s| s.start))
        .ok_or_else(|| format!("{path}: the database maps no segment"))?;
    args.push("--raw-image".to_string());
    args.extend(["--base".to_string(), hex(base)]);
    if let Some(i) = args.iter().position(|a| a == "--functions")
        && let Some(names) = args.get(i + 1).cloned()
    {
        args.drain(i..i + 2);
        let names: Vec<&str> = names
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .collect();
        if names.is_empty() {
            return Err("--functions names no function".to_string());
        }
        for name in names {
            let address = find_function(&db, &path, name)?;
            args.extend(["--addr".to_string(), hex(address)]);
        }
    }
    let seeded = args.iter().any(|a| a == "--entry" || a == "--addr");
    if !matches!(sub, "decompile" | "map") && !seeded {
        for f in &db.functions {
            args.extend(["--entry".to_string(), hex(f.start)]);
        }
    }
    let k = knowledge(&db, selection);
    push_knowledge(&path, &k, args, temp)?;
    eprintln!(
        "[unlace idb] {path}: {} {}-bit as {target}, {} segments, {} functions, {} directives",
        db.info.processor,
        db.info.bitness,
        db.memory.len(),
        db.functions.len(),
        k.directives.len()
    );
    Ok(())
}

/// Pass the knowledge's directives as one `--assert @FILE` (a temporary file
/// pushed onto `temp`).
fn push_knowledge(
    path: &str,
    k: &Knowledge,
    args: &mut Vec<String>,
    temp: &mut Vec<PathBuf>,
) -> Result<(), String> {
    if k.directives.is_empty() {
        return Ok(());
    }
    let mut text = k.directives.join("\n");
    text.push('\n');
    let file = crate::scratchfile::write("unlace-idb", path, "assert", text.as_bytes())?;
    args.extend(["--assert".to_string(), format!("@{}", file.display())]);
    temp.push(file);
    Ok(())
}

/// The knowledge as directives on the file the database was made from: a function
/// IDA put in its synthesized extern segment has no bytes in that file, where the
/// import of that name stands for it, so it is declared by name only (its
/// prototype bound to the name, no `function` directive, and a `callee` naming it
/// by name).
fn for_binary(db: &Database, mut k: Knowledge) -> Knowledge {
    let externs: BTreeMap<u64, &str> = db
        .functions
        .iter()
        .filter(|f| {
            db.segments
                .iter()
                .any(|s| s.kind == "xtrn" && s.start <= f.start && f.start < s.end)
        })
        .filter(|f| f.named && usable_name(&f.name))
        .map(|f| (f.start, f.name.as_str()))
        .collect();
    if externs.is_empty() {
        return k;
    }
    k.directives = k
        .directives
        .into_iter()
        .filter_map(|d| {
            let (kind, rest) = d.split_once(' ')?;
            let (target, tail) = rest.split_once(' ').unwrap_or((rest, ""));
            let start = target
                .split(['-', '='])
                .next()
                .and_then(|a| a.strip_prefix("0x"))
                .and_then(|a| u64::from_str_radix(a, 16).ok());
            let callee = tail
                .strip_prefix("0x")
                .and_then(|a| u64::from_str_radix(a, 16).ok())
                .and_then(|a| externs.get(&a))
                .filter(|_| kind == "callee");
            if let Some(name) = callee {
                return Some(format!("callee {target} {name}"));
            }
            match (kind, start.and_then(|a| externs.get(&a))) {
                ("function", Some(_)) => None,
                ("noreturn", Some(name)) => Some(format!("noreturn {name}")),
                ("prototype", Some(name)) => Some(format!("prototype {name} {tail}")),
                _ => Some(d),
            }
        })
        .collect();
    k
}

/// On the binary the database was made from, a selector naming a function by
/// the C spelling of its IDA name (`foo_bar` for `foo.bar`), which the binary's
/// symbols do not carry, as that function's entry: `--functions` names as
/// `--addr`es, and the function `decompile` and `map` take.
fn respell_selectors(db: &Database, sub: &str, args: &mut Vec<String>) {
    let respelled = |name: &str| {
        (!db.functions.iter().any(|f| f.name == name))
            .then(|| find_function(db, "", name).ok())
            .flatten()
    };
    if matches!(sub, "decompile" | "map")
        && let Some(name) = args.get(1).filter(|a| !a.starts_with('-'))
        && let Some(address) = respelled(name)
    {
        args[1] = hex(address);
    }
    let Some(i) = args.iter().position(|a| a == "--functions") else {
        return;
    };
    let Some(names) = args.get(i + 1).cloned() else {
        return;
    };
    let mut kept = Vec::new();
    let mut addrs = Vec::new();
    for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        match respelled(name) {
            Some(address) => addrs.push(hex(address)),
            None => kept.push(name),
        }
    }
    if addrs.is_empty() {
        return;
    }
    if kept.is_empty() {
        args.drain(i..i + 2);
    } else {
        args[i + 1] = kept.join(",");
    }
    for address in addrs {
        args.extend(["--addr".to_string(), address]);
    }
}

/// Does `--project` name a project bound to the database itself (`idb import`
/// without `--binary`)? Its directives are for the database's own load.
fn project_bound_to(args: &[String], db_path: &str) -> bool {
    let Some(project) = args
        .iter()
        .rposition(|a| a == "--project")
        .and_then(|i| args.get(i + 1))
    else {
        return false;
    };
    let Ok(bound) = Project::open(Path::new(project)).and_then(|p| p.binary()) else {
        return false;
    };
    BinaryIdentity::of_file(Path::new(db_path)).is_ok_and(|id| id.sha256 == bound.sha256)
}

/// Does the normal loader map `bytes` (the file the database was made from) at
/// the database's addresses? Only an object file it parses itself qualifies,
/// and every segment of the database but its synthesized extern one must lie in
/// one of the file's segments or sections: a database IDA rebased, or one of
/// headerless bytes, keeps its own segments.
fn loads_alike(db: &Database, bytes: &[u8]) -> bool {
    use object::{Object, ObjectSection, ObjectSegment};
    if !crate::rawfront::is_object(bytes) {
        return false;
    }
    let Ok(file) = unlace_analysis::loadimage_object::parse_object(bytes) else {
        return false;
    };
    let ranges: Vec<(u64, u64)> = file
        .segments()
        .map(|s| (s.address(), s.size()))
        .chain(
            file.sections()
                .map(|s| (s.address(), s.size()))
                .filter(|&(address, _)| address != 0),
        )
        .filter(|&(_, size)| size > 0)
        .collect();
    let mut mapped = db
        .segments
        .iter()
        .filter(|s| s.kind != "xtrn" && s.end > s.start)
        .peekable();
    mapped.peek().is_some()
        && mapped.all(|s| {
            ranges
                .iter()
                .any(|&(address, size)| address <= s.start && s.start - address < size)
        })
}

/// The file the database was made from, when it sits beside the database
/// (named as the database without its extension, or as IDA recorded the input)
/// and its size and SHA-256 are the ones the database recorded.
fn beside_binary(db: &Database, path: &str) -> Option<PathBuf> {
    let want = db.info.input_sha256.as_deref()?.to_ascii_lowercase();
    let db_path = Path::new(path);
    let dir = db_path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut candidates = Vec::new();
    if let Some(stem) = db_path.file_stem() {
        candidates.push(dir.join(stem));
    }
    if let Some(input) = &db.info.input_file
        && let Some(name) = Path::new(&input.replace('\\', "/")).file_name()
    {
        candidates.push(dir.join(name));
    }
    candidates.into_iter().find(|c| {
        c.is_file()
            && db
                .info
                .input_size
                .is_none_or(|size| std::fs::metadata(c).is_ok_and(|m| m.len() == size))
            && BinaryIdentity::of_file(c).is_ok_and(|id| id.sha256.eq_ignore_ascii_case(&want))
    })
}

/// A note when `selector` is an address inside a function the database knows
/// but not its entry: a raw load decompiles from there as asked, which is
/// rarely what was meant (an xref's source is an instruction, not a function).
fn interior_note(db: &Database, selector: &str) -> Option<String> {
    let hex = selector
        .strip_prefix("0x")
        .or_else(|| selector.strip_prefix("0X"))?;
    let addr = u64::from_str_radix(hex, 16).ok()?;
    if db.functions.iter().any(|f| f.start == addr) {
        return None;
    }
    let (f, chunk) = db.functions.iter().find_map(|f| {
        if f.start < addr && addr < f.end {
            return Some((f, f.start));
        }
        f.tails
            .iter()
            .find(|&&(s, e)| s <= addr && addr < e)
            .map(|&(s, _)| (f, s))
    })?;
    Some(format!(
        "note: {addr:#x} is interior to {} ({chunk:#x}+{:#x}) in the database, not a function \
         entry; decompiled from {addr:#x} as asked (decompile {:#x} for the whole function)",
        f.name,
        addr - chunk,
        f.start
    ))
}

/// What a raw load of a database maps and marks: its segments as `(address, bytes,
/// section flags)` runs, and the entries of the functions IDA marked no-return.
pub(crate) struct RawLoad {
    pub(crate) runs: Vec<(u64, Vec<u8>, u32)>,
    pub(crate) noreturn: Vec<u64>,
}

/// The raw load of the database at `path`, or `None` when it is not a database.
pub(crate) fn raw_load(path: &str) -> Result<Option<RawLoad>, String> {
    if !is_database_file(path) {
        return Ok(None);
    }
    let db = cached(path)?;
    let runs = db
        .memory
        .iter()
        .map(|run| {
            (
                run.start,
                run.bytes.clone(),
                crate::embed::segment_flags(run.perms.execute, run.perms.write),
            )
        })
        .collect();
    let noreturn = db
        .functions
        .iter()
        .filter(|f| f.no_return)
        .map(|f| f.start)
        .collect();
    Ok(Some(RawLoad { runs, noreturn }))
}

/// Read the database at `path`, with its segment bytes when `memory` is set.
pub(crate) fn open(path: &str, memory: bool) -> Result<Database, String> {
    let mut db = Database::open(path, Load { memory }).map_err(|e| format!("{path}: {e}"))?;
    render_types(&mut db);
    Ok(db)
}

/// The SLEIGH language id for a database's processor, or `None` when unlace has no
/// mapping for it (pass `--target`).
pub(crate) fn sleigh_target(processor: &str, bitness: u32, big_endian: bool) -> Option<String> {
    let endian = if big_endian { "BE" } else { "LE" };
    let wide = bitness == 64;
    let id = match processor.to_ascii_lowercase().as_str() {
        "metapc" | "80386p" | "80386r" | "80486p" | "80586p" | "80686p" | "p2" | "p3" | "p4" => {
            match bitness {
                64 => "x86:LE:64:default".to_string(),
                16 => "x86:LE:16:Real Mode".to_string(),
                _ => "x86:LE:32:default".to_string(),
            }
        }
        "arm" | "armb" | "arml" => {
            let endian = if processor.eq_ignore_ascii_case("armb") {
                "BE"
            } else {
                endian
            };
            if wide {
                format!("AARCH64:{endian}:64:v8A")
            } else {
                format!("ARM:{endian}:32:v8")
            }
        }
        "mipsl" | "mipsr" | "mipsrl" | "r5900l" | "psp" => {
            format!("MIPS:LE:{}:default", if wide { 64 } else { 32 })
        }
        "mipsb" | "mipsrb" | "r5900b" => format!("MIPS:BE:{}:default", if wide { 64 } else { 32 }),
        "ppc" | "ppcb" => format!("PowerPC:BE:{}:default", if wide { 64 } else { 32 }),
        "ppcl" => format!("PowerPC:LE:{}:default", if wide { 64 } else { 32 }),
        "sparcb" | "sparc" => format!("sparc:BE:{}:default", if wide { 64 } else { 32 }),
        "riscv" => {
            if wide {
                "RISCV:LE:64:RV64GC".to_string()
            } else {
                "RISCV:LE:32:RV32GC".to_string()
            }
        }
        "68k" | "68000" | "68020" | "68030" | "68040" | "68330" | "coldfire" => {
            "68000:BE:32:default".to_string()
        }
        "8051" => "8051:BE:16:default".to_string(),
        "avr" => "avr8:LE:16:default".to_string(),
        "tricore" => "tricore:LE:32:default".to_string(),
        "sh4" | "sh3" => "SuperH4:LE:32:default".to_string(),
        "sh4b" | "sh3b" => "SuperH4:BE:32:default".to_string(),
        "hppa" => "pa-risc:BE:32:default".to_string(),
        "z80" => "z80:LE:16:default".to_string(),
        "m6502" | "m65c02" | "6502" => "6502:LE:16:default".to_string(),
        "msp430" => "TI_MSP430:LE:16:default".to_string(),
        "xtensa" => format!("Xtensa:{endian}:32:default"),
        "v850" => "V850:LE:32:default".to_string(),
        "8085" => "8085:LE:16:default".to_string(),
        _ => return None,
    };
    Some(id)
}

/// What to take from a database.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Selection {
    /// Local types as `typedef` directives.
    pub(crate) types: bool,
    /// Function comments and the regular and repeatable comments inside functions.
    pub(crate) comments: bool,
}

/// A database's knowledge as directives.
#[derive(Clone, Debug, Default)]
pub(crate) struct Knowledge {
    /// `typedef`s first, then `function` (each with its `noreturn`), `prototype`,
    /// `callproto`, `format`, `callee`, `bytes` and `comment` directives.
    pub(crate) directives: Vec<String>,
    /// Entries of functions IDA marked no-return.
    pub(crate) noreturn: Vec<u64>,
    /// `(what, why)` for each record left out.
    pub(crate) skipped: Vec<(String, String)>,
    pub(crate) counts: BTreeMap<&'static str, usize>,
}

/// Decode the database's type strings with unlace's TIL reader
/// (`unlace_analysis::protos::til`): the local types from its type library section,
/// and each function's prototype, named by its C identifier.
fn render_types(db: &mut Database) {
    let (til, error) = local_til(db.til.as_deref(), &db.info);
    if let Some(e) = error {
        db.errors.push(format!(
            "type library: {e}; local types and the prototypes using them are left out"
        ));
    }
    let ptr_size = data_pointer_size(&db.info);
    db.types = til::c_declarations(&til, ptr_size)
        .into_iter()
        .map(|(ordinal, name, declaration)| LocalType {
            ordinal,
            name,
            declaration,
        })
        .collect();
    let (_, til) = standard::Standard::new(&db.info, &til);
    let info = db.info.clone();
    for f in &mut db.functions {
        if let Some(t) = &f.type_info {
            f.prototype = declare_function(
                &info,
                &til,
                &t.type_bytes,
                &t.fields,
                &c_identifier(&f.name),
            );
        }
    }
}

/// The C declaration of a function type string named `name`: a `__usercall` or
/// `__userpurge` one in IDA's dialect, its plain form rendered by the TIL renderer
/// with each value's location spliced in (`int __usercall f@<eax>(int a@<ecx>)`),
/// which unlace's declaration grammar reads (`crates/unlace-console/src/idaproto.rs`).
fn declare_function(
    info: &unlace_idb::Info,
    til: &til::Til,
    type_bytes: &[u8],
    fields: &[u8],
    name: &str,
) -> Option<String> {
    let ptr_size = data_pointer_size(info);
    let sizes = unlace_idb::Sizes {
        int: info.size_int,
        bool: info.size_bool,
        enumeration: info.size_enum,
        pointer: ptr_size,
    };
    match unlace_idb::usercall(type_bytes, sizes, info.address_bits == 64) {
        Ok(Some(u)) => {
            let plain = til::declare_type_string(til, &u.plain, fields, name, ptr_size)?;
            locate(info, til, &u, &plain, name)
        }
        Ok(None) => til::declare_type_string(til, type_bytes, fields, name, ptr_size),
        Err(_) => None,
    }
}

/// `plain` (`int f(int a, int b)`) with `u`'s convention and locations put in.
fn locate(
    info: &unlace_idb::Info,
    til: &til::Til,
    u: &unlace_idb::UserCallType,
    plain: &str,
    name: &str,
) -> Option<String> {
    let open = plain.find(&format!("{name}("))?;
    let first = open + name.len() + 1;
    let mut depth = 1usize;
    let mut close = None;
    for (i, c) in plain[first..].char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(first + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let params = split_parameters(&plain[first..close]);
    let ptr_size = u64::from(data_pointer_size(info));
    let size = |w: &unlace_idb::Width| width_bytes(til, w, 0).unwrap_or(ptr_size);
    let at = |(loc, w): &(unlace_idb::VarLocation, unlace_idb::Width)| -> Option<String> {
        match loc {
            unlace_idb::VarLocation::None => Some(String::new()),
            _ => Some(format!(
                "@<{}>",
                place(&info.processor, loc, size(w), false)?
            )),
        }
    };
    let mut located = Vec::with_capacity(params.len());
    if u.args.is_empty() {
        located.extend(params.iter().map(|p| p.to_string()));
    } else {
        let variadic = params.last().is_some_and(|p| *p == "...");
        if params.len() != u.args.len() + usize::from(variadic) {
            return None;
        }
        for (i, p) in params.iter().enumerate() {
            match u.args.get(i) {
                Some(arg) => located.push(format!("{p}{}", at(arg)?)),
                None => located.push(p.to_string()),
            }
        }
    }
    let ret = match &u.ret {
        Some(r) => at(r)?,
        None => String::new(),
    };
    Some(format!(
        "{}{} {name}{ret}({}){}",
        &plain[..open],
        u.keyword,
        located.join(", "),
        &plain[close + 1..]
    ))
}

/// The parameters of a C parameter list, split at its top-level commas.
fn split_parameters(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in list.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(list[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    let last = list[start..].trim();
    if !last.is_empty() {
        out.push(last);
    }
    out
}

/// The width of a value whose type string says `w`, through the database's types.
fn width_bytes(til: &til::Til, w: &unlace_idb::Width, depth: usize) -> Option<u64> {
    match w {
        unlace_idb::Width::Bytes(n) => (*n > 0).then_some(*n),
        unlace_idb::Width::Named(name) => {
            let entry = til.types.iter().find(|e| e.name == *name)?;
            type_width(til, entry.ty.as_ref()?, depth + 1)
        }
        unlace_idb::Width::Unknown => None,
    }
}

fn type_width(til: &til::Til, ty: &til::Type, depth: usize) -> Option<u64> {
    if depth > 16 {
        return None;
    }
    let ptr = u64::from(til.header.ptr_size);
    Some(match &ty.kind {
        til::Kind::Int(0, _) => u64::from(til.header.size_int),
        til::Kind::Int(n, _) | til::Kind::Bool(n) | til::Kind::Float(n) | til::Kind::Unknown(n) => {
            u64::from(*n)
        }
        til::Kind::Char => 1,
        til::Kind::Ptr(_) if ptr > 0 => ptr,
        til::Kind::Enum(0, ..) => u64::from(til.header.size_enum).max(4),
        til::Kind::Enum(n, ..) => u64::from(*n),
        til::Kind::Ref(r) => {
            let name = r.name.as_deref()?;
            return width_bytes(til, &unlace_idb::Width::Named(name.to_string()), depth);
        }
        _ => return None,
    })
    .filter(|n| *n > 0)
}

/// IDA's spelling of location `loc` of a `size`-byte value (`ecx`, `^8`, `edx:eax`,
/// `0:ecx, 4:^0.4`); `piece` for one piece of a scattered value. `None` for a location
/// in memory, which a parameter cannot have, or a register without a name.
fn place(processor: &str, loc: &unlace_idb::VarLocation, size: u64, piece: bool) -> Option<String> {
    use unlace_idb::VarLocation as L;
    let reg = |r: u32, n: u64| unlace_idb::register_name(processor, r, n);
    match loc {
        L::Stack(off) if piece => Some(format!("^{off}.{size}")),
        L::Stack(off) => Some(format!("^{off}")),
        L::Reg { reg: r, off: 0 } => reg(*r, size),
        L::Reg { reg: r, off } => {
            let whole = (u64::from(*off) + size).next_power_of_two();
            Some(format!("{}^{off}.{size}", reg(*r, whole)?))
        }
        L::Pair { lo, hi } => {
            let half = size / 2;
            Some(format!("{}:{}", reg(*hi, half)?, reg(*lo, half)?))
        }
        L::Scattered(parts) if !piece && !parts.is_empty() => {
            let mut out = Vec::with_capacity(parts.len());
            for (part, off, n) in parts {
                out.push(format!(
                    "{off}:{}",
                    place(processor, part, u64::from(*n), true)?
                ));
            }
            Some(out.join(", "))
        }
        _ => None,
    }
}

/// The size of a data pointer: from IDA's memory model (`cm_t`) when it says, else the bitness.
/// A type library that records its own pointer size overrides this.
pub(crate) fn data_pointer_size(info: &unlace_idb::Info) -> u8 {
    let cm = info.memory_model;
    let far_data = matches!(cm & 0x0C, 0x04 | 0x08);
    let from_model = match cm & 0x03 {
        0x01 if info.size_int > 2 => Some(8),
        0x01 => Some(if far_data { 2 } else { 1 }),
        0x02 => Some(if far_data { 4 } else { 2 }),
        0x03 => Some(if far_data { 6 } else { 4 }),
        _ => None,
    };
    from_model.unwrap_or_else(|| u8::try_from(info.bitness / 8).unwrap_or(8))
}

/// The database's type library parsed, or an empty one sized by the root record, with why
/// when the section is there but does not parse.
pub(crate) fn local_til(
    bytes: Option<&[u8]>,
    info: &unlace_idb::Info,
) -> (til::Til, Option<String>) {
    let empty = || til::Til {
        header: til::Header {
            format: 0x12,
            flags: 0,
            title: String::new(),
            compiler: 0,
            size_int: info.size_int,
            size_bool: info.size_bool,
            size_enum: info.size_enum,
            size_long_double: 0,
            ptr_size: 0,
        },
        symbols: Vec::new(),
        types: Vec::new(),
        aliases: BTreeMap::new(),
        macros: Vec::new(),
    };
    match bytes.map(til::Til::parse) {
        Some(Ok(til)) => (til, None),
        Some(Err(e)) => (empty(), Some(e)),
        None => (empty(), None),
    }
}

fn bump(counts: &mut BTreeMap<&'static str, usize>, what: &'static str) {
    *counts.entry(what).or_insert(0) += 1;
}

/// Turn a database into directives: its local types, functions (entries, extents,
/// names), prototypes and, when selected, comments.
pub(crate) fn knowledge(db: &Database, selection: Selection) -> Knowledge {
    let mut k = Knowledge::default();
    let (til, _) = local_til(db.til.as_deref(), &db.info);
    let (mut standard, til) = standard::Standard::new(&db.info, &til);
    if selection.types {
        for ty in &db.types {
            let decl = ty.declaration.trim().trim_end_matches(';').trim();
            if decl.is_empty() {
                continue;
            }
            k.directives.push(format!("typedef {decl};"));
            bump(&mut k.counts, "types");
        }
    }
    let types_end = k.directives.len();
    for f in &db.functions {
        let name = Some(f.name.as_str()).filter(|n| f.named && usable_name(n));
        let end = (f.tails.is_empty() && f.end > f.start).then_some(f.end);
        k.directives
            .push(unlace_project::directive::function_directive(
                f.start, end, name,
            ));
        bump(&mut k.counts, "functions");
        if f.no_return {
            k.directives.push(format!("noreturn {:#x}", f.start));
            k.noreturn.push(f.start);
            bump(&mut k.counts, "noreturn");
        }
    }
    for f in &db.functions {
        match (&f.prototype, &f.type_info) {
            (Some(decl), _) => {
                let decl = decl.trim().trim_end_matches(';').trim();
                standard.require(decl);
                k.directives.push(format!("prototype {:#x} {decl}", f.start));
                bump(&mut k.counts, "prototypes");
            }
            (None, Some(_)) => k.skipped.push((
                format!("prototype {:#x}", f.start),
                "a type C cannot spell here (a 128-bit integer, a location in memory, a register without a name, a type neither type library defines)".to_string(),
            )),
            (None, None) => {}
        }
    }
    exact_matches(db, &til, &mut standard, &mut k);
    hexrays_variables(db, &til, &mut standard, selection, &mut k);
    frames(db, &til, &mut standard, &mut k);
    data(db, &til, &mut standard, &mut k);
    if selection.comments {
        for (address, text) in comments(db) {
            k.directives.push(format!("comment {address:#x} {text}"));
            bump(&mut k.counts, "comments");
        }
    }
    if !standard.is_empty() {
        k.counts.insert("standard_types", standard.len());
        let declared: Vec<String> = standard.directives().collect();
        k.directives.splice(types_end..types_end, declared);
    }
    k
}

/// `-0x18`, `0x8`.
fn signed_hex(value: i64) -> String {
    if value < 0 {
        format!("-{:#x}", value.unsigned_abs())
    } else {
        format!("{value:#x}")
    }
}

/// `stack <func>::<offset> <decl>` for each named, typed member of an IDA 9 frame below
/// the stack pointer at entry: the locals, not the return address, the saved registers
/// or the arguments, which the prototype states. A member IDA only knows the width of
/// (`_QWORD var_178`) says nothing unlace does not find itself and is left out. A
/// register variable (`regvar_t`) has no directive and is listed in `skipped`.
fn frames(db: &Database, til: &til::Til, standard: &mut standard::Standard, k: &mut Knowledge) {
    let ptr_size = data_pointer_size(&db.info);
    let sizes = unlace_idb::Sizes {
        int: db.info.size_int,
        bool: db.info.size_bool,
        enumeration: db.info.size_enum,
        pointer: ptr_size,
    };
    let wide = db.info.address_bits == 64;
    for f in &db.functions {
        for r in &f.regvars {
            k.skipped.push((
                format!(
                    "register variable {} ({}) in {:#x}",
                    r.name, r.register, f.start
                ),
                "no directive renames a register over an address range".to_string(),
            ));
        }
        let members = match frame_members(f, sizes, wide) {
            Ok(members) => members,
            Err(e) => {
                k.skipped
                    .push((format!("frame of {:#x}", f.start), e.to_string()));
                continue;
            }
        };
        for m in members {
            let offset = f.frame.entry_offset(m.offset);
            if offset >= 0 || m.special {
                continue;
            }
            let Some(raw) = m.name.as_deref() else {
                continue;
            };
            // `a5`: the name of the argument whose value the slot holds, which the
            // prototype states; as a local it would shadow unlace's own parameters.
            if positional_argument_name(raw) {
                continue;
            }
            let name = c_identifier(raw);
            let what = format!("stack {:#x}::{}", f.start, signed_hex(offset));
            let width = (!m.type_bytes.is_empty())
                .then(|| variable_width(db, til, &m.type_bytes))
                .flatten();
            if m.width_only {
                // IDA's own name for an untyped slot says nothing unlace does not find
                // itself; a name the analyst gave it does.
                if ida_frame_name(raw) {
                    continue;
                }
                if let Some(decl) = m.size.or(width).and_then(|n| sized_local(n, &name)) {
                    k.directives.push(format!("{what} {decl}"));
                    bump(&mut k.counts, "stack");
                }
                continue;
            }
            // An older frame types a member by its element: a 4-byte `_BYTE` is `_BYTE[4]`.
            let declarator = match (m.size, width) {
                (Some(size), Some(w)) if size > w && size % w == 0 => {
                    format!("{name}[{}]", size / w)
                }
                _ => name.clone(),
            };
            match til::declare_type_string(til, &m.type_bytes, &m.fields, &declarator, ptr_size) {
                Some(decl) => {
                    standard.require(&decl);
                    k.directives.push(format!("{what} {decl}"));
                    bump(&mut k.counts, "stack");
                }
                None => k
                    .skipped
                    .push((what, "a type C cannot spell here".to_string())),
            }
        }
    }
}

/// The storage of a Hex-Rays variable of `width` bytes (`None` when its type does
/// not say) as the `--assert` grammar spells it (`%RBX`, `%EBX`, `[stack,-0x6c,4]`,
/// `[stack,-0xc8]`): a micro-register as its processor register of that width,
/// where that numbering is known (x86), and a stack offset made relative to the
/// stack pointer at entry (`hx - delta - frsize - frregs`), without a size when the
/// width is unknown. `delta` is [`hexrays_delta`]'s.
fn variable_storage(
    db: &Database,
    f: &Function,
    delta: i64,
    location: &unlace_idb::VarLocation,
    width: Option<u64>,
) -> Option<String> {
    let pointer = u64::from(data_pointer_size(&db.info));
    match location {
        unlace_idb::VarLocation::Reg { reg, off: 0 } => {
            let reg = unlace_idb::micro_register(&db.info.processor, db.info.bitness, *reg)?;
            let name = width
                .and_then(|w| unlace_idb::register_name(&db.info.processor, reg, w))
                .or_else(|| unlace_idb::register_name(&db.info.processor, reg, pointer))?;
            Some(format!("%{}", name.to_ascii_uppercase()))
        }
        unlace_idb::VarLocation::Stack(hx) => {
            let frame = (f.frame.locals + f.frame.saved) as i64;
            let offset = signed_hex(hx - delta - frame);
            Some(match width {
                Some(width) => format!("[stack,{offset},{width}]"),
                None => format!("[stack,{offset}]"),
            })
        }
        _ => None,
    }
}

/// A name IDA gives a frame member itself: `var_<hex>`, `arg_<hex>`, `anonymous_<n>`.
fn ida_frame_name(name: &str) -> bool {
    ["var_", "arg_", "anonymous_"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_hexdigit()))
    })
}

/// A positional argument name, as IDA and Hex-Rays number arguments (`a1`, `a12`).
fn positional_argument_name(name: &str) -> bool {
    name.strip_prefix('a')
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
}

/// An unsigned integer of `width` bytes named `name`, or a byte array of it.
fn sized_local(width: u64, name: &str) -> Option<String> {
    Some(match width {
        0 => return None,
        1 => format!("unsigned char {name}"),
        2 => format!("unsigned short {name}"),
        4 => format!("unsigned int {name}"),
        8 => format!("unsigned long long {name}"),
        n => format!("unsigned char {name}[{n}]"),
    })
}

/// The members of `f`'s frame: an IDA 9 frame record, or the structure an older
/// database keeps (`Frame::members`).
fn frame_members(
    f: &Function,
    sizes: unlace_idb::Sizes,
    wide: bool,
) -> Result<Vec<unlace_idb::FrameMember>, unlace_idb::Error> {
    match &f.frame.type_info {
        Some(t) => unlace_idb::frame_members(&t.type_bytes, &t.fields, sizes, wide),
        None => Ok(f.frame.members.clone()),
    }
}

/// The delta between Hex-Rays' stack offsets and IDA's frame offsets for `f`'s
/// variables. Hex-Rays saves the delta with the edits but recomputes it at each
/// decompile and applies the saved offsets against the new one, so one saved before
/// the function was analysed again is stale (8 bytes on two ComRAT functions). Its
/// stack variables start on frame members, so of the saved delta and none, the one
/// that puts more of them on a member's start is taken, the saved one on a tie
/// (measured with IDA's frames: Hex-Rays' current delta for 485 of 487 functions of
/// ComRAT, mdmebg and y0da, and never in place of a saved delta that was current).
/// A function without a frame keeps the saved delta.
fn hexrays_delta(db: &Database, f: &Function) -> i64 {
    let saved = f.hexrays.stack_delta;
    if saved == 0 {
        return 0;
    }
    let sizes = unlace_idb::Sizes {
        int: db.info.size_int,
        bool: db.info.size_bool,
        enumeration: db.info.size_enum,
        pointer: data_pointer_size(&db.info),
    };
    let members = match frame_members(f, sizes, db.info.address_bits == 64) {
        Ok(members) if !members.is_empty() => members,
        _ => return saved,
    };
    let starts: BTreeSet<i64> = members.iter().map(|m| m.offset as i64).collect();
    let on_members = |delta: i64| {
        f.hexrays
            .variables
            .iter()
            .filter(|v| match v.location {
                unlace_idb::VarLocation::Stack(hx) => starts.contains(&(hx - delta)),
                _ => false,
            })
            .count()
    };
    if on_members(0) > on_members(saved) {
        0
    } else {
        saved
    }
}

/// The width of a Hex-Rays variable from its type string, through the database's
/// types for a named one.
fn variable_width(db: &Database, til: &til::Til, type_bytes: &[u8]) -> Option<u64> {
    if type_bytes.is_empty() {
        return None;
    }
    let sizes = unlace_idb::Sizes {
        int: db.info.size_int,
        bool: db.info.size_bool,
        enumeration: db.info.size_enum,
        pointer: data_pointer_size(&db.info),
    };
    let w = unlace_idb::width(type_bytes, sizes, db.info.address_bits == 64).ok()?;
    width_bytes(til, &w, 0)
}

/// The analyst's Hex-Rays variable edits, each on the local Hex-Rays keys them by (its
/// storage and defining instruction, the `<addr>@<storage>` target): a type (with the
/// name, when renamed too) as `type`, a name alone as `name`; `LVINF_SPLIT` as `split`,
/// `LVINF_NOMAP` as `isolate`, `LVINF_NOPROP` as `noprop`, and a comment, when selected,
/// as a `comment` at the definition. An argument (defined before the entry) is named by
/// the prototype; a merge, and a location the grammar cannot spell, are listed in
/// `skipped`.
fn hexrays_variables(
    db: &Database,
    til: &til::Til,
    standard: &mut standard::Standard,
    selection: Selection,
    k: &mut Knowledge,
) {
    const LVINF_SPLIT: u32 = 0x2;
    const LVINF_NOMAP: u32 = 0x8;
    const LVINF_NOPROP: u32 = 0x20;
    let ptr_size = data_pointer_size(&db.info);
    for f in &db.functions {
        let delta = hexrays_delta(db, f);
        for v in &f.hexrays.variables {
            let what = || format!("Hex-Rays variable {:?} in {:#x}", v.name, f.start);
            // Hex-Rays saves an argument as defined at the entry, or the byte before it.
            if v.definition == f.start || v.definition == f.start.wrapping_sub(1) {
                k.skipped
                    .push((what(), "an argument, which the prototype names".to_string()));
                continue;
            }
            let width = variable_width(db, til, &v.type_bytes);
            let Some(storage) = variable_storage(db, f, delta, &v.location, width) else {
                k.skipped.push((
                    what(),
                    "a location the --assert grammar cannot spell here (a micro-register                      of a processor whose numbering is not known, a register pair,                      scattered pieces)"
                        .to_string(),
                ));
                continue;
            };
            let locator = format!("{:#x}::{:#x}@{storage}", f.start, v.instruction);
            let name = if v.name.is_empty() {
                String::new()
            } else {
                c_identifier(&v.name)
            };
            if !v.type_bytes.is_empty() {
                match til::declare_type_string(til, &v.type_bytes, &[], &name, ptr_size) {
                    Some(decl) => {
                        standard.require(&decl);
                        // The name stated on its own as well: unlace may give the
                        // variable another width and refuse the type, and the name
                        // still holds.
                        if !name.is_empty() {
                            k.directives.push(format!("name {locator} {name}"));
                        }
                        k.directives.push(format!("type {locator} {decl}"));
                        bump(&mut k.counts, "variables");
                    }
                    None => k
                        .skipped
                        .push((what(), "a type C cannot spell here".to_string())),
                }
            } else if !name.is_empty() {
                k.directives.push(format!("name {locator} {name}"));
                bump(&mut k.counts, "variables");
            }
            if v.flags & LVINF_SPLIT != 0 {
                k.directives.push(format!(
                    "split {:#x}::{:#x} {storage}",
                    f.start, v.instruction
                ));
            }
            if v.flags & LVINF_NOMAP != 0 {
                k.directives.push(format!("isolate {locator}"));
            }
            if v.flags & LVINF_NOPROP != 0 {
                k.directives
                    .push(format!("noprop {:#x}::{:#x}", f.start, v.instruction));
            }
            let comment = v.comment.split_whitespace().collect::<Vec<_>>().join(" ");
            if selection.comments && !comment.is_empty() {
                let label = if name.is_empty() {
                    "variable"
                } else {
                    name.as_str()
                };
                k.directives
                    .push(format!("comment {:#x} {label}: {comment}", v.instruction));
                bump(&mut k.counts, "comments");
            }
        }
        for _ in &f.hexrays.maps {
            k.skipped.push((
                format!("Hex-Rays variable merge in {:#x}", f.start),
                "map takes printed names, not the storage key".to_string(),
            ));
        }
    }
}

/// The declaration of a data item IDA gave no type, from its own kind and size
/// (`unsigned int`, `unsigned char[16]`).
fn sized_declaration(item: &unlace_idb::DataItem, name: &str) -> Option<String> {
    let (ty, width) = match item.kind {
        "Byte" | "Oword" | "Yword" | "Zword" => ("unsigned char", 1),
        "Word" => ("unsigned short", 2),
        "Dword" => ("unsigned int", 4),
        "Qword" => ("unsigned long long", 8),
        "Float" => ("float", 4),
        "Double" => ("double", 8),
        _ => return None,
    };
    match item.size / width {
        0 => None,
        _ if !item.size.is_multiple_of(width) => None,
        1 => Some(format!("{ty} {name}")),
        n => Some(format!("{ty} {name}[{n}]")),
    }
}

/// `data <addr> <decl>` for each data item with a name that is not a dummy or a type
/// of its own: the type IDA applied, else one of the item's kind and size. A string
/// literal is left to unlace, which prints the literal, and so is an item of IDA's
/// synthesized extern segment, which the file has no bytes for.
fn data(db: &Database, til: &til::Til, standard: &mut standard::Standard, k: &mut Knowledge) {
    let ptr_size = data_pointer_size(&db.info);
    let xtrn = |a: u64| {
        db.segments
            .iter()
            .any(|s| s.kind == "xtrn" && s.start <= a && a < s.end)
    };
    for item in &db.data {
        if item.kind == "Strlit" || xtrn(item.address) {
            continue;
        }
        let name = item
            .name
            .as_deref()
            .map(c_identifier)
            .unwrap_or_else(|| format!("unk_{:X}", item.address));
        let what = || format!("data {:#x}", item.address);
        let decl = match &item.type_info {
            Some(t) if t.type_bytes.first().is_some_and(|b| b & 0x0f == 0x0c) => {
                k.skipped
                    .push((what(), "a function type on a data item".to_string()));
                continue;
            }
            Some(t) => {
                match til::declare_type_string(til, &t.type_bytes, &t.fields, &name, ptr_size) {
                    Some(decl) => decl,
                    None => {
                        k.skipped
                            .push((what(), "a type C cannot spell here".to_string()));
                        continue;
                    }
                }
            }
            None => match sized_declaration(item, &name) {
                Some(decl) => decl,
                None => continue,
            },
        };
        standard.require(&decl);
        k.directives
            .push(format!("data {:#x} {decl}", item.address));
        bump(&mut k.counts, "data");
    }
}

/// The function whose chunks hold `address`.
fn owner_of(db: &Database) -> impl Fn(u64) -> Option<u64> + '_ {
    let mut chunks: Vec<(u64, u64, u64)> = Vec::new();
    for f in &db.functions {
        chunks.push((f.start, f.end, f.start));
        chunks.extend(f.tails.iter().map(|&(s, e)| (s, e, f.start)));
    }
    chunks.sort_unstable();
    move |address| {
        let i = chunks.partition_point(|c| c.0 <= address);
        let (_, end, owner) = *chunks.get(i.checked_sub(1)?)?;
        (address < end).then_some(owner)
    }
}

/// The `format` word for a number format IDA or Hex-Rays recorded, when it has one.
fn format_word(form: &str) -> Option<&'static str> {
    Some(match form {
        "hex" => "hex",
        "dec" => "dec",
        "oct" => "oct",
        "bin" => "bin",
        "char" => "char",
        _ => return None,
    })
}

/// The longest run of patched bytes one `bytes` directive carries.
const MAX_PATCH_RUN: usize = 4096;

/// Directives that state exactly what the database recorded: Hex-Rays' call
/// prototypes (`callproto`), its number formats and IDA's operand representations
/// (`format`; Hex-Rays' first, which its output follows, and of IDA's only the forms
/// it does not choose itself, so no `hex`), the one target an analyst gave an
/// indirect call (`callee`), and patched bytes in runs (`bytes`).
fn exact_matches(
    db: &Database,
    til: &til::Til,
    standard: &mut standard::Standard,
    k: &mut Knowledge,
) {
    let owner = owner_of(db);
    let mut formatted = BTreeSet::new();
    for f in &db.functions {
        for call in &f.hexrays.calls {
            let what = format!("callproto {:#x}::{:#x}", f.start, call.address);
            let name = if call.name.is_empty() {
                "f".to_string()
            } else {
                c_identifier(&call.name)
            };
            let t = &call.type_info;
            match declare_function(&db.info, til, &t.type_bytes, &t.fields, &name) {
                Some(decl) => {
                    standard.require(&decl);
                    k.directives.push(format!("{what} {decl}"));
                    bump(&mut k.counts, "callprotos");
                }
                None => k.skipped.push((
                    what,
                    "a type C cannot spell here (a 128-bit integer, a location in memory, a register without a name, a type neither type library defines)".to_string(),
                )),
            }
        }
        for n in &f.hexrays.numbers {
            let what = format!("format {:#x}::{:#x}", f.start, n.address);
            match format_word(n.form) {
                Some(form) => {
                    if formatted.insert(n.address) {
                        k.directives.push(format!("{what} {form}"));
                        bump(&mut k.counts, "formats");
                    }
                }
                None => k.skipped.push((
                    what,
                    format!("a {} number format, which format does not take", n.form),
                )),
            }
        }
    }
    for o in &db.operand_forms {
        let Some(form) = format_word(o.form).filter(|f| *f != "hex") else {
            continue;
        };
        let Some(func) = owner(o.address) else {
            continue;
        };
        if formatted.insert(o.address) {
            k.directives
                .push(format!("format {func:#x}::{:#x} {form}", o.address));
            bump(&mut k.counts, "formats");
        }
    }
    for (call, targets) in &db.user_calls {
        let Some(func) = owner(*call) else {
            continue;
        };
        let what = format!("callee {func:#x}::{call:#x}");
        match targets.as_slice() {
            [target] => {
                k.directives.push(format!("{what} {target:#x}"));
                bump(&mut k.counts, "callees");
            }
            _ => k
                .skipped
                .push((what, format!("{} targets; callee takes one", targets.len()))),
        }
    }
    let mut runs: Vec<(u64, Vec<u8>)> = Vec::new();
    for p in &db.patches {
        match runs.last_mut() {
            Some((start, bytes))
                if *start + bytes.len() as u64 == p.address && bytes.len() < MAX_PATCH_RUN =>
            {
                bytes.push(p.value);
            }
            _ => runs.push((p.address, vec![p.value])),
        }
    }
    for (start, bytes) in runs {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        k.directives.push(format!("bytes {start:#x} {hex}"));
        bump(&mut k.counts, "patches");
    }
}

/// A name the `function START=NAME` form carries whole.
fn usable_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(|c: char| c.is_whitespace() || c == '#')
}

/// `name` with every character C does not allow in an identifier replaced by `_`.
pub(crate) fn c_identifier(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// The comments that land on code: each function's own comment at its entry, and the
/// regular and repeatable comments at addresses inside a function, one line per address.
/// A comment that is a single identifier is left out (see [`is_identifier`]).
fn comments(db: &Database) -> Vec<(u64, String)> {
    let mut chunks: Vec<(u64, u64)> = Vec::new();
    for f in &db.functions {
        chunks.push((f.start, f.end));
        chunks.extend(f.tails.iter().copied());
    }
    chunks.sort_unstable();
    let inside = |address: u64| {
        let i = chunks.partition_point(|c| c.0 <= address);
        i > 0 && address < chunks[i - 1].1
    };
    let mut by_address: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for f in &db.functions {
        for text in [&f.comment, &f.repeatable_comment].into_iter().flatten() {
            by_address.entry(f.start).or_default().push(text.clone());
        }
        for c in &f.hexrays.comments {
            by_address
                .entry(c.address)
                .or_default()
                .push(c.text.clone());
        }
    }
    for c in &db.comments {
        if matches!(c.kind, CommentKind::Regular | CommentKind::Repeatable)
            && inside(c.address)
            && !is_identifier(&c.text)
        {
            by_address
                .entry(c.address)
                .or_default()
                .push(c.text.clone());
        }
    }
    by_address
        .into_iter()
        .filter_map(|(address, texts)| {
            let mut seen = BTreeSet::new();
            let text = texts
                .iter()
                .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|t| !t.is_empty() && seen.insert(t.clone()))
                .collect::<Vec<_>>()
                .join("; ");
            (!text.is_empty()).then_some((address, text))
        })
        .collect()
}

/// A comment that is one C identifier: the argument name IDA writes beside each
/// instruction that sets up a typed call, not something a person wrote.
fn is_identifier(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty()
        && !text.starts_with(|c: char| c.is_ascii_digit())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn run(argv: &[String]) -> i32 {
    crate::args::report(main(argv))
}

fn main(argv: &[String]) -> Result<i32, String> {
    let Some(verb) = argv.first() else {
        eprintln!("{USAGE}");
        return Ok(2);
    };
    if matches!(verb.as_str(), "-h" | "--help") || argv.iter().any(|a| a == "-h" || a == "--help") {
        eprintln!("{USAGE}");
        return Ok(0);
    }
    let mut json = false;
    let mut jsonl = false;
    let mut force = false;
    let mut types = true;
    let mut comments = true;
    let mut project: Option<String> = None;
    let mut binary: Option<String> = None;
    let mut pseudocode_dir: Option<String> = None;
    let mut pseudocode_project: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let a = argv[i].as_str();
        match a {
            "--json" => json = true,
            "--jsonl" => jsonl = true,
            "--force" => force = true,
            "--no-types" => types = false,
            "--no-comments" => comments = false,
            "--project" => project = Some(take_value(argv, &mut i, a)?),
            "--binary" => binary = Some(take_value(argv, &mut i, a)?),
            "--pseudocode-dir" => pseudocode_dir = Some(take_value(argv, &mut i, a)?),
            "--pseudocode-project" => pseudocode_project = Some(take_value(argv, &mut i, a)?),
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => positional.push(a.to_string()),
        }
        i += 1;
    }
    if json && jsonl {
        return Err("--json and --jsonl are exclusive".into());
    }
    let Some(path) = positional.first().cloned() else {
        return Err(format!("idb {verb} needs <db.i64|db.idb>\n{USAGE}"));
    };
    match verb.as_str() {
        "info" => {
            if positional.len() > 1 {
                return Err(format!("unexpected argument {:?}", positional[1]));
            }
            let db = open(&path, false)?;
            let value = info_json(&path, &db);
            let text = info_text(&value);
            Ok(emit(json || jsonl, value, text))
        }
        "list" => {
            let kind = positional.get(1).map_or("functions", String::as_str);
            if positional.len() > 2 {
                return Err(format!("unexpected argument {:?}", positional[2]));
            }
            let db = open(&path, false)?;
            let records = records(&db, kind)?;
            if jsonl {
                let text: String = records.iter().map(|r| r.to_string() + "\n").collect();
                return Ok(crate::output::emit_with_status(&text, 0));
            }
            let text: String = records.iter().map(|r| record_line(r) + "\n").collect();
            Ok(emit(json, json!({"kind": kind, "records": records}), text))
        }
        "import" => {
            if positional.len() > 1 {
                return Err(format!("unexpected argument {:?}", positional[1]));
            }
            if project.is_some() && binary.is_some() {
                return Err("--project and --binary are exclusive".into());
            }
            let db = open(&path, false)?;
            let selection = Selection { types, comments };
            let outcome = import(
                &path,
                &db,
                project.as_deref(),
                binary.as_deref(),
                selection,
                force,
            )?;
            let text = format!(
                "stored {} directives in {} ({} skipped)\n",
                outcome["stored"],
                outcome["project"].as_str().unwrap_or_default(),
                outcome["skipped_count"]
            );
            Ok(emit(json || jsonl, outcome, text))
        }
        "export-sqlite" => {
            let Some(output) = positional.get(1) else {
                return Err(format!("idb export-sqlite needs <out.sqlite>\n{USAGE}"));
            };
            if positional.len() > 2 {
                return Err(format!("unexpected argument {:?}", positional[2]));
            }
            let output = PathBuf::from(output);
            let pseudocode = match (pseudocode_dir, pseudocode_project) {
                (Some(_), Some(_)) => {
                    return Err("--pseudocode-dir and --pseudocode-project are exclusive".into());
                }
                (Some(dir), None) => Some(export_sqlite::Pseudocode::Dir(dir.into())),
                (None, Some(project)) => Some(export_sqlite::Pseudocode::Project(project.into())),
                (None, None) => None,
            };
            let outcome = export_sqlite::export(&path, &output, force, pseudocode.as_ref())?;
            let text = export_sqlite::outcome_text(&output, &outcome);
            let value = export_sqlite::outcome_json(&path, &output, &outcome);
            if jsonl {
                return Ok(crate::output::emit_with_status(
                    &(value.to_string() + "\n"),
                    0,
                ));
            }
            Ok(emit(json, value, text))
        }
        other => Err(format!("unknown idb command {other:?}\n{USAGE}")),
    }
}

fn emit(json: bool, value: Value, text: String) -> i32 {
    let body = if json {
        serde_json::to_string_pretty(&value).unwrap_or_default() + "\n"
    } else {
        text
    };
    crate::output::emit_with_status(&body, 0)
}

fn hex(address: u64) -> String {
    format!("{address:#x}")
}

fn info_json(path: &str, db: &Database) -> Value {
    let info = &db.info;
    let count = |pred: fn(&Function) -> bool| db.functions.iter().filter(|f| pred(f)).count();
    json!({
        "path": path,
        "processor": info.processor,
        "target": sleigh_target(&info.processor, info.bitness, info.big_endian),
        "address_bits": info.address_bits,
        "bitness": info.bitness,
        "big_endian": info.big_endian,
        "version": info.version,
        "file_format": info.file_format,
        "compiler": info.compiler,
        "input": {
            "file": info.input_file,
            "size": info.input_size,
            "crc32": info.input_crc32.map(|c| format!("{c:08x}")),
            "md5": info.input_md5,
            "sha256": info.input_sha256,
        },
        "image_base": info.image_base.map(hex),
        "segments": db.segments.iter().map(segment_json).collect::<Vec<_>>(),
        "counts": {
            "functions": db.functions.len(),
            "named": count(|f| f.named),
            "typed": count(|f| f.prototype.is_some()),
            "noreturn": count(|f| f.no_return),
            "library": count(|f| f.library),
            "names": db.names.len(),
            "comments": db.comments.len(),
            "types": db.types.len(),
            "entry_points": db.entry_points.len(),
        },
        "errors": db.errors,
    })
}

fn info_text(v: &Value) -> String {
    let s = |key: &str| match &v[key] {
        Value::String(s) => s.clone(),
        Value::Null => "-".to_string(),
        other => other.to_string(),
    };
    let mut out = format!(
        "{}: {} {}-bit{} ({}), target {}\ninput {} sha256 {}\n",
        s("path"),
        s("processor"),
        s("bitness"),
        if v["big_endian"] == true {
            " big-endian"
        } else {
            ""
        },
        s("file_format"),
        s("target"),
        v["input"]["file"].as_str().unwrap_or("-"),
        v["input"]["sha256"].as_str().unwrap_or("-"),
    );
    if let Some(counts) = v["counts"].as_object() {
        let line: Vec<String> = counts.iter().map(|(k, n)| format!("{k} {n}")).collect();
        out.push_str(&line.join(", "));
        out.push('\n');
    }
    for seg in v["segments"].as_array().into_iter().flatten() {
        out.push_str(&record_line(seg));
        out.push('\n');
    }
    out
}

fn segment_json(s: &unlace_idb::Segment) -> Value {
    json!({
        "start": hex(s.start),
        "end": hex(s.end),
        "name": s.name,
        "class": s.class,
        "perms": s.perms.map(|p| format!(
            "{}{}{}",
            if p.read { 'r' } else { '-' },
            if p.write { 'w' } else { '-' },
            if p.execute { 'x' } else { '-' },
        )),
        "bitness": s.bitness,
        "kind": s.kind,
    })
}

fn records(db: &Database, kind: &str) -> Result<Vec<Value>, String> {
    Ok(match kind {
        "functions" => db
            .functions
            .iter()
            .map(|f| {
                json!({
                    "start": hex(f.start),
                    "end": hex(f.end),
                    "name": f.name,
                    "named": f.named,
                    "noreturn": f.no_return,
                    "library": f.library,
                    "thunk": f.thunk,
                    "prototype": f.prototype,
                    "comment": f.comment,
                    "tails": f.tails.iter().map(|(s, e)| json!([hex(*s), hex(*e)])).collect::<Vec<_>>(),
                })
            })
            .collect(),
        "segments" => db.segments.iter().map(segment_json).collect(),
        "names" => db
            .names
            .iter()
            .map(|n| json!({"address": hex(n.address), "name": n.name}))
            .collect(),
        "comments" => db
            .comments
            .iter()
            .map(|c| {
                let kind = match c.kind {
                    CommentKind::Regular => "regular",
                    CommentKind::Repeatable => "repeatable",
                    CommentKind::Anterior => "anterior",
                    CommentKind::Posterior => "posterior",
                };
                json!({"address": hex(c.address), "kind": kind, "text": c.text})
            })
            .collect(),
        "types" => db
            .types
            .iter()
            .map(|t| json!({"ordinal": t.ordinal, "name": t.name, "declaration": t.declaration}))
            .collect(),
        "entries" => db
            .entry_points
            .iter()
            .map(|e| json!({"address": hex(e.address), "name": e.name, "forwarded": e.forwarded}))
            .collect(),
        other => {
            return Err(format!(
                "unknown record kind {other:?}; one of functions segments names comments types entries"
            ));
        }
    })
}

/// A record as one tab-separated line of its values.
fn record_line(record: &Value) -> String {
    let Some(map) = record.as_object() else {
        return record.to_string();
    };
    map.values()
        .map(|v| match v {
            Value::String(s) => s.replace(['\t', '\n'], " "),
            Value::Null => "-".to_string(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\t")
}

/// Where `import` stores the knowledge, created when it does not exist yet.
fn project_for(
    db_path: &str,
    db: &Database,
    project: Option<&str>,
    binary: Option<&str>,
    force: bool,
) -> Result<(PathBuf, Project, BinaryIdentity), String> {
    let identity_of =
        |path: &str| BinaryIdentity::of_file(Path::new(path)).map_err(|e| format!("{path}: {e}"));
    let check_input = |identity: &BinaryIdentity, what: &str| -> Result<(), String> {
        match &db.info.input_sha256 {
            Some(sha) if !force && *sha != identity.sha256 => Err(format!(
                "{db_path} was made from a file with SHA-256 {sha}, but {what} is {}; \
                 pass --force to import anyway",
                identity.sha256
            )),
            _ => Ok(()),
        }
    };
    if let Some(project) = project {
        let path = PathBuf::from(project);
        let p = Project::open(&path).map_err(|e| format!("{project}: {e}"))?;
        let identity = p.binary().map_err(|e| format!("{project}: {e}"))?;
        let db_identity = identity_of(db_path)?;
        if identity.sha256 != db_identity.sha256 {
            check_input(&identity, &format!("the binary {project} is bound to"))?;
        }
        return Ok((path, p, identity));
    }
    let (bound, identity) = match binary {
        Some(binary) => {
            let identity = identity_of(binary)?;
            check_input(&identity, binary)?;
            (binary, identity)
        }
        None => (db_path, identity_of(db_path)?),
    };
    let mut name = Path::new(bound)
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".unlace");
    let path = Path::new(bound).with_file_name(name);
    let p = if path.exists() {
        let p = Project::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        p.check_binary(&identity)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        p
    } else {
        Project::create(&path, &identity, false).map_err(|e| format!("{}: {e}", path.display()))?
    };
    Ok((path, p, identity))
}

fn import(
    db_path: &str,
    db: &Database,
    project: Option<&str>,
    binary: Option<&str>,
    selection: Selection,
    force: bool,
) -> Result<Value, String> {
    let (path, mut p, identity) = project_for(db_path, db, project, binary, force)?;
    let target = sleigh_target(&db.info.processor, db.info.bitness, db.info.big_endian);
    let k = knowledge(db, selection);
    let mut skipped: Vec<Value> = k
        .skipped
        .iter()
        .map(|(what, why)| json!({"record": what, "reason": why}))
        .collect();
    let mut stored = Vec::with_capacity(k.directives.len());
    for d in &k.directives {
        match unlace_console::assertsyntax::parse_directive(d) {
            Ok(_) => match unlace_project::directive::parse(d) {
                Ok(_) => stored.push(d.as_str()),
                Err(e) => skipped.push(json!({
                    "record": d,
                    "reason": format!("the project file cannot store it yet: {e}"),
                })),
            },
            Err(e) => skipped.push(json!({"record": d, "reason": e})),
        }
    }
    let count = p
        .set_all(stored.iter().copied())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(json!({
        "project": path.to_string_lossy(),
        "binary": {"sha256": identity.sha256, "path": identity.path, "size": identity.size},
        "target": target,
        "stored": count,
        "counts": k.counts,
        "noreturn": k.noreturn.iter().copied().map(hex).collect::<Vec<_>>(),
        "skipped_count": skipped.len(),
        "skipped": skipped,
    }))
}
