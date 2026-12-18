use super::descriptor::{FieldType, Label, decode_file, decode_file_set};
use super::render::render_file;
use super::wire::put_varint;
use super::{scan_descriptors, scan_gzipped_descriptors, scan_python_source};

const SET: &[u8] = include_bytes!("../../../tests/fixtures/protobuf/shop_set.pb");
const SHOP_EXPECTED: &str = include_str!("../../../tests/fixtures/protobuf/shop.expected.proto");
const LEGACY_EXPECTED: &str =
    include_str!("../../../tests/fixtures/protobuf/legacy.expected.proto");

fn raw_file<'s>(name: &str) -> &'s [u8] {
    decode_file_set(SET)
        .unwrap()
        .into_iter()
        .find(|(f, _)| f.name == name)
        .map(|(_, raw)| raw)
        .unwrap()
}

#[test]
fn protoc_descriptors_render_back_to_their_schemas() {
    let files = decode_file_set(SET).unwrap();
    let names: Vec<&str> = files.iter().map(|(f, _)| f.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "google/protobuf/timestamp.proto",
            "shop.proto",
            "legacy.proto"
        ]
    );
    assert_eq!(render_file(&files[1].0, &[]), SHOP_EXPECTED);
    assert_eq!(render_file(&files[2].0, &[]), LEGACY_EXPECTED);
}

#[test]
fn blobs_back_to_back_in_data_are_found_with_exact_extents() {
    let shop = raw_file("shop.proto");
    let legacy = raw_file("legacy.proto");
    let mut data = b"\x00\x0a\x05x.proto junk \x0a\x09bad.proto".to_vec();
    let shop_at = data.len();
    data.extend_from_slice(shop);
    let legacy_at = data.len();
    data.extend_from_slice(legacy);
    data.extend_from_slice(b"\x0a\x03abc trailing text.proto\0\0");
    let found = scan_descriptors(&data);
    let got: Vec<(usize, usize, &str)> = found
        .iter()
        .map(|b| (b.offset, b.len, b.file.name.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (shop_at, shop.len(), "shop.proto"),
            (legacy_at, legacy.len(), "legacy.proto")
        ]
    );
}

#[test]
fn a_go_string_run_ends_the_blob_at_the_next_string() {
    let shop = raw_file("shop.proto");
    let mut data = shop.to_vec();
    data.extend_from_slice(b"github.com/x/y.Foo/BarBaz");
    let found = scan_descriptors(&data);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].len, shop.len());
}

#[test]
fn a_name_alone_is_not_a_descriptor() {
    assert!(scan_descriptors(b"\x0a\x0bhello.proto\x00\x00\x00").is_empty());
    assert!(scan_descriptors(b"\x0a\x0bhello.proto\x12\x03a b").is_empty());
}

/// A tiny encoder for descriptor.proto, to build a schema by hand.
#[derive(Default)]
struct Msg(Vec<u8>);

impl Msg {
    fn bytes(mut self, field: u32, data: &[u8]) -> Msg {
        put_varint(&mut self.0, u64::from(field << 3 | 2));
        put_varint(&mut self.0, data.len() as u64);
        self.0.extend_from_slice(data);
        self
    }
    fn str(self, field: u32, s: &str) -> Msg {
        self.bytes(field, s.as_bytes())
    }
    fn msg(self, field: u32, m: Msg) -> Msg {
        self.bytes(field, &m.0)
    }
    fn int(mut self, field: u32, v: i64) -> Msg {
        put_varint(&mut self.0, u64::from(field << 3));
        put_varint(&mut self.0, v as u64);
        self
    }
}

fn field(name: &str, number: i64, label: i64, ty: i64) -> Msg {
    Msg::default()
        .str(1, name)
        .int(3, number)
        .int(4, label)
        .int(5, ty)
}

#[test]
fn a_hand_encoded_schema_decodes_and_renders() {
    let file = Msg::default()
        .str(1, "chat/v1/chat.proto")
        .str(2, "chat.v1")
        .msg(
            4,
            Msg::default()
                .str(1, "Message")
                .msg(2, field("id", 1, 1, 4))
                .msg(2, field("body", 2, 1, 9))
                .msg(2, field("sender", 3, 1, 11).str(6, ".chat.v1.User"))
                .msg(2, field("level", 4, 1, 14).str(6, ".chat.v1.Level"))
                .msg(2, field("score", 5, 1, 17).int(9, 0))
                .msg(8, Msg::default().str(1, "payload")),
        )
        .msg(4, Msg::default().str(1, "User"))
        .msg(
            5,
            Msg::default()
                .str(1, "Level")
                .msg(2, Msg::default().str(1, "LOW").int(2, 0))
                .msg(2, Msg::default().str(1, "NEG").int(2, -1)),
        )
        .msg(
            6,
            Msg::default().str(1, "Chat").msg(
                2,
                Msg::default()
                    .str(1, "Send")
                    .str(2, ".chat.v1.Message")
                    .str(3, ".chat.v1.User")
                    .int(6, 1),
            ),
        )
        .str(12, "proto3");
    let decoded = decode_file(&file.0).unwrap();
    let m = &decoded.messages[0];
    assert_eq!(m.fields[2].ty, FieldType::Message);
    assert_eq!(m.fields[0].label, Label::Optional);
    assert_eq!(decoded.enums[0].values[1], ("NEG".to_string(), -1));
    let mut data = vec![0xffu8; 7];
    data.extend_from_slice(&file.0);
    let found = scan_descriptors(&data);
    assert_eq!((found[0].offset, found[0].len), (7, file.0.len()));
    assert_eq!(
        render_file(&found[0].file, &["found at 0x7".into()]),
        "// found at 0x7

syntax = \"proto3\";

package chat.v1;

message Message {
  uint64 id = 1;
  string body = 2;
  User sender = 3;
  Level level = 4;
  oneof payload {
    sint32 score = 5;
  }
}

message User {
}

enum Level {
  LOW = 0;
  NEG = -1;
}

service Chat {
  rpc Send(Message) returns (stream User);
}
"
    );
}

#[test]
fn a_field_of_the_wrong_wire_type_is_not_a_descriptor() {
    let bad = Msg::default()
        .str(1, "a.proto")
        .msg(4, Msg::default().str(1, "M").str(2, "not a field"));
    assert!(decode_file(&bad.0).is_none());
    let bad_name = Msg::default().str(1, "../a.proto").str(2, "p");
    assert!(decode_file(&bad_name.0).is_none());
}

#[test]
fn python_serialized_files_are_unescaped() {
    let shop = raw_file("legacy.proto");
    let mut literal = String::new();
    for &b in shop {
        match b {
            b'\'' | b'\\' => literal.push_str(&format!("\\{}", b as char)),
            0x20..=0x7e => literal.push(b as char),
            b'\n' => literal.push_str("\\n"),
            _ => literal.push_str(&format!("\\x{b:02x}")),
        }
    }
    let source = format!(
        "DESCRIPTOR = _descriptor_pool.Default().AddSerializedFile(b'{literal}')\n_globals = globals()\n"
    );
    let found = scan_python_source(source.as_bytes());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].file.name, "legacy.proto");
    assert_eq!(found[0].len, shop.len());
}

#[test]
fn gzipped_descriptors_are_inflated() {
    use std::io::Write as _;
    let shop = raw_file("shop.proto");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(shop).unwrap();
    let member = gz.finish().unwrap();
    let mut data = b"\x1f\x8b\x08 not a member".to_vec();
    let at = data.len();
    data.extend_from_slice(&member);
    data.extend_from_slice(b"\x1f\x8b\x08\0\0\0\0\0\0\xff\x01\x02");
    let found = scan_gzipped_descriptors(&data);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].offset, found[0].len), (at, member.len()));
    assert!(found[0].gzip);
    assert_eq!(found[0].file.name, "shop.proto");
    let mut text = Vec::new();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(b"just some text that is long enough to inflate")
        .unwrap();
    text.extend(gz.finish().unwrap());
    assert!(scan_gzipped_descriptors(&text).is_empty());
}
