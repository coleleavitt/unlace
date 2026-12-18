#!/usr/bin/env python3
"""Regenerate the `unlace proto` fixtures in
crates/unlace-analysis/tests/fixtures/protobuf/ from shop.proto and
legacy.proto there. Needs protoc, clang and ld.lld; the goldens also need an
`unlace` binary ($UNLACE_BIN, default target/release/unlace).

  shop_set.pb                  protoc's FileDescriptorSet (with timestamp.proto)
  protobuf_schemas_x86_64.c    the descriptors as C arrays, a C++-style
                               descriptor table, two SwiftProtobuf name-map
                               programs and three gRPC method paths
  protobuf_schemas_x86_64.so   that file built as a shared object
  shop.expected.proto,         `unlace proto -o` rendering of shop_set.pb,
  legacy.expected.proto        kept only if protoc compiles it back to the
                               same descriptors

    python3 scripts/gen_protobuf_fixture.py [--goldens]
"""
import os
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HERE = os.path.join(ROOT, "crates", "unlace-analysis", "tests", "fixtures", "protobuf")

# Item's and Item.Kind's `_NameMap(bytecode:)` programs as protoc-gen-swift
# writes them, each after the pad NUL that precedes a Swift literal.
ITEM_MAP = (b"\0\0\x01sku\0\x03price_cents\0\x01tags\0\x01stock\0\x01note\0"
            b"\x01percent\0\x03fixed_cents\0\x01kind\0\x01added\0\x01size\0"
            b"\x0blegacy\0\x0c\x0b\x01\x0c\x0f\x06")
KIND_MAP = b"\0\0\x02\0KIND_UNSPECIFIED\0\x01KIND_BOOK\0\x01KIND_TOY\0"

HEADER = """/* Protocol Buffers schemas for `unlace proto`, written by
 * scripts/gen_protobuf_fixture.py: shop.proto and legacy.proto as protoc
 * serializes them into C++ and Go output, a C++-style descriptor table
 * pointing at the first, two SwiftProtobuf `_NameMap(bytecode:)` programs
 * (Item's and Item.Kind's, each after a pad NUL as Swift lays them out), and
 * gRPC method paths.
 *
 *   clang -O2 -fPIC -fcf-protection=full -c protobuf_schemas_x86_64.c -o protobuf_schemas_x86_64.o
 *   ld.lld -shared -o protobuf_schemas_x86_64.so protobuf_schemas_x86_64.o
 *
 * Not stripped, so the hidden descriptor table keeps its name.
 */

"""

BODY = """struct DescriptorTable {
  const unsigned char *descriptor;
  int size;
  const char *filename;
};

__attribute__((visibility("hidden")))
const struct DescriptorTable descriptor_table_shop_2eproto = {
  protodef_shop_2eproto, sizeof protodef_shop_2eproto, "shop.proto"
};

const unsigned char *legacy_descriptor(void) { return protodef_legacy_2eproto; }

const struct DescriptorTable *add_descriptors(void) { return &descriptor_table_shop_2eproto; }

static const char item_name_map[] = %(item)s;
static const char kind_name_map[] = %(kind)s;

/* The import a SwiftProtobuf client names, which `unlace proto` looks for
 * before it reads name maps. */
const char *swiftprotobuf_import(void) {
  return "$s13SwiftProtobuf8_NameMapV8bytecodeACs12StaticStringV_tcfC";
}

const char *item_name_map_bytecode(void) { return item_name_map + 1; }
const char *kind_name_map_bytecode(void) { return kind_name_map + 1; }

const char *shop_get_item_path(void) { return "/demo.shop.Shop/GetItem"; }
const char *shop_watch_path(void) { return "/demo.shop.Shop/Watch"; }
const char *shop_upload_path(void) { return "/demo.shop.Shop/Upload"; }
"""


def varint(data, i):
    value = shift = 0
    while True:
        byte = data[i]
        i += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if byte < 0x80:
            return value, i


def set_files(data):
    """name -> serialized FileDescriptorProto, from a FileDescriptorSet."""
    files = {}
    i = 0
    while i < len(data):
        _, i = varint(data, i)
        size, i = varint(data, i)
        raw = data[i:i + size]
        i += size
        name_len, j = varint(raw, 1)
        files[raw[j:j + name_len].decode()] = raw
    return files


def c_array(name, data):
    rows = [", ".join("0x%02x" % b for b in data[k:k + 16]) for k in range(0, len(data), 16)]
    return "static const unsigned char %s[%d] = {\n  %s\n};\n" % (
        name, len(data), ",\n  ".join(rows))


def c_string(data):
    out = []
    for b in data:
        c = chr(b)
        out.append("\\%03o" % b if b < 0x20 or b > 0x7E or c in '"\\' else c)
    return '"%s"' % "".join(out)


def descriptor_set(cwd, out, names):
    subprocess.run(["protoc", "--include_imports", "--descriptor_set_out=" + out] + names,
                   cwd=cwd, check=True)


def build():
    set_path = os.path.join(HERE, "shop_set.pb")
    descriptor_set(HERE, set_path, ["shop.proto", "legacy.proto"])
    with open(set_path, "rb") as fh:
        files = set_files(fh.read())
    source = (HEADER + c_array("protodef_shop_2eproto", files["shop.proto"]) + "\n"
              + c_array("protodef_legacy_2eproto", files["legacy.proto"]) + "\n"
              + BODY % {"item": c_string(ITEM_MAP), "kind": c_string(KIND_MAP)})
    c_path = os.path.join(HERE, "protobuf_schemas_x86_64.c")
    with open(c_path, "w") as fh:
        fh.write(source)
    with tempfile.TemporaryDirectory() as tmp:
        obj = os.path.join(tmp, "protobuf_schemas_x86_64.o")
        subprocess.run(["clang", "-O2", "-fPIC", "-fcf-protection=full", "-c", c_path, "-o", obj],
                       check=True)
        subprocess.run(["ld.lld", "-shared", "-o",
                        os.path.join(HERE, "protobuf_schemas_x86_64.so"), obj], check=True)


def strip_header(text):
    lines = text.splitlines(keepends=True)
    while lines and (lines[0].startswith("//") or lines[0].strip() == ""):
        lines.pop(0)
    return "".join(lines)


def goldens():
    unlace = os.environ.get("UNLACE_BIN", os.path.join(ROOT, "target", "release", "unlace"))
    set_path = os.path.join(HERE, "shop_set.pb")
    with tempfile.TemporaryDirectory() as tmp:
        out = os.path.join(tmp, "out")
        subprocess.run([unlace, "proto", set_path, "-o", out], check=True,
                       stdout=subprocess.DEVNULL)
        for name in ("shop.proto", "legacy.proto"):
            path = os.path.join(out, name)
            with open(path) as fh:
                text = strip_header(fh.read())
            with open(path, "w") as fh:
                fh.write(text)
        again = os.path.join(tmp, "again.pb")
        descriptor_set(out, again, ["shop.proto", "legacy.proto"])
        with open(again, "rb") as a, open(set_path, "rb") as b:
            if a.read() != b.read():
                sys.exit("the rendered .proto files do not compile back to shop_set.pb")
        for name in ("shop", "legacy"):
            with open(os.path.join(out, name + ".proto")) as fh:
                text = fh.read()
            with open(os.path.join(HERE, name + ".expected.proto"), "w") as fh:
                fh.write(text)


def main():
    build()
    if "--goldens" in sys.argv[1:]:
        goldens()


if __name__ == "__main__":
    main()
