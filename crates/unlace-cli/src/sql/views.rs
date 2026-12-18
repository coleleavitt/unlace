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

/// `hop` and `thunk_target`: where each thunk (a function with IDA's FUNC_THUNK flag, 0x80)
/// ends. A hop leaves a thunk by the first jump or read inside it that goes outside it (a thunk
/// with no end reaches to the next function) and a pointer slot by its offset xref, so
/// `.setlocale` reaches `setlocale` through its GOT slot and `j_.x` reaches `x` through `.x`.
/// The target is the deepest hop that is a function or an import, else the address the chain
/// ends at when a name covers it (a pointer slot's own name never wins over what it points to).
macro_rules! thunk_targets {
    () => {
        "hop(thunk, ea, depth) AS (
             SELECT start, start, 0 FROM functions WHERE flags & 128
             UNION ALL
             SELECT h.thunk,
                    CASE WHEN t.start IS NOT NULL
                         THEN (SELECT x.\"to\" FROM xrefs x
                               WHERE x.frm >= t.start AND x.frm < t.stop
                                 AND x.type_name IN ('jump_near', 'jump_far', 'read')
                                 AND NOT (x.\"to\" >= t.start AND x.\"to\" < t.stop)
                               ORDER BY x.frm LIMIT 1)
                         ELSE (SELECT x.\"to\" FROM xrefs x
                               WHERE x.frm = h.ea AND x.type_name = 'offset' LIMIT 1)
                    END,
                    h.depth + 1
             FROM hop h
             LEFT JOIN (SELECT start,
                               COALESCE(end, (SELECT min(n.start) FROM functions n
                                              WHERE n.start > f.start), start + 1) AS stop
                        FROM functions f WHERE flags & 128) t ON t.start = h.ea
             WHERE h.ea IS NOT NULL AND h.depth < 8
               AND (t.start IS NOT NULL OR NOT EXISTS (SELECT 1 FROM functions WHERE start = h.ea))
         ),
         thunk_target(thunk, name, depth) AS (
             SELECT thunk, name, max(depth) FROM (
                 SELECT h.thunk, h.depth,
                        COALESCE(g.name, (SELECT i.name FROM imports i WHERE i.ea = h.ea),
                                 CASE WHEN h.depth = (SELECT max(e.depth) FROM hop e
                                                      WHERE e.thunk = h.thunk AND e.ea IS NOT NULL)
                                      THEN (SELECT n.name FROM names n WHERE n.ea = h.ea) END)
                            AS name
                 FROM hop h LEFT JOIN functions g ON g.start = h.ea
                 WHERE h.depth > 0 AND (g.flags IS NULL OR NOT g.flags & 128)
             )
             WHERE name IS NOT NULL
             GROUP BY thunk
         )"
    };
}

pub(crate) const VIEWS: &[View] = &[
    View {
        name: "calls",
        description: "Call edges: site, the calling function (caller_ea, caller) and the target \
                      (callee_ea, callee: a function's or a name's). A call to a thunk (an IDA \
                      PLT stub or j_ jump) names the function or import it ends in as callee, \
                      and the thunk's own name as thunk; thunk is NULL for any other call.",
        sql: concat!(
            "WITH RECURSIVE ",
            thunk_targets!(),
            " SELECT x.frm AS site, f.start AS caller_ea, f.name AS caller, x.\"to\" AS callee_ea,
                    COALESCE(tt.name, g.name, (SELECT n.name FROM names n WHERE n.ea = x.\"to\"))
                        AS callee,
                    CASE WHEN tt.name IS NOT NULL THEN g.name END AS thunk
             FROM xrefs x ",
            owner!("f", "x.frm"),
            " LEFT JOIN functions g ON g.start = x.\"to\"
             LEFT JOIN thunk_target tt ON tt.thunk = x.\"to\"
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
