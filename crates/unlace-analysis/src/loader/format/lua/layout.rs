//! (unlace) The address plan for a parsed Lua chunk: where each prototype's code
//! sits, where each string constant sits, and the name each function is given.
//! A loader maps the chunk from this plan. The plan is deterministic (depth-first
//! prototype order, first-use string order), every address is computed with
//! checked arithmetic, and both regions are capped. It reads only a
//! [`LuaChunk`] that [`LuaChunk::parse`] has already checked, and maps nothing.

use std::collections::{BTreeMap, BTreeSet};

use super::{LuaChunk, LuaConstant, LuaProto, LuaResult, LuaVersion, MAX_PROTO_DEPTH};

/// Base of the code region. Prototypes are placed from here in depth-first order.
pub const LUA_CODE_BASE: u64 = 0x4000_0000;

/// Base of the string pool, above the code region.
pub const LUA_STRING_BASE: u64 = 0x5000_0000;

/// Most bytes either region may take. Both regions are capped, so neither can
/// grow into the other's base.
pub const MAX_LAYOUT_BYTES: u64 = 64 << 20;

/// Every prototype starts on this boundary.
const FUNCTION_ALIGN: u64 = 16;

/// One prototype's place in the image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LuaFunctionLayout {
    /// Depth-first index; the main chunk is 0.
    pub index: usize,
    /// Nesting depth; the main chunk is 0.
    pub depth: usize,
    pub addr: u64,
    /// Bytes of instruction words, four per instruction.
    pub code_len: u64,
    /// `lua_main` for the main chunk. Another function is named for the variable the
    /// debug information or the defining code binds it to (`local function inc`,
    /// `function inc`) when that is an identifier no other function took, and
    /// otherwise `lua_L<line>_<index>`.
    pub name: String,
}

/// One string constant in the pool, stored NUL-terminated at `addr`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LuaStringLayout {
    pub addr: u64,
    pub bytes: Vec<u8>,
}

/// The full plan for one chunk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LuaLayout {
    /// The main prototype's source name, as the chunk recorded it.
    pub source: Option<Vec<u8>>,
    /// Every prototype, depth-first.
    pub functions: Vec<LuaFunctionLayout>,
    /// Every distinct string constant, in first-use order.
    pub strings: Vec<LuaStringLayout>,
    /// One past the last code byte placed; the code region spans [LUA_CODE_BASE, code_end).
    pub code_end: u64,
    /// One past the last string byte placed; the pool spans [LUA_STRING_BASE, string_end).
    pub string_end: u64,
    string_index: BTreeMap<Vec<u8>, u64>,
}

/// Next free address in each region, and the next prototype index.
struct Cursor {
    version: LuaVersion,
    code: u64,
    strings: u64,
    ordinal: usize,
    names: BTreeSet<String>,
}

impl LuaLayout {
    /// Plan `chunk`: prototypes first, depth-first, then their string constants
    /// as each prototype is reached.
    pub fn plan(chunk: &LuaChunk) -> LuaResult<Self> {
        let mut layout = Self {
            source: chunk.main.source.clone(),
            ..Self::default()
        };
        let mut cursor = Cursor {
            version: chunk.header.version,
            code: LUA_CODE_BASE,
            strings: LUA_STRING_BASE,
            ordinal: 0,
            names: BTreeSet::from([MAIN_NAME.to_string()]),
        };
        place(&chunk.main, 0, None, &mut cursor, &mut layout)?;
        layout.code_end = cursor.code;
        layout.string_end = cursor.strings;
        Ok(layout)
    }

    /// The pool address of a string constant, if the chunk has it.
    pub fn string_addr(&self, bytes: &[u8]) -> Option<u64> {
        self.string_index.get(bytes).copied()
    }
}

/// Round `value` up to a multiple of `align`, or `None` on overflow.
fn align_up(value: u64, align: u64) -> Option<u64> {
    value
        .checked_add(align - 1)
        .map(|rounded| rounded / align * align)
}

/// Reject a region whose cursor has moved past the cap above its base.
fn check_region(end: u64, base: u64, what: &str) -> LuaResult<()> {
    if end - base > MAX_LAYOUT_BYTES {
        return Err(format!("{what} exceeds {MAX_LAYOUT_BYTES} bytes"));
    }
    Ok(())
}

const MAIN_NAME: &str = "lua_main";

fn place(
    proto: &LuaProto,
    depth: usize,
    hint: Option<String>,
    cur: &mut Cursor,
    out: &mut LuaLayout,
) -> LuaResult<()> {
    if depth > MAX_PROTO_DEPTH {
        return Err(format!("prototype nesting exceeds {MAX_PROTO_DEPTH}"));
    }
    let index = cur.ordinal;
    cur.ordinal += 1;

    let code_len = (proto.code.len() as u64)
        .checked_mul(4)
        .ok_or_else(|| "prototype code length overflows".to_string())?;
    // A prototype with no code still takes a slot, so two empty ones never share an address.
    let span = align_up(code_len.max(4), FUNCTION_ALIGN)
        .ok_or_else(|| "prototype code length overflows".to_string())?;
    let addr = cur.code;
    cur.code = cur
        .code
        .checked_add(span)
        .ok_or_else(|| "code region overflows".to_string())?;
    check_region(cur.code, LUA_CODE_BASE, "code region")?;

    let name = if depth == 0 {
        MAIN_NAME.to_string()
    } else {
        let name = hint
            .filter(|name| !cur.names.contains(name))
            .unwrap_or_else(|| format!("lua_L{}_{index}", proto.line_defined));
        cur.names.insert(name.clone());
        name
    };
    out.functions.push(LuaFunctionLayout {
        index,
        depth,
        addr,
        code_len,
        name,
    });

    for constant in &proto.constants {
        if let LuaConstant::String(bytes) = constant {
            place_string(bytes, cur, out)?;
        }
    }
    let hints = closure_names(proto, cur.version);
    for (child, hint) in proto.protos.iter().zip(hints) {
        place(child, depth + 1, hint, cur, out)?;
    }
    Ok(())
}

/// The fields of one instruction word the naming reads: opcode, `A`, `Bx` and the
/// `B`, `C`, `k` operands. Lua 5.1 to 5.3 put `C` below `B`; 5.4 puts `B` below `C`.
struct Word {
    op: u32,
    a: u32,
    bx: u32,
    b: u32,
    c: u32,
    k: bool,
}

fn decode(version: LuaVersion, word: u32) -> Word {
    if version == LuaVersion::V54 {
        Word {
            op: word & 0x7f,
            a: (word >> 7) & 0xff,
            bx: word >> 15,
            b: (word >> 16) & 0xff,
            c: word >> 24,
            k: word & 0x8000 != 0,
        }
    } else {
        Word {
            op: word & 0x3f,
            a: (word >> 6) & 0xff,
            bx: word >> 14,
            b: word >> 23,
            c: (word >> 14) & 0x1ff,
            k: false,
        }
    }
}

/// `OP_CLOSURE`, from each release's `lopcodes.h`.
fn closure_op(version: LuaVersion) -> u32 {
    match version {
        LuaVersion::V51 => 36,
        LuaVersion::V52 => 37,
        LuaVersion::V53 => 44,
        LuaVersion::V54 => 79,
    }
}

fn is_identifier(name: &[u8]) -> Option<String> {
    let first = *name.first()?;
    (first.is_ascii_alphabetic() || first == b'_')
        .then_some(())
        .filter(|()| name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_'))
        .map(|()| String::from_utf8_lossy(name).into_owned())
}

/// The name each nested prototype of `proto` is bound to, by child index: the debug
/// local that comes into scope right after the `CLOSURE` that creates it, else
/// the string constant the next instruction stores that closure's register under in
/// the globals table (`function inc() end`). `None` where neither says.
fn closure_names(proto: &LuaProto, version: LuaVersion) -> Vec<Option<String>> {
    let mut names: Vec<Option<String>> = vec![None; proto.protos.len()];
    for (pc, word) in proto.code.iter().enumerate() {
        let closure = decode(version, *word);
        if closure.op != closure_op(version) {
            continue;
        }
        let Some(slot) = names.get_mut(closure.bx as usize).filter(|n| n.is_none()) else {
            continue;
        };
        let local = proto
            .locals
            .iter()
            .find(|local| local.start_pc as usize == pc + 1)
            .and_then(|local| is_identifier(&local.name));
        *slot = local.or_else(|| {
            let store = decode(version, *proto.code.get(pc + 1)?);
            let key = match version {
                // OP_SETGLOBAL A Bx: _G[K[Bx]] = R[A].
                LuaVersion::V51 => (store.op == 7 && store.a == closure.a).then_some(store.bx)?,
                // OP_SETTABUP A B C: UpValue[A][RK(B)] = RK(C), with the constant bit 0x100.
                LuaVersion::V52 | LuaVersion::V53 => (store.op == 8
                    && store.b & 0x100 != 0
                    && store.c & 0x100 == 0
                    && store.c == closure.a)
                    .then_some(store.b & 0xff)?,
                // OP_SETTABUP A B C: UpValue[A][K[B]] = RK(C), with k set for a constant.
                LuaVersion::V54 => {
                    (store.op == 15 && !store.k && store.c == closure.a).then_some(store.b)?
                }
            };
            match proto.constants.get(key as usize)? {
                LuaConstant::String(bytes) => is_identifier(bytes),
                _ => None,
            }
        });
    }
    names
}

/// Give a string its pool slot the first time it is seen; later uses share it.
fn place_string(bytes: &[u8], cur: &mut Cursor, out: &mut LuaLayout) -> LuaResult<()> {
    if out.string_index.contains_key(bytes) {
        return Ok(());
    }
    let addr = cur.strings;
    let len = (bytes.len() as u64)
        .checked_add(1)
        .ok_or_else(|| "string length overflows".to_string())?;
    cur.strings = cur
        .strings
        .checked_add(len)
        .ok_or_else(|| "string pool overflows".to_string())?;
    check_region(cur.strings, LUA_STRING_BASE, "string pool")?;
    out.string_index.insert(bytes.to_vec(), addr);
    out.strings.push(LuaStringLayout {
        addr,
        bytes: bytes.to_vec(),
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{LUA_CODE_BASE, LUA_STRING_BASE, LuaLayout};
    use crate::loader::format::lua::{
        LuaChunk, LuaConstant, LuaHeader, LuaProto, LuaVersion, MAX_PROTO_DEPTH,
    };

    fn header() -> LuaHeader {
        LuaHeader {
            version: LuaVersion::V54,
            format: 0,
            little_endian: true,
            int_size: 4,
            size_t_size: 8,
            instruction_size: 4,
            integer_size: 8,
            number_size: 8,
            number_is_integer: false,
        }
    }

    fn bare(line_defined: u32, code: usize) -> LuaProto {
        LuaProto {
            source: None,
            line_defined,
            last_line_defined: line_defined,
            num_upvalues: 0,
            num_params: 0,
            is_vararg: false,
            max_stack_size: 2,
            code: vec![0; code],
            constants: Vec::new(),
            upvalues: Vec::new(),
            protos: Vec::new(),
            line_info: Vec::new(),
            abs_line_info: Vec::new(),
            locals: Vec::new(),
            upvalue_names: Vec::new(),
        }
    }

    fn chunk(main: LuaProto) -> LuaChunk {
        LuaChunk {
            header: header(),
            main_upvalues: 0,
            main,
        }
    }

    /// A chain of `wraps` parents around one leaf; the leaf is at depth `wraps`.
    fn chain(wraps: usize) -> LuaProto {
        let mut p = bare(0, 0);
        for _ in 0..wraps {
            let mut parent = bare(0, 0);
            parent.protos.push(p);
            p = parent;
        }
        p
    }

    #[test]
    fn lone_empty_main_takes_one_slot() {
        let layout = LuaLayout::plan(&chunk(bare(0, 0))).unwrap();
        assert_eq!(layout.functions.len(), 1);
        let f = &layout.functions[0];
        assert_eq!(
            (f.index, f.depth, f.addr, f.code_len, f.name.as_str()),
            (0, 0, LUA_CODE_BASE, 0, "lua_main")
        );
        assert!(layout.strings.is_empty());
    }

    #[test]
    fn prototypes_are_placed_depth_first_and_aligned() {
        let mut child = bare(7, 5);
        child.protos.push(bare(9, 0));
        let mut main = bare(0, 2);
        main.protos.push(child);
        let layout = LuaLayout::plan(&chunk(main)).unwrap();
        let got: Vec<(u64, u64, usize, &str)> = layout
            .functions
            .iter()
            .map(|f| (f.addr, f.code_len, f.depth, f.name.as_str()))
            .collect();
        // main: 8 bytes in a 16-byte slot; child: 20 bytes in a 32-byte slot; grandchild: empty.
        assert_eq!(
            got,
            vec![
                (LUA_CODE_BASE, 8, 0, "lua_main"),
                (LUA_CODE_BASE + 16, 20, 1, "lua_L7_1"),
                (LUA_CODE_BASE + 48, 0, 2, "lua_L9_2"),
            ]
        );
    }

    #[test]
    fn string_constants_are_pooled_once_and_nul_terminated() {
        let mut main = bare(0, 1);
        main.constants = vec![
            LuaConstant::String(b"print".to_vec()),
            LuaConstant::Integer(1),
            LuaConstant::String(b"print".to_vec()),
            LuaConstant::String(Vec::new()),
            LuaConstant::String(b"a\0b".to_vec()),
        ];
        let layout = LuaLayout::plan(&chunk(main)).unwrap();
        assert_eq!(layout.string_addr(b"print"), Some(LUA_STRING_BASE));
        // "print" takes 6 bytes with its NUL, so the empty string follows it.
        assert_eq!(layout.string_addr(b""), Some(LUA_STRING_BASE + 6));
        assert_eq!(layout.string_addr(b"a\0b"), Some(LUA_STRING_BASE + 7));
        assert_eq!(layout.string_addr(b"missing"), None);
        assert_eq!(layout.strings.len(), 3);
    }

    #[test]
    fn nesting_at_the_cap_is_accepted_and_one_past_it_is_not() {
        assert!(LuaLayout::plan(&chunk(chain(MAX_PROTO_DEPTH))).is_ok());
        assert!(LuaLayout::plan(&chunk(chain(MAX_PROTO_DEPTH + 1))).is_err());
    }
}
