//! `.proto` source text from a decoded [`FileDesc`].
//!
//! The text is what protoc would accept back: map fields are folded from
//! their synthetic `*Entry` types, proto2 groups are printed inline,
//! proto3 `optional` fields drop their synthetic oneof, and type names are
//! printed relative to the file's package.

use std::fmt::Write as _;

use super::descriptor::{
    EnumDesc, FieldDesc, FieldType, FileDesc, Label, MessageDesc, OptionValue, ServiceDesc,
};

const MESSAGE_MAX: i32 = 536_870_911;
const ENUM_MAX: i32 = i32::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Syntax {
    Proto2,
    Proto3,
    Editions,
}

struct Ctx<'f> {
    syntax: Syntax,
    package: Option<&'f str>,
}

impl Ctx<'_> {
    fn type_ref(&self, name: &str) -> String {
        let bare = name.strip_prefix('.').unwrap_or(name);
        if !name.starts_with('.') {
            return bare.to_string();
        }
        match self.package {
            Some(p) if !p.is_empty() => bare
                .strip_prefix(p)
                .and_then(|rest| rest.strip_prefix('.'))
                .map_or_else(|| format!(".{bare}"), str::to_string),
            _ => bare.to_string(),
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\{:03o}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// protoc's default `json_name`: underscores dropped, the letter after each
/// one upper-cased.
pub fn default_json_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper = false;
    for c in name.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.push(c.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn edition_name(edition: i32) -> String {
    match edition {
        998 => "proto2".into(),
        999 => "proto3".into(),
        1000 => "2023".into(),
        1001 => "2024".into(),
        other => other.to_string(),
    }
}

/// The text of `file` as a `.proto` source; `header` lines are written as
/// `//` comments at the top.
pub fn render_file(file: &FileDesc, header: &[String]) -> String {
    let syntax = match file.syntax.as_deref() {
        Some("proto3") => Syntax::Proto3,
        Some("editions") => Syntax::Editions,
        _ => Syntax::Proto2,
    };
    let ctx = Ctx {
        syntax,
        package: file.package.as_deref(),
    };
    let mut out = String::new();
    for line in header {
        let _ = writeln!(out, "// {line}");
    }
    if !header.is_empty() {
        out.push('\n');
    }
    match syntax {
        Syntax::Editions => {
            let edition = file.edition.map_or_else(|| "2023".into(), edition_name);
            let _ = writeln!(out, "edition = {};", quote(&edition));
        }
        Syntax::Proto3 => out.push_str("syntax = \"proto3\";\n"),
        Syntax::Proto2 => out.push_str("syntax = \"proto2\";\n"),
    }
    if let Some(p) = &file.package {
        let _ = writeln!(out, "\npackage {p};");
    }
    if !file.dependencies.is_empty() {
        out.push('\n');
        for (i, dep) in file.dependencies.iter().enumerate() {
            let i = i as i32;
            let kind = if file.public_dependencies.contains(&i) {
                "public "
            } else if file.weak_dependencies.contains(&i) {
                "weak "
            } else {
                ""
            };
            let _ = writeln!(out, "import {kind}{};", quote(dep));
        }
    }
    if !file.options.is_empty() {
        out.push('\n');
        for (name, value) in &file.options {
            let value = match value {
                OptionValue::Str(s) => quote(s),
                OptionValue::Bool(b) => b.to_string(),
                OptionValue::Ident(i) => (*i).to_string(),
            };
            let _ = writeln!(out, "option {name} = {value};");
        }
    }
    for m in &file.messages {
        out.push('\n');
        render_message(&ctx, m, 0, &mut out);
    }
    for e in &file.enums {
        out.push('\n');
        render_enum(e, 0, &mut out);
    }
    render_extends(&ctx, &file.extensions, 0, &mut out);
    for s in &file.services {
        out.push('\n');
        render_service(&ctx, s, &mut out);
    }
    out
}

fn last_component(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// The nested `*Entry` type a map field points at.
fn map_entry<'m>(m: &'m MessageDesc, f: &FieldDesc) -> Option<&'m MessageDesc> {
    if f.label != Label::Repeated || f.ty != FieldType::Message {
        return None;
    }
    let target = last_component(f.type_name.as_deref()?);
    m.nested.iter().find(|n| n.map_entry && n.name == target)
}

fn group_type<'m>(m: &'m MessageDesc, f: &FieldDesc) -> Option<&'m MessageDesc> {
    if f.ty != FieldType::Group {
        return None;
    }
    let target = last_component(f.type_name.as_deref()?);
    m.nested.iter().find(|n| n.name == target)
}

fn type_of(ctx: &Ctx, f: &FieldDesc) -> String {
    match f.ty.keyword() {
        Some(k) => k.to_string(),
        None => f
            .type_name
            .as_deref()
            .map_or_else(|| "bytes".into(), |t| ctx.type_ref(t)),
    }
}

fn label_of(ctx: &Ctx, f: &FieldDesc, in_oneof: bool) -> &'static str {
    if in_oneof {
        return "";
    }
    match (ctx.syntax, f.label) {
        (_, Label::Repeated) => "repeated ",
        (Syntax::Proto2, Label::Required) => "required ",
        (Syntax::Proto2, _) => "optional ",
        (_, _) if f.proto3_optional => "optional ",
        _ => "",
    }
}

fn field_options(f: &FieldDesc) -> String {
    let mut opts = Vec::new();
    if let Some(d) = &f.default_value {
        let value = match f.ty {
            FieldType::String => quote(d),
            FieldType::Bytes => format!("\"{d}\""),
            _ => d.clone(),
        };
        opts.push(format!("default = {value}"));
    }
    if let Some(j) = &f.json_name
        && *j != default_json_name(&f.name)
    {
        opts.push(format!("json_name = {}", quote(j)));
    }
    if let Some(p) = f.packed {
        opts.push(format!("packed = {p}"));
    }
    if f.deprecated {
        opts.push("deprecated = true".into());
    }
    if opts.is_empty() {
        String::new()
    } else {
        format!(" [{}]", opts.join(", "))
    }
}

fn render_field(
    ctx: &Ctx,
    m: &MessageDesc,
    f: &FieldDesc,
    in_oneof: bool,
    depth: usize,
    out: &mut String,
) {
    indent(out, depth);
    if let Some(entry) = map_entry(m, f) {
        let key = entry.fields.iter().find(|e| e.number == 1);
        let value = entry.fields.iter().find(|e| e.number == 2);
        if let (Some(k), Some(v)) = (key, value) {
            let _ = writeln!(
                out,
                "map<{}, {}> {} = {}{};",
                type_of(ctx, k),
                type_of(ctx, v),
                f.name,
                f.number,
                field_options(f)
            );
            return;
        }
    }
    if let Some(group) = group_type(m, f) {
        let _ = writeln!(
            out,
            "{}group {} = {}{} {{",
            label_of(ctx, f, in_oneof),
            group.name,
            f.number,
            field_options(f)
        );
        render_message_body(ctx, group, depth + 1, out);
        indent(out, depth);
        out.push_str("}\n");
        return;
    }
    let _ = writeln!(
        out,
        "{}{} {} = {}{};",
        label_of(ctx, f, in_oneof),
        type_of(ctx, f),
        f.name,
        f.number,
        field_options(f)
    );
}

fn reserved(ranges: &[(i32, i32)], names: &[String], inclusive: bool, max: i32) -> Vec<String> {
    let mut lines = Vec::new();
    if !ranges.is_empty() {
        let parts: Vec<String> = ranges
            .iter()
            .map(|&(start, end)| {
                let last = if inclusive { end } else { end - 1 };
                if last == start {
                    start.to_string()
                } else if last == max {
                    format!("{start} to max")
                } else {
                    format!("{start} to {last}")
                }
            })
            .collect();
        lines.push(format!("reserved {};", parts.join(", ")));
    }
    if !names.is_empty() {
        let parts: Vec<String> = names.iter().map(|n| quote(n)).collect();
        lines.push(format!("reserved {};", parts.join(", ")));
    }
    lines
}

fn render_message(ctx: &Ctx, m: &MessageDesc, depth: usize, out: &mut String) {
    indent(out, depth);
    let _ = writeln!(out, "message {} {{", m.name);
    render_message_body(ctx, m, depth + 1, out);
    indent(out, depth);
    out.push_str("}\n");
}

fn render_message_body(ctx: &Ctx, m: &MessageDesc, depth: usize, out: &mut String) {
    if m.deprecated {
        indent(out, depth);
        out.push_str("option deprecated = true;\n");
    }
    let real_oneof = |i: i32| {
        m.fields
            .iter()
            .any(|f| f.oneof_index == Some(i) && !f.proto3_optional)
    };
    let mut oneofs_done = vec![false; m.oneofs.len()];
    for f in &m.fields {
        match f.oneof_index {
            Some(i) if !f.proto3_optional && real_oneof(i) => {
                let idx = i as usize;
                if oneofs_done.get(idx).copied().unwrap_or(true) {
                    if idx >= m.oneofs.len() {
                        render_field(ctx, m, f, false, depth, out);
                    }
                    continue;
                }
                oneofs_done[idx] = true;
                indent(out, depth);
                let _ = writeln!(out, "oneof {} {{", m.oneofs[idx]);
                for member in m.fields.iter().filter(|g| g.oneof_index == Some(i)) {
                    render_field(ctx, m, member, true, depth + 1, out);
                }
                indent(out, depth);
                out.push_str("}\n");
            }
            _ => render_field(ctx, m, f, false, depth, out),
        }
    }
    for line in reserved(&m.reserved_ranges, &m.reserved_names, false, MESSAGE_MAX) {
        indent(out, depth);
        let _ = writeln!(out, "{line}");
    }
    if !m.extension_ranges.is_empty() {
        let parts: Vec<String> = m
            .extension_ranges
            .iter()
            .map(|&(start, end)| {
                if end - 1 == start {
                    start.to_string()
                } else if end > MESSAGE_MAX {
                    format!("{start} to max")
                } else {
                    format!("{start} to {}", end - 1)
                }
            })
            .collect();
        indent(out, depth);
        let _ = writeln!(out, "extensions {};", parts.join(", "));
    }
    let hidden: Vec<&str> = m
        .fields
        .iter()
        .filter_map(|f| map_entry(m, f).or_else(|| group_type(m, f)))
        .map(|n| n.name.as_str())
        .collect();
    for n in &m.nested {
        if hidden.contains(&n.name.as_str()) {
            continue;
        }
        render_message(ctx, n, depth, out);
    }
    for e in &m.enums {
        render_enum(e, depth, out);
    }
    render_extends(ctx, &m.extensions, depth, out);
}

fn render_enum(e: &EnumDesc, depth: usize, out: &mut String) {
    indent(out, depth);
    let _ = writeln!(out, "enum {} {{", e.name);
    if e.allow_alias {
        indent(out, depth + 1);
        out.push_str("option allow_alias = true;\n");
    }
    if e.deprecated {
        indent(out, depth + 1);
        out.push_str("option deprecated = true;\n");
    }
    for (name, number) in &e.values {
        indent(out, depth + 1);
        let _ = writeln!(out, "{name} = {number};");
    }
    for line in reserved(&e.reserved_ranges, &e.reserved_names, true, ENUM_MAX) {
        indent(out, depth + 1);
        let _ = writeln!(out, "{line}");
    }
    indent(out, depth);
    out.push_str("}\n");
}

fn render_extends(ctx: &Ctx, extensions: &[FieldDesc], depth: usize, out: &mut String) {
    let mut extendees: Vec<&str> = Vec::new();
    for f in extensions {
        let e = f.extendee.as_deref().unwrap_or("");
        if !extendees.contains(&e) {
            extendees.push(e);
        }
    }
    let empty = MessageDesc::default();
    for extendee in extendees {
        out.push('\n');
        indent(out, depth);
        let _ = writeln!(out, "extend {} {{", ctx.type_ref(extendee));
        for f in extensions
            .iter()
            .filter(|f| f.extendee.as_deref().unwrap_or("") == extendee)
        {
            render_field(ctx, &empty, f, false, depth + 1, out);
        }
        indent(out, depth);
        out.push_str("}\n");
    }
}

fn render_service(ctx: &Ctx, s: &ServiceDesc, out: &mut String) {
    let _ = writeln!(out, "service {} {{", s.name);
    if s.deprecated {
        out.push_str("  option deprecated = true;\n");
    }
    for m in &s.methods {
        let stream = |b: bool| if b { "stream " } else { "" };
        let _ = write!(
            out,
            "  rpc {}({}{}) returns ({}{})",
            m.name,
            stream(m.client_streaming),
            ctx.type_ref(&m.input_type),
            stream(m.server_streaming),
            ctx.type_ref(&m.output_type)
        );
        if m.deprecated {
            out.push_str(" {\n    option deprecated = true;\n  }\n");
        } else {
            out.push_str(";\n");
        }
    }
    out.push_str("}\n");
}
