//! A decoder for `google/protobuf/descriptor.proto`'s `FileDescriptorProto`,
//! written by hand so no protoc or generated code is needed.
//!
//! The decoder is strict where a stray byte run could pass: every field it
//! knows must have its declared wire type, every name must be an identifier,
//! every string valid UTF-8. Unknown fields inside a nested message are
//! skipped (a newer protoc adds some); [`decode_file_prefix`] treats an unknown
//! top-level field as the end of the blob.

use super::wire::{Reader, Value};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileDesc {
    pub name: String,
    pub package: Option<String>,
    pub dependencies: Vec<String>,
    pub public_dependencies: Vec<i32>,
    pub weak_dependencies: Vec<i32>,
    pub messages: Vec<MessageDesc>,
    pub enums: Vec<EnumDesc>,
    pub services: Vec<ServiceDesc>,
    pub extensions: Vec<FieldDesc>,
    pub options: Vec<(String, OptionValue)>,
    pub syntax: Option<String>,
    pub edition: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageDesc {
    pub name: String,
    pub fields: Vec<FieldDesc>,
    pub extensions: Vec<FieldDesc>,
    pub nested: Vec<MessageDesc>,
    pub enums: Vec<EnumDesc>,
    pub extension_ranges: Vec<(i32, i32)>,
    pub oneofs: Vec<String>,
    pub map_entry: bool,
    pub deprecated: bool,
    pub reserved_ranges: Vec<(i32, i32)>,
    pub reserved_names: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldDesc {
    pub name: String,
    pub number: i32,
    pub label: Label,
    pub ty: FieldType,
    pub type_name: Option<String>,
    pub extendee: Option<String>,
    pub default_value: Option<String>,
    pub oneof_index: Option<i32>,
    pub json_name: Option<String>,
    pub packed: Option<bool>,
    pub deprecated: bool,
    pub proto3_optional: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct EnumDesc {
    pub name: String,
    pub values: Vec<(String, i32)>,
    pub allow_alias: bool,
    pub deprecated: bool,
    pub reserved_ranges: Vec<(i32, i32)>,
    pub reserved_names: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServiceDesc {
    pub name: String,
    pub methods: Vec<MethodDesc>,
    pub deprecated: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MethodDesc {
    pub name: String,
    pub input_type: String,
    pub output_type: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
    pub deprecated: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Label {
    #[default]
    Optional,
    Required,
    Repeated,
}

impl Label {
    pub fn as_str(self) -> &'static str {
        match self {
            Label::Optional => "optional",
            Label::Required => "required",
            Label::Repeated => "repeated",
        }
    }
}

/// `FieldDescriptorProto.Type`, 1..=18; `Unknown` when absent (a field whose
/// type is only named by `type_name`, resolved later by protoc).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FieldType {
    #[default]
    Unknown,
    Double,
    Float,
    Int64,
    Uint64,
    Int32,
    Fixed64,
    Fixed32,
    Bool,
    String,
    Group,
    Message,
    Bytes,
    Uint32,
    Enum,
    Sfixed32,
    Sfixed64,
    Sint32,
    Sint64,
}

impl FieldType {
    fn from_number(n: u64) -> Option<FieldType> {
        use FieldType::*;
        Some(match n {
            1 => Double,
            2 => Float,
            3 => Int64,
            4 => Uint64,
            5 => Int32,
            6 => Fixed64,
            7 => Fixed32,
            8 => Bool,
            9 => String,
            10 => Group,
            11 => Message,
            12 => Bytes,
            13 => Uint32,
            14 => Enum,
            15 => Sfixed32,
            16 => Sfixed64,
            17 => Sint32,
            18 => Sint64,
            _ => return None,
        })
    }

    /// The `.proto` keyword of a scalar type; `None` for message, enum and
    /// group, which are spelled by their type name.
    pub fn keyword(self) -> Option<&'static str> {
        use FieldType::*;
        Some(match self {
            Double => "double",
            Float => "float",
            Int64 => "int64",
            Uint64 => "uint64",
            Int32 => "int32",
            Fixed64 => "fixed64",
            Fixed32 => "fixed32",
            Bool => "bool",
            String => "string",
            Bytes => "bytes",
            Uint32 => "uint32",
            Sfixed32 => "sfixed32",
            Sfixed64 => "sfixed64",
            Sint32 => "sint32",
            Sint64 => "sint64",
            Group | Message | Enum | Unknown => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FieldType::Group => "group",
            FieldType::Message => "message",
            FieldType::Enum => "enum",
            FieldType::Unknown => "unknown",
            other => other.keyword().unwrap_or("unknown"),
        }
    }
}

/// A file option's value, kept only for the scalar options worth printing.
#[derive(Debug, Clone, PartialEq)]
pub enum OptionValue {
    Str(String),
    Bool(bool),
    Ident(&'static str),
}

pub fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A type reference: `.pkg.Msg`, `pkg.Msg` or `Msg`.
fn is_type_name(s: &str) -> bool {
    let body = s.strip_prefix('.').unwrap_or(s);
    !body.is_empty() && body.split('.').all(is_identifier)
}

fn is_package(s: &str) -> bool {
    s.split('.').all(is_identifier)
}

/// A `.proto` path: printable, relative, no empty or `..` component.
pub fn is_proto_path(s: &str) -> bool {
    s.len() > ".proto".len()
        && s.ends_with(".proto")
        && !s.starts_with('/')
        && s.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && s.split('/').all(|c| !c.is_empty() && c != "..")
}

fn utf8(value: Value<'_>) -> Option<String> {
    match value {
        Value::Bytes(b) => std::str::from_utf8(b).ok().map(str::to_string),
        _ => None,
    }
}

fn ident(value: Value<'_>) -> Option<String> {
    utf8(value).filter(|s| is_identifier(s))
}

fn type_name(value: Value<'_>) -> Option<String> {
    utf8(value).filter(|s| is_type_name(s))
}

fn varint(value: Value<'_>) -> Option<u64> {
    match value {
        Value::Varint(v) => Some(v),
        _ => None,
    }
}

fn int32(value: Value<'_>) -> Option<i32> {
    let v = varint(value)? as i64;
    i32::try_from(v).ok()
}

fn boolean(value: Value<'_>) -> Option<bool> {
    match varint(value)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn bytes(value: Value<'_>) -> Option<&[u8]> {
    match value {
        Value::Bytes(b) => Some(b),
        _ => None,
    }
}

/// Walk every field of `data`, handing each to `f`; `None` when the encoding
/// is malformed or `f` rejects a field.
fn each<'d>(data: &'d [u8], mut f: impl FnMut(u32, Value<'d>) -> Option<()>) -> Option<()> {
    let mut r = Reader::new(data);
    while !r.at_end() {
        let (n, v) = r.field()?;
        f(n, v)?;
    }
    Some(())
}

/// A repeated `int32`, packed or not.
fn push_int32s(out: &mut Vec<i32>, value: Value<'_>) -> Option<()> {
    match value {
        Value::Varint(_) => out.push(int32(value)?),
        Value::Bytes(b) => {
            let mut r = Reader::new(b);
            while !r.at_end() {
                out.push(int32(Value::Varint(r.varint()?))?);
            }
        }
        _ => return None,
    }
    Some(())
}

fn range(data: &[u8]) -> Option<(i32, i32)> {
    let (mut start, mut end) = (0, 0);
    each(data, |n, v| {
        match n {
            1 => start = int32(v)?,
            2 => end = int32(v)?,
            _ => {}
        }
        Some(())
    })?;
    Some((start, end))
}

pub fn decode_message(data: &[u8]) -> Option<MessageDesc> {
    let mut m = MessageDesc::default();
    let mut named = false;
    each(data, |n, v| {
        match n {
            1 => {
                m.name = ident(v)?;
                named = true;
            }
            2 => m.fields.push(decode_field(bytes(v)?)?),
            6 => m.extensions.push(decode_field(bytes(v)?)?),
            3 => m.nested.push(decode_message(bytes(v)?)?),
            4 => m.enums.push(decode_enum(bytes(v)?)?),
            5 => m.extension_ranges.push(range(bytes(v)?)?),
            8 => {
                let mut name = None;
                each(bytes(v)?, |n, v| {
                    if n == 1 {
                        name = Some(ident(v)?);
                    }
                    Some(())
                })?;
                m.oneofs.push(name?);
            }
            7 => each(bytes(v)?, |n, v| {
                match n {
                    3 => m.deprecated = boolean(v)?,
                    7 => m.map_entry = boolean(v)?,
                    _ => {}
                }
                Some(())
            })?,
            9 => m.reserved_ranges.push(range(bytes(v)?)?),
            10 => m.reserved_names.push(ident(v)?),
            _ => {}
        }
        Some(())
    })?;
    named.then_some(m)
}

pub fn decode_field(data: &[u8]) -> Option<FieldDesc> {
    let mut f = FieldDesc::default();
    let (mut named, mut numbered) = (false, false);
    each(data, |n, v| {
        match n {
            1 => {
                f.name = ident(v)?;
                named = true;
            }
            3 => {
                f.number = int32(v).filter(|&n| n > 0)?;
                numbered = true;
            }
            4 => {
                f.label = match varint(v)? {
                    1 => Label::Optional,
                    2 => Label::Required,
                    3 => Label::Repeated,
                    _ => return None,
                }
            }
            5 => f.ty = FieldType::from_number(varint(v)?)?,
            6 => f.type_name = Some(type_name(v)?),
            2 => f.extendee = Some(type_name(v)?),
            7 => f.default_value = Some(utf8(v)?),
            9 => f.oneof_index = Some(int32(v).filter(|&i| i >= 0)?),
            10 => f.json_name = Some(utf8(v)?),
            8 => each(bytes(v)?, |n, v| {
                match n {
                    2 => f.packed = Some(boolean(v)?),
                    3 => f.deprecated = boolean(v)?,
                    _ => {}
                }
                Some(())
            })?,
            17 => f.proto3_optional = boolean(v)?,
            _ => {}
        }
        Some(())
    })?;
    (named && numbered).then_some(f)
}

pub fn decode_enum(data: &[u8]) -> Option<EnumDesc> {
    let mut e = EnumDesc::default();
    let mut named = false;
    each(data, |n, v| {
        match n {
            1 => {
                e.name = ident(v)?;
                named = true;
            }
            2 => {
                let (mut name, mut number) = (None, 0);
                each(bytes(v)?, |n, v| {
                    match n {
                        1 => name = Some(ident(v)?),
                        2 => number = int32(v)?,
                        _ => {}
                    }
                    Some(())
                })?;
                e.values.push((name?, number));
            }
            3 => each(bytes(v)?, |n, v| {
                match n {
                    2 => e.allow_alias = boolean(v)?,
                    3 => e.deprecated = boolean(v)?,
                    _ => {}
                }
                Some(())
            })?,
            4 => e.reserved_ranges.push(range(bytes(v)?)?),
            5 => e.reserved_names.push(ident(v)?),
            _ => {}
        }
        Some(())
    })?;
    named.then_some(e)
}

fn decode_service(data: &[u8]) -> Option<ServiceDesc> {
    let mut s = ServiceDesc::default();
    let mut named = false;
    each(data, |n, v| {
        match n {
            1 => {
                s.name = ident(v)?;
                named = true;
            }
            2 => s.methods.push(decode_method(bytes(v)?)?),
            3 => each(bytes(v)?, |n, v| {
                if n == 33 {
                    s.deprecated = boolean(v)?;
                }
                Some(())
            })?,
            _ => {}
        }
        Some(())
    })?;
    named.then_some(s)
}

fn decode_method(data: &[u8]) -> Option<MethodDesc> {
    let mut m = MethodDesc::default();
    let mut named = false;
    each(data, |n, v| {
        match n {
            1 => {
                m.name = ident(v)?;
                named = true;
            }
            2 => m.input_type = type_name(v)?,
            3 => m.output_type = type_name(v)?,
            4 => each(bytes(v)?, |n, v| {
                if n == 33 {
                    m.deprecated = boolean(v)?;
                }
                Some(())
            })?,
            5 => m.client_streaming = boolean(v)?,
            6 => m.server_streaming = boolean(v)?,
            _ => {}
        }
        Some(())
    })?;
    (named && !m.input_type.is_empty() && !m.output_type.is_empty()).then_some(m)
}

/// The `FileOptions` worth printing: the string and bool ones by name, and
/// `optimize_for`.
fn decode_file_options(data: &[u8], out: &mut Vec<(String, OptionValue)>) -> Option<()> {
    each(data, |n, v| {
        let string = match n {
            1 => Some("java_package"),
            8 => Some("java_outer_classname"),
            11 => Some("go_package"),
            36 => Some("objc_class_prefix"),
            37 => Some("csharp_namespace"),
            39 => Some("swift_prefix"),
            40 => Some("php_class_prefix"),
            41 => Some("php_namespace"),
            44 => Some("php_metadata_namespace"),
            45 => Some("ruby_package"),
            _ => None,
        };
        let flag = match n {
            10 => Some("java_multiple_files"),
            20 => Some("java_generate_equals_and_hash"),
            27 => Some("java_string_check_utf8"),
            16 => Some("cc_generic_services"),
            17 => Some("java_generic_services"),
            18 => Some("py_generic_services"),
            23 => Some("deprecated"),
            31 => Some("cc_enable_arenas"),
            _ => None,
        };
        if let Some(name) = string {
            out.push((name.into(), OptionValue::Str(utf8(v)?)));
        } else if let Some(name) = flag {
            out.push((name.into(), OptionValue::Bool(boolean(v)?)));
        } else if n == 9 {
            let mode = match varint(v)? {
                1 => "SPEED",
                2 => "CODE_SIZE",
                3 => "LITE_RUNTIME",
                _ => return None,
            };
            out.push(("optimize_for".into(), OptionValue::Ident(mode)));
        }
        Some(())
    })
}

/// Fold one top-level field into `file`; `None`, with `file` unchanged, when
/// the field is not a valid `FileDescriptorProto` field.
fn file_field(file: &mut FileDesc, n: u32, v: Value<'_>) -> Option<()> {
    match n {
        1 => file.name = utf8(v).filter(|s| is_proto_path(s))?,
        2 => file.package = Some(utf8(v).filter(|s| is_package(s))?),
        3 => file
            .dependencies
            .push(utf8(v).filter(|s| is_proto_path(s))?),
        10 | 11 => {
            let mut ids = Vec::new();
            push_int32s(&mut ids, v)?;
            let into = if n == 10 {
                &mut file.public_dependencies
            } else {
                &mut file.weak_dependencies
            };
            into.extend(ids);
        }
        4 => file.messages.push(decode_message(bytes(v)?)?),
        5 => file.enums.push(decode_enum(bytes(v)?)?),
        6 => file.services.push(decode_service(bytes(v)?)?),
        7 => file.extensions.push(decode_field(bytes(v)?)?),
        8 => {
            let mut opts = Vec::new();
            decode_file_options(bytes(v)?, &mut opts)?;
            file.options.extend(opts);
        }
        9 => {
            bytes(v)?;
        }
        12 => {
            file.syntax =
                Some(utf8(v).filter(|s| matches!(s.as_str(), "proto2" | "proto3" | "editions"))?)
        }
        14 => file.edition = Some(int32(v)?),
        _ => return None,
    }
    Some(())
}

/// Decode the longest `FileDescriptorProto` that starts at `data[0]`.
///
/// protoc serializes fields in ascending number order, so the blob ends at
/// the first field that is malformed, not a `FileDescriptorProto` field, does
/// not decode, or has a lower number than the one before it (the next blob's
/// `name` included). Returns the file and the bytes it spans; `None` unless
/// the blob starts with a `.proto` name and has something besides it.
pub fn decode_file_prefix(data: &[u8]) -> Option<(FileDesc, usize)> {
    let mut file = FileDesc::default();
    let mut r = Reader::new(data);
    let mut end = 0;
    let mut last = 0;
    let mut count = 0;
    while !r.at_end() {
        let Some((n, v)) = r.field() else { break };
        if n < last || (n == last && !matches!(n, 3 | 4 | 5 | 6 | 7 | 10 | 11)) {
            break;
        }
        if count == 0 && n != 1 {
            return None;
        }
        if file_field(&mut file, n, v).is_none() {
            break;
        }
        last = n;
        count += 1;
        end = r.pos();
    }
    (count >= 2).then_some((file, end))
}

/// Decode `data` as exactly one `FileDescriptorProto`.
pub fn decode_file(data: &[u8]) -> Option<FileDesc> {
    let mut file = FileDesc::default();
    each(data, |n, v| file_field(&mut file, n, v))?;
    is_proto_path(&file.name).then_some(file)
}

/// The files of a `FileDescriptorSet` (`protoc --descriptor_set_out`).
pub fn decode_file_set(data: &[u8]) -> Option<Vec<(FileDesc, &[u8])>> {
    let mut out = Vec::new();
    each(data, |n, v| {
        if n == 1 {
            let raw = bytes(v)?;
            out.push((decode_file(raw)?, raw));
        }
        Some(())
    })?;
    Some(out)
}
