//! `unlace proto` — Protocol Buffers schemas embedded in a binary.
//!
//! ```text
//!   unlace proto <binary> [--json] [-o DIR] [--section NAME] [--no-xrefs]
//!                       [--mode MODE] [--option N V].. [--isa auto|arm|thumb] [--slice ARCH]
//!                       [--target T] [--sleighpath D]
//! ```
//!
//! Scans the image's mapped sections with [`unlace_analysis::protobuf`] for
//! serialized `FileDescriptorProto`s, SwiftProtobuf name maps, Objective-C
//! `GPBMessageFieldDescription` tables and gRPC method paths, and reports each
//! with its address and the functions that reference it. A descriptor is also
//! reported with the data words that point at it (a C++ `descriptor_table_*`)
//! and the functions that reference those. `-o DIR` writes each descriptor as
//! `.proto` source, and what the other three recover as `recovered.proto`.
//! A file that is not an object (a `.pyc`, a Python `_pb2.py`, a raw dump)
//! is scanned whole, without references. Read-only on the image.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use object::{Object, ObjectSection, ObjectSymbol, SectionKind};
use unlace_analysis::protobuf::descriptor::{FileDesc, MessageDesc};
use unlace_analysis::protobuf::gpb::{self, GpbTable};
use unlace_analysis::protobuf::grpc::{self, GrpcMethod};
use unlace_analysis::protobuf::render::render_file;
use unlace_analysis::protobuf::swift::{self, MapKind, NameMap};
use unlace_analysis::protobuf::{self as pb, DescriptorBlob};

use crate::args::take_value as take;
use crate::decompile_all::{Args, DriverDefaults, load_program, mode_options_for_binary};
use crate::function_info::function_json;
use crate::jsonfmt::{Json, dumps_indent2};

pub(crate) struct ProtoArgs {
    binary: String,
    json: bool,
    out_dir: Option<String>,
    section: Option<String>,
    no_xrefs: bool,
    options: Vec<(String, String)>,
    mode: Option<String>,
    slice: Option<String>,
    target: Option<String>,
    sleighpath: Option<String>,
    isa: Option<unlace_console::engine::ArmIsa>,
}

/// Where a finding sits and who references it.
#[derive(Default)]
struct Site {
    addr: u64,
    len: u64,
    section: Option<String>,
    xrefs_count: usize,
    functions: Vec<(u64, String)>,
}

/// A data word that points at a descriptor, and the symbol holding it.
struct Holder {
    slot: u64,
    symbol: Option<String>,
    /// The span code references count against: the holding symbol, or the word.
    span: (u64, u64),
}

struct FileRow {
    site: Site,
    gzip: bool,
    file: FileDesc,
    holders: Vec<Holder>,
    written: Option<String>,
}

struct MapRow {
    site: Site,
    map: NameMap,
    /// The `_protobuf_nameMap` accessor that reaches the referencing code.
    accessor: Option<String>,
}

struct GpbRow {
    site: Site,
    table: GpbTable,
}

struct GrpcRow {
    site: Site,
    method: GrpcMethod,
}

#[derive(Default)]
struct Found {
    scanned: &'static str,
    files: Vec<FileRow>,
    maps: Vec<MapRow>,
    gpb: Vec<GpbRow>,
    grpc: Vec<GrpcRow>,
    recovered: Option<String>,
}

/// `unlace proto` entry point.
pub fn run(argv: &[String]) -> i32 {
    let args = match parse_args(argv) {
        Ok(a) => a,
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

fn section_matches(name: Option<&str>, want: &str) -> bool {
    matches!(name, Some(n) if n == want || n.strip_prefix('.') == Some(want))
}

fn site(vma: u64, offset: usize, len: usize, section: &Option<String>) -> Site {
    Site {
        addr: vma.wrapping_add(offset as u64),
        len: len as u64,
        section: section.clone(),
        ..Site::default()
    }
}

pub(crate) fn query(args: &ProtoArgs) -> Result<String, String> {
    let pref = unlace_analysis::loader::macho_fat::slice_pref(
        args.slice.as_deref(),
        args.target.as_deref(),
    );
    let bytes = match crate::image::image_bytes(&args.binary, pref) {
        Ok(b) => b,
        Err(e) => std::fs::read(&args.binary).map_err(|_| e)?,
    };
    let mut found = match unlace_analysis::loadimage_object::parse_object(&bytes) {
        Ok(raw) => scan_object(args, raw, &bytes)?,
        Err(_) if args.section.is_some() => {
            return Err(format!(
                "{} is not an object file, so it has no sections",
                args.binary
            ));
        }
        Err(_) => scan_raw(&bytes),
    };
    if let Some(dir) = &args.out_dir {
        write_out(Path::new(dir), &args.binary, &mut found)?;
    }
    Ok(if args.json {
        format!("{}\n", dumps_indent2(&result_json(args, &found)))
    } else {
        render_text(args, &found)
    })
}

fn scan_raw(bytes: &[u8]) -> Found {
    let none = None;
    let mut found = Found {
        scanned: "file",
        ..Found::default()
    };
    let mut blobs = pb::scan_descriptors(bytes);
    blobs.extend(pb::scan_gzipped_descriptors(bytes));
    if blobs.is_empty() {
        blobs = pb::scan_python_source(bytes);
    }
    for b in blobs {
        found.files.push(FileRow {
            site: site(0, b.offset, b.len, &none),
            gzip: b.gzip,
            file: b.file,
            holders: Vec::new(),
            written: None,
        });
    }
    if swift::image_uses_bytecode(bytes) {
        for map in swift::scan(bytes) {
            found.maps.push(MapRow {
                site: site(0, map.offset, map.len, &none),
                map,
                accessor: None,
            });
        }
    }
    for method in grpc::scan(bytes) {
        found.grpc.push(GrpcRow {
            site: site(0, method.offset, method.len, &none),
            method,
        });
    }
    found
}

fn scan_object(args: &ProtoArgs, raw: object::File, bytes: &[u8]) -> Result<Found, String> {
    let options =
        mode_options_for_binary(args.mode.as_deref(), &args.binary, args.options.clone())?;
    let _load = crate::loadtime::load_options(&options, args.slice.as_deref(), 1, false).enter();
    let view = unlace_analysis::loader::relocrebase::rebased_view(&raw, bytes);
    let (file, _) = unlace_analysis::loader::relocrebase::select(raw, bytes, &view);
    let (mut regions, from_segments) = unlace_analysis::blobs::mapped_regions(&file);
    if let Some(want) = &args.section {
        let names: Vec<String> = regions.iter().filter_map(|r| r.name.clone()).collect();
        regions.retain(|r| section_matches(r.name.as_deref(), want));
        if regions.is_empty() {
            let have = if names.is_empty() {
                "the image has no named sections".into()
            } else {
                format!("have: {}", names.join(", "))
            };
            return Err(format!("no section named {want:?} ({have})"));
        }
    }
    let code: BTreeSet<u64> = file
        .sections()
        .filter(|s| s.kind() == SectionKind::Text)
        .map(|s| s.address())
        .collect();
    let swift_maps = swift::image_uses_bytecode(bytes);
    let mut found = Found {
        scanned: if from_segments {
            "segments"
        } else {
            "sections"
        },
        ..Found::default()
    };
    for region in &regions {
        let blobs = pb::scan_descriptors(region.data)
            .into_iter()
            .chain(pb::scan_gzipped_descriptors(region.data));
        for DescriptorBlob {
            offset,
            len,
            gzip,
            file,
        } in blobs
        {
            found.files.push(FileRow {
                site: site(region.vma, offset, len, &region.name),
                gzip,
                file,
                holders: Vec::new(),
                written: None,
            });
        }
        if !from_segments && code.contains(&region.vma) {
            continue;
        }
        if swift_maps && (from_segments || is_rodata(region.name.as_deref())) {
            for map in swift::scan(region.data) {
                found.maps.push(MapRow {
                    site: site(region.vma, map.offset, map.len, &region.name),
                    map,
                    accessor: None,
                });
            }
        }
        for method in grpc::scan(region.data) {
            found.grpc.push(GrpcRow {
                site: site(region.vma, method.offset, method.len, &region.name),
                method,
            });
        }
    }
    scan_gpb(args, &file, bytes, &mut found);
    found.files.sort_by_key(|r| r.site.addr);
    found.maps.sort_by_key(|r| r.site.addr);
    found.grpc.sort_by_key(|r| r.site.addr);
    holders(&file, bytes, &mut found);
    if !args.no_xrefs && !is_empty(&found) {
        attribute(args, options, &file, &mut found)?;
    }
    Ok(found)
}

/// The read-only data sections a Swift `StaticString` with NULs lands in.
fn is_rodata(name: Option<&str>) -> bool {
    matches!(name, Some("__const" | ".rodata"))
}

fn is_empty(found: &Found) -> bool {
    found.files.is_empty() && found.maps.is_empty() && found.gpb.is_empty() && found.grpc.is_empty()
}

/// The Objective-C field tables of a 64-bit little-endian Mach-O, in its
/// `__DATA*` constant and data sections.
fn scan_gpb(args: &ProtoArgs, file: &object::File, bytes: &[u8], found: &mut Found) {
    if file.format() != object::BinaryFormat::MachO || !file.is_64() || !file.is_little_endian() {
        return;
    }
    let fixups =
        unlace_analysis::loader::format::macho::chained::resolve_chained_fixups(file, bytes);
    let image = unlace_analysis::objc::sections::MachoImage::with_fixups(file, fixups);
    for sec in file.sections() {
        let segment = sec.segment_name().ok().flatten().unwrap_or("");
        let name = sec.name().unwrap_or("");
        if !segment.starts_with("__DATA") || !matches!(name, "__const" | "__data") {
            continue;
        }
        if args
            .section
            .as_deref()
            .is_some_and(|want| !section_matches(Some(name), want))
        {
            continue;
        }
        for table in gpb::scan(&image, sec.address(), sec.size()) {
            found.gpb.push(GpbRow {
                site: Site {
                    addr: table.addr,
                    len: table.len(),
                    section: Some(name.to_string()),
                    ..Site::default()
                },
                table,
            });
        }
    }
}

/// Every data symbol of the image, by address, with its size.
fn data_symbols(file: &object::File) -> BTreeMap<u64, (u64, String)> {
    let mut out = BTreeMap::new();
    for sym in file.symbols().chain(file.dynamic_symbols()) {
        if sym.kind() != object::SymbolKind::Data || sym.address() == 0 {
            continue;
        }
        if let Ok(name) = sym.name()
            && !name.is_empty()
        {
            out.entry(sym.address())
                .or_insert((sym.size(), name.to_string()));
        }
    }
    out
}

/// The data words that point at each descriptor's first byte.
fn holders(file: &object::File, bytes: &[u8], found: &mut Found) {
    if found.files.is_empty() {
        return;
    }
    let pointers = unlace_analysis::loader::dataptrs::data_pointers(file, bytes);
    let symbols = data_symbols(file);
    let mut by_target: BTreeMap<u64, Vec<(u64, u8)>> = BTreeMap::new();
    for p in &pointers.pointers {
        by_target
            .entry(p.target)
            .or_default()
            .push((p.slot, p.width));
    }
    for row in &mut found.files {
        let Some(slots) = by_target.get(&row.site.addr) else {
            continue;
        };
        for &(slot, width) in slots {
            let owner = symbols
                .range(..=slot)
                .next_back()
                .filter(|(addr, (size, _))| slot < **addr + (*size).max(1));
            let (symbol, span) = match owner {
                Some((addr, (size, name))) => (Some(name.clone()), (*addr, *addr + (*size).max(1))),
                None => (None, (slot, slot + u64::from(width))),
            };
            row.holders.push(Holder { slot, symbol, span });
        }
    }
}

/// Name the functions that reference each finding (and each descriptor's
/// holding symbol).
fn attribute(
    args: &ProtoArgs,
    options: Vec<(String, String)>,
    file: &object::File,
    found: &mut Found,
) -> Result<(), String> {
    let load = Args {
        binary: args.binary.clone(),
        json: args.json,
        names: None,
        addrs: Vec::new(),
        no_vars: true,
        max_fn_seconds: 0,
        options,
        func_decls: Vec::new(),
        assertions: Vec::new(),
        assert_strict: false,
        slice: args.slice.clone(),
        target: args.target.clone(),
        sleighpath: args.sleighpath.clone(),
        isa: args.isa,
        raw_image: false,
        base: None,
        ..Args::serial()
    };
    let prog = load_program(&load, DriverDefaults::Inventory)?;
    let inventory: BTreeMap<u64, String> = prog
        .function_entries_canonical()
        .into_iter()
        .map(|e| (e.addr.get_offset(), e.name))
        .collect();
    let seeds: Vec<u64> = inventory.keys().copied().collect();
    let index =
        unlace_analysis::listing::xrefs::build(file, prog.arch(), prog.arch().translate(), &seeds);
    let resolve = |site: &mut Site, extra: &[(u64, u64)]| {
        let mut owners: BTreeMap<u64, String> = BTreeMap::new();
        let spans = std::iter::once((site.addr, site.addr.saturating_add(site.len.max(1))))
            .chain(extra.iter().copied());
        for (lo, hi) in spans {
            for xref in index.refs_into(lo..hi) {
                site.xrefs_count += 1;
                if let Some(entry) = crate::function_info::owning_function(&prog, &index, xref.from)
                {
                    owners.entry(entry).or_insert_with(|| {
                        crate::function_info::function_name(&prog, &inventory, entry)
                    });
                }
            }
        }
        site.functions = owners.into_iter().collect();
    };
    for row in &mut found.files {
        let spans: Vec<(u64, u64)> = row.holders.iter().map(|h| h.span).collect();
        resolve(&mut row.site, &spans);
    }
    let name_of = |entry: u64| crate::function_info::function_name(&prog, &inventory, entry);
    for row in &mut found.maps {
        resolve(&mut row.site, &[]);
        row.accessor = accessor(&row.site.functions, |entry| {
            index
                .refs_into(entry..entry + 1)
                .filter_map(|x| crate::function_info::owning_function(&prog, &index, x.from))
                .map(|e| (e, name_of(e)))
                .collect()
        });
    }
    for row in &mut found.gpb {
        resolve(&mut row.site, &[]);
    }
    for row in &mut found.grpc {
        resolve(&mut row.site, &[]);
    }
    Ok(())
}

/// Whether `name` is a SwiftProtobuf name-map accessor: the
/// `_ProtoNameProviding` witness (`<Mod.Type:SwiftProtobuf._ProtoNameProviding>…`)
/// or a `_protobuf_nameMap` getter, addressor or initializer.
fn is_accessor(name: &str) -> bool {
    name.contains("._ProtoNameProviding>") || name.contains("_protobuf_nameMap")
}

/// The first name-map accessor among `functions` and up to three levels of
/// what references them: a stripped image keeps the map's one-time
/// initializer anonymous, but the conformance witness or the exported
/// getter reaches it through `swift_once`.
fn accessor(
    functions: &[(u64, String)],
    referrers: impl Fn(u64) -> Vec<(u64, String)>,
) -> Option<String> {
    let mut seen: BTreeSet<u64> = BTreeSet::new();
    let mut level: Vec<(u64, String)> = functions.to_vec();
    for _ in 0..4 {
        if let Some((_, name)) = level.iter().find(|(_, n)| is_accessor(n)) {
            return Some(name.clone());
        }
        let mut next = Vec::new();
        for (entry, _) in level {
            if seen.insert(entry) {
                next.extend(referrers(entry));
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    None
}

/// The Swift type an accessor name belongs to.
fn accessor_owner(name: &str) -> Option<String> {
    if let Some(at) = name.find("._ProtoNameProviding>") {
        let head = &name[..at];
        let open = head.rfind('<')?;
        let (ty, _module) = head[open + 1..].rsplit_once(':')?;
        return Some(ty.to_string());
    }
    let demangled = unlace_analysis::demangle::demangle_raw(name);
    let text = demangled.as_deref().unwrap_or(name);
    let at = text.find("._protobuf_nameMap")?;
    let owner = &text[..at];
    Some(owner.rsplit(' ').next().unwrap_or(owner).to_string())
}

/// The type a SwiftProtobuf name map belongs to.
fn swift_owner(row: &MapRow) -> Option<String> {
    row.accessor.as_deref().and_then(accessor_owner)
}

/// The message an Objective-C field table belongs to, from its `+descriptor`.
fn gpb_owner(functions: &[(u64, String)]) -> Option<String> {
    functions.iter().find_map(|(_, n)| {
        n.strip_prefix("+[")
            .and_then(|r| r.strip_suffix(" descriptor]"))
            .map(str::to_string)
    })
}

fn flat_messages<'m>(
    prefix: &str,
    messages: &'m [MessageDesc],
    out: &mut Vec<(String, &'m MessageDesc)>,
) {
    for m in messages {
        let full = if prefix.is_empty() {
            m.name.clone()
        } else {
            format!("{prefix}.{}", m.name)
        };
        out.push((full.clone(), m));
        flat_messages(&full, &m.nested, out);
    }
}

fn package_prefix(file: &FileDesc) -> String {
    file.package.clone().unwrap_or_default()
}

fn header(binary: &str, addr: u64, functions: &[(u64, String)]) -> Vec<String> {
    let mut lines = vec![format!(
        "Recovered by unlace from {} at 0x{addr:x}.",
        Path::new(binary)
            .file_name()
            .map_or_else(|| binary.to_string(), |n| n.to_string_lossy().into_owned())
    )];
    if !functions.is_empty() {
        let names: Vec<&str> = functions.iter().map(|(_, n)| n.as_str()).collect();
        lines.push(format!("Referenced by {}.", names.join(", ")));
    }
    lines
}

/// Write each descriptor as `.proto` source under `dir` at its own path, and
/// the name maps, field tables and gRPC paths as `recovered.proto`. A name
/// found twice with different contents gets its address appended.
fn write_out(dir: &Path, binary: &str, found: &mut Found) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let mut written: BTreeMap<String, String> = BTreeMap::new();
    for row in &mut found.files {
        let text = render_file(
            &row.file,
            &header(binary, row.site.addr, &row.site.functions),
        );
        let body = render_file(&row.file, &[]);
        let mut rel = row.file.name.clone();
        if let Some(prev) = written.get(&rel)
            && *prev != body
        {
            rel = format!("{rel}.0x{:x}", row.site.addr);
        }
        written.insert(rel.clone(), body);
        let path = dir.join(&rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
        std::fs::write(&path, text)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
        row.written = Some(path.to_string_lossy().into_owned());
    }
    if found.maps.is_empty() && found.gpb.is_empty() && found.grpc.is_empty() {
        return Ok(());
    }
    let path = dir.join("recovered.proto");
    std::fs::write(&path, render_recovered(binary, found))
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    found.recovered = Some(path.to_string_lossy().into_owned());
    Ok(())
}

/// Name maps arranged by their Swift type path, so a nested message prints
/// inside its parent.
#[derive(Default)]
struct TypeTree<'r> {
    map: Option<&'r MapRow>,
    children: BTreeMap<String, TypeTree<'r>>,
}

impl<'r> TypeTree<'r> {
    fn insert(&mut self, path: &[String], row: &'r MapRow) {
        match path.split_first() {
            None => self.map = Some(row),
            Some((head, rest)) => self
                .children
                .entry(head.clone())
                .or_default()
                .insert(rest, row),
        }
    }
}

fn render_node(name: &str, node: &TypeTree, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    let ident: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    out.push('\n');
    let Some(row) = node.map else {
        let _ = writeln!(
            out,
            "{pad}// no name map found for {name}\n{pad}message {ident} {{"
        );
        for (child, sub) in &node.children {
            render_node(child, sub, depth + 1, out);
        }
        let _ = writeln!(out, "{pad}}}");
        return;
    };
    let _ = writeln!(
        out,
        "{pad}// SwiftProtobuf name map at 0x{:x}",
        row.site.addr
    );
    let inner = format!("{pad}  ");
    match row.map.kind {
        MapKind::Enum => {
            let _ = writeln!(out, "{pad}enum {ident} {{");
            for e in &row.map.entries {
                let _ = writeln!(out, "{inner}{} = {};", e.name, e.number);
                for a in &e.aliases {
                    let _ = writeln!(out, "{inner}{a} = {};", e.number);
                }
            }
        }
        MapKind::Message => {
            let _ = writeln!(out, "{pad}message {ident} {{");
            for e in &row.map.entries {
                let kind = if e.group { "group" } else { "unknown" };
                let json = e
                    .json_name
                    .as_ref()
                    .map(|j| format!(" [json_name = \"{j}\"]"))
                    .unwrap_or_default();
                let _ = writeln!(out, "{inner}{kind} {} = {}{json};", e.name, e.number);
            }
        }
    }
    for &(lo, hi) in &row.map.reserved_ranges {
        let range = match hi - 1 {
            last if last == lo => lo.to_string(),
            536_870_911 => format!("{lo} to max"),
            last => format!("{lo} to {last}"),
        };
        let _ = writeln!(out, "{inner}reserved {range};");
    }
    for n in &row.map.reserved_names {
        let _ = writeln!(out, "{inner}reserved \"{n}\";");
    }
    for (child, sub) in &node.children {
        render_node(child, sub, depth + 1, out);
    }
    let _ = writeln!(out, "{pad}}}");
}

/// The schema fragments recovered without a descriptor. Name maps carry no
/// field types, so their fields are typed `unknown`; the file is a reading
/// aid, not protoc input.
fn render_recovered(binary: &str, found: &Found) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// Recovered by unlace from {binary} without a descriptor:\n\
         // SwiftProtobuf name maps (numbers and names, no types), Objective-C\n\
         // field tables (ivar names, numbers and types) and gRPC method paths."
    );
    let mut tree = TypeTree::default();
    for (i, row) in found.maps.iter().enumerate() {
        let path: Vec<String> = match swift_owner(row) {
            Some(owner) => {
                let mut parts: Vec<String> = owner.split('.').map(str::to_string).collect();
                if parts.len() > 1 {
                    parts.remove(0);
                }
                parts
            }
            None => vec![format!("NameMap{i}")],
        };
        tree.insert(&path, row);
    }
    for (name, node) in &tree.children {
        render_node(name, node, 0, &mut out);
    }
    for (i, row) in found.gpb.iter().enumerate() {
        let name = gpb_owner(&row.site.functions).unwrap_or_else(|| format!("GPBMessage{i}"));
        let _ = writeln!(
            out,
            "\n// Objective-C field table at 0x{:x}\nmessage {name} {{",
            row.site.addr
        );
        for f in &row.table.fields {
            let ty = f
                .class_name
                .clone()
                .unwrap_or_else(|| f.type_name().to_string());
            let decl = match f.map_key {
                Some(k) => format!("map<{k}, {ty}>"),
                None if f.repeated => format!("repeated {ty}"),
                None if f.required => format!("required {ty}"),
                None => ty,
            };
            let _ = writeln!(out, "  {decl} {} = {};", f.name, f.number);
        }
        out.push_str("}\n");
    }
    let mut services: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for row in &found.grpc {
        services
            .entry(row.method.full_service())
            .or_default()
            .push(row.method.method.as_str());
    }
    for (service, methods) in services {
        let _ = writeln!(
            out,
            "\n// gRPC service {service} (message types not recorded)"
        );
        let short = service.rsplit('.').next().unwrap_or(&service);
        let _ = writeln!(out, "service {short} {{");
        let mut seen = BTreeSet::new();
        for m in methods {
            if seen.insert(m) {
                let _ = writeln!(out, "  rpc {m}(unknown) returns (unknown);");
            }
        }
        out.push_str("}\n");
    }
    out
}

fn optional_str(value: Option<&str>) -> Json {
    value.map_or(Json::Null, |s| Json::Str(s.to_string()))
}

fn num(n: impl ToString) -> Json {
    Json::Number(n.to_string())
}

fn site_fields(site: &Site) -> Vec<(String, Json)> {
    vec![
        ("address".into(), num(site.addr)),
        (
            "address_hex".into(),
            Json::Str(format!("0x{:x}", site.addr)),
        ),
        ("length".into(), num(site.len)),
        ("section".into(), optional_str(site.section.as_deref())),
        ("xrefs_count".into(), num(site.xrefs_count)),
        (
            "functions".into(),
            Json::Array(
                site.functions
                    .iter()
                    .map(|(a, n)| function_json(n, *a))
                    .collect(),
            ),
        ),
    ]
}

fn strs<'a>(items: impl IntoIterator<Item = &'a str>) -> Json {
    Json::Array(
        items
            .into_iter()
            .map(|s| Json::Str(s.to_string()))
            .collect(),
    )
}

fn file_json(row: &FileRow) -> Json {
    let f = &row.file;
    let mut messages = Vec::new();
    flat_messages(&package_prefix(f), &f.messages, &mut messages);
    let messages = Json::Array(
        messages
            .iter()
            .map(|(full, m)| {
                Json::Object(vec![
                    ("name".into(), Json::Str(full.clone())),
                    (
                        "fields".into(),
                        Json::Array(
                            m.fields
                                .iter()
                                .map(|fd| {
                                    Json::Object(vec![
                                        ("name".into(), Json::Str(fd.name.clone())),
                                        ("number".into(), num(fd.number)),
                                        ("label".into(), Json::Str(fd.label.as_str().into())),
                                        ("type".into(), Json::Str(fd.ty.as_str().into())),
                                        ("type_name".into(), optional_str(fd.type_name.as_deref())),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ])
            })
            .collect(),
    );
    let mut enums: Vec<(String, &unlace_analysis::protobuf::descriptor::EnumDesc)> = Vec::new();
    let prefix = package_prefix(f);
    let join = |p: &str, n: &str| {
        if p.is_empty() {
            n.to_string()
        } else {
            format!("{p}.{n}")
        }
    };
    for e in &f.enums {
        enums.push((join(&prefix, &e.name), e));
    }
    let mut all = Vec::new();
    flat_messages(&prefix, &f.messages, &mut all);
    for (full, m) in &all {
        for e in &m.enums {
            enums.push((join(full, &e.name), e));
        }
    }
    let enums = Json::Array(
        enums
            .iter()
            .map(|(full, e)| {
                Json::Object(vec![
                    ("name".into(), Json::Str(full.clone())),
                    (
                        "values".into(),
                        Json::Array(
                            e.values
                                .iter()
                                .map(|(n, v)| {
                                    Json::Object(vec![
                                        ("name".into(), Json::Str(n.clone())),
                                        ("number".into(), num(v)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ])
            })
            .collect(),
    );
    let services = Json::Array(
        f.services
            .iter()
            .map(|s| {
                Json::Object(vec![
                    ("name".into(), Json::Str(join(&prefix, &s.name))),
                    (
                        "methods".into(),
                        Json::Array(
                            s.methods
                                .iter()
                                .map(|m| {
                                    Json::Object(vec![
                                        ("name".into(), Json::Str(m.name.clone())),
                                        ("input_type".into(), Json::Str(m.input_type.clone())),
                                        ("output_type".into(), Json::Str(m.output_type.clone())),
                                        ("client_streaming".into(), Json::Bool(m.client_streaming)),
                                        ("server_streaming".into(), Json::Bool(m.server_streaming)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ])
            })
            .collect(),
    );
    let mut fields = vec![
        ("name".into(), Json::Str(f.name.clone())),
        ("package".into(), optional_str(f.package.as_deref())),
        (
            "syntax".into(),
            Json::Str(f.syntax.clone().unwrap_or_else(|| "proto2".into())),
        ),
        (
            "dependencies".into(),
            strs(f.dependencies.iter().map(String::as_str)),
        ),
    ];
    fields.extend(site_fields(&row.site));
    fields.push((
        "data_refs".into(),
        Json::Array(
            row.holders
                .iter()
                .map(|h| {
                    Json::Object(vec![
                        ("slot".into(), num(h.slot)),
                        ("slot_hex".into(), Json::Str(format!("0x{:x}", h.slot))),
                        ("symbol".into(), optional_str(h.symbol.as_deref())),
                    ])
                })
                .collect(),
        ),
    ));
    fields.push(("output".into(), optional_str(row.written.as_deref())));
    fields.push(("messages".into(), messages));
    fields.push(("enums".into(), enums));
    fields.push(("services".into(), services));
    Json::Object(fields)
}

fn map_json(row: &MapRow) -> Json {
    let mut fields = site_fields(&row.site);
    fields.push(("kind".into(), Json::Str(row.map.kind.as_str().into())));
    fields.push(("owner".into(), optional_str(swift_owner(row).as_deref())));
    fields.push((
        "entries".into(),
        Json::Array(
            row.map
                .entries
                .iter()
                .map(|e| {
                    let mut o = vec![
                        ("number".into(), num(e.number)),
                        ("name".into(), Json::Str(e.name.clone())),
                        ("json_name".into(), optional_str(e.json_name.as_deref())),
                    ];
                    if !e.aliases.is_empty() {
                        o.push(("aliases".into(), strs(e.aliases.iter().map(String::as_str))));
                    }
                    if e.group {
                        o.push(("group".into(), Json::Bool(true)));
                    }
                    Json::Object(o)
                })
                .collect(),
        ),
    ));
    fields.push((
        "reserved_names".into(),
        strs(row.map.reserved_names.iter().map(String::as_str)),
    ));
    fields.push((
        "reserved_ranges".into(),
        Json::Array(
            row.map
                .reserved_ranges
                .iter()
                .map(|(lo, hi)| Json::Array(vec![num(lo), num(hi)]))
                .collect(),
        ),
    ));
    Json::Object(fields)
}

fn gpb_json(row: &GpbRow) -> Json {
    let mut fields = site_fields(&row.site);
    fields.push((
        "owner".into(),
        optional_str(gpb_owner(&row.site.functions).as_deref()),
    ));
    fields.push(("stride".into(), num(row.table.stride)));
    fields.push((
        "fields".into(),
        Json::Array(
            row.table
                .fields
                .iter()
                .map(|f| {
                    let label = if f.repeated {
                        "repeated"
                    } else if f.required {
                        "required"
                    } else {
                        "optional"
                    };
                    Json::Object(vec![
                        ("name".into(), Json::Str(f.name.clone())),
                        ("number".into(), num(f.number)),
                        ("type".into(), Json::Str(f.type_name().into())),
                        ("label".into(), Json::Str(label.into())),
                        ("map_key".into(), optional_str(f.map_key)),
                        ("class".into(), optional_str(f.class_name.as_deref())),
                    ])
                })
                .collect(),
        ),
    ));
    Json::Object(fields)
}

fn grpc_json(row: &GrpcRow) -> Json {
    let mut fields = site_fields(&row.site);
    fields.push(("path".into(), Json::Str(row.method.path())));
    fields.push((
        "package".into(),
        optional_str(row.method.package.as_deref()),
    ));
    fields.push(("service".into(), Json::Str(row.method.service.clone())));
    fields.push(("method".into(), Json::Str(row.method.method.clone())));
    Json::Object(fields)
}

fn result_json(args: &ProtoArgs, found: &Found) -> Json {
    Json::Object(vec![
        ("binary".into(), Json::Str(args.binary.clone())),
        ("section".into(), optional_str(args.section.as_deref())),
        ("scanned".into(), Json::Str(found.scanned.into())),
        (
            "xrefs".into(),
            Json::Bool(!args.no_xrefs && found.scanned != "file"),
        ),
        (
            "counts".into(),
            Json::Object(vec![
                ("files".into(), num(found.files.len())),
                ("name_maps".into(), num(found.maps.len())),
                ("objc_tables".into(), num(found.gpb.len())),
                ("grpc_methods".into(), num(found.grpc.len())),
            ]),
        ),
        ("recovered".into(), optional_str(found.recovered.as_deref())),
        (
            "files".into(),
            Json::Array(found.files.iter().map(file_json).collect()),
        ),
        (
            "name_maps".into(),
            Json::Array(found.maps.iter().map(map_json).collect()),
        ),
        (
            "objc_tables".into(),
            Json::Array(found.gpb.iter().map(gpb_json).collect()),
        ),
        (
            "grpc_methods".into(),
            Json::Array(found.grpc.iter().map(grpc_json).collect()),
        ),
    ])
}

fn function_list(site: &Site) -> String {
    if site.functions.is_empty() {
        "-".to_string()
    } else {
        site.functions
            .iter()
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// One tab-separated row per finding, its kind first: `file`, `namemap`,
/// `objc` or `grpc`.
fn render_text(args: &ProtoArgs, found: &Found) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# {} descriptor files, {} Swift name maps, {} Objective-C field tables, {} gRPC methods in {} (scanned by {})",
        found.files.len(),
        found.maps.len(),
        found.gpb.len(),
        found.grpc.len(),
        args.binary,
        found.scanned
    );
    for row in &found.files {
        let f = &row.file;
        let mut all = Vec::new();
        flat_messages("", &f.messages, &mut all);
        let _ = write!(
            out,
            "{}\t0x{:x}\t{}\t{}\t{}\t{}\t{}\tmessages={} enums={} services={}\t{}",
            if row.gzip { "file-gzip" } else { "file" },
            row.site.addr,
            row.site.len,
            row.site.section.as_deref().unwrap_or("-"),
            f.name,
            f.package.as_deref().unwrap_or("-"),
            f.syntax.as_deref().unwrap_or("proto2"),
            all.len(),
            f.enums.len() + all.iter().map(|(_, m)| m.enums.len()).sum::<usize>(),
            f.services.len(),
            function_list(&row.site)
        );
        if let Some(path) = &row.written {
            let _ = write!(out, "\t{path}");
        }
        out.push('\n');
    }
    for row in &found.maps {
        let names: Vec<String> = row
            .map
            .entries
            .iter()
            .map(|e| format!("{}={}", e.number, e.name))
            .collect();
        let _ = writeln!(
            out,
            "namemap\t0x{:x}\t{}\t{}\t{}\t{}\t{}\t{}",
            row.site.addr,
            row.site.len,
            row.site.section.as_deref().unwrap_or("-"),
            row.map.kind.as_str(),
            swift_owner(row).unwrap_or_else(|| "-".into()),
            names.join(","),
            function_list(&row.site)
        );
    }
    for row in &found.gpb {
        let names: Vec<String> = row
            .table
            .fields
            .iter()
            .map(|f| format!("{}={}:{}", f.number, f.name, f.type_name()))
            .collect();
        let _ = writeln!(
            out,
            "objc\t0x{:x}\t{}\t{}\t{}\t{}\t{}",
            row.site.addr,
            row.site.len,
            row.site.section.as_deref().unwrap_or("-"),
            gpb_owner(&row.site.functions).unwrap_or_else(|| "-".into()),
            names.join(","),
            function_list(&row.site)
        );
    }
    for row in &found.grpc {
        let _ = writeln!(
            out,
            "grpc\t0x{:x}\t{}\t{}\t{}\t{}",
            row.site.addr,
            row.site.len,
            row.site.section.as_deref().unwrap_or("-"),
            row.method.path(),
            function_list(&row.site)
        );
    }
    if let Some(path) = &found.recovered {
        let _ = writeln!(out, "# recovered fragments written to {path}");
    }
    out
}

pub(crate) fn parse_args(argv: &[String]) -> Result<ProtoArgs, String> {
    let mut binary: Option<String> = None;
    let mut json = false;
    let mut out_dir = None;
    let mut section = None;
    let mut no_xrefs = false;
    let mut options = Vec::new();
    let mut mode = None;
    let mut slice = None;
    let mut target = None;
    let mut sleighpath = None;
    let mut isa = None;
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        match a {
            "--json" => json = true,
            "-o" | "--out" => out_dir = Some(take(argv, &mut i, a)?),
            "--section" => section = Some(take(argv, &mut i, "--section")?),
            "--no-xrefs" => no_xrefs = true,
            "--option" => options.push(crate::args::take_option(argv, &mut i)?),
            "--mode" => mode = Some(take(argv, &mut i, "--mode")?),
            "--isa" => isa = unlace_console::engine::ArmIsa::parse(&take(argv, &mut i, "--isa")?)?,
            "--slice" => slice = Some(take(argv, &mut i, "--slice")?),
            "--target" => target = Some(take(argv, &mut i, "--target")?),
            "--sleighpath" => sleighpath = Some(take(argv, &mut i, "--sleighpath")?),
            "-h" | "--help" => {
                usage();
                std::process::exit(0);
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            _ if binary.is_none() => binary = Some(a.to_string()),
            _ => return Err(format!("unexpected argument {a:?}")),
        }
        i += 1;
    }
    let binary = binary.ok_or("proto requires <binary>")?;
    if no_xrefs && isa.is_some() {
        return Err("--isa has no effect with --no-xrefs (no code is decoded)".into());
    }
    Ok(ProtoArgs {
        binary,
        json,
        out_dir,
        section,
        no_xrefs,
        options,
        mode,
        slice,
        target,
        sleighpath,
        isa,
    })
}

fn usage() {
    eprintln!(
        "usage: unlace proto <binary> [--json] [-o DIR] [--section NAME] [--no-xrefs] \\\n\
         \x20                  [--mode auto|reliable|aggressive|fast] [--option N V].. \\\n\
         \x20                  [--isa auto|arm|thumb] [--slice ARCH] [--target T] [--sleighpath D]\n\
         \n\
         Recovers the Protocol Buffers schemas stored in the image, each with its\n\
         address and the functions that reference it:\n\
         \x20 file     a serialized FileDescriptorProto (C++, Go, Python, any runtime that\n\
         \x20          embeds one), decoded in full: messages, fields, enums, services\n\
         \x20 namemap  a SwiftProtobuf _NameMap(bytecode:) program: field or enum-case\n\
         \x20          numbers and names, no types\n\
         \x20 objc     an Objective-C GPBMessageFieldDescription table: ivar names,\n\
         \x20          numbers, types and labels\n\
         \x20 grpc     a /package.Service/Method path\n\
         \n\
         -o DIR writes each descriptor as .proto source at its own path under DIR, and\n\
         the other kinds as DIR/recovered.proto. A file that is not an object (a .pyc,\n\
         a _pb2.py, a raw dump) is scanned whole, without references.\n\
         --section scans one section; --no-xrefs skips the reference walk.\n\
         \n\
         --json emits {{binary,section,scanned,xrefs,counts,recovered,files:[{{name,package,\n\
         syntax,dependencies,address,address_hex,length,section,xrefs_count,functions,\n\
         data_refs,output,messages,enums,services}}],name_maps:[..],objc_tables:[..],\n\
         grpc_methods:[..]}}; without it, one tab-separated row each."
    );
}
