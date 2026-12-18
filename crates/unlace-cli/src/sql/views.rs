//! The views `unlace sql` puts over the analysis tables. Each is a temporary view written in
//! the idb-rs names only, so it reads an IDA export and unlace's own analysis alike.
//!
//! To add one, append a [`View`] to [`VIEWS`]: `--help`, `--schema` and the docs list it from
//! here. A view over a table only some inputs have (Swift metadata, say) still goes here; a
//! statement naming it on another input then fails with "no such table", which says why.

use rusqlite::Connection;

pub(crate) struct View {
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) sql: &'static str,
}

/// The function holding `ea`: the one with the greatest start at or below it whose extent
/// (when it has one) covers it.
macro_rules! owner {
    ($alias:literal, $ea:literal) => {
        concat!(
            "LEFT JOIN functions ",
            $alias,
            " ON ",
            $alias,
            ".start = (SELECT max(start) FROM functions WHERE start <= ",
            $ea,
            ") AND (",
            $alias,
            ".end IS NULL OR ",
            $ea,
            " < ",
            $alias,
            ".end)"
        )
    };
}

pub(crate) const VIEWS: &[View] = &[
    View {
        name: "calls",
        description: "Call edges: site, the calling function (caller_ea, caller) and the target \
                      (callee_ea, callee: a function's or a name's).",
        sql: concat!(
            "SELECT x.frm AS site, f.start AS caller_ea, f.name AS caller, x.\"to\" AS callee_ea,
                    COALESCE(g.name, (SELECT n.name FROM names n WHERE n.ea = x.\"to\")) AS callee
             FROM xrefs x ",
            owner!("f", "x.frm"),
            " LEFT JOIN functions g ON g.start = x.\"to\"
             WHERE x.type_name IN ('call_near', 'call_far')"
        ),
    },
    View {
        name: "string_refs",
        description: "References to strings: the string (string_ea, text), the referencing \
                      site and the function holding it (func_ea, func; NULL from data).",
        sql: concat!(
            "SELECT s.ea AS string_ea, s.text AS text, x.frm AS site, f.start AS func_ea,
                    f.name AS func
             FROM strings s JOIN xrefs x ON x.\"to\" = s.ea ",
            owner!("f", "x.frm")
        ),
    },
];

/// Create every view on `conn` (temporary: nothing is written to the database).
pub(crate) fn create(conn: &Connection) -> rusqlite::Result<()> {
    for v in VIEWS {
        conn.execute_batch(&format!("CREATE TEMP VIEW {} AS {}", v.name, v.sql))?;
    }
    Ok(())
}
