//! (unlace `idaproto`) IDA's declaration dialect, read as C.
//!
//! A prototype an IDA database, a Hex-Rays listing or an IDA type library
//! spells is C with IDA's own words in it: a calling convention on every
//! function (`__fastcall` on any x86-64 target), `__usercall` register
//! locations (`f@<eax>(int a@<ecx>)`), `__spoils<...>`, the `__int64` and
//! `_DWORD` integer names, `__hidden`/`__return_ptr` argument marks, `__ptr32`,
//! `__noreturn`, C++ references and qualified names (`std::string *this`), and
//! `()` for a function that takes nothing. [`rewrite`] turns that into the C the
//! declaration grammar reads, keeping a convention only when the target's
//! compiler spec registers it, moving `__usercall` locations into the `@`
//! storage the call-site prototype syntax places ([`location`] reads the ones
//! that are not one register), naming each `__shifted` pointer for [`prepare`]
//! to define as a relative pointer, and reporting `__noreturn`. [`prepare`]
//! defines the IDA types C has no spelling for (`__int128`, `_OWORD`, the
//! `__m128` vector types).

use std::rc::Rc;
use unlace_base::address::Address;
use unlace_base::space::{AddrSpace, VarnodeStorage};
use unlace_base::types::int4;

use unlace_decomp::dtype::{DatatypeKind, TypeFactory, type_metatype};
use unlace_decomp::fspec::PrototypePieces;

use crate::engine::ConsoleProgram;

/// A declaration [`rewrite`] read.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Rewritten {
    /// The declaration in the grammar's C, with `@REG` storage left in place.
    pub(crate) text: String,
    /// The declaration said `__noreturn`.
    pub(crate) noreturn: bool,
    /// The C++ names folded into identifiers, and the class qualifying each
    /// (`Foo` of `Foo::bar`): the names a record of unknown members may stand
    /// for when nothing defines them.
    pub(crate) classes: Vec<String>,
    /// The shifted pointers the declaration spells, each replaced in `text` by
    /// the name [`prepare`] defines it under.
    pub(crate) shifted: Vec<Shifted>,
    /// The record the declaration defines is `__attribute__((packed))`.
    pub(crate) packed: bool,
}

/// IDA's shifted pointer `X *__shifted(T, delta)`: a pointer to the `X` that
/// sits `delta` bytes into a `T`, which is the engine's relative pointer
/// (`TypePointerRel`, printed through `ADJ(p)`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Shifted {
    /// The identifier the declaration names the pointer type by.
    pub(crate) name: String,
    /// `X`, in the grammar's C.
    pub(crate) pointee: String,
    /// `T`, in the grammar's C.
    pub(crate) parent: String,
    pub(crate) delta: i64,
}

/// Calling conventions IDA prints. One the compiler spec registers stays; the
/// rest name the target's only convention, or one the engine cannot model
/// (`__usercall`, whose register locations become storage).
const CONVENTIONS: &[&str] = &[
    "__cdecl",
    "__stdcall",
    "__fastcall",
    "__thiscall",
    "__pascal",
    "__vectorcall",
    "__usercall",
    "__userpurge",
    "__golang",
    "__swiftcall",
    "__rust",
    "__regcall",
    "__clrcall",
    "__ccall",
];

/// Marks with no reading in the grammar's C, dropped where they stand.
const DROPPED: &[&str] = &[
    "__hidden",
    "__return_ptr",
    "__struct_ptr",
    "__array_ptr",
    "__ptr32",
    "__ptr64",
    "__unaligned",
    "__near",
    "__far",
    "__huge",
    "__cppobj",
    "__restrict",
    "__restrict__",
    "__high",
    "__sptr",
    "__uptr",
    "__pure",
    "__noexcept",
    "__forceinline",
    "__inline",
    "__extension__",
    "__fastfail",
    // Display formats IDA writes on an enum (`enum __dec E {...}`).
    "__dec",
    "__hex",
    "__oct",
    "__bin",
    "__char",
    "__segm",
    "__bitmask",
];

/// Marks followed by one parenthesized group, dropped with it.
const DROPPED_CALLS: &[&str] = &["__attribute__", "__declspec", "__alignof"];

/// IDA's integer and register-sized names spelled in C.
fn spelled(word: &str) -> Option<&'static str> {
    Some(match word {
        "__int8" => "char",
        "__int16" => "short",
        "__int32" => "int",
        "__int64" => "long long",
        "_BYTE" => "unsigned char",
        "_WORD" => "unsigned short",
        "_DWORD" => "unsigned int",
        "_QWORD" => "unsigned long long",
        "_OWORD" => "__uint128",
        "_TBYTE" => "long double",
        "_UNKNOWN" => "void",
        "_BOOL1" => "bool",
        "_BOOL2" => "short",
        "_BOOL4" => "int",
        "_BOOL8" => "long long",
        "__mmask8" => "unsigned char",
        "__mmask16" => "unsigned short",
        "__mmask32" => "unsigned int",
        "__mmask64" => "unsigned long long",
        _ => return None,
    })
}

/// The IDA types [`intern_types`] defines: name, size, and whether an integer.
const DEFINED: &[(&str, int4, Option<bool>)] = &[
    ("__int128", 16, Some(true)),
    ("__uint128", 16, Some(false)),
    ("__m64", 8, None),
    ("__m128", 16, None),
    ("__m128i", 16, None),
    ("__m128d", 16, None),
    ("__m256", 32, None),
    ("__m256i", 32, None),
    ("__m256d", 32, None),
    ("__m512", 64, None),
    ("__m512i", 64, None),
    ("__m512d", 64, None),
];

/// Make every type a rewritten declaration names known before it is parsed,
/// and return the declaration to parse: the IDA types C cannot spell, the
/// platform C library's types (`size_t`, `HWND`) from the built-in type
/// library, the glibc and kernel integer names IDA's Linux libraries use
/// (`__pid_t`, `u64`), and, for a C++ class nothing defines that is only
/// pointed to (`std__string *this`), a record of unknown members. Any other
/// unknown name stays an error. A `struct`, `union` or `enum` tag on a name
/// the factory holds as a typedef (`union pthread_attr_t`) is dropped. A
/// nested record definition that does not parse fails the declaration, as does
/// a shifted pointer whose types are unknown; each other is defined under its
/// name. A packed record is defined here, at its packed layout
/// ([`define_packed`]), and the declaration returned names it.
pub(crate) fn prepare(prog: &ConsoleProgram, ida: &Rewritten) -> Result<String, String> {
    let text = ida.text.as_str();
    let types = prog.arch().types();
    intern_ida_bases(types, text);
    let typed = type_words(text);
    crate::typelib::intern_named(prog, &typed);
    intern_aliases(prog, &typed);
    for shifted in &ida.shifted {
        define_shifted(prog, shifted)?;
    }
    for name in pointed_names(text) {
        if ida.classes.contains(&name) && !matches!(types.find_by_name(&name), Ok(Some(_))) {
            let _ = types.unlace_declare_record(&name, false);
        }
    }
    let (addr_size, word_size) = prog.arch().data_org();
    let org = crate::grammar::DataOrg {
        addr_size,
        word_size,
    };
    let exists = |name: &str| matches!(types.find_by_name(name), Ok(Some(_)));
    let (outer, nested) = hoist(text, &exists);
    if !nested.is_empty() {
        let models = crate::assertions::model_names(prog);
        for def in &nested {
            let def = untag(types, def);
            crate::grammar::parse_c(&def, types, org, &models, |_, _| Ok(()))
                .map_err(|e| format!("{def}: {}", e.explain()))?;
        }
    }
    let outer = untag(types, &outer);
    if ida.packed {
        return define_packed(types, org, &outer);
    }
    Ok(outer)
}

/// Define the packed record `text` declares (`struct __attribute__((packed))
/// S {...}`, the attribute already dropped) at its packed layout, each member
/// at the byte after the one before it (a union's at 0) and aligned to one
/// byte, which the grammar cannot lay out itself; return `text` with the body
/// gone, naming the record. A bit-field, or a member whose type does not
/// parse, refuses the declaration rather than read it padded.
fn define_packed(
    types: &dyn TypeFactory,
    org: crate::grammar::DataOrg,
    text: &str,
) -> Result<String, String> {
    let toks = lex(text);
    let Some(open) = toks.iter().position(|t| punct(Some(t), "{")) else {
        return Ok(text.to_string());
    };
    let (kind, name) = match (open.checked_sub(2).map(|k| &toks[k]), toks.get(open - 1)) {
        (Some(Tok::Word(k)), Some(Tok::Word(n))) if k == "struct" || k == "union" => (k, n),
        _ => return Err("a packed record needs a tag".into()),
    };
    let union = kind == "union";
    let close = close_of(&toks, open, "{", "}");
    let mut members = Vec::new();
    let mut from = open + 1;
    for k in open + 1..close.saturating_sub(1) {
        if punct(toks.get(k), ";") {
            members.push(&toks[from..k]);
            from = k + 1;
        }
    }
    let mut fields = Vec::with_capacity(members.len());
    let mut offset: int4 = 0;
    let mut size: int4 = 0;
    for member in members {
        if member.iter().any(|t| punct(Some(t), ":")) {
            return Err(format!(
                "packed {kind} {name}: a bit-field's packed layout is not read"
            ));
        }
        let (ty, field) = crate::grammar::parse_type(&render(member), types, org)
            .map_err(|e| format!("packed {kind} {name}: {}", e.explain()))?;
        let at = if union { 0 } else { offset };
        let ident = int4::try_from(fields.len()).unwrap_or(int4::MAX);
        offset = at.saturating_add(ty.get_size());
        size = size.max(offset);
        fields.push(unlace_decomp::dtype::TypeField::new(
            if union { ident } else { at },
            at,
            &field,
            ty,
        ));
    }
    let shell = types
        .unlace_declare_record(name, union)
        .map_err(|e| e.explain().to_string())?;
    let done = if union {
        types.set_fields_union_raw(&shell, fields, size.max(1), 1)
    } else {
        types.set_fields_struct_raw(&shell, fields, Vec::new(), size.max(1), 1, 0)
    };
    done.map_err(|e| format!("packed {kind} {name}: {}", e.explain()))?;
    let mut out = toks[..open].to_vec();
    out.extend_from_slice(&toks[close..]);
    Ok(render(&out))
}

/// Define `shifted` as a named relative pointer, once.
fn define_shifted(prog: &ConsoleProgram, shifted: &Shifted) -> Result<(), String> {
    let types = prog.arch().types();
    if matches!(types.find_by_name(&shifted.name), Ok(Some(_))) {
        return Ok(());
    }
    let (addr_size, word_size) = prog.arch().data_org();
    let org = crate::grammar::DataOrg {
        addr_size,
        word_size,
    };
    let read = |text: &str| {
        intern_ida_bases(types, text);
        let typed = type_words(text);
        crate::typelib::intern_named(prog, &typed);
        intern_aliases(prog, &typed);
        crate::grammar::parse_type(&untag(types, text), types, org)
            .map(|(t, _)| t)
            .map_err(|e| format!("__shifted({}, {}): {e}", shifted.parent, shifted.delta))
    };
    let pointee = read(&shifted.pointee)?;
    let parent = read(&shifted.parent)?;
    let delta = int4::try_from(shifted.delta)
        .map_err(|_| format!("__shifted delta {} is out of range", shifted.delta))?;
    types
        .get_type_pointer_rel_full(
            addr_size,
            parent,
            pointee,
            word_size as int4,
            delta,
            &shifted.name,
        )
        .map(|_| ())
        .map_err(|e| format!("__shifted({}, {}): {e}", shifted.parent, shifted.delta))
}

/// `text` without the `@REG` and `@<...>` storage [`rewrite`] placed: a type
/// carries no register locations, so a `__usercall` typedef names the type
/// without them.
pub(crate) fn without_storage(text: &str) -> String {
    let toks = lex(text);
    if !toks
        .iter()
        .any(|t| punct(Some(t), "@") || matches!(t, Tok::At(_)))
    {
        return text.to_string();
    }
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        if matches!(toks.get(i), Some(Tok::At(_))) {
            i += 1;
            continue;
        }
        if punct(toks.get(i), "@") {
            i += 1 + usize::from(is_word(toks.get(i + 1)));
            continue;
        }
        out.push(toks[i].clone());
        i += 1;
    }
    render(&out)
}

/// Refuse a prototype that passes or returns by value a record nothing
/// defines (a C++ class [`prepare`] declared opaque for a pointer to it, a
/// `.fid` record's undefined struct): an opaque size cannot be assigned storage.
pub(crate) fn check_by_value(pieces: &PrototypePieces) -> Result<(), String> {
    let opaque = pieces.outtype.iter().chain(&pieces.intypes).find(|ct| {
        let mut t = Rc::clone(ct);
        while let Some(base) = t.get_typedef().cloned() {
            t = base;
        }
        matches!(
            t.kind,
            DatatypeKind::Struct { .. } | DatatypeKind::Union { .. }
        ) && t.is_incomplete()
    });
    match opaque {
        Some(t) => Err(format!(
            "{} is passed by value but has no definition",
            t.get_name()
        )),
        None => Ok(()),
    }
}

/// A record definition with the records defined inside it (IDA's unions of
/// anonymous bitfield structs, `struct {...} u;` members) moved out, which the
/// grammar cannot read in place: each nested body becomes its own definition,
/// named by its tag or `<parent>__<n>` (a name neither the declaration nor
/// `exists` holds), returned innermost first, and the member names it by that
/// tag; an anonymous member is named `anon<n>`. An unclosed body is left as it
/// is, for the grammar to reject.
pub(crate) fn hoist(text: &str, exists: &dyn Fn(&str) -> bool) -> (String, Vec<String>) {
    let toks = lex(text);
    let Some(open) = toks.iter().position(|t| punct(Some(t), "{")) else {
        return (text.to_string(), Vec::new());
    };
    let parent = match open.checked_sub(1).and_then(|i| toks.get(i)) {
        Some(Tok::Word(w)) if !matches!(w.as_str(), "struct" | "union") => w.clone(),
        _ => "anon".to_string(),
    };
    let close = close_of(&toks, open, "{", "}");
    if !closes(&toks, open, close) {
        return (text.to_string(), Vec::new());
    }
    let taken: Vec<&str> = toks
        .windows(2)
        .filter_map(|w| match w {
            [Tok::Word(k), Tok::Word(tag)] if matches!(k.as_str(), "struct" | "union" | "enum") => {
                Some(tag.as_str())
            }
            _ => None,
        })
        .collect();
    let mut defs = Vec::new();
    let mut names = Names {
        count: 0,
        taken,
        exists,
    };
    let inside = &toks[open + 1..close.saturating_sub(1)];
    let body = hoist_body(inside, &parent, &mut names, &mut defs);
    if defs.is_empty() && body == inside {
        return (text.to_string(), Vec::new());
    }
    let mut out: Vec<Tok> = toks[..=open].to_vec();
    out.extend(body);
    out.extend(toks[close.saturating_sub(1)..].iter().cloned());
    (render(&out), defs)
}

/// Does the group `toks[open]` opens end at `close` ([`close_of`]'s answer)?
fn closes(toks: &[Tok], open: usize, close: usize) -> bool {
    let depth = toks[open..close].iter().fold(0isize, |d, t| {
        d + isize::from(punct(Some(t), "{")) - isize::from(punct(Some(t), "}"))
    });
    close > open + 1 && depth == 0
}

/// The tags [`hoist`] makes up: `<parent>__<n>` by a running count, past any
/// tag the declaration spells itself or the program already has.
struct Names<'a> {
    count: usize,
    taken: Vec<&'a str>,
    exists: &'a dyn Fn(&str) -> bool,
}

impl Names<'_> {
    fn next(&mut self, parent: &str) -> (usize, String) {
        loop {
            self.count += 1;
            let tag = format!("{parent}__{}", self.count);
            if !self.taken.contains(&tag.as_str()) && !(self.exists)(&tag) {
                return (self.count, tag);
            }
        }
    }
}

fn hoist_body(body: &[Tok], parent: &str, names: &mut Names, defs: &mut Vec<String>) -> Vec<Tok> {
    let mut out = Vec::with_capacity(body.len());
    let mut i = 0;
    while i < body.len() {
        let kind = match body.get(i) {
            Some(Tok::Word(w)) if w == "struct" || w == "union" => w.clone(),
            // `$C3CF...;`: an anonymous member of IDA's anonymous record type.
            Some(Tok::Word(_))
                if punct(body.get(i + 1), ";") && (i == 0 || punct(body.get(i - 1), ";")) =>
            {
                names.count += 1;
                out.extend([body[i].clone(), Tok::Word(format!("anon{}", names.count))]);
                i += 1;
                continue;
            }
            _ => {
                out.push(body[i].clone());
                i += 1;
                continue;
            }
        };
        let (tag, open) = match (body.get(i + 1), body.get(i + 2)) {
            (Some(Tok::Word(t)), Some(b)) if punct(Some(b), "{") => (Some(t.clone()), i + 2),
            (Some(b), _) if punct(Some(b), "{") => (None, i + 1),
            // `struct Outer::$::$A;`: an anonymous member of a named record type.
            (Some(Tok::Word(t)), Some(b)) if punct(Some(b), ";") => {
                names.count += 1;
                out.extend([
                    Tok::Word(kind),
                    Tok::Word(t.clone()),
                    Tok::Word(format!("anon{}", names.count)),
                ]);
                i += 2;
                continue;
            }
            _ => {
                out.push(body[i].clone());
                i += 1;
                continue;
            }
        };
        let close = close_of(body, open, "{", "}");
        if !closes(body, open, close) {
            out.extend(body[i..].iter().cloned());
            break;
        }
        let (n, tag) = match tag {
            Some(tag) => {
                names.count += 1;
                (names.count, tag)
            }
            None => names.next(parent),
        };
        let inner = hoist_body(&body[open + 1..close.saturating_sub(1)], &tag, names, defs);
        let mut def = vec![
            Tok::Word(kind.clone()),
            Tok::Word(tag.clone()),
            Tok::Punct("{".into()),
        ];
        def.extend(inner);
        def.extend([Tok::Punct("}".into()), Tok::Punct(";".into())]);
        defs.push(render(&def));
        out.extend([Tok::Word(kind), Tok::Word(tag)]);
        i = close;
        if punct(body.get(i), ";") {
            out.push(Tok::Word(format!("anon{n}")));
        }
    }
    out
}

/// Integer and pointer typedefs of glibc and the Linux kernel headers that
/// IDA's Linux type libraries spell prototypes with, defined when a
/// declaration names one nothing else did.
const ALIASES: &[(&str, &str)] = &[
    ("__off_t", "typedef long __off_t;"),
    ("__off64_t", "typedef long long __off64_t;"),
    ("__loff_t", "typedef long long __loff_t;"),
    ("loff_t", "typedef long long loff_t;"),
    ("old_sigset_t", "typedef unsigned long old_sigset_t;"),
    ("__pid_t", "typedef int __pid_t;"),
    ("__uid_t", "typedef unsigned int __uid_t;"),
    ("__gid_t", "typedef unsigned int __gid_t;"),
    ("__id_t", "typedef unsigned int __id_t;"),
    ("__mode_t", "typedef unsigned int __mode_t;"),
    ("__dev_t", "typedef unsigned long __dev_t;"),
    ("__ino_t", "typedef unsigned long __ino_t;"),
    ("__ino64_t", "typedef unsigned long long __ino64_t;"),
    ("__nlink_t", "typedef unsigned long __nlink_t;"),
    ("__time_t", "typedef long __time_t;"),
    ("__suseconds_t", "typedef long __suseconds_t;"),
    ("__useconds_t", "typedef unsigned int __useconds_t;"),
    ("__clock_t", "typedef long __clock_t;"),
    ("__clockid_t", "typedef int __clockid_t;"),
    ("__timer_t", "typedef void *__timer_t;"),
    ("__ssize_t", "typedef long __ssize_t;"),
    ("__socklen_t", "typedef unsigned int __socklen_t;"),
    ("__blksize_t", "typedef long __blksize_t;"),
    ("__blkcnt_t", "typedef long __blkcnt_t;"),
    ("__fsblkcnt_t", "typedef unsigned long __fsblkcnt_t;"),
    ("__fsfilcnt_t", "typedef unsigned long __fsfilcnt_t;"),
    ("__key_t", "typedef int __key_t;"),
    ("__sighandler_t", "typedef void (*__sighandler_t)(int);"),
    (
        "__timezone_ptr_t",
        "typedef struct timezone *__timezone_ptr_t;",
    ),
    ("__s8", "typedef signed char __s8;"),
    ("__u8", "typedef unsigned char __u8;"),
    ("__s16", "typedef short __s16;"),
    ("__u16", "typedef unsigned short __u16;"),
    ("__s32", "typedef int __s32;"),
    ("__u32", "typedef unsigned int __u32;"),
    ("__s64", "typedef long long __s64;"),
    ("__u64", "typedef unsigned long long __u64;"),
    ("s8", "typedef signed char s8;"),
    ("u8", "typedef unsigned char u8;"),
    ("s16", "typedef short s16;"),
    ("u16", "typedef unsigned short u16;"),
    ("s32", "typedef int s32;"),
    ("u32", "typedef unsigned int u32;"),
    ("s64", "typedef long long s64;"),
    ("u64", "typedef unsigned long long u64;"),
    ("umode_t", "typedef unsigned short umode_t;"),
    ("qid_t", "typedef unsigned int qid_t;"),
    ("key_serial_t", "typedef int key_serial_t;"),
    ("aio_context_t", "typedef unsigned long aio_context_t;"),
    ("cap_user_header_t", "typedef void *cap_user_header_t;"),
    ("cap_user_data_t", "typedef void *cap_user_data_t;"),
    ("__kernel_pid_t", "typedef int __kernel_pid_t;"),
    ("__kernel_size_t", "typedef unsigned long __kernel_size_t;"),
    ("__kernel_ssize_t", "typedef long __kernel_ssize_t;"),
    ("__kernel_off_t", "typedef long __kernel_off_t;"),
    ("__kernel_time_t", "typedef long __kernel_time_t;"),
    ("__kernel_clockid_t", "typedef int __kernel_clockid_t;"),
    ("__kernel_timer_t", "typedef int __kernel_timer_t;"),
    ("__kernel_mqd_t", "typedef int __kernel_mqd_t;"),
    ("__kernel_key_t", "typedef int __kernel_key_t;"),
    ("__kernel_rwf_t", "typedef int __kernel_rwf_t;"),
    ("mqd_t", "typedef int mqd_t;"),
    ("pthread_t", "typedef unsigned long pthread_t;"),
    ("pthread_key_t", "typedef unsigned int pthread_key_t;"),
];

/// The Objective-C runtime and Foundation names a Mach-O image's methods are
/// spelled with, as IDA's macOS type libraries define them, for an image read
/// without them (no `UNLACE_TIL_DIR`). `BOOL` is the target's own: `bool` on
/// arm64, `signed char` on x86-64.
fn apple_aliases(arm: bool, wide: bool) -> [(&'static str, &'static str); 9] {
    [
        ("id", "typedef void *id;"),
        ("instancetype", "typedef void *instancetype;"),
        ("SEL", "typedef const char *SEL;"),
        ("Class", "typedef struct objc_class *Class;"),
        ("IMP", "typedef void (*IMP)(void);"),
        (
            "BOOL",
            if arm {
                "typedef bool BOOL;"
            } else {
                "typedef signed char BOOL;"
            },
        ),
        ("NSInteger", "typedef long NSInteger;"),
        ("NSUInteger", "typedef unsigned long NSUInteger;"),
        (
            "CGFloat",
            if wide {
                "typedef double CGFloat;"
            } else {
                "typedef float CGFloat;"
            },
        ),
    ]
}

fn intern_aliases(prog: &ConsoleProgram, text: &str) {
    let toks = lex(text);
    let types = prog.arch().types();
    let (addr_size, word_size) = prog.arch().data_org();
    let org = crate::grammar::DataOrg {
        addr_size,
        word_size,
    };
    let macho = prog
        .typelib_choice()
        .is_some_and(|c| c.target.starts_with("macho "));
    let apple =
        macho.then(|| apple_aliases(prog.arch().archid.starts_with("AARCH64"), addr_size == 8));
    for &(name, decl) in ALIASES.iter().chain(apple.iter().flatten()) {
        let named = toks.iter().any(|t| matches!(t, Tok::Word(w) if w == name));
        if named && !matches!(types.find_by_name(name), Ok(Some(_))) {
            let _ = crate::grammar::parse_c(decl, types, org, &[], |_, _| Ok(()));
        }
    }
}

/// `text` with the tag dropped from every `struct`/`union`/`enum` naming a
/// type the factory holds as a typedef or as another kind of type (IDA writes
/// `union pthread_attr_t` where the C library declares a struct).
fn untag(types: &dyn TypeFactory, text: &str) -> String {
    let toks = lex(text);
    let tagged_typedef = |i: usize| {
        let Some(Tok::Word(tag)) = toks.get(i) else {
            return false;
        };
        let want = match tag.as_str() {
            "struct" => type_metatype::TYPE_STRUCT,
            "union" => type_metatype::TYPE_UNION,
            "enum" => type_metatype::TYPE_INT,
            _ => return false,
        };
        let Some(Tok::Word(name)) = toks.get(i + 1) else {
            return false;
        };
        if punct(toks.get(i + 2), "{") {
            return false;
        }
        match types.find_by_name(name) {
            Ok(Some(t)) => t.get_typedef().is_some() || (tag != "enum" && t.get_metatype() != want),
            _ => false,
        }
    };
    if !(0..toks.len()).any(tagged_typedef) {
        return text.to_string();
    }
    let kept: Vec<Tok> = toks
        .iter()
        .enumerate()
        .filter(|(i, _)| !tagged_typedef(*i))
        .map(|(_, t)| t.clone())
        .collect();
    render(&kept)
}

/// Define the IDA types C cannot spell that `text` names, each once: `__int128`
/// and `__uint128` as 16-byte integers, the vector types as undefined bytes of
/// their width.
fn intern_ida_bases(types: &dyn TypeFactory, text: &str) {
    for &(name, size, int) in DEFINED {
        if !text.contains(name) || matches!(types.find_by_name(name), Ok(Some(_))) {
            continue;
        }
        let meta = match int {
            Some(true) => type_metatype::TYPE_INT,
            Some(false) => type_metatype::TYPE_UINT,
            None => type_metatype::TYPE_UNKNOWN,
        };
        if let Ok(base) = types.get_base(size, meta) {
            let _ = types.get_typedef(&base, name, 0, 0);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Word(String),
    Punct(String),
    /// `@<...>`, its inside.
    At(String),
    /// A character or string literal, quotes and escapes included.
    Lit(String),
}

fn lex(text: &str) -> Vec<Tok> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if text[i..].starts_with("/*") {
            i = text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
        } else if text[i..].starts_with("//") {
            i = text[i..].find('\n').map_or(b.len(), |e| i + e);
        } else if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
                i += 1;
            }
            out.push(Tok::Word(text[start..i].to_string()));
        } else if c == b'\'' || c == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != c {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            out.push(Tok::Lit(text[start..i].to_string()));
        } else if c == b'@' && b.get(i + 1) == Some(&b'<') {
            let start = i + 2;
            let end = text[start..].find('>').map_or(b.len(), |e| start + e);
            out.push(Tok::At(text[start..end].to_string()));
            i = (end + 1).min(b.len());
        } else if text[i..].starts_with("::") || text[i..].starts_with("&&") {
            out.push(Tok::Punct(text[i..i + 2].to_string()));
            i += 2;
        } else if text[i..].starts_with("...") {
            out.push(Tok::Punct("...".into()));
            i += 3;
        } else {
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(Tok::Punct(ch.to_string()));
            i += ch.len_utf8();
        }
    }
    out
}

fn is_word(t: Option<&Tok>) -> bool {
    matches!(t, Some(Tok::Word(_)))
}

fn punct(t: Option<&Tok>, p: &str) -> bool {
    matches!(t, Some(Tok::Punct(q)) if q == p)
}

/// Index just past the group `toks[open]` opens (`(`/`)` or `<`/`>`).
fn close_of(toks: &[Tok], open: usize, left: &str, right: &str) -> usize {
    let mut depth = 0usize;
    for (i, t) in toks.iter().enumerate().skip(open) {
        if punct(Some(t), left) {
            depth += 1;
        } else if punct(Some(t), right) {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
    }
    toks.len()
}

/// A qualified or decorated C++ name (`std::string`, `Foo<int>::~Foo`,
/// `operator==`) folded into one identifier.
fn fold_names(toks: Vec<Tok>, classes: &mut Vec<String>) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        let starts = is_word(toks.get(i))
            || (punct(toks.get(i), "~") && is_word(toks.get(i + 1)))
            || (punct(toks.get(i), "::") && is_word(toks.get(i + 1)));
        if !starts {
            out.push(toks[i].clone());
            i += 1;
            continue;
        }
        let mut name = String::new();
        let mut j = i;
        let mut folded = false;
        loop {
            if punct(toks.get(j), "::") {
                name.push_str("::");
                folded = true;
                j += 1;
                continue;
            }
            if punct(toks.get(j), "~") {
                name.push('~');
                folded = true;
                j += 1;
            }
            let Some(Tok::Word(w)) = toks.get(j) else {
                break;
            };
            name.push_str(w);
            j += 1;
            if w == "operator" {
                folded = true;
                if let Some(Tok::Word(op)) = toks.get(j) {
                    name.push('_');
                    name.push_str(op);
                    j += 1;
                    if punct(toks.get(j), "[") && punct(toks.get(j + 1), "]") {
                        name.push_str("[]");
                        j += 2;
                    }
                }
                while let Some(Tok::Punct(p)) = toks.get(j) {
                    if p == "(" && !punct(toks.get(j + 1), ")") {
                        break;
                    }
                    name.push_str(p);
                    j += 1;
                    if p == "(" {
                        name.push(')');
                        j += 1;
                        break;
                    }
                }
            } else if w != "__spoils" && punct(toks.get(j), "<") {
                let end = close_of(&toks, j, "<", ">");
                for t in &toks[j..end] {
                    match t {
                        Tok::Word(w) | Tok::Punct(w) | Tok::Lit(w) => name.push_str(w),
                        Tok::At(a) => name.push_str(a),
                    }
                }
                folded = true;
                j = end;
            }
            if !punct(toks.get(j), "::") {
                break;
            }
        }
        if folded {
            for name in [Some(name.as_str()), name.rsplit_once("::").map(|(q, _)| q)]
                .into_iter()
                .flatten()
                .filter(|n| !n.is_empty())
            {
                let id = identifier(name);
                if !classes.contains(&id) {
                    classes.push(id);
                }
            }
            out.push(Tok::Word(identifier(&name)));
            i = j.max(i + 1);
        } else {
            out.push(toks[i].clone());
            i += 1;
        }
    }
    out
}

/// `name` with every character C does not allow in an identifier made `_`.
fn identifier(name: &str) -> String {
    let mut out: String = name
        .trim_start_matches("::")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// IDA's `@<...>` location as the storage the grammar's `@` syntax reads: one
/// register, named as `register` spells it for the target, and any other
/// location in IDA's own spelling, `<...>`, for [`location`] to place.
fn storage(loc: &str, register: &dyn Fn(&str) -> Result<String, String>) -> Result<String, String> {
    let loc: String = loc.chars().filter(|c| !c.is_whitespace()).collect();
    if !loc.is_empty() && loc.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        register(&loc)
    } else {
        Ok(format!("<{loc}>"))
    }
}

/// The target's register IDA names `name`: IDA spells x86 registers in lower
/// case where the SLEIGH specs use upper case, and AArch64's in the case the
/// spec does, so the name is tried as written, then in upper and lower case.
pub(crate) fn find_register(prog: &ConsoleProgram, name: &str) -> Option<VarnodeStorage> {
    let translate = prog.arch().translate();
    [
        name.to_string(),
        name.to_ascii_uppercase(),
        name.to_ascii_lowercase(),
    ]
    .iter()
    .find_map(|n| translate.probe_register_varnode(n.as_bytes()))
    .map(|r| VarnodeStorage {
        space: r.space,
        offset: r.offset,
        size: r.size,
    })
}

/// Where a value of `size` bytes is that IDA places at `@<loc>` (the location
/// syntax libida's `print_argloc` writes, `loc` without blanks):
///
/// - `ecx`, `ecx^1.1`: a register, or the `1` byte `1` byte above its least
///   significant byte;
/// - `^8`, `^8.4`: the stack argument `8` bytes above the stack pointer at the
///   call (above the return address a call pushes), of `4` bytes;
/// - `edx:eax`, a register pair, most significant first: a join of the two;
/// - `0:ecx,4:^0.4`, a scattered value: the bytes at each offset of the value
///   in a register or stack piece, joined when the pieces tile it.
///
/// A register-relative location (`[esi+8]`), a fixed address, and a location
/// whose size is not the type's are errors.
pub(crate) fn location(prog: &ConsoleProgram, loc: &str, size: int4) -> Result<Address, String> {
    let unplaced = |why: &str| format!("the IDA location @<{loc}> {why}");
    let parts: Vec<&str> = loc.split(',').collect();
    let scattered = parts.len() > 1
        || loc
            .split_once(':')
            .is_some_and(|(off, _)| off.starts_with(|c: char| c.is_ascii_digit()));
    if loc.starts_with('[') {
        return Err(unplaced(
            "is memory a register points at; a parameter is placed in registers or on the stack only",
        ));
    }
    if !scattered && loc.starts_with(|c: char| c == '@' || c.is_ascii_digit()) {
        return Err(unplaced(
            "is a fixed memory address; a parameter is placed in registers or on the stack only",
        ));
    }
    let pieces = if scattered {
        let mut placed = Vec::with_capacity(parts.len());
        for part in &parts {
            let (off, text) = part
                .split_once(':')
                .ok_or_else(|| unplaced("has a piece without an offset"))?;
            let off = number(off).ok_or_else(|| unplaced("has a piece without an offset"))?;
            placed.push((off, piece(prog, text, None).map_err(|e| unplaced(&e))?));
        }
        placed.sort_by_key(|(off, _)| *off);
        let mut next = 0i64;
        for (off, piece) in &placed {
            if *off != next {
                return Err(unplaced("leaves a gap or an overlap between its pieces"));
            }
            next += i64::from(piece.size);
        }
        let big_endian = prog
            .arch()
            .manage()
            .get_default_data_space()
            .is_some_and(|s| s.is_big_endian());
        if !big_endian {
            placed.reverse();
        }
        placed.into_iter().map(|(_, piece)| piece).collect()
    } else if let Some((hi, lo)) = loc.split_once(':') {
        vec![
            piece(prog, hi, None).map_err(|e| unplaced(&e))?,
            piece(prog, lo, None).map_err(|e| unplaced(&e))?,
        ]
    } else {
        let whole = u32::try_from(size).ok();
        vec![piece(prog, loc, whole).map_err(|e| unplaced(&e))?]
    };
    let total: u32 = pieces.iter().map(|p| p.size).sum();
    if i64::from(total) != i64::from(size) {
        return Err(unplaced(&format!(
            "holds {total} bytes, but the type is {size}"
        )));
    }
    let piece = match pieces.as_slice() {
        [one] => one.clone(),
        _ => prog
            .arch()
            .manage()
            .find_add_join(&pieces, 0)
            .map_err(|e| unplaced(&e.to_string()))?
            .get_unified()
            .clone(),
    };
    let space = piece
        .space
        .ok_or_else(|| unplaced("has no address space"))?;
    Ok(Address::new(space, piece.offset))
}

/// One piece of an IDA location: `^off[.width]` on the stack, or
/// `reg[^off][.width]`, `width` bytes `off` bytes above the register's least
/// significant byte. A stack piece without a width is `whole` bytes.
fn piece(prog: &ConsoleProgram, text: &str, whole: Option<u32>) -> Result<VarnodeStorage, String> {
    let (body, width) = match text.split_once('.') {
        Some((body, w)) => {
            let w = number(w)
                .and_then(|w| u32::try_from(w).ok())
                .filter(|w| *w > 0)
                .ok_or_else(|| format!("has a bad width in {text}"))?;
            (body, Some(w))
        }
        None => (text, None),
    };
    if let Some(off) = body.strip_prefix('^') {
        let off = number(off).ok_or_else(|| format!("has a bad stack offset in {text}"))?;
        let size = width
            .or(whole)
            .ok_or_else(|| format!("does not say how many bytes {text} holds"))?;
        let (stack, base) = stack_arguments(prog)
            .ok_or("is on the stack, which this target does not pass arguments on")?;
        return Ok(VarnodeStorage {
            space: Some(stack),
            offset: base.wrapping_add(off as u64),
            size,
        });
    }
    let (name, off) = match body.split_once('^') {
        Some((name, off)) => (
            name,
            number(off)
                .and_then(|o| u32::try_from(o).ok())
                .ok_or_else(|| format!("has a bad register offset in {text}"))?,
        ),
        None => (body, 0),
    };
    let mut reg = find_register(prog, name)
        .ok_or_else(|| format!("names {name}, which is not a register here"))?;
    let size = width.unwrap_or(reg.size.saturating_sub(off));
    if size == 0 || off + size > reg.size {
        return Err(format!("does not fit {text} inside {name}"));
    }
    reg.offset += u64::from(if reg.space.as_ref().is_some_and(|s| s.is_big_endian()) {
        reg.size - off - size
    } else {
        off
    });
    reg.size = size;
    Ok(reg)
}
/// A non-negative number in decimal, `0x` hex or IDA's `h`-suffixed hex.
fn number(text: &str) -> Option<i64> {
    let n = if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).ok()?
    } else if let Some(hex) = text.strip_suffix('h').or_else(|| text.strip_suffix('H')) {
        i64::from_str_radix(hex, 16).ok()?
    } else {
        text.parse().ok()?
    };
    (n >= 0).then_some(n)
}

/// The stack space and the offset in it of IDA's `^0`: the stack pointer at
/// the call, which is the entry stack pointer plus the return address a call
/// pushes onto the stack (none where it goes to a register).
fn stack_arguments(prog: &ConsoleProgram) -> Option<(Rc<AddrSpace>, u64)> {
    let arch = prog.arch();
    let stack = arch.manage().get_stack_space()?;
    if !stack.stack_grows_negative() {
        return None;
    }
    let base = match arch.default_return_addr() {
        Some(ret) if ret.space.as_ref().is_some_and(|s| Rc::ptr_eq(s, stack)) => {
            ret.offset.wrapping_add(u64::from(ret.size))
        }
        _ => 0,
    };
    Some((Rc::clone(stack), base))
}

/// IDA's register name in upper case, the spelling x86's SLEIGH uses.
fn upper(name: &str) -> Result<String, String> {
    Ok(name.to_ascii_uppercase())
}

/// [`rewrite`] for the program's target: on 32-bit x86, where `__stdcall`,
/// `__fastcall` and `__thiscall` place arguments differently, a convention the
/// compiler spec does not declare is kept, so the grammar rejects it rather
/// than the default silently standing in; everywhere else IDA's label names the
/// target's one convention. A register location is the target's register of
/// that name, else of that name in upper case (IDA writes x86's `eax` for `EAX`,
/// AArch64's `x0` as the target does).
pub(crate) fn read(prog: &ConsoleProgram, decl: &str) -> Result<Rewritten, String> {
    let archid = &prog.arch().archid;
    let strict = archid.starts_with("x86:") && !archid.contains(":64:");
    let known = |name: &str| prog.arch().get_register_varnode(name.as_bytes()).is_ok();
    let register = |name: &str| {
        if known(name) {
            return Ok(name.to_string());
        }
        let upper = name.to_ascii_uppercase();
        if known(&upper) {
            Ok(upper)
        } else {
            Err(format!(
                "the IDA location @<{name}> names no register of {archid}"
            ))
        }
    };
    rewrite_with(
        decl,
        &crate::assertions::model_names(prog),
        strict,
        &register,
    )
}

/// Read IDA's declaration dialect as the grammar's C; see the module comment.
/// `models` are the calling conventions the target's compiler spec registers.
pub(crate) fn rewrite(decl: &str, models: &[String]) -> Result<Rewritten, String> {
    rewrite_with(decl, models, false, &upper)
}

fn rewrite_with(
    decl: &str,
    models: &[String],
    strict: bool,
    register: &dyn Fn(&str) -> Result<String, String>,
) -> Result<Rewritten, String> {
    let mut classes = Vec::new();
    let decl = objc_methods(decl, &mut classes);
    let toks = fold_names(unglue(lex(&decl)), &mut classes);
    let mut out: Vec<Tok> = Vec::with_capacity(toks.len());
    let mut noreturn = false;
    let mut packed = false;
    let mut shifted = Vec::new();
    // Parentheses open around the current token: a `__noreturn` inside one
    // marks a declarator nested in the declaration (a callback parameter).
    let mut depth = 0usize;
    // A return location written between the name and its parameter list.
    let mut ret_at: Option<String> = None;
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        match t {
            Tok::Word(w) if w == "__noreturn" || w == "_Noreturn" => noreturn |= depth == 0,
            Tok::Word(w) if w == "__spoils" && punct(toks.get(i + 1), "<") => {
                i = close_of(&toks, i + 1, "<", ">");
                continue;
            }
            Tok::Word(w) if w == "__shifted" && punct(toks.get(i + 1), "(") => {
                let end = close_of(&toks, i + 1, "(", ")");
                shift(&mut out, &toks[i + 2..end.saturating_sub(1)], &mut shifted)?;
                i = end;
                continue;
            }
            Tok::Word(w) if DROPPED_CALLS.contains(&w.as_str()) && punct(toks.get(i + 1), "(") => {
                let end = close_of(&toks, i + 1, "(", ")");
                let says = |words: &[&str]| {
                    w == "__attribute__"
                        && toks[i..end]
                            .iter()
                            .any(|t| matches!(t, Tok::Word(a) if words.contains(&a.as_str())))
                };
                noreturn |= depth == 0 && says(&["noreturn", "__noreturn__"]);
                // Only a record's own attribute packs it, not one inside its body.
                packed |=
                    says(&["packed", "__packed__"]) && !out.iter().any(|t| punct(Some(t), "{"));
                i = end;
                continue;
            }
            Tok::Word(w) if DROPPED.contains(&w.as_str()) => {}
            Tok::Word(w)
                if CONVENTIONS.contains(&w.as_str())
                    && (w.starts_with("__user")
                        || w == "__cdecl" && !models.iter().any(|m| m == w)
                        || !strict && !models.iter().any(|m| m == w)) => {}
            Tok::Word(w)
                if (w == "unsigned" || w == "signed")
                    && matches!(toks.get(i + 1), Some(Tok::Word(n)) if n == "__int128") =>
            {
                let name = if w == "unsigned" {
                    "__uint128"
                } else {
                    "__int128"
                };
                out.push(Tok::Word(name.into()));
                i += 2;
                continue;
            }
            Tok::Word(w) => match spelled(w) {
                Some(c) => out.extend(c.split(' ').map(|p| Tok::Word(p.to_string()))),
                // IDA's name for an anonymous type (`$8CE80F6F...`).
                None if w.contains('$') => out.push(Tok::Word(identifier(w))),
                None => out.push(t.clone()),
            },
            Tok::Punct(p) if p == "&" || p == "&&" => out.push(Tok::Punct("*".into())),
            Tok::Punct(p) if p == "(" && punct(toks.get(i + 1), ")") => {
                out.extend([
                    Tok::Punct("(".into()),
                    Tok::Word("void".into()),
                    Tok::Punct(")".into()),
                ]);
                i += 2;
                continue;
            }
            Tok::Punct(p) if p == ")" => {
                depth = depth.saturating_sub(1);
                out.push(t.clone());
                // `) const`, `) noexcept` on a member function's parameter list.
                while matches!(toks.get(i + 1), Some(Tok::Word(w)) if matches!(w.as_str(), "const" | "volatile" | "noexcept" | "override" | "final"))
                {
                    i += 1;
                }
            }
            Tok::At(loc) => {
                let reg = storage(loc, register)?;
                // `name@<reg>(`: the return's location, which the storage
                // syntax places after the parameter list.
                if punct(toks.get(i + 1), "(") && is_word(out.last()) {
                    ret_at = Some(reg);
                } else {
                    out.push(Tok::Punct(format!("@{reg}")));
                }
            }
            Tok::Punct(p) => {
                depth += usize::from(p == "(");
                out.push(t.clone());
            }
            Tok::Lit(_) => out.push(t.clone()),
        }
        i += 1;
    }
    let out = unsized_arrays(name_bitfields(signed_enums(out)));
    let mut text = render(&out);
    if let Some(reg) = ret_at {
        let trimmed = text.trim_end().trim_end_matches(';').trim_end().to_string();
        text = format!("{trimmed} @{reg}");
    }
    Ok(Rewritten {
        text,
        noreturn,
        classes,
        shifted,
        packed,
    })
}

/// Objective-C method names (`-[NSString initWithFormat:]`, `+[C new]`) folded
/// into identifiers, each method's class recorded as one a pointer may stand
/// for (`NSString *self`).
fn objc_methods<'a>(decl: &'a str, classes: &mut Vec<String>) -> std::borrow::Cow<'a, str> {
    let b = decl.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    while i + 1 < b.len() {
        let opens = matches!(b[i], b'-' | b'+') && b[i + 1] == b'[';
        let after_type = decl[..i]
            .trim_end()
            .ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '*');
        if let (true, true, Some(end)) = (opens, after_type, decl[i..].find(']')) {
            let name = &decl[i..=i + end];
            let class = name[2..].split([' ', '(', ']']).next().unwrap_or("");
            if !class.is_empty() && !classes.iter().any(|c| c == class) {
                classes.push(class.to_string());
            }
            out.push_str(&decl[last..i]);
            out.push_str(&identifier(name));
            last = i + end + 1;
            i = last;
            continue;
        }
        i += 1;
    }
    if last == 0 {
        return std::borrow::Cow::Borrowed(decl);
    }
    out.push_str(&decl[last..]);
    std::borrow::Cow::Owned(out)
}

/// IDA's `unsigned__int8` (an enum's underlying type, printed without its
/// space) as the two words it is.
fn unglue(toks: Vec<Tok>) -> Vec<Tok> {
    let mut out = Vec::with_capacity(toks.len());
    for t in toks {
        let split = match &t {
            Tok::Word(w) => ["unsigned", "signed"].into_iter().find_map(|sign| {
                let rest = w.strip_prefix(sign)?;
                rest.starts_with("__int").then(|| (sign, rest.to_string()))
            }),
            _ => None,
        };
        match split {
            Some((sign, rest)) => out.extend([Tok::Word(sign.into()), Tok::Word(rest)]),
            None => out.push(t),
        }
    }
    out
}

/// A C integer literal's value (`0xFFFFEB88`, `12`).
fn literal(word: &str) -> Option<u64> {
    let word = word.trim_end_matches(['u', 'U', 'l', 'L']);
    match word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => word.parse().ok(),
    }
}

/// An enum of a signed underlying type with its negative enumerators written
/// as negative decimals: IDA writes one as its unsigned bits (`enum E :
/// __int32 {A = 0xFFFFEB88}`), which does not fit the type the grammar reads
/// it as. A plain `char` base is `signed char`, IDA's `__int8`.
fn signed_enums(toks: Vec<Tok>) -> Vec<Tok> {
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        let colon = i + 1 + usize::from(is_word(toks.get(i + 1)));
        let open = toks
            .iter()
            .skip(colon + 1)
            .position(|t| !is_word(Some(t)))
            .map(|p| colon + 1 + p);
        let based = matches!(&toks[i], Tok::Word(w) if w == "enum")
            && punct(toks.get(colon), ":")
            && open.is_some_and(|o| punct(toks.get(o), "{"));
        let Some(open) = open.filter(|_| based) else {
            out.push(toks[i].clone());
            i += 1;
            continue;
        };
        let base: Vec<&str> = toks[colon + 1..open]
            .iter()
            .filter_map(|t| match t {
                Tok::Word(w) => Some(w.as_str()),
                _ => None,
            })
            .collect();
        let signed = !base.contains(&"unsigned");
        let width: Vec<&str> = base
            .iter()
            .copied()
            .filter(|w| !matches!(*w, "signed" | "unsigned"))
            .collect();
        let bits: u32 = match width[..] {
            ["char"] => 8,
            ["short"] | ["short", "int"] => 16,
            [] | ["int"] => 32,
            _ => 0,
        };
        out.extend_from_slice(&toks[i..=colon]);
        if base == ["char"] {
            out.extend([Tok::Word("signed".into()), Tok::Word("char".into())]);
        } else {
            out.extend_from_slice(&toks[colon + 1..open]);
        }
        let close = close_of(&toks, open, "{", "}");
        for k in open..close {
            let negative = match &toks[k] {
                Tok::Word(w) if signed && bits > 0 && punct(toks.get(k - 1), "=") => literal(w)
                    .filter(|v| v >> (bits - 1) == 1)
                    .map(|v| (v | (!0u64 << bits)).cast_signed()),
                _ => None,
            };
            match negative {
                Some(v) => out.push(Tok::Word(v.to_string())),
                None => out.push(toks[k].clone()),
            }
        }
        i = close;
    }
    out
}

/// C's basic type words, the last word of a bit-field's type.
const BASIC: &[&str] = &[
    "char", "short", "int", "long", "signed", "unsigned", "bool", "_Bool",
];

/// Every unnamed bit-field of a record (`unsigned short : 2;`, padding) named
/// `pad<n>`, which the grammar requires; its bits stay where they are.
fn name_bitfields(toks: Vec<Tok>) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::with_capacity(toks.len());
    let mut depth = 0usize;
    let mut start = 0;
    let mut n = 0;
    for t in toks {
        if punct(Some(&t), ":") && depth > 0 {
            let member = &out[start..];
            let words: Vec<&str> = member
                .iter()
                .filter_map(|t| match t {
                    Tok::Word(w) => Some(w.as_str()),
                    _ => None,
                })
                .collect();
            let unnamed = words.len() == member.len()
                && !words
                    .iter()
                    .any(|w| matches!(*w, "enum" | "struct" | "union"))
                && match words[..] {
                    [_] => true,
                    [.., last] => BASIC.contains(&last),
                    [] => false,
                };
            if unnamed {
                n += 1;
                out.push(Tok::Word(format!("pad{n}")));
            }
        }
        let resets = punct(Some(&t), "{") || punct(Some(&t), "}") || punct(Some(&t), ";");
        if punct(Some(&t), "{") {
            depth += 1;
        } else if punct(Some(&t), "}") {
            depth = depth.saturating_sub(1);
        }
        out.push(t);
        if resets {
            start = out.len();
        }
    }
    out
}

/// Arrays of unstated length: a parameter's (`const char *argv[]`) is the
/// pointer it decays to, and a record's flexible array member (`char
/// name[];`), which adds nothing to the record's size, is dropped. An empty
/// record body (`struct std::output_iterator_tag {}`, C++'s empty class) is
/// dropped too, leaving a record of unknown members.
fn unsized_arrays(toks: Vec<Tok>) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::with_capacity(toks.len());
    let (mut braces, mut parens) = (0usize, 0usize);
    let mut start = 0;
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        if punct(Some(t), "{") && punct(toks.get(i + 1), "}") {
            i += 2;
            continue;
        }
        if punct(Some(t), "[") && punct(toks.get(i + 1), "]") {
            if parens > 0 {
                let n = out.len();
                let named = is_word(out.last())
                    && n >= 2
                    && (is_word(out.get(n - 2)) || punct(out.get(n - 2), "*"));
                let at = if named { n - 1 } else { n };
                out.insert(at, Tok::Punct("*".into()));
                i += 2;
                continue;
            }
            if braces > 0 {
                out.truncate(start);
                while i < toks.len() && !punct(toks.get(i), ";") {
                    i += 1;
                }
                i += 1;
                continue;
            }
        }
        match t {
            Tok::Punct(p) if p == "{" => braces += 1,
            Tok::Punct(p) if p == "}" => braces = braces.saturating_sub(1),
            Tok::Punct(p) if p == "(" => parens += 1,
            Tok::Punct(p) if p == ")" => parens = parens.saturating_sub(1),
            _ => {}
        }
        out.push(t.clone());
        if parens == 0 && (punct(Some(t), "{") || punct(Some(t), "}") || punct(Some(t), ";")) {
            start = out.len();
        }
        i += 1;
    }
    out
}

/// Replace the `X *` before `__shifted(args)` in `out` with the name of the
/// relative pointer it spells. `X` runs back to the start of the declaration
/// or parameter (`(`, `,`, `;`, a brace, `typedef`).
fn shift(out: &mut Vec<Tok>, args: &[Tok], shifted: &mut Vec<Shifted>) -> Result<(), String> {
    let comma = args
        .iter()
        .rposition(|t| punct(Some(t), ","))
        .ok_or("__shifted needs a parent type and a delta: __shifted(T, delta)")?;
    let parent: Vec<Tok> = args[..comma]
        .iter()
        .flat_map(|t| match t {
            Tok::Word(w) => match spelled(w) {
                Some(c) => c.split(' ').map(|p| Tok::Word(p.to_string())).collect(),
                None if w.contains('$') => vec![Tok::Word(identifier(w))],
                None => vec![t.clone()],
            },
            _ => vec![t.clone()],
        })
        .collect();
    let parent = render(&parent);
    let negative = punct(args.get(comma + 1), "-");
    let delta = match &args[comma + 1 + usize::from(negative)..] {
        [Tok::Word(d)] => number(d),
        _ => None,
    }
    .ok_or_else(|| format!("__shifted({}): the delta is not a number", render(args)))?;
    let delta = if negative { -delta } else { delta };
    if !punct(out.last(), "*") {
        return Err(format!(
            "__shifted({}) must follow the `*` of the pointer it shifts",
            render(args)
        ));
    }
    out.pop();
    let start = out
        .iter()
        .rposition(|t| match t {
            Tok::Punct(p) => matches!(p.as_str(), "(" | "," | ";" | "{" | "}"),
            Tok::Word(w) => matches!(w.as_str(), "typedef" | "extern" | "static"),
            Tok::At(_) | Tok::Lit(_) => false,
        })
        .map_or(0, |p| p + 1);
    let pointee = render(&out[start..]);
    if pointee.is_empty() || parent.is_empty() {
        return Err(format!("__shifted({}) has no type", render(args)));
    }
    out.truncate(start);
    let offset = if delta < 0 {
        format!("m{:#x}", -delta)
    } else {
        format!("{delta:#x}")
    };
    let name = identifier(&format!("{pointee}_shifted_{parent}_{offset}"));
    out.push(Tok::Word(name.clone()));
    if !shifted.iter().any(|s: &Shifted| s.name == name) {
        shifted.push(Shifted {
            name,
            pointee,
            parent,
            delta,
        });
    }
    Ok(())
}

fn render(toks: &[Tok]) -> String {
    let mut s = String::new();
    let mut prev_word = false;
    for t in toks {
        match t {
            Tok::Word(w) => {
                if prev_word {
                    s.push(' ');
                }
                s.push_str(w);
                prev_word = true;
            }
            Tok::Punct(p) if p.starts_with('@') => {
                s.push(' ');
                s.push_str(p);
                prev_word = true;
            }
            Tok::Punct(p) => {
                if (p == "*" || p == "...") && prev_word {
                    s.push(' ');
                }
                s.push_str(p);
                if p == "," {
                    s.push(' ');
                }
                prev_word = false;
            }
            Tok::At(a) => {
                s.push_str(" @<");
                s.push_str(a);
                s.push('>');
                prev_word = true;
            }
            Tok::Lit(l) => {
                s.push_str(l);
                prev_word = true;
            }
        }
    }
    s
}

/// The words of `text` that may name a type, with the `struct`/`union` tags
/// before them: a word after a type or a record's body and before `;`, `,`,
/// `)`, `[`, `:` or `}`,
/// or before `=`, is the name a member, parameter or enumerator declares, and
/// looking it up as a type would turn a member called `Version` into the
/// library's type `Version`; the tag a definition declares (`struct S {`) is
/// this declaration's own.
pub(crate) fn type_words(text: &str) -> String {
    let toks = lex(text);
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let Tok::Word(w) = t else { continue };
        if w.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let after_type = i
            .checked_sub(1)
            .and_then(|p| toks.get(p))
            .is_some_and(|p| match p {
                Tok::Word(q) => !matches!(
                    q.as_str(),
                    "const" | "volatile" | "restrict" | "struct" | "union" | "enum"
                ),
                _ => punct(Some(p), "*") || punct(Some(p), "}"),
            });
        let tagged = matches!(i.checked_sub(1).and_then(|p| toks.get(p)), Some(Tok::Word(t)) if matches!(t.as_str(), "struct" | "union" | "enum"));
        // `struct S {`, and `enum E : int {` with its base.
        let defined = tagged && (punct(toks.get(i + 1), "{") || punct(toks.get(i + 1), ":"));
        let declared = match toks.get(i + 1) {
            _ if defined => true,
            Some(Tok::Punct(p)) if p == "=" => true,
            // `void *__stdcall NAME(`: the function or function type declared.
            Some(Tok::Punct(p)) if p == "(" => {
                after_type
                    && !matches!(i.checked_sub(1).and_then(|p| toks.get(p)), Some(Tok::Word(w)) if NOT_TYPES.contains(&w.as_str()))
            }
            Some(Tok::Punct(p)) => {
                after_type && matches!(p.as_str(), ";" | "," | ")" | "[" | ":" | "}")
            }
            _ => false,
        };
        let tag = matches!(w.as_str(), "struct" | "union" | "enum");
        if defined && matches!(out.last(), Some(t) if matches!(*t, "struct" | "union" | "enum")) {
            out.pop();
        } else if tag
            || (!declared && !C_WORDS.contains(&w.as_str()) && !CONVENTIONS.contains(&w.as_str()))
        {
            out.push(w.as_str());
        }
    }
    // A tag with no name after it would make the reader take the next word as one.
    let mut words: Vec<&str> = Vec::with_capacity(out.len());
    for (i, w) in out.iter().enumerate() {
        let tag = matches!(*w, "struct" | "union" | "enum");
        if !tag
            || out
                .get(i + 1)
                .is_some_and(|n| !matches!(*n, "struct" | "union" | "enum"))
        {
            words.push(w);
        }
    }
    words.join(" ")
}

/// C words that are never a type name the factory could be missing.
const C_WORDS: &[&str] = &[
    "void", "char", "short", "int", "long", "float", "double", "signed", "unsigned", "bool",
    "_Bool", "const", "volatile", "struct", "union", "enum", "typedef", "extern", "static",
    "register", "auto", "inline", "restrict", "wchar_t",
];

/// Words before a declaration's type, after which a word is the type itself
/// (`typedef HRESULT (*PFN)(...)`), never the name declared.
const NOT_TYPES: &[&str] = &[
    "typedef", "extern", "static", "register", "auto", "inline", "const", "volatile",
];

/// The identifiers `text` uses as a type behind a pointer (`Foo *`, `const Foo *`)
/// that are not C words: the names an opaque record can stand for.
pub(crate) fn pointed_names(text: &str) -> Vec<String> {
    let toks = lex(text);
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let Tok::Word(w) = t else { continue };
        if C_WORDS.contains(&w.as_str()) || w.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let tagged = matches!(i.checked_sub(1).and_then(|p| toks.get(p)), Some(Tok::Word(p)) if matches!(p.as_str(), "struct" | "union" | "enum"));
        let mut j = i + 1;
        while matches!(toks.get(j), Some(Tok::Word(q)) if q == "const" || q == "volatile") {
            j += 1;
        }
        if !tagged && punct(toks.get(j), "*") && !out.contains(w) {
            out.push(w.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests;
