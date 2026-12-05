use super::*;

/// A 5.4 varint: 7-bit groups, most significant first, high bit on the last.
fn varint(mut v: u64) -> Vec<u8> {
    let mut groups = vec![(v & 0x7f) as u8];
    v >>= 7;
    while v != 0 {
        groups.push((v & 0x7f) as u8);
        v >>= 7;
    }
    groups.reverse();
    let last = groups.len() - 1;
    groups[last] |= 0x80;
    groups
}

/// A little-endian 5.4 chunk: one instruction, a string and an integer
/// constant, one debug local.
fn chunk54() -> Vec<u8> {
    let mut b = b"\x1bLua".to_vec();
    b.push(0x54);
    b.push(0);
    b.extend_from_slice(b"\x19\x93\r\n\x1a\n");
    b.push(4);
    b.push(8);
    b.push(8);
    b.extend_from_slice(&0x5678i64.to_le_bytes());
    b.extend_from_slice(&370.5f64.to_le_bytes());
    b.push(0);
    b.extend(varint(0));
    b.extend(varint(0));
    b.extend(varint(0));
    b.push(0);
    b.push(1);
    b.push(2);
    b.extend(varint(1));
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend(varint(2));
    b.push(0x04);
    b.extend(varint(3));
    b.extend_from_slice(b"hi");
    b.push(0x03);
    b.extend_from_slice(&42i64.to_le_bytes());
    b.extend(varint(0));
    b.extend(varint(0));
    b.extend(varint(1));
    b.push(5);
    b.extend(varint(0));
    b.extend(varint(1));
    b.extend(varint(2));
    b.extend_from_slice(b"x");
    b.extend(varint(0));
    b.extend(varint(1));
    b.extend(varint(0));
    b
}

#[test]
fn parses_lua54_main_prototype() {
    let chunk = LuaChunk::parse(&chunk54()).expect("valid 5.4 chunk");
    assert_eq!(chunk.header.version, LuaVersion::V54);
    assert!(chunk.header.little_endian);
    assert_eq!(chunk.main_upvalues, 0);
    assert_eq!(chunk.main.source, None);
    assert!(chunk.main.is_vararg);
    assert_eq!(chunk.main.max_stack_size, 2);
    assert_eq!(chunk.main.code, vec![1]);
    assert_eq!(
        chunk.main.constants,
        vec![
            LuaConstant::String(b"hi".to_vec()),
            LuaConstant::Integer(42)
        ]
    );
    assert_eq!(chunk.main.line_info, vec![5]);
    assert_eq!(chunk.main.locals.len(), 1);
    assert_eq!(chunk.main.locals[0].name, b"x".to_vec());
    assert_eq!(chunk.main.locals[0].end_pc, 1);
}

#[test]
fn every_truncation_is_an_error() {
    let full = chunk54();
    assert!(is_lua_chunk(&full));
    for n in 0..full.len() {
        assert!(
            LuaChunk::parse(&full[..n]).is_err(),
            "prefix of {n} bytes parsed"
        );
    }
}

#[test]
fn rejects_bad_signature_and_huge_count() {
    assert!(!is_lua_chunk(b"\x7fELF"));
    assert!(LuaChunk::parse(b"\x7fELF\x01").is_err());
    let b = chunk54();
    // Replace the code count (varint 1, then one instruction word) with a
    // count far beyond the chunk: the reader must refuse it, not allocate.
    let at = b
        .windows(5)
        .position(|w| w == [0x81, 1, 0, 0, 0])
        .expect("code count present");
    let mut huge = b[..at].to_vec();
    huge.extend(varint(1 << 40));
    huge.extend_from_slice(&b[at + 5..]);
    assert!(LuaChunk::parse(&huge).is_err());
}

/// `t.lua` as the reference `luac` of each release dumped it. Every release lays the
/// header, strings, prototype and upvalue sections out differently, so each is a
/// separate read of a separate real file.
fn real_chunk(name: &str) -> LuaChunk {
    let path = format!("{}/tests/fixtures/lua/{name}", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(path).expect("the vendored luac chunk");
    assert!(is_lua_chunk(&bytes));
    LuaChunk::parse(&bytes).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn text(s: &str) -> LuaConstant {
    LuaConstant::String(s.as_bytes().to_vec())
}

/// The names of the main function's locals, in dump order.
fn local_names(proto: &LuaProto) -> Vec<String> {
    proto
        .locals
        .iter()
        .map(|l| String::from_utf8_lossy(&l.name).into_owned())
        .collect()
}

/// The part of the `t.lua` read every release agrees on: one nested function of two
/// parameters at lines 1 to 5 whose constants are `"count"`, `"print"`, `"ok"` and
/// 2.5, and a main function of six locals whose first is `inc`.
fn check_common(chunk: &LuaChunk, source: &[u8]) {
    assert!(chunk.header.little_endian);
    assert_eq!(chunk.header.instruction_size, 4);
    assert_eq!(chunk.main.source.as_deref(), Some(source));
    assert!(chunk.main.is_vararg);
    assert_eq!(chunk.main.protos.len(), 1);
    let inc = &chunk.main.protos[0];
    assert_eq!(inc.source, None, "the same source is the NULL encoding");
    assert_eq!((inc.line_defined, inc.last_line_defined), (1, 5));
    assert_eq!(inc.num_params, 2);
    assert_eq!(
        inc.constants,
        vec![
            text("count"),
            text("print"),
            text("ok"),
            LuaConstant::Float(2.5)
        ]
    );
    assert_eq!(local_names(inc), ["t", "n"]);
    let names = local_names(&chunk.main);
    assert_eq!(names.len(), 6, "{names:?}");
    assert_eq!((names[0].as_str(), names[1].as_str()), ("inc", "total"));
    assert_eq!(names[5], "i");
}

#[test]
fn reads_a_real_lua_54_chunk() {
    let chunk = real_chunk("t-5.4.7.luac");
    assert_eq!(chunk.header.version, LuaVersion::V54);
    check_common(&chunk, b"@t.lua");
    assert_eq!(chunk.main_upvalues, 1);
    // 5.4 folds the small integers into the instructions.
    assert_eq!(chunk.main.constants, vec![text("count")]);
    assert_eq!(chunk.main.protos[0].code.len(), 14);
    assert_eq!(
        chunk.main.protos[0].upvalues,
        vec![LuaUpvalueDesc {
            in_stack: false,
            index: 0,
            kind: 0
        }]
    );
    assert_eq!(chunk.main.upvalues.len(), 1);
    assert!(chunk.main.upvalues[0].in_stack);
    assert_eq!(chunk.main.upvalue_names, vec![b"_ENV".to_vec()]);
}

#[test]
fn reads_a_real_lua_53_chunk() {
    let chunk = real_chunk("t-5.3.6.luac");
    assert_eq!(chunk.header.version, LuaVersion::V53);
    assert_eq!((chunk.header.int_size, chunk.header.size_t_size), (4, 8));
    check_common(&chunk, b"@t.lua");
    assert_eq!(chunk.main_upvalues, 1);
    assert_eq!(
        chunk.main.constants,
        vec![
            LuaConstant::Integer(0),
            LuaConstant::Integer(1),
            LuaConstant::Integer(10),
            text("count"),
            LuaConstant::Integer(3),
        ]
    );
    assert_eq!(chunk.main.protos[0].code.len(), 12);
    assert_eq!(chunk.main.upvalue_names, vec![b"_ENV".to_vec()]);
}

#[test]
fn reads_a_real_lua_52_chunk() {
    let chunk = real_chunk("t-5.2.4.luac");
    assert_eq!(chunk.header.version, LuaVersion::V52);
    check_common(&chunk, b"@t.lua");
    assert_eq!(chunk.main_upvalues, 0, "5.2 writes no main upvalue count");
    // Every 5.2 number is a double.
    assert_eq!(
        chunk.main.constants,
        vec![
            LuaConstant::Float(0.0),
            LuaConstant::Float(1.0),
            LuaConstant::Float(10.0),
            text("count"),
            LuaConstant::Float(3.0),
        ]
    );
    assert_eq!(chunk.main.protos[0].code.len(), 12);
    assert_eq!(chunk.main.upvalues.len(), 1);
    assert_eq!(chunk.main.protos[0].upvalues.len(), 1);
    assert_eq!(chunk.main.upvalue_names, vec![b"_ENV".to_vec()]);
}

#[test]
fn reads_a_real_lua_51_chunk() {
    let chunk = real_chunk("t-5.1.5.luac");
    assert_eq!(chunk.header.version, LuaVersion::V51);
    check_common(&chunk, b"@t.lua");
    assert_eq!(chunk.main.num_upvalues, 0);
    assert_eq!(chunk.main.protos[0].num_upvalues, 0);
    assert_eq!(chunk.main.constants.len(), 5);
    assert_eq!(chunk.main.constants[3], text("count"));
    assert_eq!(chunk.main.protos[0].code.len(), 12);
    assert!(chunk.main.upvalues.is_empty());
}

/// A chunk cut anywhere is an error, never a panic, in every release's layout.
#[test]
fn every_real_chunk_truncation_is_an_error() {
    for name in [
        "t-5.4.7.luac",
        "t-5.3.6.luac",
        "t-5.2.4.luac",
        "t-5.1.5.luac",
    ] {
        let path = format!("{}/tests/fixtures/lua/{name}", env!("CARGO_MANIFEST_DIR"));
        let bytes = std::fs::read(path).unwrap();
        for n in 0..bytes.len() {
            assert!(
                LuaChunk::parse(&bytes[..n]).is_err(),
                "{name}: prefix of {n} bytes parsed"
            );
        }
    }
}

fn function_names(file: &str) -> Vec<String> {
    let layout = super::layout::LuaLayout::plan(&real_chunk(file)).expect("plan");
    layout.functions.iter().map(|f| f.name.clone()).collect()
}

/// A function takes the name of the local it is bound to, or of the global its
/// defining code stores it under, in each release's own instruction encoding. A name
/// two functions would share, and a function bound to neither, keep `lua_L<line>_<index>`.
#[test]
fn functions_are_named_for_what_they_are_bound_to() {
    for version in ["5.1.5", "5.2.4", "5.3.6", "5.4.7"] {
        assert_eq!(
            function_names(&format!("t-{version}.luac")),
            ["lua_main", "inc"],
            "t-{version}: a `local function`"
        );
        assert_eq!(
            function_names(&format!("g-{version}.luac")),
            ["lua_main", "greet", "dup", "lua_L3_3"],
            "g-{version}: a global function, a local, and the local's namesake"
        );
    }
}
