//! `unlace swift` — the Swift types an image declares, from its reflection
//! metadata.
//!
//! ```text
//!   unlace swift <binary> [--json] [--type REGEX] [--codable] [--summary] [--slice ARCH]
//! ```
//!
//! Each struct, class and enum with its stored properties (name, `let`/`var`,
//! type, byte offset when the layout is static), its enum cases in tag order
//! with their payloads, the protocols it conforms to, and the JSON keys of its
//! `CodingKeys`. Read-only and engine-free: the image is parsed, never loaded.

use regex::Regex;
use serde_json::{Value, json};
use unlace_analysis::analyzers::swift::swiftreflect::{self, Catalog, Type};

use crate::args::take_value as take;

pub(crate) struct SwiftArgs {
    binary: String,
    json: bool,
    filter: Option<Regex>,
    codable: bool,
    summary: bool,
    slice: Option<String>,
}

fn usage() {
    eprintln!(
        "usage: unlace swift <binary> [--json] [--type REGEX] [--codable] [--summary] [--slice ARCH]\n\
         \n\
         List the Swift structs, classes and enums the image's reflection metadata declares:\n\
         stored properties (offset when the layout is static), enum cases in tag order with\n\
         their payloads, conformances, and the JSON keys of each type's CodingKeys.\n\
         --type keeps types whose dotted name matches REGEX; --codable keeps types with\n\
         CodingKeys; --summary prints only the counts.  --json emits\n\
         {{binary, counts, types:[{{name, kind, descriptor, ...}}], foreign_conformances}}."
    );
}

/// `unlace swift` entry point.
pub fn run(argv: &[String]) -> i32 {
    let args = match parse_args(argv) {
        Ok(Some(a)) => a,
        Ok(None) => {
            usage();
            return 0;
        }
        Err(e) => {
            eprintln!("error: {e}");
            usage();
            return 2;
        }
    };
    match query(&args) {
        Ok(text) => crate::output::emit_with_status(&text, 0),
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn parse_args(argv: &[String]) -> Result<Option<SwiftArgs>, String> {
    let mut binary = None;
    let mut json = false;
    let mut filter = None;
    let mut codable = false;
    let mut summary = false;
    let mut slice = None;
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        match a {
            "--json" => json = true,
            "--type" => {
                let pattern = take(argv, &mut i, "--type")?;
                filter = Some(Regex::new(&pattern).map_err(|e| format!("--type: {e}"))?);
            }
            "--codable" => codable = true,
            "--summary" => summary = true,
            "--slice" => slice = Some(take(argv, &mut i, "--slice")?),
            "-h" | "--help" => return Ok(None),
            s if s.starts_with('-') && s.len() > 1 => return Err(format!("unknown option {s}")),
            _ if binary.is_none() => binary = Some(a.to_string()),
            _ => return Err(format!("unexpected argument {a:?}")),
        }
        i += 1;
    }
    Ok(Some(SwiftArgs {
        binary: binary.ok_or("swift requires <binary>")?,
        json,
        filter,
        codable,
        summary,
        slice,
    }))
}

fn query(args: &SwiftArgs) -> Result<String, String> {
    let image = crate::image::image_bytes(
        &args.binary,
        unlace_analysis::loader::macho_fat::slice_pref(args.slice.as_deref(), None),
    )?;
    let file = object::File::parse(&*image).map_err(|e| format!("{}: {e}", args.binary))?;
    let mut catalog = swiftreflect::catalog(&file, &image).unwrap_or_default();
    catalog.types.retain(|t| {
        args.filter.as_ref().is_none_or(|re| re.is_match(&t.name))
            && (!args.codable || t.coding_keys.is_some())
    });
    let counts = counts(&catalog);
    if args.json {
        let types: Vec<Value> = if args.summary {
            Vec::new()
        } else {
            catalog.types.iter().map(type_json).collect()
        };
        let foreign: Vec<Value> = catalog
            .foreign_conformances
            .iter()
            .map(|(t, p)| json!({"type": t, "protocol": p}))
            .collect();
        let mut doc = json!({
            "binary": args.binary,
            "counts": counts,
            "types": types,
        });
        if !args.summary {
            doc["foreign_conformances"] = Value::Array(foreign);
        }
        let mut text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
        text.push('\n');
        return Ok(text);
    }
    let mut out = String::new();
    if !args.summary {
        for t in &catalog.types {
            type_text(t, &mut out);
        }
    }
    let c = &counts;
    out.push_str(&format!(
        "{} types ({} structs, {} classes, {} enums), {} stored properties, {} enum cases, \
         {} with CodingKeys ({} keys), {} conformances\n",
        c["types"],
        c["structs"],
        c["classes"],
        c["enums"],
        c["fields"],
        c["cases"],
        c["coding_keys"],
        c["keys"],
        c["conformances"]
    ));
    Ok(out)
}

fn counts(catalog: &Catalog) -> Value {
    let of = |k: &str| catalog.types.iter().filter(|t| t.kind_name() == k).count();
    let keyed: Vec<_> = catalog
        .types
        .iter()
        .filter_map(|t| t.coding_keys.as_ref())
        .collect();
    json!({
        "types": catalog.types.len(),
        "structs": of("struct"),
        "classes": of("class"),
        "enums": of("enum"),
        "fields": catalog.types.iter().map(|t| t.fields.len()).sum::<usize>(),
        "cases": catalog.types.iter().map(|t| t.cases.len()).sum::<usize>(),
        "coding_keys": keyed.len(),
        "keys": keyed.iter().map(|k| k.keys.len()).sum::<usize>(),
        "conformances": catalog.types.iter().map(|t| t.protocols.len()).sum::<usize>(),
    })
}

fn type_json(t: &Type) -> Value {
    let mut v = json!({
        "name": t.name,
        "kind": t.kind_name(),
        "descriptor": format!("0x{:x}", t.descriptor),
        "generic": t.generic,
    });
    if let Some(s) = &t.swift_name {
        v["swift_name"] = json!(s);
    }
    if let Some(s) = &t.superclass {
        v["superclass"] = json!(s);
    }
    if let Some(m) = t.metadata {
        v["metadata"] = json!(format!("0x{m:x}"));
    }
    if !t.fields.is_empty() {
        v["fields"] = t
            .fields
            .iter()
            .map(|f| {
                let mut o = json!({
                    "name": f.name,
                    "type": f.type_name,
                    "var": f.mutable,
                });
                if let Some(off) = f.offset {
                    o["offset"] = json!(off);
                }
                o
            })
            .collect();
    }
    if !t.cases.is_empty() {
        v["cases"] = t
            .cases
            .iter()
            .map(|c| {
                let mut o = json!({"tag": c.tag, "name": c.name});
                if let Some(p) = &c.payload {
                    o["payload"] = json!(p);
                }
                if c.indirect {
                    o["indirect"] = json!(true);
                }
                o
            })
            .collect();
    }
    if !t.protocols.is_empty() {
        v["protocols"] = json!(t.protocols);
    }
    if let Some(k) = &t.coding_keys {
        v["coding_keys"] = json!({
            "enum": k.enum_name,
            "keys": k.keys,
            "raw_values": k.raw_values,
        });
    }
    v
}

fn type_text(t: &Type, out: &mut String) {
    out.push_str(t.kind_name());
    out.push(' ');
    out.push_str(&t.name);
    let mut heads: Vec<&str> = t.superclass.iter().map(String::as_str).collect();
    heads.extend(t.protocols.iter().map(String::as_str));
    if !heads.is_empty() {
        out.push_str(" : ");
        out.push_str(&heads.join(", "));
    }
    out.push_str(&format!("  // descriptor 0x{:x}", t.descriptor));
    if let Some(s) = &t.swift_name {
        out.push_str(&format!(", Swift name {s}"));
    }
    if t.generic {
        out.push_str(", generic");
    }
    out.push('\n');
    for f in &t.fields {
        let ty = f.type_name.as_deref().unwrap_or("?");
        let kw = if f.mutable { "var" } else { "let" };
        match f.offset {
            Some(off) => out.push_str(&format!("    {kw} {}: {ty}  // +0x{off:x}\n", f.name)),
            None => out.push_str(&format!("    {kw} {}: {ty}\n", f.name)),
        }
    }
    for c in &t.cases {
        let ind = if c.indirect { "indirect " } else { "" };
        let payload = match &c.payload {
            Some(p) if p.starts_with('(') => p.clone(),
            Some(p) => format!("({p})"),
            None => String::new(),
        };
        out.push_str(&format!(
            "    {ind}case {}{payload}  // {}\n",
            c.name, c.tag
        ));
    }
    if let Some(k) = &t.coding_keys {
        let note = if k.raw_values {
            " (raw-valued: a case may rename its key)"
        } else {
            ""
        };
        out.push_str(&format!("    coding keys{note}: {}\n", k.keys.join(", ")));
    }
}
