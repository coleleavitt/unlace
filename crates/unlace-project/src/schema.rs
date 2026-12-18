//! The project file's schema and its migrations.
//!
//! The file is an ordinary SQLite database. `PRAGMA application_id` marks it as an unlace project,
//! `PRAGMA user_version` holds the schema version, and `schema_migrations` records when each
//! migration ran. A migration runs once, in order, inside the transaction that opens the file for
//! writing; a file from a newer unlace (a higher version than [`CURRENT_VERSION`]) is refused
//! rather than half-read.

/// `PRAGMA application_id` of an unlace project file: "UNLC".
pub const APPLICATION_ID: i64 = 0x554e_4c43;

/// The schema version this build writes.
pub const CURRENT_VERSION: i64 = 5;

/// Each migration takes the schema from version `n - 1` to `n` (index `n - 1`).
pub const MIGRATIONS: &[&str] = &[
    // v1: the binary identity and one table per kind of override.
    "CREATE TABLE schema_migrations (
         version INTEGER PRIMARY KEY,
         applied_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
     );
     CREATE TABLE binary (
         id INTEGER PRIMARY KEY CHECK (id = 1),
         sha256 TEXT NOT NULL,
         path TEXT,
         size INTEGER
     );
     CREATE TABLE functions (
         address INTEGER PRIMARY KEY,
         end_address INTEGER,
         name TEXT
     );
     CREATE TABLE prototypes (
         function TEXT PRIMARY KEY,
         declaration TEXT NOT NULL
     );
     CREATE TABLE locals (
         target TEXT PRIMARY KEY,
         name TEXT,
         type TEXT,
         isolate INTEGER NOT NULL DEFAULT 0
     );
     CREATE TABLE types (
         name TEXT PRIMARY KEY,
         declaration TEXT NOT NULL
     );
     CREATE TABLE data (
         address INTEGER PRIMARY KEY,
         declaration TEXT NOT NULL
     );
     CREATE TABLE comments (
         target TEXT PRIMARY KEY,
         text TEXT NOT NULL
     );
     CREATE TABLE callsites (
         target TEXT PRIMARY KEY,
         callee TEXT,
         prototype TEXT
     );
     CREATE TABLE patches (
         address INTEGER PRIMARY KEY,
         bytes BLOB NOT NULL
     );
     CREATE TABLE bookmarks (
         address INTEGER PRIMARY KEY,
         title TEXT NOT NULL,
         description TEXT NOT NULL DEFAULT ''
     );
     CREATE TABLE assertions (
         kind TEXT NOT NULL,
         target TEXT NOT NULL,
         directive TEXT NOT NULL,
        PRIMARY KEY (kind, target)
    );",
    // v2: the analysis cache (decompile results keyed by binary hash, request and tool version).
    "CREATE TABLE decompile_cache (
        key TEXT PRIMARY KEY,
        sha256 TEXT NOT NULL,
        tool_version TEXT NOT NULL,
        text TEXT NOT NULL,
        failure TEXT,
        created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
    );",
    // v3: one row per decompiled function; the source of truth for `functions`, `decompile` and exports.
    "CREATE TABLE decompiled (
        address INTEGER NOT NULL,
        options TEXT NOT NULL,
        byte_address INTEGER NOT NULL DEFAULT 0,
        name TEXT NOT NULL,
        aliases TEXT NOT NULL DEFAULT '[]',
        size INTEGER NOT NULL DEFAULT 0,
        text TEXT,
        failure TEXT,
        tool_version TEXT NOT NULL,
        created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
        PRIMARY KEY (address, options)
    );
    CREATE TABLE decompiled_runs (
        options TEXT PRIMARY KEY,
        tool_version TEXT NOT NULL,
        language TEXT NOT NULL,
        seq INTEGER NOT NULL,
        stored_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
    );",
    // v4: unlace's own analysis in the tables and columns of `unlace idb export-sqlite`
    // (idb-rs's schema), so one query reads either. `functions` and `comments` already name
    // directive tables, so those two are stored as `analysis_functions`/`analysis_comments`
    // and `project query --analysis` shows them under the idb-rs names.
    "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
    CREATE TABLE segments (
        start INTEGER, end INTEGER, name TEXT, class TEXT, perm TEXT,
        bitness INTEGER, type TEXT, align TEXT, comb TEXT, selector INTEGER,
        flags TEXT, orgbase INTEGER, color INTEGER
    );
    CREATE TABLE analysis_functions (
        start INTEGER PRIMARY KEY, end INTEGER, name TEXT, dummy_name INTEGER, flags INTEGER,
        flags_text TEXT, frame INTEGER, frsize INTEGER, frregs INTEGER,
        argsize INTEGER, fpd INTEGER, tailqty INTEGER, pntqty INTEGER,
        regvarqty INTEGER, llabelqty INTEGER, color INTEGER, prototype TEXT
    );
    CREATE TABLE function_chunks (start INTEGER, end INTEGER, owner INTEGER, flags INTEGER);
    CREATE TABLE names (
        ea INTEGER PRIMARY KEY, name TEXT, aflags INTEGER, is_public INTEGER, is_weak INTEGER
    );
    CREATE TABLE analysis_comments (ea INTEGER, kind TEXT, line INTEGER, text TEXT);
    CREATE TABLE imports (module TEXT, ea INTEGER, name TEXT, ordinal INTEGER);
    CREATE TABLE exports (ea INTEGER, name TEXT, forwarded TEXT, prototype TEXT);
    CREATE TABLE heads (ea INTEGER PRIMARY KEY, size INTEGER, flags INTEGER, kind TEXT, data_type TEXT);
    CREATE TABLE strings (
        ea INTEGER PRIMARY KEY, len INTEGER, width INTEGER, layout TEXT, text TEXT,
        encoding TEXT, section TEXT
    );
    CREATE TABLE xrefs (
        frm INTEGER, \"to\" INTEGER, type INTEGER, type_name TEXT, is_code INTEGER, user INTEGER,
        kind TEXT
    );
    CREATE VIEW pseudocode AS
        SELECT byte_address AS ea, name, text FROM decompiled
        WHERE text IS NOT NULL
          AND options = (SELECT options FROM decompiled_runs ORDER BY seq DESC LIMIT 1);
    CREATE INDEX segments_start ON segments(start);
    CREATE INDEX analysis_functions_name ON analysis_functions(name);
    CREATE INDEX analysis_functions_end ON analysis_functions(end);
    CREATE INDEX function_chunks_owner ON function_chunks(owner);
    CREATE INDEX names_name ON names(name);
    CREATE INDEX analysis_comments_ea ON analysis_comments(ea);
    CREATE INDEX imports_name ON imports(name);
    CREATE INDEX imports_ea ON imports(ea);
    CREATE INDEX exports_name ON exports(name);
    CREATE INDEX exports_ea ON exports(ea);
    CREATE INDEX xrefs_frm ON xrefs(frm);
    CREATE INDEX xrefs_to ON xrefs(\"to\");",
    // v5: a cached decompile records what it depended on, so a directive outside that set
    // keeps it; the v2 rows were keyed by every directive and are dropped.
    "DELETE FROM decompile_cache;
    ALTER TABLE decompile_cache ADD COLUMN closure TEXT;
    ALTER TABLE decompile_cache ADD COLUMN inventory TEXT;
    ALTER TABLE decompile_cache ADD COLUMN digest TEXT;
    CREATE TABLE decompile_cache_inventory (
        digest TEXT PRIMARY KEY,
        entries TEXT NOT NULL
    );",
];

/// The analysis tables stored under another name, and the idb-rs name
/// `project query --analysis` shows each under.
pub const ANALYSIS_RENAMED: &[(&str, &str)] = &[
    ("functions", "analysis_functions"),
    ("comments", "analysis_comments"),
];

/// The tables `project analyze` refills on every store, all in one transaction.
pub const ANALYSIS_TABLES: &[&str] = &[
    "meta",
    "segments",
    "analysis_functions",
    "function_chunks",
    "names",
    "analysis_comments",
    "imports",
    "exports",
    "heads",
    "strings",
    "xrefs",
];

/// One column of a user table: name, SQLite type, description.
pub type Column = (&'static str, &'static str, &'static str);

/// Every user table: name, key columns, description, columns. `unlace project schema` prints it.
pub const DESCRIPTION: &[(&str, &[&str], &str, &[Column])] = &[
    (
        "binary",
        &["id"],
        "The binary the project is bound to (one row).",
        &[
            ("id", "INTEGER", "Always 1."),
            (
                "sha256",
                "TEXT",
                "Lowercase hex SHA-256 of the binary's bytes: the identity --project checks.",
            ),
            (
                "path",
                "TEXT",
                "The path it was recorded from (informational).",
            ),
            ("size", "INTEGER", "Its size in bytes."),
        ],
    ),
    (
        "types",
        &["name"],
        "C types interned before everything else (directive: typedef).",
        &[
            (
                "name",
                "TEXT",
                "The declared name: 'struct point', 'point_t'.",
            ),
            (
                "declaration",
                "TEXT",
                "The C declaration, as given to typedef.",
            ),
        ],
    ),
    (
        "functions",
        &["address"],
        "Function entries, extents and names (directive: function).",
        &[
            (
                "address",
                "INTEGER",
                "Entry address (64-bit, stored bit for bit; printf('0x%x', address) prints it).",
            ),
            (
                "end_address",
                "INTEGER",
                "Exclusive end of the declared extent, or NULL for the natural one.",
            ),
            (
                "name",
                "TEXT",
                "The function's name, or NULL to keep the image's.",
            ),
        ],
    ),
    (
        "data",
        &["address"],
        "Named, typed globals (directive: data).",
        &[
            ("address", "INTEGER", "Address of the global."),
            (
                "declaration",
                "TEXT",
                "The C declaration giving its type and name.",
            ),
        ],
    ),
    (
        "prototypes",
        &["function"],
        "Function signatures (directive: prototype).",
        &[
            (
                "function",
                "TEXT",
                "The function, a name or an address as written.",
            ),
            ("declaration", "TEXT", "The C declaration of the signature."),
        ],
    ),
    (
        "patches",
        &["address"],
        "Bytes overlaid on the loaded image (directive: bytes).",
        &[
            ("address", "INTEGER", "First patched address."),
            ("bytes", "BLOB", "The bytes (hex in query output)."),
        ],
    ),
    (
        "assertions",
        &["kind", "target"],
        "Directives stored verbatim: param, return, flow, format, readonly, volatile, register, noreturn.",
        &[
            ("kind", "TEXT", "The directive keyword."),
            (
                "target",
                "TEXT",
                "What it is about: its first argument ([func::]addr, storage, range, register).",
            ),
            ("directive", "TEXT", "The whole directive, as applied."),
        ],
    ),
    (
        "callsites",
        &["target"],
        "Indirect-call targets and per-call prototypes (directives: callee, callproto).",
        &[
            ("target", "TEXT", "The call instruction: [func::]address."),
            (
                "callee",
                "TEXT",
                "The function it calls (name or address), or NULL.",
            ),
            (
                "prototype",
                "TEXT",
                "The C declaration of that one call, or NULL.",
            ),
        ],
    ),
    (
        "locals",
        &["target"],
        "Local variable names, types and isolation (directives: name, type, isolate).",
        &[
            (
                "target",
                "TEXT",
                "The local as the decompiler names it: [func::]symbol.",
            ),
            ("name", "TEXT", "Its new name, or NULL."),
            ("type", "TEXT", "Its C type, or NULL."),
            (
                "isolate",
                "INTEGER",
                "1: never merged with another variable.",
            ),
        ],
    ),
    (
        "comments",
        &["target"],
        "Comments rendered into the C (directive: comment).",
        &[
            ("target", "TEXT", "The instruction: [func::]address."),
            ("text", "TEXT", "The comment."),
        ],
    ),
    (
        "bookmarks",
        &["address"],
        "Places worth returning to; for the reader, never sent to the engine.",
        &[
            ("address", "INTEGER", "The address."),
            ("title", "TEXT", "A short title."),
            ("description", "TEXT", "Longer notes (empty by default)."),
        ],
    ),
    (
        "decompile_cache",
        &["key"],
        "Cached decompile results; never read as overrides. Safe to delete.",
        &[
            (
                "key",
                "TEXT",
                "Hash of the binary SHA-256, the canonical request and the tool version (not the project's directives).",
            ),
            ("sha256", "TEXT", "SHA-256 of the binary the result is for."),
            (
                "tool_version",
                "TEXT",
                "The unlace build that produced it; other builds' rows are purged.",
            ),
            ("text", "TEXT", "The rendered output (text or JSON)."),
            (
                "failure",
                "TEXT",
                "The failure message, if the run reported one.",
            ),
            ("created_at", "TEXT", "UTC time stored (ISO 8601)."),
            (
                "closure",
                "TEXT",
                "JSON array of the entry addresses the function reaches by call, tail jump or taken address, itself included.",
            ),
            (
                "inventory",
                "TEXT",
                "The decompile_cache_inventory row the run's function names and extents are in.",
            ),
            (
                "digest",
                "TEXT",
                "Hash of the project directives the result depends on; a lookup recomputes it.",
            ),
        ],
    ),
    (
        "decompile_cache_inventory",
        &["digest"],
        "The function inventory a cached decompile saw, shared by the rows that name it.",
        &[
            ("digest", "TEXT", "SHA-256 of `entries`."),
            (
                "entries",
                "TEXT",
                "JSON array of [address, printed address, size, [names]] per function entry.",
            ),
        ],
    ),
    (
        "decompiled",
        &["address", "options"],
        "One row per decompiled function; the source of truth for `functions`, `decompile` and exports.",
        &[
            ("address", "INTEGER", "The function's address."),
            (
                "options",
                "TEXT",
                "Hash of the options the function was decompiled with.",
            ),
            ("byte_address", "INTEGER", "The engine's byte offset."),
            ("name", "TEXT", "The function's name."),
            (
                "aliases",
                "TEXT",
                "Other names, as a JSON array of strings.",
            ),
            ("size", "INTEGER", "Size in bytes (0 if unknown)."),
            ("text", "TEXT", "The decompiled C, if it succeeded."),
            ("failure", "TEXT", "The failure message, if it failed."),
            ("tool_version", "TEXT", "The unlace build that produced it."),
            ("created_at", "TEXT", "UTC time stored (ISO 8601)."),
        ],
    ),
    (
        "decompiled_runs",
        &["options"],
        "One row per stored `project analyze` run: which options key is the latest result set.",
        &[
            (
                "options",
                "TEXT",
                "The options key the run stored its functions under.",
            ),
            ("tool_version", "TEXT", "The unlace build that ran it."),
            (
                "language",
                "TEXT",
                "The output language its text is in (`c-language` for C).",
            ),
            (
                "seq",
                "INTEGER",
                "Increases with every stored run; the highest is the latest.",
            ),
            ("stored_at", "TEXT", "UTC time stored (ISO 8601)."),
        ],
    ),
    (
        "meta",
        &["key"],
        "Analysis (idb-rs schema): what the stored analysis is of and how it was made. Keys: \
         input_file, input_file_size, input_file_sha256, processor, format, entry_point, \
         producer, unlace_build, analysis_options, analyzed_at.",
        &[("key", "TEXT", "The key."), ("value", "TEXT", "Its value.")],
    ),
    (
        "segments",
        &["start"],
        "Analysis (idb-rs schema): the loader's sections (or its segments when there are none).",
        &[
            ("start", "INTEGER", "First address."),
            ("end", "INTEGER", "Exclusive end address."),
            ("name", "TEXT", "The section name."),
            (
                "class",
                "TEXT",
                "CODE, DATA, CONST, BSS, or the loader's kind in capitals.",
            ),
            (
                "perm",
                "TEXT",
                "rwx with - for a missing right; NULL when the loader does not say.",
            ),
            ("bitness", "INTEGER", "S16Bits, S32Bits or S64Bits."),
            ("type", "TEXT", "Code, Data, Bss or Norm."),
            ("align", "TEXT", "NULL (IDA only)."),
            ("comb", "TEXT", "NULL (IDA only)."),
            ("selector", "INTEGER", "NULL (IDA only)."),
            ("flags", "TEXT", "NULL (IDA only)."),
            ("orgbase", "INTEGER", "NULL (IDA only)."),
            ("color", "INTEGER", "NULL (IDA only)."),
        ],
    ),
    (
        "analysis_functions",
        &["start"],
        "Analysis (idb-rs `functions`): every function `unlace functions` lists. \
         `project query --analysis` names it `functions`.",
        &[
            (
                "start",
                "INTEGER",
                "Entry address, as `unlace functions` prints it.",
            ),
            (
                "end",
                "INTEGER",
                "Exclusive end of the inventory extent; NULL when unmeasured.",
            ),
            ("name", "TEXT", "The canonical name."),
            (
                "dummy_name",
                "INTEGER",
                "1: the name is generated (sub_...), not from the image.",
            ),
            ("flags", "INTEGER", "NULL (IDA only)."),
            ("flags_text", "TEXT", "NULL (IDA only)."),
            ("frame", "INTEGER", "NULL (IDA only)."),
            ("frsize", "INTEGER", "NULL (IDA only)."),
            ("frregs", "INTEGER", "NULL (IDA only)."),
            ("argsize", "INTEGER", "NULL (IDA only)."),
            ("fpd", "INTEGER", "NULL (IDA only)."),
            ("tailqty", "INTEGER", "NULL (IDA only)."),
            ("pntqty", "INTEGER", "NULL (IDA only)."),
            ("regvarqty", "INTEGER", "NULL (IDA only)."),
            ("llabelqty", "INTEGER", "NULL (IDA only)."),
            ("color", "INTEGER", "NULL (IDA only)."),
            ("prototype", "TEXT", "NULL: the decompiled text carries it."),
        ],
    ),
    (
        "function_chunks",
        &["start"],
        "Analysis (idb-rs schema): function tail chunks. Empty: the inventory has no tails.",
        &[
            ("start", "INTEGER", "First address."),
            ("end", "INTEGER", "Exclusive end address."),
            ("owner", "INTEGER", "The owning function's entry."),
            ("flags", "INTEGER", "IDA's chunk flags."),
        ],
    ),
    (
        "names",
        &["ea"],
        "Analysis (idb-rs schema): named addresses: functions with a non-generated name, \
         then data symbols.",
        &[
            ("ea", "INTEGER", "The address."),
            ("name", "TEXT", "The name."),
            ("aflags", "INTEGER", "NULL (IDA only)."),
            (
                "is_public",
                "INTEGER",
                "1: a global symbol; NULL when the binding is unknown.",
            ),
            (
                "is_weak",
                "INTEGER",
                "1: a weak symbol; NULL when the binding is unknown.",
            ),
        ],
    ),
    (
        "analysis_comments",
        &["ea"],
        "Analysis (idb-rs `comments`): empty, the analysis writes no comments. \
         `project query --analysis` names it `comments`.",
        &[
            ("ea", "INTEGER", "The address."),
            (
                "kind",
                "TEXT",
                "regular, repeatable, anterior, posterior, function.",
            ),
            ("line", "INTEGER", "Line of an anterior/posterior comment."),
            ("text", "TEXT", "The comment."),
        ],
    ),
    (
        "imports",
        &["name"],
        "Analysis (idb-rs schema): the image's imported symbols.",
        &[
            (
                "module",
                "TEXT",
                "The library, when the format names one (PE, Mach-O); NULL on ELF.",
            ),
            (
                "ea",
                "INTEGER",
                "The function entry that stands for it (PLT stub, IAT slot), or NULL.",
            ),
            ("name", "TEXT", "The imported name."),
            ("ordinal", "INTEGER", "NULL: imports by ordinal are named."),
        ],
    ),
    (
        "exports",
        &["ea"],
        "Analysis (idb-rs schema): the image's exported symbols and its entry point.",
        &[
            ("ea", "INTEGER", "The address."),
            ("name", "TEXT", "The exported name."),
            ("forwarded", "TEXT", "NULL (IDA only)."),
            ("prototype", "TEXT", "NULL (IDA only)."),
        ],
    ),
    (
        "heads",
        &["ea"],
        "Analysis (idb-rs schema): IDA's per-item map. Empty: unlace keeps no item map.",
        &[
            ("ea", "INTEGER", "The address."),
            ("size", "INTEGER", "Item size."),
            ("flags", "INTEGER", "IDA's flags word."),
            ("kind", "TEXT", "code or data."),
            ("data_type", "TEXT", "Data type name."),
        ],
    ),
    (
        "strings",
        &["ea"],
        "Analysis (idb-rs schema, two more columns): the strings `unlace strings` lists \
         (encoding ascii) and `--encoding utf16` adds.",
        &[
            ("ea", "INTEGER", "Address of the first character."),
            (
                "len",
                "INTEGER",
                "Bytes occupied, terminator included (an unterminated run: its visible bytes).",
            ),
            ("width", "INTEGER", "Bytes per character: 1 or 2."),
            (
                "layout",
                "TEXT",
                "TerminatedChar for a NUL-ended string, NULL for a run ended by another byte.",
            ),
            ("text", "TEXT", "The decoded text, terminator excluded."),
            ("encoding", "TEXT", "unlace's encoding: ascii or utf16."),
            (
                "section",
                "TEXT",
                "The section it is in; NULL when scanned by segment.",
            ),
        ],
    ),
    (
        "xrefs",
        &["frm", "to"],
        "Analysis (idb-rs schema, one more column): every reference `unlace xrefs` reports, \
         instruction edges and data-held pointers.",
        &[
            (
                "frm",
                "INTEGER",
                "The referencing instruction, or the pointer's slot.",
            ),
            (
                "to",
                "INTEGER",
                "The referenced address (quote it: \"to\").",
            ),
            (
                "type",
                "INTEGER",
                "IDA's cref_t/dref_t: 17 call, 19 jump, 1 offset, 3 read, 2 write.",
            ),
            (
                "type_name",
                "TEXT",
                "IDA's name for type: call_near, jump_near, offset, read, write.",
            ),
            ("is_code", "INTEGER", "1 for a call or jump."),
            ("user", "INTEGER", "0: found by analysis."),
            (
                "kind",
                "TEXT",
                "unlace's kind (`unlace xrefs --kind`): call, jump, data, read, write, vcall, pointer.",
            ),
        ],
    ),
    (
        "pseudocode",
        &["ea"],
        "Analysis (idb-rs schema, a view): the latest `project analyze` run's C, one row per \
         decompiled function.",
        &[
            ("ea", "INTEGER", "The function's byte address."),
            ("name", "TEXT", "The function's name."),
            ("text", "TEXT", "The decompiled C."),
        ],
    ),
    (
        "schema_migrations",
        &["version"],
        "When each schema migration ran.",
        &[
            (
                "version",
                "INTEGER",
                "The schema version the migration reached.",
            ),
            ("applied_at", "TEXT", "UTC time it ran (ISO 8601)."),
        ],
    ),
];

/// The tables a user may name in `get`/`list`, in the order their directives apply.
pub const TABLES: &[&str] = &[
    "types",
    "functions",
    "data",
    "prototypes",
    "patches",
    "assertions",
    "callsites",
    "locals",
    "comments",
    "bookmarks",
];
