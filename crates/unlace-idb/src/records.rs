//! A database read into the rows of idb-rs's `export-sqlite` tool (`tools/export_sqlite.rs`):
//! the raw netnodes, and the segments, functions with their chunks and register variables,
//! names, comments, imports, exports, items, string literals and cross-references decoded
//! from them.
//!
//! Ported from idb-rs (https://github.com/Vector35/idb-rs, Apache-2.0), Copyright Rubens
//! Brandao and the idb-rs contributors; see NOTICE.

use std::collections::BTreeMap;
use std::path::Path;

use crate::bytes::Item;
use crate::database::{Parts, Walk, parts};
use crate::id0::{ARRAY_ALT_TAG, ARRAY_SUP_TAG, Entry, Id0};
use crate::reader::{Reader, Width, cstr};
use crate::root::{self, RootInfo};
use crate::{Error, Info, Result, TypeInfo};

const FUNC_TAIL: u64 = 0x8000;
/// Every `FUNC_*` bit IDA defines (`funcs.hpp`); 0x2000 is unused.
const FUNC_VALID: u64 = 0x1f_ffff & !0x2000;
const NALT_AFLAGS: u64 = 8;
const NALT_STRTYPE: u64 = 16;
const NSUP_REGVARS: u64 = 0x4000;
const NSUP_TYPEINFO: u64 = 0x3000;
const MS_CLS: u32 = 0x0000_0600;
const FF_DATA: u32 = 0x0000_0400;
const FF_CODE: u32 = 0x0000_0600;
const DT_TYPE: u32 = 0xf000_0000;
const FF_STRLIT: u32 = 0x5000_0000;
const XREF_USER: u8 = 0x20;
/// The most bytes of one string literal read for its text.
const MAX_STRING_BYTES: u64 = 1 << 20;
const RIDX_H_PATH: i64 = 65;
const RIDX_C_MACROS: i64 = 66;
const RIDX_IDA_VERSION: i64 = 1303;
const RIDX_ALT_VERSION: i64 = -1;
const RIDX_ALT_CTIME: i64 = -2;
const RIDX_ALT_ELAPSED: i64 = -3;
const RIDX_ALT_NOPENS: i64 = -4;

/// One `$ segs` record.
#[derive(Clone, Debug)]
pub struct SegmentRow {
    pub start: u64,
    pub end: u64,
    pub name: Option<String>,
    pub class: Option<String>,
    /// `rwx` with `-` for a missing right; `None` when the database records none.
    pub perm: Option<String>,
    /// idb-rs's names: `S16Bits`, `S32Bits`, `S64Bits`.
    pub bitness: &'static str,
    /// `Norm`, `Xtrn`, `Code`, `Data`, `Bss`, ...
    pub kind: &'static str,
    /// `Abs`, `RelByte`, `RelPara`, ...
    pub align: &'static str,
    /// `Priv`, `Pub`, `Stack`, ...
    pub comb: &'static str,
    pub selector: u64,
    /// `SegmentFlag(Orgbase,LoaderCreated)`.
    pub flags: String,
    pub orgbase: u64,
    pub color: u32,
}

/// One function entry chunk (`func_t` that is not a tail).
#[derive(Clone, Debug)]
pub struct FunctionRow {
    pub start: u64,
    pub end: u64,
    /// `None` when the database holds no name for it.
    pub name: Option<String>,
    pub flags: u64,
    pub frame: u64,
    pub frsize: u64,
    pub frregs: u16,
    pub argsize: u64,
    pub fpd: u64,
    pub tailqty: u16,
    pub pntqty: u16,
    pub regvarqty: u16,
    pub llabelqty: u16,
    pub color: Option<u32>,
    pub type_info: Option<TypeInfo>,
}

/// One function tail chunk.
#[derive(Clone, Debug)]
pub struct ChunkRow {
    pub start: u64,
    pub end: u64,
    pub owner: u64,
    pub flags: u64,
}

/// A register renamed over a range of a function (`regvar_t`).
#[derive(Clone, Debug)]
pub struct RegVarRow {
    pub func: u64,
    pub start: u64,
    pub end: u64,
    pub register: String,
    pub name: String,
    pub comment: String,
}

/// An address the NAM section lists.
#[derive(Clone, Debug)]
pub struct NameRow {
    pub address: u64,
    pub name: Option<String>,
    /// `NALT_AFLAGS`.
    pub aflags: Option<u64>,
}

/// A comment: `regular`, `repeatable`, `anterior`, `posterior` (with its line), or a
/// function's `function` / `function_repeatable` comment.
#[derive(Clone, Debug)]
pub struct CommentRow {
    pub address: u64,
    pub kind: &'static str,
    pub line: u64,
    pub text: String,
}

/// One imported symbol of `$ imports`.
#[derive(Clone, Debug)]
pub struct ImportRow {
    pub module: Option<String>,
    pub address: u64,
    pub name: String,
    pub ordinal: Option<u64>,
}

/// One `$ entry points` entry that has both an address and a name.
#[derive(Clone, Debug)]
pub struct ExportRow {
    pub address: u64,
    pub name: String,
    pub forwarded: Option<String>,
    /// The type string stored for the entry, without field names.
    pub type_info: Option<TypeInfo>,
}

/// A code or data item.
#[derive(Clone, Debug)]
pub struct HeadRow {
    pub address: u64,
    pub size: u64,
    pub flags: u32,
    /// `code` or `data`.
    pub kind: &'static str,
    /// For data, idb-rs's name of its type: `Byte`, `Dword`, `Strlit`, `Struct`, ...
    pub data_type: Option<&'static str>,
}

/// A string literal item and its text.
#[derive(Clone, Debug)]
pub struct StringRow {
    pub address: u64,
    pub len: u64,
    /// Bytes per character: 1, 2 or 4.
    pub width: u8,
    /// `TerminatedChar`, `Pascal1`, `Pascal2` or `Pascal4`.
    pub layout: &'static str,
    pub text: String,
}

/// A cross-reference from an `x` (code) or `d` (data) netnode tag.
#[derive(Clone, Debug)]
pub struct XrefRow {
    pub from: u64,
    pub to: u64,
    /// The raw `cref_t`/`dref_t` byte with its `XREF_*` bits.
    pub kind: u8,
    pub type_name: &'static str,
    pub is_code: bool,
    pub user: bool,
}

/// One ID0 entry with its key split as a netnode key, when it is one.
#[derive(Clone, Copy, Debug)]
pub struct NetnodeRow<'a> {
    pub key: &'a [u8],
    pub value: &'a [u8],
    pub node: Option<u64>,
    pub tag: Option<u8>,
    /// The address-sized index after the tag.
    pub idx: Option<u64>,
    /// The rest of the key when it is not an index (a hash key).
    pub subkey: Option<&'a [u8]>,
}

/// Decode failures per table: how many, and the first one's message.
pub type RecordErrors = BTreeMap<&'static str, (u64, String)>;

/// A database's contents as export rows.
pub struct Records {
    pub info: Info,
    /// `(key, value)` of the database-wide facts.
    pub meta: Vec<(&'static str, String)>,
    pub segment_strings: Vec<(u64, String)>,
    pub segments: Vec<SegmentRow>,
    /// In `$ funcs` order (address order).
    pub functions: Vec<FunctionRow>,
    pub chunks: Vec<ChunkRow>,
    pub regvars: Vec<RegVarRow>,
    pub names: Vec<NameRow>,
    /// Function comments first, then the comments on items in netnode order.
    pub comments: Vec<CommentRow>,
    pub imports: Vec<ImportRow>,
    pub exports: Vec<ExportRow>,
    pub heads: Vec<HeadRow>,
    pub strings: Vec<StringRow>,
    pub xrefs: Vec<XrefRow>,
    /// The database's type library section, when it has one.
    pub til: Option<Vec<u8>>,
    pub errors: RecordErrors,
    id0: Id0,
    w: Width,
    netdelta: u64,
}

impl Records {
    /// Read the `.idb`/`.i64` at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let data = std::fs::read(path.as_ref())?;
        Self::from_bytes(&data)
    }

    /// Read a database held in memory.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        std::panic::catch_unwind(|| read(data))
            .unwrap_or_else(|_| Err(Error::Format("the IDB reader panicked".into())))
    }

    /// Every ID0 entry in key order.
    pub fn netnodes(&self) -> impl Iterator<Item = NetnodeRow<'_>> {
        let w = self.w;
        self.id0.entries.iter().map(move |e| netnode_row(w, e))
    }

    /// The netnode that holds an address's facts.
    pub fn node_of(&self, address: u64) -> u64 {
        if address == self.w.max() {
            address
        } else {
            self.w.wrap(address.wrapping_add(self.netdelta))
        }
    }
}

pub(crate) fn netnode_row(w: Width, e: &Entry) -> NetnodeRow<'_> {
    let word = w.bytes();
    let key = e.key.as_slice();
    let mut row = NetnodeRow {
        key,
        value: &e.value,
        node: None,
        tag: None,
        idx: None,
        subkey: None,
    };
    if key.first() != Some(&b'.') || key.len() <= word {
        return row;
    }
    row.node = w.from_be(&key[1..1 + word]);
    row.tag = key.get(1 + word).copied();
    let rest = key.get(2 + word..).unwrap_or(&[]);
    row.idx = (rest.len() == word).then(|| w.from_be(rest)).flatten();
    row.subkey = (!rest.is_empty() && row.idx.is_none()).then_some(rest);
    row
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn trim_nul(value: &[u8]) -> &[u8] {
    value.strip_suffix(b"\0").unwrap_or(value)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Errors(RecordErrors);

impl Errors {
    fn add(&mut self, table: &'static str, err: impl std::fmt::Display) {
        let entry = self.0.entry(table).or_insert((0, err.to_string()));
        entry.0 += 1;
    }
}

fn read(data: &[u8]) -> Result<Records> {
    let Parts {
        w,
        id0,
        root,
        bytes,
        names,
        til,
    } = parts(data)?;
    let mut walk = Walk {
        w,
        id0: &id0,
        root: &root,
        bytes: &bytes,
        errors: Vec::new(),
    };
    let info = walk.info()?;
    let mut e = Errors(BTreeMap::new());
    let x = Ctx {
        w,
        id0: &id0,
        root: &root,
        walk: &walk,
    };
    let meta = x.meta(&mut e);
    let (segment_strings, segments) = x.segments(&mut e);
    let mut comments = Vec::new();
    let (functions, chunks, regvars) = x.functions(&mut comments, &mut e);
    let names = x.names(&names, &mut e);
    let imports = x.imports(&mut e);
    let exports = x.exports(&mut e);
    let items = walk.bytes.items();
    let (heads, strings) = x.heads(&items, &mut e);
    let xrefs = x.netnode_facts(&mut comments, &mut e);
    let netdelta = root.netdelta;
    Ok(Records {
        info,
        meta,
        segment_strings,
        segments,
        functions,
        chunks,
        regvars,
        names,
        comments,
        imports,
        exports,
        heads,
        strings,
        xrefs,
        til,
        errors: e.0,
        id0,
        w,
        netdelta,
    })
}

struct Ctx<'a> {
    w: Width,
    id0: &'a Id0,
    root: &'a RootInfo,
    walk: &'a Walk<'a>,
}

impl Ctx<'_> {
    fn node(&self, address: u64) -> u64 {
        self.walk.node(address)
    }

    fn address(&self, node: u64) -> u64 {
        self.w.wrap(node.wrapping_sub(self.root.netdelta))
    }

    fn root_value(&self, index: i64, tag: u8) -> Option<&[u8]> {
        let root = root::root_node(self.id0).ok()?;
        root::root_value(self.id0, root, index, tag)
    }

    fn meta(&self, e: &mut Errors) -> Vec<(&'static str, String)> {
        let w = self.w;
        let mut rows: Vec<(&'static str, String)> = vec![
            ("bitness", (w.bytes() * 8).to_string()),
            ("processor", self.root.processor.clone()),
            ("idb_version", self.root.version.to_string()),
            ("netdelta", format!("{:#x}", self.root.netdelta)),
            ("ida_info", format!("{:?}", self.root)),
        ];
        let mut opt =
            |key: &'static str, value: std::result::Result<Option<String>, String>| match value {
                Ok(Some(v)) => rows.push((key, v)),
                Ok(None) => {}
                Err(err) => e.add("meta", format!("{key}: {err}")),
            };
        let alt = |index: i64, what: &str| -> std::result::Result<Option<u64>, String> {
            self.root_value(index, ARRAY_ALT_TAG)
                .map(|v| {
                    w.from_le(v)
                        .ok_or_else(|| format!("Unable to parse {what}"))
                })
                .transpose()
        };
        let sup = |index: i64| self.root_value(index, ARRAY_SUP_TAG);
        let root_node = root::root_node(self.id0).ok();
        opt(
            "input_file",
            Ok(root_node
                .and_then(|n| self.id0.node_value(n))
                .map(|v| lossy(cstr(v)))),
        );
        opt(
            "input_file_size",
            alt(root::RIDX_ALT_FSIZE, "the input file size").map(|v| v.map(|v| v.to_string())),
        );
        opt(
            "input_file_crc32",
            alt(root::RIDX_ALT_CRC32, "file_input crc32 value").and_then(|v| {
                v.map(|v| {
                    u32::try_from(v)
                        .map(|v| format!("{v:08x}"))
                        .map_err(|_| "Unable to parse file_input crc32 value".to_string())
                })
                .transpose()
            }),
        );
        let digest = |index: i64, len: usize, what: &str| {
            sup(index)
                .map(|v| {
                    (v.len() == len)
                        .then(|| hex(v))
                        .ok_or_else(|| format!("Invalid {what} value len"))
                })
                .transpose()
        };
        opt("input_file_md5", digest(root::RIDX_MD5, 16, "MD5"));
        opt("input_file_sha256", digest(root::RIDX_SHA256, 32, "SHA256"));
        opt(
            "image_base",
            alt(root::RIDX_ALT_IMAGEBASE, "imagebase value").map(|v| v.map(|v| format!("{v:#x}"))),
        );
        opt(
            "database_creation_version",
            Ok(sup(RIDX_IDA_VERSION).map(lossy)),
        );
        let number = |index: i64, what: &str| alt(index, what).map(|v| v.map(|v| v.to_string()));
        opt(
            "database_initial_version",
            number(RIDX_ALT_VERSION, "the database initial version"),
        );
        opt(
            "database_creation_time",
            number(RIDX_ALT_CTIME, "the database creation time"),
        );
        opt(
            "database_num_opens",
            number(RIDX_ALT_NOPENS, "number of id0 opens"),
        );
        opt(
            "database_secs_opens",
            number(RIDX_ALT_ELAPSED, "number of id0 seconds opens"),
        );
        opt("c_header_path", Ok(sup(RIDX_H_PATH).map(lossy)));
        opt("c_predefined_macros", Ok(sup(RIDX_C_MACROS).map(lossy)));
        rows
    }

    fn segments(&self, e: &mut Errors) -> (Vec<(u64, String)>, Vec<SegmentRow>) {
        let w = self.w;
        let mut strings = Vec::new();
        let mut by_index = BTreeMap::new();
        if let Some(node) = self.id0.node_by_name("$ segstrings") {
            for (_, value) in self.id0.sup_range(node, ARRAY_SUP_TAG) {
                let mut r = Reader::new(value);
                let parsed = (|| -> Result<()> {
                    let start = r.unpack_dd()?;
                    let end = r.unpack_dd()?;
                    if start == 0 {
                        return Err(Error::Format("Invalid ID0 Segment String idx start".into()));
                    }
                    if start > end {
                        return Err(Error::Format("Invalid ID0 Segment String idx end".into()));
                    }
                    for index in start..end {
                        let len = r.unpack_dd()? as usize;
                        let name = r
                            .take(len)
                            .map_err(|_| Error::Format("Invalid ID0 Segment String len".into()))?;
                        strings.push((u64::from(index), lossy(name)));
                        by_index.insert(u64::from(index), lossy(name));
                    }
                    if !r.is_empty() {
                        return Err(Error::Format(format!(
                            "Unparsed data in ID0 Segment String: {}",
                            r.rest().len()
                        )));
                    }
                    Ok(())
                })();
                if let Err(err) = parsed {
                    e.add("segment_strings", err);
                }
            }
        }
        let name_of = |index: u64| -> Option<String> {
            if !by_index.is_empty() {
                by_index.get(&index).cloned()
            } else {
                self.id0.name_by_index(index).map(|n| lossy(&n))
            }
        };
        let mut out = Vec::new();
        let Some(node) = self.id0.node_by_name("$ segs") else {
            return (strings, out);
        };
        for (_, value) in self.id0.sup_range(node, ARRAY_SUP_TAG) {
            match read_segment(value, w) {
                Ok((mut row, name, class)) => {
                    row.name = name_of(name);
                    row.class = name_of(class);
                    out.push(row);
                }
                Err(err) => e.add("segments", err),
            }
        }
        (strings, out)
    }

    /// The name stored for an address, as idb-rs's `AddressInfo::label` reads it.
    fn label(&self, address: u64) -> std::result::Result<Option<String>, String> {
        let Some(value) = self.id0.node_name(self.node(address)) else {
            return Ok(None);
        };
        if let [0, rest @ ..] = value {
            let reference = self
                .w
                .from_be(rest)
                .ok_or("Label is not a valid CStr or ID0 Ref")?;
            return Ok(Some(lossy(cstr(&self.id0.long_name(reference)))));
        }
        Ok(Some(lossy(cstr(value))))
    }

    fn function_comment(
        &self,
        funcs: u64,
        address: u64,
        tag: u8,
    ) -> std::result::Result<Option<String>, String> {
        let Some(value) = self.id0.sup(funcs, address, tag) else {
            return Ok(None);
        };
        if !value.starts_with(&0x0102_0304u32.to_le_bytes()) {
            return Ok(Some(lossy(cstr(value))));
        }
        let Some(indirect) = self.id0.sup(funcs, self.node(address), tag) else {
            return Ok(None);
        };
        let mut r = Reader::new(indirect);
        let header = r
            .usize(self.w)
            .map_err(|_| "Missing function cmt 4321 header")?;
        if header != 0x0102_0304 {
            return Err("Invalid cmt type 4321".into());
        }
        let node = r
            .usize(self.w)
            .map_err(|_| "Missing function cmt 4321 netnode_idx")?;
        let mut joined = Vec::new();
        for line in self.id0.continuous(node, ARRAY_SUP_TAG, 0) {
            joined.extend_from_slice(cstr(line));
            joined.push(b'\n');
        }
        Ok(Some(lossy(&joined)))
    }

    fn functions(
        &self,
        comments: &mut Vec<CommentRow>,
        e: &mut Errors,
    ) -> (Vec<FunctionRow>, Vec<ChunkRow>, Vec<RegVarRow>) {
        let (mut funcs, mut chunks, mut regvars) = (Vec::new(), Vec::new(), Vec::new());
        let Some(node) = self.id0.node_by_name("$ funcs") else {
            return (funcs, chunks, regvars);
        };
        for (_, value) in self.id0.sup_range(node, ARRAY_SUP_TAG) {
            let chunk = match read_function(value, self.w) {
                Ok(chunk) => chunk,
                Err(err) => {
                    e.add("functions", err);
                    continue;
                }
            };
            let mut row = match chunk {
                Chunk::Tail(tail) => {
                    chunks.push(tail);
                    continue;
                }
                Chunk::Entry(row) => row,
            };
            row.name = self.label(row.start).unwrap_or_else(|err| {
                e.add("functions.name", format!("{:#x}: {err}", row.start));
                None
            });
            row.type_info = self.walk.type_info(row.start);
            if row.regvarqty > 0 {
                self.regvars(&row, &mut regvars, e);
            }
            for (kind, tag) in [("function", b'C'), ("function_repeatable", b'R')] {
                match self.function_comment(node, row.start, tag) {
                    Ok(Some(text)) => comments.push(CommentRow {
                        address: row.start,
                        kind,
                        line: 0,
                        text,
                    }),
                    Ok(None) => {}
                    Err(err) => e.add("comments.function", err),
                }
            }
            funcs.push(row);
        }
        (funcs, chunks, regvars)
    }

    fn regvars(&self, f: &FunctionRow, out: &mut Vec<RegVarRow>, e: &mut Errors) {
        let blob: Vec<u8> = self
            .id0
            .continuous(self.node(f.start), ARRAY_SUP_TAG, NSUP_REGVARS)
            .concat();
        let mut r = Reader::new(&blob);
        let w = self.w;
        for _ in 0..f.regvarqty {
            let parsed = (|| -> std::result::Result<RegVarRow, String> {
                let short = |_| "unexpected end of the register variables".to_string();
                let start = w.wrap(f.start.wrapping_add(r.unpack_usize(w).map_err(short)?));
                let end = start
                    .checked_add(r.unpack_usize(w).map_err(short)?)
                    .filter(|e| *e <= w.max())
                    .ok_or("Invalid function register address end")?;
                let mut ds = || -> std::result::Result<String, String> {
                    let len = r.unpack_dd().map_err(short)? as usize;
                    Ok(lossy(r.take(len).map_err(short)?))
                };
                let register = ds()?;
                if register.is_empty() {
                    return Err("Invalid function register name".into());
                }
                let name = ds()?;
                if name.is_empty() {
                    return Err("Invalid function register variable name".into());
                }
                let comment = ds()?;
                Ok(RegVarRow {
                    func: f.start,
                    start,
                    end,
                    register,
                    name,
                    comment,
                })
            })();
            match parsed {
                Ok(row) => out.push(row),
                Err(err) => {
                    e.add("function_regvars", err);
                    break;
                }
            }
        }
    }

    fn names(&self, addresses: &[u64], e: &mut Errors) -> Vec<NameRow> {
        let mut out = Vec::with_capacity(addresses.len());
        for &address in addresses {
            let name = match self.label(address) {
                Ok(name) => name,
                Err(err) => {
                    e.add("names", format!("{address:#x}: {err}"));
                    continue;
                }
            };
            let aflags = self
                .id0
                .sup(self.node(address), NALT_AFLAGS, ARRAY_ALT_TAG)
                .and_then(|v| {
                    let parsed = self.w.from_le(v);
                    if parsed.is_none() {
                        e.add("names.aflags", "Invalid netnode_altval");
                    }
                    parsed
                });
            out.push(NameRow {
                address,
                name,
                aflags,
            });
        }
        out
    }

    fn imports(&self, e: &mut Errors) -> Vec<ImportRow> {
        let mut out = Vec::new();
        let Some(imports) = self.id0.node_by_name("$ imports") else {
            return out;
        };
        let w = self.w;
        let mut modules: Vec<(u64, u64)> = Vec::new();
        for (i, value) in self.id0.sup_range(imports, ARRAY_ALT_TAG) {
            if i == w.max() {
                continue;
            }
            match w.from_le(value) {
                Some(node) => modules.push((i, node)),
                None => e.add("imports", format!("module {i}: Invalid netnode_altval")),
            }
        }
        for (i, node) in modules {
            let module = self
                .id0
                .sup(imports, i, ARRAY_SUP_TAG)
                .map(|v| lossy(trim_nul(v)));
            let prefix_len = self.id0.node_key(node).len() + 1;
            let range = self
                .id0
                .prefixed(&[self.id0.node_key(node), vec![ARRAY_SUP_TAG]].concat());
            for entry in range {
                let Some(address) = entry.key.get(prefix_len..).and_then(|k| w.from_be(k)) else {
                    e.add("imports", "Invalid sup index key");
                    continue;
                };
                let ordinal = self.id0.sup(node, address, ARRAY_ALT_TAG).and_then(|v| {
                    let ordinal = w.from_le(v);
                    if ordinal.is_none() {
                        e.add("imports", format!("{address:#x}: Invalid ordinal altval"));
                    }
                    ordinal
                });
                out.push(ImportRow {
                    module: module.clone(),
                    address,
                    name: lossy(trim_nul(&entry.value)),
                    ordinal,
                });
            }
        }
        out
    }

    fn exports(&self, e: &mut Errors) -> Vec<ExportRow> {
        match self.entry_points() {
            Ok(rows) => rows,
            Err(err) => {
                e.add("exports", err);
                Vec::new()
            }
        }
    }

    /// `ID0Section::entry_points`: a duplicate or undecodable entry fails the whole table.
    fn entry_points(&self) -> std::result::Result<Vec<ExportRow>, String> {
        let w = self.w;
        let Some(node) = self.id0.node_by_name("$ entry points") else {
            return Ok(Vec::new());
        };
        let prefix = self.id0.node_key(node);
        type Slot = (Option<u64>, Option<String>, Option<String>);
        let mut by_key: BTreeMap<u64, Slot> = BTreeMap::new();
        let utf8 = |value: &[u8], what: &str| {
            std::str::from_utf8(cstr(value))
                .map(str::to_string)
                .map_err(|_| format!("Invalid {what}"))
        };
        for entry in self.id0.prefixed(&prefix) {
            let Some((&tag, sub)) = entry.key[prefix.len()..].split_first() else {
                continue;
            };
            if tag == b'N' {
                if cstr(&entry.value) != b"$ entry points" {
                    return Err("invalid $ entry points name".into());
                }
                continue;
            }
            let Some(key) = w.from_be(sub) else {
                continue;
            };
            let duplicate = || format!("Duplicated function value for {key}");
            match tag {
                ARRAY_ALT_TAG => {
                    let address = Reader::new(&entry.value)
                        .usize(w)
                        .map_err(|_| "Invalid Function address")?;
                    let slot = by_key.entry(key).or_default();
                    if slot.0.replace(w.wrap(address.wrapping_sub(1))).is_some() {
                        return Err(duplicate());
                    }
                }
                b'I' => {
                    Reader::new(&entry.value)
                        .usize(w)
                        .map_err(|_| "Invalid Ordinal value")?;
                }
                b'F' => {
                    let symbol = utf8(&entry.value, "Forwarded symbol name")?;
                    if by_key.entry(key).or_default().1.replace(symbol).is_some() {
                        return Err(duplicate());
                    }
                }
                ARRAY_SUP_TAG => {
                    let name = utf8(&entry.value, "Function name")?;
                    if by_key.entry(key).or_default().2.replace(name).is_some() {
                        return Err(duplicate());
                    }
                }
                _ => {}
            }
        }
        let type_at = |node: u64| {
            self.id0
                .sup(node, NSUP_TYPEINFO, ARRAY_SUP_TAG)
                .map(|v| TypeInfo {
                    type_bytes: v.to_vec(),
                    fields: Vec::new(),
                })
        };
        let mut out: Vec<ExportRow> = by_key
            .into_iter()
            .filter_map(|(key, (address, forwarded, name))| {
                let (address, name) = (address?, name?);
                Some(ExportRow {
                    address,
                    name,
                    forwarded,
                    type_info: type_at(key).or_else(|| type_at(address)),
                })
            })
            .collect();
        out.sort_by(|a, b| a.address.cmp(&b.address).then_with(|| a.name.cmp(&b.name)));
        Ok(out)
    }

    fn heads(&self, items: &[Item], e: &mut Errors) -> (Vec<HeadRow>, Vec<StringRow>) {
        let mut heads = Vec::with_capacity(items.len());
        let mut strings = Vec::new();
        for item in items {
            let raw = item.flags.0;
            let (kind, data_type) = match raw & MS_CLS {
                FF_CODE => ("code", None),
                FF_DATA => ("data", Some(data_type_name(raw))),
                _ => continue,
            };
            heads.push(HeadRow {
                address: item.address,
                size: item.size,
                flags: raw,
                kind,
                data_type,
            });
            if kind != "data" || raw & DT_TYPE != FF_STRLIT {
                continue;
            }
            let Some(code) = self
                .id0
                .sup(self.node(item.address), NALT_STRTYPE, ARRAY_ALT_TAG)
                .map(|v| {
                    v.iter()
                        .take(8)
                        .rev()
                        .fold(0u64, |acc, b| (acc << 8) | u64::from(*b))
                        .wrapping_sub(1) as u8
                })
            else {
                e.add("strings", format!("{:#x}: no strtype", item.address));
                continue;
            };
            let want = item.size.min(MAX_STRING_BYTES);
            if want < item.size {
                e.add(
                    "strings",
                    format!(
                        "{:#x}: a {}-byte string, read the first {want}",
                        item.address, item.size
                    ),
                );
            }
            let mut buf = Vec::new();
            for i in 0..want {
                let Some(at) = item.address.checked_add(i).filter(|a| *a <= self.w.max()) else {
                    break;
                };
                match self.walk.bytes.flags(at).and_then(|f| f.value()) {
                    Some(b) => buf.push(b),
                    None => break,
                }
            }
            let (layout, width, text) = string_text(&buf, code, self.root.big_endian());
            strings.push(StringRow {
                address: item.address,
                len: item.size,
                width,
                layout,
                text,
            });
        }
        (heads, strings)
    }

    /// One pass over every ID0 entry: the xrefs and item comments decoded from their tags.
    fn netnode_facts(&self, comments: &mut Vec<CommentRow>, e: &mut Errors) -> Vec<XrefRow> {
        let mut xrefs = Vec::new();
        for entry in &self.id0.entries {
            let row = netnode_row(self.w, entry);
            let (Some(node), Some(tag), Some(idx)) = (row.node, row.tag, row.idx) else {
                continue;
            };
            match tag {
                b'x' | b'd' => {
                    let is_code = tag == b'x';
                    let Some(&kind) = entry.value.first() else {
                        e.add("xrefs", "empty xref value");
                        continue;
                    };
                    let from = self.address(node);
                    if self.walk.bytes.flags(from).is_none() {
                        continue;
                    }
                    xrefs.push(XrefRow {
                        from,
                        to: self.address(idx),
                        kind,
                        type_name: xref_type_name(is_code, kind),
                        is_code,
                        user: kind & XREF_USER != 0,
                    });
                }
                ARRAY_SUP_TAG => {
                    let (kind, line) = match idx {
                        0 => ("regular", 0),
                        1 => ("repeatable", 0),
                        1000..2000 => ("anterior", idx - 1000),
                        2000..3000 => ("posterior", idx - 2000),
                        _ => continue,
                    };
                    let address = self.address(node);
                    if !self.walk.bytes.flags(address).is_some_and(|f| !f.is_tail()) {
                        continue;
                    }
                    comments.push(CommentRow {
                        address,
                        kind,
                        line,
                        text: lossy(trim_nul(&entry.value)),
                    });
                }
                _ => {}
            }
        }
        xrefs
    }
}

/// `cref_t` / `dref_t` names (`xref.hpp`).
fn xref_type_name(is_code: bool, raw: u8) -> &'static str {
    match (is_code, raw & 0x1f) {
        (true, 16) => "call_far",
        (true, 17) => "call_near",
        (true, 18) => "jump_far",
        (true, 19) => "jump_near",
        (true, 20) => "user_specified",
        (true, 21) => "flow",
        (false, 1) => "offset",
        (false, 2) => "write",
        (false, 3) => "read",
        (false, 4) => "text",
        (false, 5) => "informational",
        (false, 6) => "enum_member",
        _ => "unknown",
    }
}

fn data_type_name(flags: u32) -> &'static str {
    match flags >> 28 {
        0x0 => "Byte",
        0x1 => "Word",
        0x2 => "Dword",
        0x3 => "Qword",
        0x4 => "Tbyte",
        0x5 => "Strlit",
        0x6 => "Struct",
        0x7 => "Oword",
        0x8 => "Float",
        0x9 => "Double",
        0xa => "Packreal",
        0xb => "Align",
        0xc => "Reserved",
        0xd => "Custom",
        0xe => "Yword",
        _ => "Zword",
    }
}

/// A string literal's `strtype` code decoded (`nalt.hpp`): its layout name, bytes per
/// character, and the text after a Pascal length prefix, to the stated length or the first
/// zero character, in the database's byte order.
pub(crate) fn string_text(bytes: &[u8], code: u8, big_endian: bool) -> (&'static str, u8, String) {
    let width: usize = match code & 3 {
        1 => 2,
        2 => 4,
        _ => 1,
    };
    let (layout, prefix) = match (code & 0xfc) >> 2 {
        1 => ("Pascal1", 1),
        2 => ("Pascal2", 2),
        3 => ("Pascal4", 4),
        _ => ("TerminatedChar", 0),
    };
    let unit = |c: &[u8]| -> u64 {
        let fold = |acc: u64, b: &u8| (acc << 8) | u64::from(*b);
        if big_endian {
            c.iter().fold(0, fold)
        } else {
            c.iter().rev().fold(0, fold)
        }
    };
    let mut body = bytes;
    if prefix > 0 {
        let Some((len, rest)) = bytes.split_at_checked(prefix) else {
            return (layout, width as u8, String::new());
        };
        let chars = usize::try_from(unit(len)).unwrap_or(usize::MAX);
        body = &rest[..chars.saturating_mul(width).min(rest.len())];
    }
    let units = body.chunks_exact(width).map(unit).take_while(|c| *c != 0);
    let text = match width {
        1 => lossy(cstr(body)),
        2 => {
            let units: Vec<u16> = units.map(|c| c as u16).collect();
            String::from_utf16_lossy(&units)
        }
        _ => units
            .map(|c| char::from_u32(c as u32).unwrap_or('\u{fffd}'))
            .collect(),
    };
    (layout, width as u8, text)
}

/// One `$ segs` record, with its name and class string indexes.
fn read_segment(value: &[u8], w: Width) -> std::result::Result<(SegmentRow, u64, u64), String> {
    let mut r = Reader::new(value);
    let fmt = |e: Error| e.to_string();
    let start = r.unpack_usize(w).map_err(fmt)?;
    let size = r.unpack_usize(w).map_err(fmt)?;
    let name = r.unpack_usize(w).map_err(fmt)?;
    let class = r.unpack_usize(w).map_err(fmt)?;
    let orgbase = r.unpack_usize(w).map_err(fmt)?;
    let flags = r.unpack_dd().map_err(fmt)?;
    if flags > 0x7f {
        return Err("Invalid Segment Flag value".into());
    }
    let align = match r.unpack_dd().map_err(fmt)? {
        0 => "Abs",
        1 => "RelByte",
        2 => "RelWord",
        3 => "RelPara",
        4 => "RelPage",
        5 => "RelDble",
        6 => "Rel4K",
        7 => "Group",
        8 => "Rel32Bytes",
        9 => "Rel64Bytes",
        10 => "RelQword",
        11 => "Rel128Bytes",
        12 => "Rel512Bytes",
        13 => "Rel1024Bytes",
        14 => "Rel2048Bytes",
        _ => return Err("Invalid Segment Alignment value".into()),
    };
    let comb = match r.unpack_dd().map_err(fmt)? {
        0 => "Priv",
        1 => "Group",
        2 => "Pub",
        4 => "Pub2",
        5 => "Stack",
        6 => "Common",
        7 => "Pub3",
        _ => return Err("Invalid Segment Combination value".into()),
    };
    let perm = r.unpack_dd().map_err(fmt)?;
    if perm > 7 {
        return Err("Invalid Segment Permission value".into());
    }
    let bitness = match r.unpack_dd().map_err(fmt)? {
        0 => "S16Bits",
        1 => "S32Bits",
        2 => "S64Bits",
        _ => return Err("Invalid Segment Bitness value".into()),
    };
    let kind = match r.unpack_dd().map_err(fmt)? {
        0 => "Norm",
        1 => "Xtrn",
        2 => "Code",
        3 => "Data",
        4 => "Imp",
        6 => "Grp",
        7 => "Null",
        8 => "Undf",
        9 => "Bss",
        10 => "Abssym",
        11 => "Comm",
        12 => "Imem",
        _ => return Err("Invalid Segment Type value".into()),
    };
    let selector = r.unpack_usize(w).map_err(fmt)?;
    for _ in 0..16 {
        r.unpack_usize(w).map_err(fmt)?;
    }
    let color = r.unpack_dd().map_err(fmt)?;
    if !r.is_empty() {
        return Err(format!("{} bytes after the segment", r.rest().len()));
    }
    let end = start
        .checked_add(size)
        .filter(|e| *e <= w.max())
        .ok_or("a segment wraps the address space")?;
    let names = [
        (0x01, "Comorg"),
        (0x02, "Orgbase"),
        (0x04, "Hidden"),
        (0x08, "Debug"),
        (0x10, "LoaderCreated"),
        (0x20, "HideType"),
        (0x40, "Header"),
    ];
    let set: Vec<&str> = names
        .iter()
        .filter(|(bit, _)| flags & bit != 0)
        .map(|(_, n)| *n)
        .collect();
    let row = SegmentRow {
        start,
        end,
        name: None,
        class: None,
        perm: (perm != 0).then(|| {
            [(4, 'r'), (2, 'w'), (1, 'x')]
                .iter()
                .map(|(bit, c)| if perm & bit != 0 { *c } else { '-' })
                .collect()
        }),
        bitness,
        kind,
        align,
        comb,
        selector,
        flags: format!("SegmentFlag({})", set.join(",")),
        orgbase,
        color,
    };
    Ok((row, name, class))
}

enum Chunk {
    Entry(FunctionRow),
    Tail(ChunkRow),
}

/// One `$ funcs` record (`IDBFunction::read`).
fn read_function(value: &[u8], w: Width) -> std::result::Result<Chunk, String> {
    let mut r = Reader::new(value);
    let fmt = |e: Error| e.to_string();
    let start = r.unpack_usize(w).map_err(fmt)?;
    let len = r.unpack_usize(w).map_err(fmt)?;
    let end = start.saturating_add(len).min(w.max());
    let part = u64::from(r.unpack_dw().map_err(fmt)?);
    let valid = |flags: u64| {
        if flags & !FUNC_VALID != 0 {
            Err(format!(
                "Flag IDBFunctionFlag with invalid bits {:X}",
                flags & !FUNC_VALID
            ))
        } else {
            Ok(flags)
        }
    };
    let mut flags = valid(part)?;
    let mut chunk = if part & FUNC_TAIL != 0 {
        let offset = r.unpack_usize(w).map_err(fmt)?;
        if r.unpack_dw().map_err(fmt)? == 0 {
            r.unpack_dd().map_err(fmt)?;
        }
        Chunk::Tail(ChunkRow {
            start,
            end,
            owner: w.wrap(start.wrapping_sub(offset)),
            flags,
        })
    } else {
        let owner_offset = r.unpack_usize(w).map_err(fmt)?;
        let high_bit = 1u64 << ((w.bytes() - 1) * 8);
        let frame = if owner_offset == start | high_bit {
            start
        } else {
            owner_offset
        };
        let frsize = r.unpack_usize(w).map_err(fmt)?;
        let frregs = r.unpack_dw().map_err(fmt)?;
        let argsize = r.unpack_usize(w).map_err(fmt)?;
        let pntqty = r.unpack_dw().map_err(fmt)?;
        let regvarqty = r.unpack_dw().map_err(fmt)?;
        let llabelqty = r.unpack_dw().map_err(fmt)?;
        r.unpack_dw().map_err(fmt)?;
        let color = r.unpack_dd().map_err(fmt)?;
        let tailqty = r.unpack_dw().map_err(fmt)?;
        let fpd = r.unpack_usize(w).map_err(fmt)?;
        Chunk::Entry(FunctionRow {
            start,
            end,
            name: None,
            flags,
            frame,
            frsize,
            frregs,
            argsize,
            fpd,
            tailqty,
            pntqty,
            regvarqty,
            llabelqty,
            color: color.checked_sub(1),
            type_info: None,
        })
    };
    if !r.is_empty() {
        let full = r.unpack_dq().map_err(fmt)?;
        if full & 0xffff != part {
            return Err("Full flag conflict with partial flag".into());
        }
        flags = valid(full)?;
    }
    if !r.is_empty() {
        return Err(format!("unable to parse {}bytes", r.rest().len()));
    }
    match &mut chunk {
        Chunk::Entry(f) => f.flags = flags,
        Chunk::Tail(t) => t.flags = flags,
    }
    Ok(chunk)
}
