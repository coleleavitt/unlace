//! The SQL functions `unlace sql` registers on its connection.
//!
//! To add one, append a [`SqlFunction`] to [`FUNCTIONS`]: its name, its arguments as the help
//! shows them, a description, and `make`, which builds the body from the [`Env`] (the input's
//! database, binary and project). `--help`, `--schema` and the docs list it from here. A body
//! that loads the binary is slow, so it memoizes per argument; one that cannot answer for this
//! input (no binary behind an IDA export) returns NULL rather than failing the statement.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OptionalExtension};

/// What a function body can reach.
pub(crate) struct Env {
    /// The database the statement runs on (bodies that look rows up open their own
    /// read-only connection to it).
    pub(crate) db: PathBuf,
    /// Where the function list is stored under that name in `db`.
    pub(crate) functions_table: &'static str,
    /// The binary to load, when the input has one.
    pub(crate) binary: Option<String>,
    /// The project whose overrides and decompile cache `decompile()` uses.
    pub(crate) project: Option<PathBuf>,
}

type Body = Box<dyn Fn(&mut Context<'_>) -> rusqlite::Result<Value> + Send>;

pub(crate) struct SqlFunction {
    pub(crate) name: &'static str,
    pub(crate) args: &'static str,
    /// The argument count, or -1 for a variable count the body checks.
    pub(crate) arity: i32,
    pub(crate) description: &'static str,
    pub(crate) make: fn(&Arc<Env>) -> Body,
}

pub(crate) const FUNCTIONS: &[SqlFunction] = &[
    SqlFunction {
        name: "decompile",
        args: "func",
        arity: 1,
        description: "The C text of a function (a name, an address, or '0x...'), as \
                      `unlace decompile <binary> <func> --project <project>` prints it, through \
                      that command's decompile cache; NULL (and a note) when it fails. Without \
                      a binary (an IDA export) the stored `pseudocode` row.",
        make: decompile,
    },
    SqlFunction {
        name: "disasm",
        args: "addr [, n]",
        arity: -1,
        description: "The disassembly of n instructions (default 16) at addr, as \
                      `unlace disassemble <binary> <addr> --count n` lists it; NULL without a binary.",
        make: disasm,
    },
    SqlFunction {
        name: "demangle",
        args: "name",
        arity: 1,
        description: "The demangled form of a C++, Rust, Swift or MSVC symbol; the name itself \
                      when it is not mangled.",
        make: demangle,
    },
    SqlFunction {
        name: "hexaddr",
        args: "addr",
        arity: 1,
        description: "An address as '0x...' text (SQLite's own hex() hex-encodes bytes).",
        make: hexaddr,
    },
    SqlFunction {
        name: "addr",
        args: "text",
        arity: 1,
        description: "An address from '0x...' or decimal text, or the start of the function \
                      (else the name) so named; NULL when nothing matches.",
        make: addr,
    },
];

/// Register every function on `conn`.
pub(crate) fn register(conn: &Connection, env: &Arc<Env>) -> rusqlite::Result<()> {
    for f in FUNCTIONS {
        conn.create_scalar_function(
            f.name,
            f.arity,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            (f.make)(env),
        )?;
    }
    Ok(())
}

/// An argument as the target text the CLI takes, and whether it is an address.
fn target(v: ValueRef<'_>) -> Option<(String, bool)> {
    match v {
        ValueRef::Integer(n) => Some((format!("0x{:x}", n as u64), true)),
        ValueRef::Text(t) => {
            let s = String::from_utf8_lossy(t).trim().to_string();
            match parse_address(&s) {
                Some(a) => Some((format!("0x{a:x}"), true)),
                None => (!s.is_empty()).then_some((s, false)),
            }
        }
        _ => None,
    }
}

fn parse_address(s: &str) -> Option<u64> {
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => s.parse::<u64>().ok(),
    }
}

fn text(s: Option<String>) -> Value {
    s.map_or(Value::Null, Value::Text)
}

/// A lazily opened read-only connection to the queried database, for lookups.
struct Lookup {
    db: PathBuf,
    conn: Mutex<Option<Connection>>,
}

impl Lookup {
    fn new(env: &Env) -> Self {
        Lookup {
            db: env.db.clone(),
            conn: Mutex::new(None),
        }
    }

    fn one<T: rusqlite::types::FromSql>(&self, sql: &str, arg: &dyn rusqlite::ToSql) -> Option<T> {
        let mut guard = self.conn.lock().ok()?;
        if guard.is_none() {
            *guard = Some(super::source::open_read_only(&self.db).ok()?);
        }
        guard
            .as_ref()?
            .query_row(sql, [arg], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }
}

fn decompile(env: &Arc<Env>) -> Body {
    let env = env.clone();
    let lookup = Lookup::new(&env);
    let memo: Mutex<BTreeMap<String, Option<String>>> = Mutex::new(BTreeMap::new());
    Box::new(move |ctx| {
        let Some((target, by_address)) = target(ctx.get_raw(0)) else {
            return Ok(Value::Null);
        };
        if let Some(hit) = memo.lock().ok().and_then(|m| m.get(&target).cloned()) {
            return Ok(text(hit));
        }
        let answer = match &env.binary {
            Some(binary) => {
                let forwarded: Vec<String> = env
                    .project
                    .iter()
                    .flat_map(|p| ["--project".to_string(), p.to_string_lossy().into_owned()])
                    .collect();
                match crate::decompile::decompile_text(binary, &target, by_address, &forwarded) {
                    Ok(code) => Some(code),
                    Err(e) => {
                        eprintln!("note: decompile({target}): {e}");
                        None
                    }
                }
            }
            None => {
                let stored: Option<String> = match parse_address(&target) {
                    Some(a) => lookup.one(
                        "SELECT text FROM pseudocode WHERE ea = ?1",
                        &unlace_project::to_sql_address(a),
                    ),
                    None => lookup.one(
                        "SELECT text FROM pseudocode WHERE name = ?1 ORDER BY ea LIMIT 1",
                        &target,
                    ),
                };
                if stored.is_none() {
                    eprintln!(
                        "note: decompile({target}): this input has no binary to decompile and \
                         no stored pseudocode for it"
                    );
                }
                stored
            }
        };
        if let Ok(mut m) = memo.lock() {
            m.insert(target, answer.clone());
        }
        Ok(text(answer))
    })
}

fn disasm(env: &Arc<Env>) -> Body {
    let env = env.clone();
    let memo: Mutex<BTreeMap<(String, i64), Option<String>>> = Mutex::new(BTreeMap::new());
    Box::new(move |ctx| {
        let count = match ctx.len() {
            1 => 16,
            2 => ctx.get::<i64>(1)?,
            n => {
                return Err(rusqlite::Error::UserFunctionError(
                    format!("disasm takes (addr [, n]), not {n} arguments").into(),
                ));
            }
        };
        let (Some((target, _)), Some(binary)) = (target(ctx.get_raw(0)), env.binary.as_deref())
        else {
            return Ok(Value::Null);
        };
        let key = (target, count.max(1));
        if let Some(hit) = memo.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return Ok(text(hit));
        }
        let argv: Vec<String> = vec![
            binary.to_string(),
            key.0.clone(),
            "--count".into(),
            key.1.to_string(),
            "--as".into(),
            "code".into(),
        ];
        let answer = crate::disassemble::parse_args(&argv)
            .and_then(|args| crate::disassemble::render(&args))
            .map(|listing| listing.text)
            .map_err(|e| eprintln!("note: disasm({}): {e}", key.0))
            .ok();
        if let Ok(mut m) = memo.lock() {
            m.insert(key, answer.clone());
        }
        Ok(text(answer))
    })
}

fn demangle(_: &Arc<Env>) -> Body {
    Box::new(|ctx| {
        Ok(match ctx.get_raw(0) {
            ValueRef::Text(t) => {
                let raw = String::from_utf8_lossy(t);
                Value::Text(
                    unlace_analysis::analyzers::demangle::demangle_raw(&raw)
                        .unwrap_or_else(|| raw.into_owned()),
                )
            }
            ValueRef::Integer(n) => Value::Integer(n),
            ValueRef::Real(r) => Value::Real(r),
            ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        })
    })
}

fn hexaddr(_: &Arc<Env>) -> Body {
    Box::new(|ctx| {
        Ok(match ctx.get_raw(0) {
            ValueRef::Integer(n) => Value::Text(format!("0x{:x}", n as u64)),
            ValueRef::Text(t) => match parse_address(String::from_utf8_lossy(t).trim()) {
                Some(a) => Value::Text(format!("0x{a:x}")),
                None => Value::Null,
            },
            _ => Value::Null,
        })
    })
}

fn addr(env: &Arc<Env>) -> Body {
    let lookup = Lookup::new(env);
    let by_function = format!(
        "SELECT start FROM {} WHERE name = ?1 ORDER BY start LIMIT 1",
        env.functions_table
    );
    Box::new(move |ctx| {
        Ok(match ctx.get_raw(0) {
            ValueRef::Integer(n) => Value::Integer(n),
            ValueRef::Text(t) => {
                let s = String::from_utf8_lossy(t).trim().to_string();
                match parse_address(&s) {
                    Some(a) => Value::Integer(unlace_project::to_sql_address(a)),
                    None => lookup
                        .one::<i64>(&by_function, &s)
                        .or_else(|| {
                            lookup.one(
                                "SELECT ea FROM names WHERE name = ?1 ORDER BY ea LIMIT 1",
                                &s,
                            )
                        })
                        .map_or(Value::Null, Value::Integer),
                }
            }
            _ => Value::Null,
        })
    })
}
