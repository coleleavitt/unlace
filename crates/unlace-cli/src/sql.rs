//! `unlace sql` — one read-only SQLite statement over a binary's analysis, a project file,
//! or an IDA database, in the tables `unlace idb export-sqlite` writes (idb-rs's schema), so
//! one query runs on unlace's facts and on IDA's alike.
//!
//! The input is synced first ([`source`]): a binary's project gets its analysis tables, an
//! IDA database is exported into a cache file keyed by its hash. The statement then runs on a
//! read-only connection carrying the views of [`views::VIEWS`] and the functions of
//! [`functions::FUNCTIONS`]; those two tables are the extension point for new views and
//! SQL functions. `docs/cli.md` ("unlace sql") is the reference.

use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode};
use serde_json::{Value, json};

use crate::args::take_value;

pub(crate) mod functions;
pub(crate) mod source;
pub(crate) mod views;

const DEFAULT_LIMIT: usize = 1000;
const DEFAULT_TIMEOUT: u64 = 60;

fn usage() -> String {
    let views: Vec<&str> = views::VIEWS.iter().map(|v| v.name).collect();
    let functions: Vec<String> = functions::FUNCTIONS
        .iter()
        .map(|f| format!("{}({})", f.name, f.args))
        .collect();
    format!(
        "usage: unlace sql <input> <SQL> [-l|--limit N] [--timeout S] [--no-sync] [--refresh]\n\
         \x20                [--decompile-all] [--project FILE] [-j|--json|--jsonl]\n\
         \x20      unlace sql -p|--path <input> <SQL> [options]\n\
         \x20      unlace sql <input> --schema [--json]\n\
         \n\
         One read-only SQL statement (SQLite) over <input>: a binary, a project file (.unlace),\n\
         an IDA database (.idb/.i64), or an SQLite file `unlace idb export-sqlite` wrote.\n\
         <SQL> may be `-` (read stdin) or `@FILE`. A statement that could write is refused.\n\
         \n\
         The input is synced first. A binary's project (--project FILE, else <binary>.unlace\n\
         beside it, else one in the user cache when that directory is not writable) gets the\n\
         analysis tables when they are missing or stale (another build, options or overrides);\n\
         nothing is decompiled. An IDA database is exported into the user cache, keyed by its\n\
         SHA-256. --no-sync reads what is stored; --refresh rewrites the tables; --decompile-all\n\
         also stores every function's text (`project analyze`), which fills `pseudocode`.\n\
         \n\
         tables: {tables}\n\
         \x20 (a project file also holds its override and cache tables; its `functions` and\n\
         \x20 `comments` are `main.functions` and `main.comments`, as the analysis takes those names)\n\
         views: {views}\n\
         functions: {functions}\n\
         `unlace sql <input> --schema` lists every table, view and function with its columns.\n\
         \n\
         -l, --limit N     at most N rows (default {DEFAULT_LIMIT}; 0: no limit)\n\
         --timeout S       stop the statement after S seconds (default {DEFAULT_TIMEOUT}; 0: none)\n\
         -j, --json        {{columns, rows:[{{column:value}}], truncated}}; --jsonl: one row object per line\n\
         \n\
         Text output: one column prints each value as it is (decompile() output reads as C);\n\
         several columns print an aligned table, or one `column: value` block per row when a\n\
         value spans lines. Addresses are integers; hexaddr(start) prints 0x... .",
        tables = TABLES.join(" "),
        views = views.join(" "),
        functions = functions.join(" "),
    )
}

/// The analysis tables every input has, in the idb-rs names.
const TABLES: &[&str] = &[
    "meta",
    "segments",
    "functions",
    "function_chunks",
    "names",
    "comments",
    "imports",
    "exports",
    "heads",
    "strings",
    "xrefs",
    "pseudocode",
];

pub fn run(argv: &[String]) -> i32 {
    crate::args::report(main(argv))
}

/// How the rows are printed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Form {
    Text,
    Json,
    Lines,
}

fn main(argv: &[String]) -> Result<i32, String> {
    if argv.is_empty() {
        eprintln!("{}", usage());
        return Ok(2);
    }
    if argv.iter().any(|a| a == "-h" || a == "--help") {
        eprintln!("{}", usage());
        return Ok(0);
    }
    let mut path: Option<String> = None;
    let mut project: Option<String> = None;
    let mut limit = DEFAULT_LIMIT;
    let mut timeout = DEFAULT_TIMEOUT;
    let mut sync = source::Sync::Analysis;
    let mut no_sync = false;
    let mut refresh = false;
    let mut schema = false;
    let mut json = false;
    let mut jsonl = false;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        match a {
            "-p" | "--path" => path = Some(take_value(argv, &mut i, a)?),
            "--project" => project = Some(take_value(argv, &mut i, a)?),
            "-l" | "--limit" => {
                let v = take_value(argv, &mut i, a)?;
                limit = v
                    .parse()
                    .map_err(|_| format!("{a} takes a row count, not {v:?}"))?;
            }
            "--timeout" => {
                let v = take_value(argv, &mut i, a)?;
                timeout = v
                    .parse()
                    .map_err(|_| format!("--timeout takes whole seconds, not {v:?}"))?;
            }
            "--no-sync" => no_sync = true,
            "--refresh" => refresh = true,
            "--decompile-all" => sync = source::Sync::DecompileAll,
            "--schema" => schema = true,
            "-j" | "--json" => json = true,
            "--jsonl" => jsonl = true,
            "-" => positional.push(a.to_string()),
            s if s.starts_with('-') && !s.contains(char::is_whitespace) => {
                return Err(format!("unknown option {s}\n{}", usage()));
            }
            _ => positional.push(a.to_string()),
        }
        i += 1;
    }
    if json && jsonl {
        return Err("--json and --jsonl are exclusive".into());
    }
    if no_sync && (refresh || sync == source::Sync::DecompileAll) {
        return Err(
            "--no-sync reads what is stored; it takes neither --refresh nor --decompile-all".into(),
        );
    }
    let input = match path {
        Some(p) => p,
        None if positional.is_empty() => return Err(format!("sql needs <input>\n{}", usage())),
        None => positional.remove(0),
    };
    let sync = if no_sync {
        source::Sync::None
    } else if refresh && sync == source::Sync::Analysis {
        source::Sync::Refresh
    } else {
        sync
    };
    let form = if jsonl {
        Form::Lines
    } else if json {
        Form::Json
    } else {
        Form::Text
    };
    if schema {
        if let Some(extra) = positional.first() {
            return Err(format!("--schema takes no SQL (got {extra:?})"));
        }
    } else if positional.is_empty() {
        return Err(format!(
            "sql needs an SQL statement after the input\n{}",
            usage()
        ));
    }
    let statement = if schema {
        String::new()
    } else {
        read_statement(&positional.join(" "))?
    };

    let opened = match source::open(&input, project.as_deref(), sync) {
        Ok(opened) => opened,
        Err(e) => {
            eprintln!("error: {e}");
            return Ok(1);
        }
    };
    let conn = match prepare_connection(&opened) {
        Ok(conn) => conn,
        Err(e) => {
            eprintln!("error: {e}");
            return Ok(1);
        }
    };
    if schema {
        let listed = match describe(&conn) {
            Ok(listed) => listed,
            Err(e) => {
                eprintln!("error: {e}");
                return Ok(1);
            }
        };
        let text = if form == Form::Text {
            schema_text(&listed)
        } else {
            serde_json::to_string_pretty(&schema_json(&listed)).unwrap_or_default() + "\n"
        };
        return Ok(crate::output::emit_with_status(&text, 0));
    }
    let timeout = (timeout > 0).then(|| Duration::from_secs(timeout));
    match query(&conn, &statement, limit, timeout) {
        Ok(rows) => {
            if rows.truncated {
                eprintln!(
                    "note: stopped at {limit} rows (--limit {limit}); --limit 0 returns them all"
                );
            }
            Ok(crate::output::emit_with_status(&render(form, &rows), 0))
        }
        Err(e) => {
            eprintln!("error: {e}");
            Ok(1)
        }
    }
}

/// `-` reads the statement from stdin, `@FILE` from a file.
fn read_statement(arg: &str) -> Result<String, String> {
    if arg == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
            .map_err(|e| format!("stdin: {e}"))?;
        return Ok(text);
    }
    match arg.strip_prefix('@') {
        Some(file) => std::fs::read_to_string(file).map_err(|e| format!("@{file}: {e}")),
        None => Ok(arg.to_string()),
    }
}

/// The read-only connection a statement runs on: the idb-rs names over a project's
/// analysis tables, the views and the functions.
pub(crate) fn prepare_connection(opened: &source::Opened) -> Result<Connection, String> {
    let conn = opened.connect()?;
    let db = |e: rusqlite::Error| format!("{}: {e}", opened.db.display());
    if opened.renamed {
        for (shown, stored) in unlace_project::schema::ANALYSIS_RENAMED {
            conn.execute_batch(&format!(
                "CREATE TEMP VIEW {shown} AS SELECT * FROM main.{stored}"
            ))
            .map_err(db)?;
        }
    }
    views::create(&conn).map_err(db)?;
    functions::register(&conn, &opened.env()).map_err(db)?;
    conn.pragma_update(None, "query_only", "ON").map_err(db)?;
    Ok(conn)
}

/// A statement's result.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Rows {
    pub(crate) columns: Vec<String>,
    pub(crate) rows: Vec<Vec<Value>>,
    /// More rows were there than the limit let through.
    pub(crate) truncated: bool,
}

/// Run one read-only statement: at most `limit` rows (0: all), stopped after `timeout`.
pub(crate) fn query(
    conn: &Connection,
    sql: &str,
    limit: usize,
    timeout: Option<Duration>,
) -> Result<Rows, String> {
    let mut stmt = conn.prepare(sql).map_err(sql_error)?;
    if !stmt.readonly() {
        return Err(
            "unlace sql is read-only: the statement could write (use `unlace project set`/`unset`/`import` \
             to change a project)"
                .into(),
        );
    }
    let columns: Vec<String> = stmt.column_names().map(String::from).collect();
    let width = columns.len();
    let (done, waited) = std::sync::mpsc::channel::<()>();
    let timer = timeout.map(|timeout| {
        let handle = conn.get_interrupt_handle();
        std::thread::spawn(move || {
            if waited.recv_timeout(timeout) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                handle.interrupt();
            }
        })
    });
    let result = (|| {
        let mut out = Rows {
            columns,
            ..Rows::default()
        };
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if limit > 0 && out.rows.len() == limit {
                out.truncated = true;
                break;
            }
            let mut values = Vec::with_capacity(width);
            for i in 0..width {
                values.push(match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(v) => Value::from(v),
                    ValueRef::Real(v) => Value::from(v),
                    ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
                    ValueRef::Blob(b) => Value::String(unlace_project::directive::hex_bytes(b)),
                });
            }
            out.rows.push(values);
        }
        Ok::<_, rusqlite::Error>(out)
    })();
    drop(done);
    if let Some(timer) = timer {
        let _ = timer.join();
    }
    result.map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::OperationInterrupted => {
            format!(
                "the statement ran past --timeout {} s; narrow it or raise --timeout",
                timeout.map_or(0, |t| t.as_secs())
            )
        }
        _ => sql_error(e),
    })
}

fn sql_error(e: rusqlite::Error) -> String {
    format!("sql: {e}")
}

fn cell(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The JSON member names: a repeated column name is numbered `name_2`, `name_3`, ...
fn row_keys(columns: &[String]) -> Vec<String> {
    let mut used = std::collections::BTreeSet::new();
    columns
        .iter()
        .map(|c| {
            let mut key = c.clone();
            let mut n = 1;
            while !used.insert(key.clone()) {
                n += 1;
                key = format!("{c}_{n}");
            }
            key
        })
        .collect()
}

fn row_object(keys: &[String], row: &[Value]) -> String {
    let fields: Vec<String> = keys
        .iter()
        .zip(row)
        .map(|(k, v)| format!("{}:{v}", Value::String(k.clone())))
        .collect();
    format!("{{{}}}", fields.join(","))
}

pub(crate) fn render(form: Form, rows: &Rows) -> String {
    let keys = row_keys(&rows.columns);
    match form {
        Form::Lines => rows
            .rows
            .iter()
            .map(|row| row_object(&keys, row) + "\n")
            .collect(),
        Form::Json => {
            let objects: Vec<String> = rows.rows.iter().map(|r| row_object(&keys, r)).collect();
            format!(
                "{{\"columns\":{},\"rows\":[{}],\"truncated\":{}}}\n",
                Value::from(keys),
                objects.join(","),
                rows.truncated
            )
        }
        Form::Text => render_text(rows),
    }
}

fn render_text(rows: &Rows) -> String {
    let cells: Vec<Vec<String>> = rows
        .rows
        .iter()
        .map(|r| r.iter().map(cell).collect())
        .collect();
    let mut out = String::new();
    if rows.columns.len() == 1 {
        for row in &cells {
            out.push_str(&row[0]);
            if !row[0].ends_with('\n') {
                out.push('\n');
            }
        }
        return out;
    }
    if cells.iter().flatten().any(|c| c.contains('\n')) {
        for (n, row) in cells.iter().enumerate() {
            if n > 0 {
                out.push('\n');
            }
            for (column, value) in rows.columns.iter().zip(row) {
                if value.contains('\n') {
                    out.push_str(&format!("{column}:\n{value}"));
                    if !value.ends_with('\n') {
                        out.push('\n');
                    }
                } else {
                    out.push_str(&format!("{column}: {value}\n"));
                }
            }
        }
        return out;
    }
    let mut widths: Vec<usize> = rows.columns.iter().map(|c| c.chars().count()).collect();
    for row in &cells {
        for (w, c) in widths.iter_mut().zip(row) {
            *w = (*w).max(c.chars().count());
        }
    }
    let line = |out: &mut String, row: &[String]| {
        let last = row.len() - 1;
        let mut text = String::new();
        for (i, (c, w)) in row.iter().zip(&widths).enumerate() {
            text.push_str(c);
            if i < last {
                text.extend(std::iter::repeat_n(' ', w - c.chars().count() + 2));
            }
        }
        out.push_str(text.trim_end());
        out.push('\n');
    };
    line(&mut out, &rows.columns);
    for row in &cells {
        line(&mut out, row);
    }
    out
}

/// One table or view of the live schema.
pub(crate) struct Relation {
    pub(crate) name: String,
    pub(crate) view: bool,
    pub(crate) description: Option<&'static str>,
    pub(crate) columns: Vec<String>,
}

/// Every table and view a statement can name, read from the connection: the temporary
/// views first (they shadow `main`'s of the same name, which are listed as `main.NAME`).
pub(crate) fn describe(conn: &Connection) -> Result<Vec<Relation>, String> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for schema in ["temp", "main"] {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT name, type FROM {schema}.sqlite_master
                 WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'
                   AND name NOT LIKE '%_fts_%' ORDER BY type DESC, name"
            ))
            .map_err(sql_error)?;
        let names: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql_error)?
            .collect::<Result<_, _>>()
            .map_err(sql_error)?;
        for (name, kind) in names {
            let mut cols = conn
                .prepare(&format!(
                    "SELECT name FROM pragma_table_info(?1, '{schema}') ORDER BY cid"
                ))
                .map_err(sql_error)?;
            let columns: Vec<String> = cols
                .query_map([&name], |r| r.get(0))
                .map_err(sql_error)?
                .collect::<Result<_, _>>()
                .map_err(sql_error)?;
            let shown = if seen.insert(name.clone()) {
                name.clone()
            } else {
                format!("main.{name}")
            };
            out.push(Relation {
                description: views::VIEWS
                    .iter()
                    .find(|v| schema == "temp" && v.name == name)
                    .map(|v| v.description),
                name: shown,
                view: kind == "view",
                columns,
            });
        }
    }
    Ok(out)
}

fn schema_text(listed: &[Relation]) -> String {
    let mut out = String::new();
    for (title, views) in [("tables", false), ("views", true)] {
        out.push_str(&format!("{title}:\n"));
        for r in listed.iter().filter(|r| r.view == views) {
            out.push_str(&format!("  {}({})\n", r.name, r.columns.join(", ")));
            if let Some(d) = r.description {
                out.push_str(&format!("      {d}\n"));
            }
        }
    }
    out.push_str("functions:\n");
    for f in functions::FUNCTIONS {
        out.push_str(&format!(
            "  {}({})\n      {}\n",
            f.name, f.args, f.description
        ));
    }
    out
}

fn schema_json(listed: &[Relation]) -> Value {
    let relation =
        |r: &Relation| json!({"name": r.name, "description": r.description, "columns": r.columns});
    json!({
        "tables": listed.iter().filter(|r| !r.view).map(relation).collect::<Vec<_>>(),
        "views": listed.iter().filter(|r| r.view).map(relation).collect::<Vec<_>>(),
        "functions": functions::FUNCTIONS.iter().map(|f| json!({
            "name": f.name, "args": f.args, "description": f.description,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests;
