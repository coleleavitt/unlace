//! The standard C library types an IDA database names without defining them.
//!
//! IDA resolves `size_t`, `FILE` or `HWND` through the platform type libraries it
//! loaded (`gnulnx_x64`, `mssdk64`), which the database only refers to; its own type
//! library holds the analyst's and the loader's types. unlace ships the same
//! declarations as its built-in type libraries (`crates/unlace-console/typelib/*.ktl`,
//! the `typelib` option's), read here as text. [`Standard::new`] adds each type such a
//! library declares and the database does not to a copy of the database's library, as
//! a type known by name only, so the TIL renderer spells a reference to it by its name;
//! [`Standard::require`] then declares, ahead of the directives that use them, the
//! types a rendered declaration names (a typedef as itself, after the library types it
//! names; a record as a record of unknown members, which a pointer to it still names).

use std::collections::{BTreeMap, BTreeSet};

use unlace_analysis::protos::til;

const LINUX_X86_64: &str = include_str!("../../../unlace-console/typelib/linux-x86_64.ktl");
const WINDOWS_X86: &str = include_str!("../../../unlace-console/typelib/windows-x86.ktl");
const WINDOWS_X86_64: &str = include_str!("../../../unlace-console/typelib/windows-x86_64.ktl");

/// The deepest chain of typedefs one name declares.
const MAX_DEPTH: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decl {
    /// A typedef's C type (`unsigned long`, `struct _IO_FILE`, `void (*)(int)`).
    Typedef(&'static str),
    /// A record, its members left out.
    Record { union: bool },
}

impl Decl {
    fn keyword(union: bool) -> &'static str {
        if union { "union" } else { "struct" }
    }
}

/// The standard types of one platform, and those declared so far.
pub(crate) struct Standard {
    types: BTreeMap<&'static str, Decl>,
    /// The names added to the database's library (it does not define them).
    added: BTreeSet<String>,
    /// Declarations, in the order they have to be applied.
    lines: Vec<String>,
    tags: BTreeSet<String>,
    names: BTreeSet<String>,
}

/// The entries of a `.ktl` library: `T <name> <libs>\t<C type>` typedefs, and `S`/`U`
/// records (their member lines, indented, are skipped). The first entry of a name wins.
fn entries(text: &'static str) -> BTreeMap<&'static str, Decl> {
    let mut out = BTreeMap::new();
    for line in text.lines().skip(3) {
        if line.is_empty() || line.starts_with(' ') {
            continue;
        }
        let (head, body) = line.split_once('\t').unwrap_or((line, ""));
        let mut words = head.split(' ');
        let (Some(kind), Some(name)) = (words.next(), words.next()) else {
            continue;
        };
        let decl = match kind {
            "T" if !body.is_empty() => Decl::Typedef(body),
            "S" => Decl::Record { union: false },
            "U" => Decl::Record { union: true },
            _ => continue,
        };
        out.entry(name).or_insert(decl);
    }
    // A record only a typedef names by its tag (`_IO_FILE` of `typedef struct _IO_FILE FILE`).
    let tags: Vec<(&'static str, bool)> = out
        .values()
        .filter_map(|d| match d {
            Decl::Typedef(text) => {
                let text: &'static str = *text;
                let (keyword, tag) = text.split_once(' ')?;
                let union = match keyword {
                    "struct" => false,
                    "union" => true,
                    _ => return None,
                };
                is_identifier(tag).then_some((tag, union))
            }
            Decl::Record { .. } => None,
        })
        .collect();
    for (tag, union) in tags {
        out.entry(tag).or_insert(Decl::Record { union });
    }
    out
}

fn is_identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The identifiers of a C declaration, each with whether `struct` or `union` tags it.
fn identifiers(text: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut tagged = false;
    for word in text
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| is_identifier(w))
    {
        if matches!(word, "struct" | "union" | "enum") {
            tagged = true;
            continue;
        }
        out.push((word, tagged));
        tagged = false;
    }
    out
}

impl Standard {
    /// The standard types of the database's platform (a PE's Windows API, otherwise the
    /// C library of Linux, whose integer typedefs are spelled in C's own types), and a
    /// copy of `local` that knows each one it does not define by name.
    pub(crate) fn new(info: &unlace_idb::Info, local: &til::Til) -> (Self, til::Til) {
        let text = match (info.file_format.as_str(), info.bitness) {
            ("Pe", 64) => WINDOWS_X86_64,
            ("Pe", _) => WINDOWS_X86,
            _ => LINUX_X86_64,
        };
        let types = entries(text);
        let defined: BTreeSet<&str> = local.types.iter().map(|e| e.name.as_str()).collect();
        let mut extended = local.clone();
        let mut ordinal = local.types.iter().map(|e| e.ordinal).max().unwrap_or(0);
        let mut added = BTreeSet::new();
        for (name, decl) in &types {
            if defined.contains(name) {
                continue;
            }
            ordinal += 1;
            let empty = || {
                Box::new(til::Udt {
                    members: Vec::new(),
                    pack: None,
                    align: None,
                    unaligned: false,
                    fixed: false,
                })
            };
            let kind = match decl {
                Decl::Typedef(_) => til::Kind::Void,
                Decl::Record { union: false } => til::Kind::Struct(empty()),
                Decl::Record { union: true } => til::Kind::Union(empty()),
            };
            extended.types.push(til::Entry {
                name: (*name).to_string(),
                ordinal,
                ty: Some(til::Type {
                    is_const: false,
                    kind,
                }),
            });
            added.insert((*name).to_string());
        }
        let standard = Standard {
            types,
            added,
            lines: Vec::new(),
            tags: BTreeSet::new(),
            names: BTreeSet::new(),
        };
        (standard, extended)
    }

    /// Declare the standard types the C declaration `text` names.
    pub(crate) fn require(&mut self, text: &str) {
        for (word, tagged) in identifiers(text) {
            if self.added.contains(word) {
                self.declare(word, !tagged, 0);
            }
        }
    }

    /// The declarations so far, each as the `typedef` directive that interns it.
    pub(crate) fn directives(&self) -> impl Iterator<Item = String> + '_ {
        self.lines.iter().map(|l| format!("typedef {l}"))
    }

    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    fn forward(&mut self, name: &str, union: bool) {
        if self.tags.insert(name.to_string()) {
            self.lines.push(format!("{} {name};", Decl::keyword(union)));
        }
    }

    /// Declare `name`: by its bare name (`FILE`, `size_t`), or as a tag (`struct _IO_FILE`).
    fn declare(&mut self, name: &str, bare: bool, depth: usize) {
        let Some(decl) = self.types.get(name).copied() else {
            return;
        };
        if depth > MAX_DEPTH {
            return;
        }
        match decl {
            Decl::Record { union } => {
                self.forward(name, union);
                if bare && self.names.insert(name.to_string()) {
                    let keyword = Decl::keyword(union);
                    self.lines.push(format!("typedef {keyword} {name} {name};"));
                }
            }
            Decl::Typedef(_) if !bare => {}
            Decl::Typedef(text) => {
                if !self.names.insert(name.to_string()) {
                    return;
                }
                for (word, tagged) in identifiers(text) {
                    if word != name && self.types.contains_key(word) {
                        self.declare(word, !tagged, depth + 1);
                    }
                }
                let declarator = if let Some(i) = text.find("(*)") {
                    format!("{}(*{name}){}", &text[..i], &text[i + 3..])
                } else if let Some(i) = text.find('[') {
                    format!("{} {name}{}", text[..i].trim_end(), &text[i..])
                } else {
                    format!("{text} {name}")
                };
                self.lines.push(format!("typedef {declarator};"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux() -> (Standard, til::Til) {
        let (til, _) = crate::idb::local_til(None, &unlace_idb::Info::default());
        Standard::new(&unlace_idb::Info::default(), &til)
    }

    #[test]
    fn a_typedef_is_declared_after_what_it_names() {
        let (mut s, extended) = linux();
        assert!(extended.types.iter().any(|e| e.name == "size_t"));
        s.require("size_t fread(void *ptr, size_t size, size_t n, FILE *stream)");
        let lines: Vec<String> = s.directives().collect();
        assert_eq!(
            lines,
            [
                "typedef typedef unsigned long size_t;",
                "typedef struct _IO_FILE;",
                "typedef typedef struct _IO_FILE FILE;",
            ]
        );
        s.require("struct _IO_FILE *fp");
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn a_tag_only_a_typedef_names_is_a_record() {
        let (mut s, _) = linux();
        s.require("int __uflow(_IO_FILE *)");
        let lines: Vec<String> = s.directives().collect();
        assert_eq!(
            lines,
            [
                "typedef struct _IO_FILE;",
                "typedef typedef struct _IO_FILE _IO_FILE;"
            ]
        );
    }
}
