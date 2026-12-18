//! The decompile cache's dependency model: which of the project's directives one cached
//! function can depend on (`docs/project.md`, "The decompile cache").
//!
//! A `decompile --project` of one function is a fresh session over one target, so its text
//! is a function of the request, the binary and the directives that reach that target. The
//! row records the session's call-graph closure of the target (call, tail-jump and
//! taken-address edges, transitively, plus the targets of `callee` directives) and the
//! function inventory it saw; a lookup recomputes the digest of the directives relevant
//! under that record and reuses the row only when it is unchanged. When a rule cannot tell,
//! the directive is relevant.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use unlace_console::engine::ConsoleProgram;

use crate::callgraph::CallGraph;

/// The relevance rules' version, hashed into every digest: changing a rule makes rows
/// stored under the old one miss.
const MODEL: &str = "cachedeps-v1";

/// Directives that reach every function: types, globals, bytes and register facts.
const GLOBAL: &[&str] = &[
    "typedef", "data", "bytes", "readonly", "volatile", "register",
];

/// Directives about one function, `[<func>::]<operand> ...`; with no qualifier they bind
/// to the function being decompiled.
const QUALIFIED: &[&str] = &[
    "name",
    "type",
    "isolate",
    "format",
    "comment",
    "flow",
    "callee",
    "callproto",
    "split",
    "map",
    "noprop",
    "param",
    "return",
];

/// Words of a C declaration that name no function.
const C_WORDS: &[&str] = &[
    "int",
    "char",
    "void",
    "unsigned",
    "signed",
    "long",
    "short",
    "struct",
    "union",
    "enum",
    "const",
    "volatile",
    "float",
    "double",
    "bool",
    "_Bool",
    "static",
    "inline",
    "extern",
    "__stdcall",
    "__cdecl",
    "__fastcall",
    "__thiscall",
    "__vectorcall",
    "__usercall",
    "__userpurge",
    "__noreturn",
    "noreturn",
    "restrict",
];

/// One function entry the session enumerated: engine address, printed address, extent and
/// every name it carries.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Entry(pub u64, pub u64, pub u64, pub Vec<String>);

/// What one cached decompile was computed against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    /// `(engine, printed)` address of every function the target reaches, itself included.
    pub closure: Vec<(u64, u64)>,
    pub inventory: Vec<Entry>,
}

impl Record {
    /// The record of the session that decompiled the function at engine address `target`;
    /// `None` when the call graph cannot be built, and then nothing is stored.
    pub(crate) fn of(
        prog: &ConsoleProgram,
        binary: &str,
        pref: unlace_analysis::loader::macho_fat::SlicePref,
        target: u64,
        directives: &[String],
    ) -> Option<Record> {
        let inventory: Vec<Entry> = prog
            .function_entries_canonical()
            .into_iter()
            .map(|e| {
                let raw = e.addr.get_offset();
                let mut names = vec![e.name];
                names.extend(e.aliases);
                Entry(raw, prog.output_code_offset(raw), e.size, names)
            })
            .collect();
        let graph = CallGraph::build(prog, binary, pref).ok()?;
        let mut closure = graph.reachable_from_entry(target)?;
        // A `callee` directive adds an edge the image does not show.
        loop {
            let view = View::new(&closure_pairs(prog, &closure), &inventory, "");
            let renames = renames(directives);
            let added: Vec<u64> = directives
                .iter()
                .filter_map(|d| {
                    let (keyword, rest) = take_token(d);
                    if keyword != "callee" {
                        return None;
                    }
                    let (site, callee) = take_token(rest);
                    let qualified = site.rsplit_once("::").map(|(f, _)| f);
                    if qualified.is_some_and(|f| !view.refers(f, &renames)) {
                        return None;
                    }
                    let at = view.resolve(callee, &renames)?;
                    Some(inventory.iter().find(|e| e.1 == at).map_or(at, |e| e.0))
                })
                .flat_map(|at| {
                    graph
                        .reachable_from_entry(at)
                        .unwrap_or_else(|| [at].into())
                })
                .filter(|at| !closure.contains(at))
                .collect();
            if added.is_empty() {
                break;
            }
            closure.extend(added);
        }
        Some(Record {
            closure: closure_pairs(prog, &closure),
            inventory,
        })
    }

    pub(crate) fn closure_json(&self) -> String {
        serde_json::to_string(&self.closure).unwrap_or_default()
    }

    pub(crate) fn inventory_json(&self) -> String {
        serde_json::to_string(&self.inventory).unwrap_or_default()
    }

    /// Parse a stored record; `None` when either half does not parse (the row then misses).
    pub(crate) fn parse(closure: &str, inventory: &str) -> Option<Record> {
        Some(Record {
            closure: serde_json::from_str(closure).ok()?,
            inventory: serde_json::from_str(inventory).ok()?,
        })
    }

    /// The digest of the directives `text` (the cached output) depends on under this record.
    /// `strict` (`--assert-strict`, where any rejected directive fails the run) counts all.
    pub(crate) fn digest(&self, directives: &[String], text: &str, strict: bool) -> String {
        let view = View::new(&self.closure, &self.inventory, text);
        let renames = renames(directives);
        let mut hasher = Sha256::new();
        hasher.update(MODEL.as_bytes());
        for d in directives
            .iter()
            .filter(|d| strict || view.relevant(d, &renames))
        {
            hasher.update((d.len() as u64).to_le_bytes());
            hasher.update(d.as_bytes());
        }
        hex(&hasher.finalize())
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn closure_pairs(prog: &ConsoleProgram, closure: &BTreeSet<u64>) -> Vec<(u64, u64)> {
    closure
        .iter()
        .map(|&raw| (raw, prog.output_code_offset(raw)))
        .collect()
}

fn take_token(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(char::is_whitespace) {
        Some(at) => (&s[..at], s[at..].trim_start()),
        None => (s, ""),
    }
}

fn parse_address(text: &str) -> Option<u64> {
    let t = text.trim();
    let digits = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    u64::from_str_radix(digits, 16).ok()
}

/// A name with what a linker or compiler adds around the same function stripped: leading
/// underscores, an `@version`, and `.isra.0`-style suffixes.
fn normalize(name: &str) -> &str {
    let name = name.split('@').next().unwrap_or(name);
    let name = name.split('.').next().unwrap_or(name);
    let trimmed = name.trim_start_matches('_');
    if trimmed.is_empty() { name } else { trimmed }
}

/// A printed identifier without the `_<n>` suffixes the printer adds to keep a local's name
/// apart from another identifier's (`score_1` beside a function `score`).
fn stem(word: &str) -> &str {
    let mut w = normalize(word);
    while let Some((head, digits)) = w.rsplit_once('_') {
        if head.is_empty() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            break;
        }
        w = head;
    }
    w
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// `name -> address` for every `function <addr>[-<end>]=<name>` directive: the names the
/// directives themselves give.
fn renames(directives: &[String]) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for d in directives {
        let (keyword, rest) = take_token(d);
        if keyword != "function" {
            continue;
        }
        if let Some((range, name)) = rest.split_once('=')
            && let Some(start) = parse_address(range.split('-').next().unwrap_or(""))
        {
            out.insert(normalize(name.trim()).to_string(), start);
        }
    }
    out
}

/// The record, indexed for the relevance questions.
struct View<'a> {
    /// `[start, start + size]` of each closure member, in both address forms.
    extents: Vec<(u64, u64)>,
    closure_names: BTreeSet<&'a str>,
    /// Normalized name -> every address (both forms) an inventory entry of that name has.
    names: BTreeMap<&'a str, Vec<u64>>,
    inventory_addresses: BTreeSet<u64>,
    /// The stems of the words the cached output prints, and the words themselves lowercased.
    stems: BTreeSet<&'a str>,
    lowered: Vec<String>,
}

impl<'a> View<'a> {
    fn new(closure: &[(u64, u64)], inventory: &'a [Entry], text: &'a str) -> Self {
        let size_of: BTreeMap<u64, u64> = inventory.iter().map(|e| (e.0, e.2)).collect();
        let members: BTreeSet<u64> = closure.iter().map(|c| c.0).collect();
        let mut extents = Vec::new();
        for &(raw, printed) in closure {
            let size = size_of.get(&raw).copied().unwrap_or(0);
            extents.push((raw, raw.saturating_add(size)));
            extents.push((printed, printed.saturating_add(size)));
        }
        let mut closure_names = BTreeSet::new();
        let mut names: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        let mut inventory_addresses = BTreeSet::new();
        for e in inventory {
            inventory_addresses.insert(e.0);
            inventory_addresses.insert(e.1);
            for n in &e.3 {
                names.entry(normalize(n)).or_default().extend([e.0, e.1]);
                if members.contains(&e.0) {
                    closure_names.insert(normalize(n));
                }
            }
        }
        View {
            extents,
            closure_names,
            names,
            inventory_addresses,
            stems: words(text).map(stem).collect(),
            lowered: words(text).map(str::to_ascii_lowercase).collect(),
        }
    }

    /// Whether `[start, end]` touches a closure member's extent, its ends included: an entry
    /// declared there splits the member or moves where it ends.
    fn touches(&self, start: u64, end: u64) -> bool {
        self.extents.iter().any(|&(s, e)| start <= e && s <= end)
    }

    /// Whether the cached output prints something an address could be spelled into:
    /// `sub_4d00`, `DAT_00104d00`, `0x4d00`.
    fn prints_address(&self, address: u64) -> bool {
        let hex = format!("{address:x}");
        self.lowered.iter().any(|w| w.contains(&hex))
    }

    fn prints_name(&self, name: &str) -> bool {
        self.stems.contains(stem(name))
    }

    /// The engine address `spec` (a name or an address) names, if the record or a directive
    /// says.
    fn resolve(&self, spec: &str, renames: &BTreeMap<String, u64>) -> Option<u64> {
        if let Some(&at) = renames.get(normalize(spec)) {
            return Some(at);
        }
        if let Some(at) = self.names.get(normalize(spec)).and_then(|a| a.first()) {
            return Some(*at);
        }
        parse_address(spec).filter(|a| self.inventory_addresses.contains(a))
    }

    /// Whether the function `spec` names (a name or an address) can be one the target
    /// reaches. A spelling neither the inventory nor a directive knows is assumed to.
    fn refers(&self, spec: &str, renames: &BTreeMap<String, u64>) -> bool {
        let as_address = parse_address(spec);
        if as_address.is_some_and(|a| self.touches(a, a) || self.prints_address(a)) {
            return true;
        }
        let name = normalize(spec);
        if self.closure_names.contains(name) || self.prints_name(spec) {
            return true;
        }
        if let Some(&at) = renames.get(name)
            && (self.touches(at, at) || self.prints_address(at))
        {
            return true;
        }
        let known = renames.contains_key(name)
            || self.names.contains_key(name)
            || as_address.is_some_and(|a| self.inventory_addresses.contains(&a));
        !known
    }

    /// Whether a function newly called `name` could change what the output prints: the
    /// name collides with one it prints, or with a function it reaches.
    fn name_collides(&self, name: &str) -> bool {
        self.prints_name(name) || self.closure_names.contains(normalize(name))
    }

    fn relevant(&self, directive: &str, renames: &BTreeMap<String, u64>) -> bool {
        let (keyword, rest) = take_token(directive);
        if GLOBAL.contains(&keyword) {
            return true;
        }
        if QUALIFIED.contains(&keyword) {
            let (first, _) = take_token(rest);
            return match first.rsplit_once("::") {
                Some((function, _)) => self.refers(function, renames),
                None => true,
            };
        }
        match keyword {
            "function" => {
                let (range, name) = match rest.split_once('=') {
                    Some((r, n)) => (r.trim(), Some(n.trim())),
                    None => (rest.trim(), None),
                };
                let (start, end) = match range.split_once('-') {
                    Some((s, e)) => (parse_address(s), parse_address(e)),
                    None => (parse_address(range), None),
                };
                let Some(start) = start else { return true };
                let end = end.unwrap_or(start).max(start);
                self.touches(start, end)
                    || self.prints_address(start)
                    || name.is_some_and(|n| self.name_collides(n))
                    || self.inventory_names_at(start).any(|n| self.prints_name(n))
            }
            "noreturn" | "prototype" => {
                let (function, declaration) = take_token(rest);
                if self.refers(function, renames) {
                    return true;
                }
                if let Some(&at) = renames.get(normalize(function))
                    && self.inventory_names_at(at).any(|n| self.prints_name(n))
                {
                    return true;
                }
                let head = declaration.split('(').next().unwrap_or("");
                words(head)
                    .filter(|w| {
                        !C_WORDS.contains(w) && !w.starts_with(|c: char| c.is_ascii_digit())
                    })
                    .any(|w| self.name_collides(w))
            }
            // An unknown kind: assume it reaches everything.
            _ => true,
        }
    }

    fn inventory_names_at(&self, address: u64) -> impl Iterator<Item = &&'a str> {
        self.names
            .iter()
            .filter(move |(_, at)| at.contains(&address))
            .map(|(n, _)| n)
    }
}

#[cfg(test)]
mod tests;
