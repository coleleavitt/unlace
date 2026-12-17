//! `unlace idb export-sqlite`: an IDA database written to SQLite in the schema of idb-rs's
//! `export-sqlite` tool (`tools/export_sqlite.rs`, `tools/export_til_sqlite.rs`), so queries
//! written against one run on the other's output.
//!
//! Ported from idb-rs (https://github.com/Vector35/idb-rs, Apache-2.0), Copyright Rubens
//! Brandao and the idb-rs contributors; see NOTICE.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, Transaction, params};
use serde_json::{Value, json};
use unlace_analysis::protos::til;
use unlace_idb::{RecordErrors, Records, TypeInfo};

use super::local_til;

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE segments (
    start INTEGER, end INTEGER, name TEXT, class TEXT, perm TEXT,
    bitness INTEGER, type TEXT, align TEXT, comb TEXT, selector INTEGER,
    flags TEXT, orgbase INTEGER, color INTEGER
);
CREATE TABLE segment_strings (idx INTEGER, name TEXT);
CREATE TABLE functions (
    start INTEGER PRIMARY KEY, end INTEGER, name TEXT, dummy_name INTEGER, flags INTEGER,
    flags_text TEXT, frame INTEGER, frsize INTEGER, frregs INTEGER,
    argsize INTEGER, fpd INTEGER, tailqty INTEGER, pntqty INTEGER,
    regvarqty INTEGER, llabelqty INTEGER, color INTEGER, prototype TEXT
);
CREATE TABLE function_chunks (start INTEGER, end INTEGER, owner INTEGER, flags INTEGER);
CREATE TABLE function_regvars (
    func INTEGER, start INTEGER, end INTEGER, register TEXT, name TEXT, comment TEXT
);
CREATE TABLE names (
    ea INTEGER PRIMARY KEY, name TEXT, aflags INTEGER, is_public INTEGER, is_weak INTEGER
);
CREATE TABLE comments (ea INTEGER, kind TEXT, line INTEGER, text TEXT);
CREATE TABLE imports (module TEXT, ea INTEGER, name TEXT, ordinal INTEGER);
CREATE TABLE exports (ea INTEGER, name TEXT, forwarded TEXT, prototype TEXT);
CREATE TABLE heads (ea INTEGER PRIMARY KEY, size INTEGER, flags INTEGER, kind TEXT, data_type TEXT);
CREATE TABLE strings (ea INTEGER PRIMARY KEY, len INTEGER, width INTEGER, layout TEXT, text TEXT);
CREATE TABLE xrefs (frm INTEGER, \"to\" INTEGER, type INTEGER, type_name TEXT, is_code INTEGER, user INTEGER);
CREATE TABLE netnodes (
    key BLOB, value BLOB, node INTEGER, tag TEXT, idx INTEGER, subkey BLOB
);
CREATE TABLE pseudocode (ea INTEGER PRIMARY KEY, name TEXT, text TEXT);
CREATE TABLE export_errors (\"table\" TEXT, count INTEGER, example TEXT);
";

const TIL_SCHEMA: &str = "
CREATE TABLE tils (
    id INTEGER PRIMARY KEY, file TEXT NOT NULL, description TEXT, format INTEGER,
    compiler TEXT, cc TEXT, flags INTEGER, dependencies TEXT, type_count INTEGER,
    symbol_count INTEGER, macro_count INTEGER, decl_errors INTEGER NOT NULL DEFAULT 0,
    error TEXT
);
CREATE TABLE til_types (
    til_id INTEGER NOT NULL, ordinal INTEGER, name TEXT, kind TEXT, size INTEGER, decl TEXT
);
CREATE TABLE til_members (
    til_id INTEGER NOT NULL, type_name TEXT, idx INTEGER, name TEXT, decl TEXT,
    offset INTEGER, bit_offset INTEGER, size INTEGER, comment TEXT
);
CREATE TABLE til_enum_values (
    til_id INTEGER NOT NULL, enum_name TEXT, name TEXT, value INTEGER, group_name TEXT,
    comment TEXT
);
CREATE TABLE til_symbols (
    til_id INTEGER NOT NULL, value INTEGER, name TEXT, sclass TEXT, decl TEXT
);
CREATE TABLE til_macros (
    til_id INTEGER NOT NULL, name TEXT, param_count INTEGER, value TEXT
);
";

const INDEXES: &str = "
CREATE INDEX segments_start ON segments(start);
CREATE INDEX functions_name ON functions(name);
CREATE INDEX functions_end ON functions(end);
CREATE INDEX function_chunks_owner ON function_chunks(owner);
CREATE INDEX function_regvars_func ON function_regvars(func);
CREATE INDEX names_name ON names(name);
CREATE INDEX comments_ea ON comments(ea);
CREATE INDEX imports_name ON imports(name);
CREATE INDEX imports_ea ON imports(ea);
CREATE INDEX exports_name ON exports(name);
CREATE INDEX exports_ea ON exports(ea);
CREATE INDEX xrefs_frm ON xrefs(frm);
CREATE INDEX xrefs_to ON xrefs(\"to\");
CREATE INDEX netnodes_node ON netnodes(node, tag, idx);
CREATE INDEX netnodes_key ON netnodes(key);
CREATE VIEW types AS SELECT * FROM til_types WHERE til_id = 1;
CREATE VIRTUAL TABLE pseudocode_fts USING fts5(
    name, text, content='pseudocode', content_rowid='ea'
);
INSERT INTO pseudocode_fts(rowid, name, text) SELECT ea, name, text FROM pseudocode;
";

const TIL_INDEXES: &str = "
CREATE INDEX til_types_name ON til_types(name);
CREATE INDEX til_types_til ON til_types(til_id, ordinal);
CREATE INDEX til_members_type ON til_members(type_name);
CREATE INDEX til_members_name ON til_members(name);
CREATE INDEX til_enum_values_name ON til_enum_values(name);
CREATE INDEX til_enum_values_value ON til_enum_values(value);
CREATE INDEX til_symbols_name ON til_symbols(name);
CREATE INDEX til_macros_name ON til_macros(name);
CREATE VIRTUAL TABLE til_types_fts USING fts5(name, decl, content='til_types');
INSERT INTO til_types_fts(rowid, name, decl) SELECT rowid, name, decl FROM til_types;
CREATE VIRTUAL TABLE til_symbols_fts USING fts5(name, decl, content='til_symbols');
INSERT INTO til_symbols_fts(rowid, name, decl) SELECT rowid, name, decl FROM til_symbols;
";

/// The tables whose row counts the summary reports.
pub(crate) const TABLES: &[&str] = &[
    "meta",
    "segments",
    "segment_strings",
    "functions",
    "function_chunks",
    "function_regvars",
    "names",
    "comments",
    "imports",
    "exports",
    "heads",
    "strings",
    "xrefs",
    "netnodes",
    "pseudocode",
    "export_errors",
    "tils",
    "til_types",
    "til_members",
    "til_enum_values",
    "til_symbols",
    "til_macros",
];

const AFL_PUBNAM: u64 = 0x4;
const AFL_WEAKNAM: u64 = 0x8;

/// What the export wrote: rows per table and the decode failures.
pub(crate) struct Outcome {
    pub(crate) counts: Vec<(&'static str, i64)>,
    pub(crate) errors: RecordErrors,
}

fn db_err(e: rusqlite::Error) -> String {
    format!("sqlite: {e}")
}

/// Write the database at `input` to a new SQLite file at `output`. The file is built beside
/// `output` under a temporary name and moved over it only once complete, so a failed export
/// leaves an existing `output` as it was.
pub(crate) fn export(
    input: &str,
    output: &Path,
    force: bool,
    pseudocode: Option<&Pseudocode>,
) -> Result<Outcome, String> {
    let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b);
    if same(Path::new(input), output) {
        return Err(format!(
            "{} is the input database; name another output",
            output.display()
        ));
    }
    if let Some(Pseudocode::Project(project)) = pseudocode
        && same(project, output)
    {
        return Err(format!(
            "{} is the --pseudocode-project being read; name another output",
            output.display()
        ));
    }
    if output.exists() && !force {
        return Err(format!(
            "{} exists; pass --force to replace it",
            output.display()
        ));
    }
    let records = Records::open(input).map_err(|e| format!("{input}: {e}"))?;
    let name = output
        .file_name()
        .ok_or_else(|| format!("{}: not a file path", output.display()))?;
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!(".{}.partial", std::process::id()));
    let temp = output.with_file_name(temp_name);
    let _ = std::fs::remove_file(&temp);
    let written = write(&temp, &records, pseudocode).and_then(|outcome| {
        publish(&temp, output, force)
            .map(|()| outcome)
            .map_err(|e| format!("{}: {e}", output.display()))
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Move the finished file into place: over `output` with `force`, else only if nothing has
/// taken the name since the check (a hard link fails on an existing name).
pub(crate) fn publish(temp: &Path, output: &Path, force: bool) -> std::io::Result<()> {
    if force {
        return std::fs::rename(temp, output);
    }
    match std::fs::hard_link(temp, output) {
        Ok(()) => std::fs::remove_file(temp),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(std::io::Error::new(
            e.kind(),
            "created during the export; pass --force to replace it",
        )),
        Err(_) if !output.exists() => std::fs::rename(temp, output),
        Err(e) => Err(e),
    }
}

fn write(
    path: &Path,
    records: &Records,
    pseudocode: Option<&Pseudocode>,
) -> Result<Outcome, String> {
    let mut conn = Connection::open(path).map_err(db_err)?;
    conn.execute_batch(
        "PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF;
         PRAGMA temp_store = MEMORY; PRAGMA cache_size = -1000000;",
    )
    .map_err(db_err)?;
    let tx = conn.transaction().map_err(db_err)?;
    tx.execute_batch(SCHEMA).map_err(db_err)?;
    tx.execute_batch(TIL_SCHEMA).map_err(db_err)?;
    let mut errors = records.errors.clone();
    write_all(&tx, records).map_err(db_err)?;
    match pseudocode {
        Some(Pseudocode::Dir(dir)) => insert_pseudocode(&tx, dir, &mut errors)?,
        Some(Pseudocode::Project(project)) => {
            let input = records
                .meta
                .iter()
                .find(|(key, _)| *key == "input_file_sha256")
                .map(|(_, sha)| sha.as_str());
            insert_project_code(&tx, project, input, &mut errors)?
        }
        None => {}
    }
    {
        let mut stmt = tx
            .prepare("INSERT INTO export_errors (\"table\", count, example) VALUES (?1, ?2, ?3)")
            .map_err(db_err)?;
        for (table, (count, example)) in &errors {
            stmt.execute(params![table, *count as i64, example])
                .map_err(db_err)?;
        }
    }
    tx.execute_batch(INDEXES).map_err(db_err)?;
    tx.execute_batch(TIL_INDEXES).map_err(db_err)?;
    tx.commit().map_err(db_err)?;
    let mut counts = Vec::new();
    for table in TABLES {
        let n: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .map_err(db_err)?;
        counts.push((*table, n));
    }
    conn.close().map_err(|(_, e)| db_err(e))?;
    Ok(Outcome { counts, errors })
}

/// Addresses as SQLite integers: a 64-bit address above `i64::MAX` keeps its bits.
fn ea(address: u64) -> i64 {
    address as i64
}

fn add_error(errors: &mut RecordErrors, table: &'static str, err: impl std::fmt::Display) {
    let entry = errors.entry(table).or_insert((0, err.to_string()));
    entry.0 += 1;
}

fn write_all(tx: &Transaction, r: &Records) -> Result<(), rusqlite::Error> {
    {
        let mut stmt = tx.prepare("INSERT INTO meta (key, value) VALUES (?1, ?2)")?;
        for (key, value) in &r.meta {
            stmt.execute(params![key, value])?;
        }
    }
    let ptr_size = u8::try_from(r.info.bitness / 8).unwrap_or(8);
    let (til, til_error) = local_til(r.til.as_deref(), &r.info);
    insert_til(
        tx,
        (r.til.is_some() && til_error.is_none()).then_some(&til),
        til_error.as_deref(),
        ptr_size,
    )?;
    let prototype = |name: &str, info: &Option<TypeInfo>| {
        let info = info.as_ref()?;
        til::declare_type_string(&til, &info.type_bytes, &info.fields, name, ptr_size)
    };

    {
        let mut stmt = tx.prepare("INSERT INTO segment_strings (idx, name) VALUES (?1, ?2)")?;
        for (idx, name) in &r.segment_strings {
            stmt.execute(params![*idx as i64, name])?;
        }
        let mut stmt = tx.prepare(
            "INSERT INTO segments (start, end, name, class, perm, bitness, type,
                align, comb, selector, flags, orgbase, color)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )?;
        for s in &r.segments {
            stmt.execute(params![
                ea(s.start),
                ea(s.end),
                s.name,
                s.class,
                s.perm,
                s.bitness,
                s.kind,
                s.align,
                s.comb,
                ea(s.selector),
                s.flags,
                ea(s.orgbase),
                s.color,
            ])?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT OR IGNORE INTO functions (start, end, name, dummy_name, flags,
                flags_text, frame, frsize, frregs, argsize, fpd, tailqty, pntqty,
                regvarqty, llabelqty, color, prototype)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )?;
        for f in &r.functions {
            let name = f
                .name
                .clone()
                .unwrap_or_else(|| format!("sub_{:X}", f.start));
            stmt.execute(params![
                ea(f.start),
                ea(f.end),
                name,
                f.name.is_none(),
                ea(f.flags),
                format!("IDBFunctionFlag({})", f.flags),
                ea(f.frame),
                ea(f.frsize),
                f.frregs,
                ea(f.argsize),
                ea(f.fpd),
                f.tailqty,
                f.pntqty,
                f.regvarqty,
                f.llabelqty,
                f.color,
                prototype(&name, &f.type_info),
            ])?;
        }
        let mut stmt = tx.prepare(
            "INSERT INTO function_chunks (start, end, owner, flags) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for c in &r.chunks {
            stmt.execute(params![ea(c.start), ea(c.end), ea(c.owner), ea(c.flags)])?;
        }
        let mut stmt = tx.prepare(
            "INSERT INTO function_regvars (func, start, end, register, name, comment)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for v in &r.regvars {
            stmt.execute(params![
                ea(v.func),
                ea(v.start),
                ea(v.end),
                v.register,
                v.name,
                v.comment
            ])?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT OR IGNORE INTO names (ea, name, aflags, is_public, is_weak)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for n in &r.names {
            let bit = |b: u64| n.aflags.map(|f| f & b != 0);
            stmt.execute(params![
                ea(n.address),
                n.name,
                n.aflags.map(ea),
                bit(AFL_PUBNAM),
                bit(AFL_WEAKNAM),
            ])?;
        }
        let mut stmt =
            tx.prepare("INSERT INTO imports (module, ea, name, ordinal) VALUES (?1, ?2, ?3, ?4)")?;
        for i in &r.imports {
            stmt.execute(params![i.module, ea(i.address), i.name, i.ordinal.map(ea)])?;
        }
        let mut stmt = tx.prepare(
            "INSERT INTO exports (ea, name, forwarded, prototype) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for x in &r.exports {
            let decl = prototype(&x.name, &x.type_info);
            stmt.execute(params![ea(x.address), x.name, x.forwarded, decl])?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT OR IGNORE INTO heads (ea, size, flags, kind, data_type)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for h in &r.heads {
            stmt.execute(params![
                ea(h.address),
                ea(h.size),
                h.flags,
                h.kind,
                h.data_type
            ])?;
        }
        let mut stmt = tx.prepare(
            "INSERT OR IGNORE INTO strings (ea, len, width, layout, text)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for s in &r.strings {
            stmt.execute(params![ea(s.address), ea(s.len), s.width, s.layout, s.text])?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT INTO xrefs (frm, \"to\", type, type_name, is_code, user)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for x in &r.xrefs {
            stmt.execute(params![
                ea(x.from),
                ea(x.to),
                x.kind,
                x.type_name,
                x.is_code,
                x.user
            ])?;
        }
        let mut stmt =
            tx.prepare("INSERT INTO comments (ea, kind, line, text) VALUES (?1, ?2, ?3, ?4)")?;
        for c in &r.comments {
            stmt.execute(params![ea(c.address), c.kind, ea(c.line), c.text])?;
        }
        let mut stmt = tx.prepare(
            "INSERT INTO netnodes (key, value, node, tag, idx, subkey)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for n in r.netnodes() {
            stmt.execute(params![
                n.key,
                n.value,
                n.node.map(ea),
                n.tag.map(|t| char::from(t).to_string()),
                n.idx.map(ea),
                n.subkey,
            ])?;
        }
    }
    Ok(())
}

fn kind_name(kind: &til::Kind) -> &'static str {
    match kind {
        til::Kind::Ptr(_) => "pointer",
        til::Kind::Func(_) => "func",
        til::Kind::Array(..) => "array",
        til::Kind::Ref(_) => "typedef",
        til::Kind::Struct(_) => "struct",
        til::Kind::Union(_) => "union",
        til::Kind::Enum(..) => "enum",
        til::Kind::Bitfield { .. } => "bitfield",
        _ => "basic",
    }
}

/// The local types: a `tils` row, a `til_types` row per type with its C declaration, a
/// `til_members` row per record member and a `til_symbols` row per symbol. unlace's TIL
/// reader keeps no enum members, macros, member offsets or sizes, so those stay empty.
fn insert_til(
    tx: &Transaction,
    til: Option<&til::Til>,
    error: Option<&str>,
    ptr_size: u8,
) -> Result<(), rusqlite::Error> {
    let header = til.map(|t| &t.header);
    tx.execute(
        "INSERT INTO tils (file, description, format, compiler, cc, flags,
            dependencies, type_count, symbol_count, macro_count, error)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, NULL, ?6, ?7, ?8, ?9)",
        params![
            "<local types>",
            header.map(|h| h.title.clone()),
            header.map(|h| h.format),
            header.map(|h| h.compiler),
            header.map(|h| h.flags),
            til.map(|t| t.types.len() as i64),
            til.map(|t| t.symbols.len() as i64),
            til.map(|_| 0i64),
            error,
        ],
    )?;
    let til_id = tx.last_insert_rowid();
    let Some(til) = til else {
        return Ok(());
    };
    let decls: BTreeMap<u64, String> = til::c_declarations(til, ptr_size)
        .into_iter()
        .map(|(ordinal, _, decl)| (ordinal, decl))
        .collect();
    let mut types = tx.prepare(
        "INSERT INTO til_types (til_id, ordinal, name, kind, size, decl)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
    )?;
    let mut members = tx.prepare(
        "INSERT INTO til_members (til_id, type_name, idx, name) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut decl_errors = 0i64;
    for e in &til.types {
        let decl = decls.get(&e.ordinal);
        if decl.is_none() {
            decl_errors += 1;
        }
        let kind = e.ty.as_ref().map(|t| kind_name(&t.kind));
        types.execute(params![til_id, e.ordinal as i64, e.name, kind, decl])?;
        if let Some(til::Type {
            kind: til::Kind::Struct(udt) | til::Kind::Union(udt),
            ..
        }) = &e.ty
        {
            for (i, m) in udt.members.iter().enumerate() {
                members.execute(params![til_id, e.name, i as i64, m.name])?;
            }
        }
    }
    let rendered = til::render(til, "", ptr_size);
    let functions: BTreeMap<&str, &str> = rendered
        .lines()
        .filter_map(|l| {
            let (head, text) = l.strip_prefix("F ")?.split_once(" *\t")?;
            Some((head, text))
        })
        .collect();
    let mut symbols = tx.prepare(
        "INSERT INTO til_symbols (til_id, value, name, sclass, decl)
         VALUES (?1, ?2, ?3, NULL, ?4)",
    )?;
    for s in &til.symbols {
        symbols.execute(params![
            til_id,
            s.ordinal as i64,
            s.name,
            functions.get(s.name.as_str())
        ])?;
    }
    tx.execute(
        "UPDATE tils SET decl_errors = ?1 WHERE id = ?2",
        params![decl_errors, til_id],
    )?;
    Ok(())
}

/// Where the `pseudocode` table's rows come from.
pub(crate) enum Pseudocode {
    /// A Hex-Rays dump directory ([`insert_pseudocode`]).
    Dir(std::path::PathBuf),
    /// A project file's latest `project analyze` run: unlace's own output.
    Project(std::path::PathBuf),
}

/// The functions the latest `project analyze` run stored in `project`, one row
/// each at its byte address; a function that failed to decompile is counted as
/// an error.
fn insert_project_code(
    tx: &Transaction,
    project: &Path,
    input_sha256: Option<&str>,
    errors: &mut RecordErrors,
) -> Result<(), String> {
    let shown = project.display();
    let p = unlace_project::Project::open(project).map_err(|e| format!("{shown}: {e}"))?;
    let bound = p.binary().map_err(|e| format!("{shown}: {e}"))?;
    if let Some(sha) = input_sha256
        && !bound.sha256.eq_ignore_ascii_case(sha)
    {
        add_error(
            errors,
            "pseudocode",
            format!(
                "{shown} is bound to a file with SHA-256 {}, the database was made from {sha}",
                bound.sha256
            ),
        );
    }
    let run = p
        .functions_latest()
        .map_err(|e| format!("{shown}: {e}"))?
        .ok_or_else(|| format!("{shown}: no stored functions; run unlace project analyze first"))?;
    let mut stmt = tx
        .prepare("INSERT OR IGNORE INTO pseudocode (ea, name, text) VALUES (?1, ?2, ?3)")
        .map_err(db_err)?;
    for f in run.functions {
        match (f.text, f.failure) {
            (Some(text), _) => {
                stmt.execute(params![f.byte_address as i64, f.name, text])
                    .map_err(db_err)?;
            }
            (None, failure) => add_error(
                errors,
                "pseudocode",
                format!(
                    "{} at {:#x}: {}",
                    f.name,
                    f.byte_address,
                    failure.unwrap_or_else(|| "no text".into())
                ),
            ),
        }
    }
    Ok(())
}

/// A Hex-Rays dump directory: one `<name>.c` file per function whose first line is
/// `// <name> @ 0x<ea>`.
fn insert_pseudocode(
    tx: &Transaction,
    dir: &Path,
    errors: &mut RecordErrors,
) -> Result<(), String> {
    let mut stmt = tx
        .prepare("INSERT OR IGNORE INTO pseudocode (ea, name, text) VALUES (?1, ?2, ?3)")
        .map_err(db_err)?;
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .and_then(|d| d.map(|e| e.map(|e| e.path())).collect())
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    paths.sort();
    for path in paths {
        if path.extension().is_none_or(|e| e != "c") {
            continue;
        }
        let text = match std::fs::read(&path) {
            Ok(text) => String::from_utf8_lossy(&text).into_owned(),
            Err(err) => {
                add_error(errors, "pseudocode", format!("{}: {err}", path.display()));
                continue;
            }
        };
        let header = text.lines().next().unwrap_or("");
        let parsed = header
            .strip_prefix("// ")
            .and_then(|h| h.rsplit_once(" @ 0x"))
            .and_then(|(name, ea)| Some((name, u64::from_str_radix(ea.trim(), 16).ok()?)));
        let Some((name, address)) = parsed else {
            add_error(
                errors,
                "pseudocode",
                format!("{}: no `// name @ 0xEA` header", path.display()),
            );
            continue;
        };
        if stmt
            .execute(params![address as i64, name, text])
            .map_err(db_err)?
            == 0
        {
            add_error(
                errors,
                "pseudocode",
                format!("{}: duplicate ea {address:#x}", path.display()),
            );
        }
    }
    Ok(())
}

/// The `--json` document of an export.
pub(crate) fn outcome_json(input: &str, output: &Path, outcome: &Outcome) -> Value {
    json!({
        "path": input,
        "output": output.to_string_lossy(),
        "tables": outcome.counts.iter().map(|(t, n)| (t.to_string(), json!(n))).collect::<serde_json::Map<_, _>>(),
        "errors": outcome.errors.iter().map(|(t, (n, e))| json!({"table": t, "count": n, "example": e})).collect::<Vec<_>>(),
    })
}

/// One `table<TAB>rows` line per table, then one line per table with decode failures.
pub(crate) fn outcome_text(output: &Path, outcome: &Outcome) -> String {
    let mut out = format!("wrote {}\n", output.display());
    for (table, n) in &outcome.counts {
        out.push_str(&format!("{table}\t{n}\n"));
    }
    for (table, (n, example)) in &outcome.errors {
        out.push_str(&format!(
            "# {n} decode errors in {table} (first: {example})\n"
        ));
    }
    out
}
