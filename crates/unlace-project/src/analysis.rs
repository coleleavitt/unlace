//! unlace's own analysis stored in the tables `unlace idb export-sqlite` writes for an IDA
//! database (idb-rs's schema), so one query reads either. `project analyze` fills them; the
//! columns only IDA has stay NULL.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{Project, Result, schema, to_sql_address};

/// One `segments` row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Segment {
    pub start: u64,
    pub end: u64,
    pub name: String,
    pub class: String,
    pub perm: Option<String>,
    pub bitness: Option<&'static str>,
    pub kind: &'static str,
}

/// One `analysis_functions` row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Function {
    pub start: u64,
    pub end: Option<u64>,
    pub name: String,
    pub dummy_name: bool,
}

/// One `names` row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Name {
    pub ea: u64,
    pub name: String,
    pub is_public: Option<bool>,
    pub is_weak: Option<bool>,
}

/// One `imports` row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Import {
    pub module: Option<String>,
    pub ea: Option<u64>,
    pub name: String,
}

/// One `exports` row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Export {
    pub ea: u64,
    pub name: String,
}

/// One `strings` row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StringItem {
    pub ea: u64,
    pub len: u64,
    pub width: u8,
    pub terminated: bool,
    pub text: String,
    pub encoding: &'static str,
    pub section: Option<String>,
}

/// One `xrefs` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Xref {
    pub from: u64,
    pub to: u64,
    /// unlace's kind: `call`, `jump`, `data`, `read`, `write`, `vcall`, `pointer`.
    pub kind: &'static str,
}

impl Xref {
    /// IDA's `cref_t`/`dref_t` code and name for the kind, and whether it is a code ref.
    pub fn ida_type(&self) -> (u8, &'static str, bool) {
        match self.kind {
            "call" | "vcall" => (17, "call_near", true),
            "jump" => (19, "jump_near", true),
            "read" => (3, "read", false),
            "write" => (2, "write", false),
            _ => (1, "offset", false),
        }
    }
}

/// Everything one `project analyze` store writes.
#[derive(Clone, Debug, Default)]
pub struct Analysis {
    pub meta: Vec<(String, String)>,
    pub segments: Vec<Segment>,
    pub functions: Vec<Function>,
    pub names: Vec<Name>,
    pub imports: Vec<Import>,
    pub exports: Vec<Export>,
    pub strings: Vec<StringItem>,
    pub xrefs: Vec<Xref>,
}

/// The meta keys that say which run the stored analysis came from.
const OPTIONS_KEY: &str = "analysis_options";
const BUILD_KEY: &str = "unlace_build";

impl Project {
    /// Replace the stored analysis with `analysis` in one transaction. `options` and
    /// `tool_version` are recorded in `meta`, so [`Project::analysis_current`] can tell a
    /// rerun it has nothing to redo.
    pub fn analysis_put(
        &mut self,
        options: &str,
        tool_version: &str,
        analysis: &Analysis,
    ) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for table in schema::ANALYSIS_TABLES {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        {
            let mut stmt =
                tx.prepare("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)")?;
            for (key, value) in &analysis.meta {
                stmt.execute(params![key, value])?;
            }
            stmt.execute(params![OPTIONS_KEY, options])?;
            stmt.execute(params![BUILD_KEY, tool_version])?;
            stmt.execute(params![
                "analyzed_at",
                tx.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", [], |r| {
                    r.get::<_, String>(0)
                })?
            ])?;
        }
        {
            let mut stmt = tx.prepare(
                "INSERT INTO segments (start, end, name, class, perm, bitness, type)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for s in &analysis.segments {
                stmt.execute(params![
                    to_sql_address(s.start),
                    to_sql_address(s.end),
                    s.name,
                    s.class,
                    s.perm,
                    s.bitness,
                    s.kind
                ])?;
            }
        }
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO analysis_functions (start, end, name, dummy_name)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for f in &analysis.functions {
                stmt.execute(params![
                    to_sql_address(f.start),
                    f.end.map(to_sql_address),
                    f.name,
                    f.dummy_name
                ])?;
            }
        }
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO names (ea, name, is_public, is_weak) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for n in &analysis.names {
                stmt.execute(params![
                    to_sql_address(n.ea),
                    n.name,
                    n.is_public,
                    n.is_weak
                ])?;
            }
        }
        {
            let mut stmt =
                tx.prepare("INSERT INTO imports (module, ea, name) VALUES (?1, ?2, ?3)")?;
            for i in &analysis.imports {
                stmt.execute(params![i.module, i.ea.map(to_sql_address), i.name])?;
            }
            let mut stmt = tx.prepare("INSERT INTO exports (ea, name) VALUES (?1, ?2)")?;
            for x in &analysis.exports {
                stmt.execute(params![to_sql_address(x.ea), x.name])?;
            }
        }
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO strings (ea, len, width, layout, text, encoding, section)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for s in &analysis.strings {
                stmt.execute(params![
                    to_sql_address(s.ea),
                    s.len as i64,
                    s.width,
                    s.terminated.then_some("TerminatedChar"),
                    s.text,
                    s.encoding,
                    s.section
                ])?;
            }
        }
        {
            let mut stmt = tx.prepare(
                "INSERT INTO xrefs (frm, \"to\", type, type_name, is_code, user, kind)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
            )?;
            for x in &analysis.xrefs {
                let (code, name, is_code) = x.ida_type();
                stmt.execute(params![
                    to_sql_address(x.from),
                    to_sql_address(x.to),
                    code,
                    name,
                    is_code,
                    x.kind
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Does the stored analysis come from a run under `options` by this build? Then a
    /// rerun can keep it.
    pub fn analysis_current(&self, options: &str, tool_version: &str) -> Result<bool> {
        let get = |key: &str| -> Result<Option<String>> {
            Ok(self
                .conn
                .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                    r.get(0)
                })
                .optional()?)
        };
        Ok(get(OPTIONS_KEY)?.as_deref() == Some(options)
            && get(BUILD_KEY)?.as_deref() == Some(tool_version))
    }

    /// Row counts of the analysis tables, in [`schema::ANALYSIS_TABLES`] order.
    pub fn analysis_counts(&self) -> Result<Vec<(&'static str, i64)>> {
        schema::ANALYSIS_TABLES
            .iter()
            .map(|table| {
                let n = self
                    .conn
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
                Ok((*table, n))
            })
            .collect()
    }
}
