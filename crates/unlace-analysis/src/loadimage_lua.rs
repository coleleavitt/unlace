//! (unlace) A Lua `luac` chunk as a load image.
//!
//! The prototypes and string constants are placed by
//! [`crate::loader::format::lua::layout`]. This module copies that plan into two
//! flat regions: instruction words at [`LUA_CODE_BASE`] and NUL-terminated
//! string constants at [`LUA_STRING_BASE`]. Instructions stay raw: the Lua
//! SLEIGH processor decodes them. Each function is named by the plan.
//! Instruction words are stored little-endian whatever the chunk's byte order,
//! because the Lua processors are little-endian.

use std::cell::Cell;
use std::rc::Rc;

use unlace_base::address::{Address, RangeList};
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::space::AddrSpace;
use unlace_sleigh::loadimage::{LoadImage, LoadImageFunc, LoadImageSection, section_flags};

use crate::loader::format::lua::layout::{LUA_CODE_BASE, LUA_STRING_BASE, LuaLayout};
use crate::loader::format::lua::{LuaChunk, LuaProto, LuaResult, LuaVersion};

/// The SLEIGH language id a chunk of `version` decodes as.
pub fn lua_language(version: LuaVersion) -> &'static str {
    match version {
        LuaVersion::V51 => "Lua:LE:32:5.1",
        LuaVersion::V52 => "Lua:LE:32:5.2",
        LuaVersion::V53 => "Lua:LE:32:5.3",
        LuaVersion::V54 => "Lua:LE:32:5.4",
    }
}

/// One flat region: its base, its bytes and its section flags.
#[derive(Clone, Debug)]
struct Region {
    name: &'static str,
    base: u64,
    flags: u32,
    bytes: Vec<u8>,
}

impl Region {
    fn end(&self) -> u64 {
        self.base + self.bytes.len() as u64
    }
}

/// A chunk mapped as a load image.
pub struct LuaLoadImage {
    filename: String,
    language: &'static str,
    layout: LuaLayout,
    regions: Vec<Region>,
    space: Option<Rc<AddrSpace>>,
    /// The symbol and section walks each keep their own position, so reading
    /// sections between two symbols does not skip any.
    symbol_cursor: Cell<usize>,
    section_cursor: Cell<usize>,
}

impl LuaLoadImage {
    /// Plan and map `chunk`. Fails only if the chunk does not fit the layout caps.
    pub fn new(filename: &str, chunk: &LuaChunk) -> LuaResult<Self> {
        let layout = LuaLayout::plan(chunk)?;
        let code = code_bytes(chunk, &layout)?;
        let strings = string_bytes(&layout)?;
        Ok(Self {
            filename: filename.to_string(),
            language: lua_language(chunk.header.version),
            regions: vec![
                Region {
                    name: "lua_code",
                    base: LUA_CODE_BASE,
                    flags: section_flags::CODE,
                    bytes: code,
                },
                Region {
                    name: "lua_strings",
                    base: LUA_STRING_BASE,
                    flags: section_flags::READONLY,
                    bytes: strings,
                },
            ],
            layout,
            space: None,
            symbol_cursor: Cell::new(0),
            section_cursor: Cell::new(0),
        })
    }

    pub fn attach_to_space(&mut self, space: Rc<AddrSpace>) {
        self.space = Some(space);
    }

    /// The plan the image was built from.
    pub fn layout(&self) -> &LuaLayout {
        &self.layout
    }

    /// The region names, in section order.
    pub fn region_names(&self) -> Vec<&'static str> {
        self.regions.iter().map(|region| region.name).collect()
    }

    fn region(&self, addr: u64) -> Option<&Region> {
        self.regions
            .iter()
            .find(|region| region.base <= addr && addr < region.end())
    }
}

/// Every prototype in the plan's order: depth-first, parents before children.
fn collect_protos<'a>(proto: &'a LuaProto, out: &mut Vec<&'a LuaProto>) {
    out.push(proto);
    for child in &proto.protos {
        collect_protos(child, out);
    }
}

fn code_bytes(chunk: &LuaChunk, layout: &LuaLayout) -> LuaResult<Vec<u8>> {
    let mut protos = Vec::new();
    collect_protos(&chunk.main, &mut protos);
    if protos.len() != layout.functions.len() {
        return Err("layout does not match the chunk's prototypes".to_string());
    }
    let size = layout
        .code_end
        .checked_sub(LUA_CODE_BASE)
        .ok_or_else(|| "code region is inverted".to_string())?;
    let mut bytes = vec![0u8; size as usize];
    for (function, proto) in layout.functions.iter().zip(protos) {
        let at = function
            .addr
            .checked_sub(LUA_CODE_BASE)
            .ok_or_else(|| "prototype placed below the code base".to_string())?
            as usize;
        for (i, word) in proto.code.iter().enumerate() {
            let dst = at
                .checked_add(i * 4)
                .and_then(|start| bytes.get_mut(start..start + 4))
                .ok_or_else(|| "instruction outside the code region".to_string())?;
            dst.copy_from_slice(&word.to_le_bytes());
        }
    }
    Ok(bytes)
}

fn string_bytes(layout: &LuaLayout) -> LuaResult<Vec<u8>> {
    let size = layout
        .string_end
        .checked_sub(LUA_STRING_BASE)
        .ok_or_else(|| "string pool is inverted".to_string())?;
    let mut bytes = vec![0u8; size as usize];
    for string in &layout.strings {
        let at = string
            .addr
            .checked_sub(LUA_STRING_BASE)
            .ok_or_else(|| "string placed below the pool base".to_string())?
            as usize;
        let dst = bytes
            .get_mut(at..at + string.bytes.len())
            .ok_or_else(|| "string outside the pool".to_string())?;
        dst.copy_from_slice(&string.bytes);
    }
    Ok(bytes)
}

impl LoadImage for LuaLoadImage {
    fn get_file_name(&self) -> &str {
        &self.filename
    }

    fn load_fill(&mut self, ptr: &mut [u8], addr: &Address) -> UnlaceResult<()> {
        let attached = match (addr.get_space(), self.space.as_ref()) {
            (Some(space), Some(attached)) => Rc::ptr_eq(space, attached),
            _ => false,
        };
        let start = addr.get_offset();
        let Some(region) = self.region(start).filter(|_| attached) else {
            let mut message = format!("Unable to load {} bytes at ", ptr.len());
            addr.print_raw(&mut message)?;
            return Err(UnlaceError::data_unavail(message));
        };
        let offset = (start - region.base) as usize;
        let available = &region.bytes[offset..];
        let count = available.len().min(ptr.len());
        ptr[..count].copy_from_slice(&available[..count]);
        ptr[count..].fill(0);
        Ok(())
    }

    fn open_symbols(&self) {
        self.symbol_cursor.set(0);
    }

    fn get_next_symbol(&self, record: &mut LoadImageFunc) -> bool {
        let space = self
            .space
            .as_ref()
            .expect("LuaLoadImage::getNextSymbol before attachToSpace");
        let index = self.symbol_cursor.get();
        let Some(function) = self.layout.functions.get(index) else {
            return false;
        };
        record.address = Address::new(Rc::clone(space), function.addr);
        record.name = function.name.clone().into_bytes();
        self.symbol_cursor.set(index + 1);
        true
    }

    fn open_section_info(&self) {
        self.section_cursor.set(0);
    }

    fn get_next_section(&self, record: &mut LoadImageSection) -> bool {
        let index = self.section_cursor.get();
        let Some(region) = self.regions.get(index) else {
            return false;
        };
        let space = self
            .space
            .as_ref()
            .expect("LuaLoadImage::getNextSection before attachToSpace");
        record.address = Address::new(Rc::clone(space), region.base);
        record.size = region.bytes.len() as u64;
        record.flags = region.flags;
        self.section_cursor.set(index + 1);
        index + 1 < self.regions.len()
    }

    fn get_segments(&self) -> Vec<(u64, u64, u32)> {
        self.regions
            .iter()
            .map(|region| (region.base, region.bytes.len() as u64, region.flags))
            .collect()
    }

    fn get_readonly(&self, list: &mut RangeList) {
        let Some(space) = self.space.as_ref() else {
            return;
        };
        for region in &self.regions {
            if region.flags & section_flags::READONLY != 0 && !region.bytes.is_empty() {
                list.insert_range(Rc::clone(space), region.base, region.end() - 1);
            }
        }
    }

    fn get_arch_type(&self) -> Vec<u8> {
        self.language.as_bytes().to_vec()
    }

    fn adjust_vma(&mut self, _adjust: i64) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::format::lua::{LuaConstant, LuaHeader};
    use unlace_base::space::{addrspace_flags, spacetype};

    fn header(version: LuaVersion) -> LuaHeader {
        LuaHeader {
            version,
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

    fn main_proto(code: Vec<u32>, constants: Vec<LuaConstant>) -> LuaProto {
        LuaProto {
            source: None,
            line_defined: 0,
            last_line_defined: 0,
            num_upvalues: 0,
            num_params: 0,
            is_vararg: false,
            max_stack_size: 2,
            code,
            constants,
            upvalues: Vec::new(),
            protos: Vec::new(),
            line_info: Vec::new(),
            abs_line_info: Vec::new(),
            locals: Vec::new(),
            upvalue_names: Vec::new(),
        }
    }

    fn loaded(chunk: &LuaChunk) -> (LuaLoadImage, Rc<AddrSpace>) {
        let ram = Rc::new(AddrSpace::new(
            spacetype::IPTR_PROCESSOR,
            "ram",
            false,
            4,
            1,
            1,
            addrspace_flags::hasphysical,
            1,
            1,
        ));
        let mut image = LuaLoadImage::new("chunk.luac", chunk).unwrap();
        image.attach_to_space(Rc::clone(&ram));
        (image, ram)
    }

    fn read(image: &mut LuaLoadImage, ram: &Rc<AddrSpace>, addr: u64, len: usize) -> Vec<u8> {
        let mut bytes = vec![0xaa; len];
        image
            .load_fill(&mut bytes, &Address::new(Rc::clone(ram), addr))
            .unwrap();
        bytes
    }

    #[test]
    fn instruction_words_are_little_endian_at_the_code_base() {
        let chunk = LuaChunk {
            header: header(LuaVersion::V54),
            main_upvalues: 0,
            main: main_proto(vec![0x0102_0304], Vec::new()),
        };
        let (mut image, ram) = loaded(&chunk);
        assert_eq!(
            read(&mut image, &ram, LUA_CODE_BASE, 4),
            vec![0x04, 0x03, 0x02, 0x01]
        );
        assert_eq!(image.get_arch_type(), b"Lua:LE:32:5.4".to_vec());
    }

    #[test]
    fn string_constants_are_nul_terminated_and_zero_filled_past_their_end() {
        let chunk = LuaChunk {
            header: header(LuaVersion::V51),
            main_upvalues: 0,
            main: main_proto(vec![0], vec![LuaConstant::String(b"hi".to_vec())]),
        };
        let (mut image, ram) = loaded(&chunk);
        assert_eq!(
            read(&mut image, &ram, LUA_STRING_BASE, 8),
            vec![b'h', b'i', 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn reading_sections_between_symbols_skips_no_function() {
        let mut main = main_proto(vec![0], Vec::new());
        main.protos = vec![
            main_proto(vec![0], Vec::new()),
            main_proto(vec![0], Vec::new()),
        ];
        let chunk = LuaChunk {
            header: header(LuaVersion::V54),
            main_upvalues: 0,
            main,
        };
        let (image, _ram) = loaded(&chunk);
        let mut symbol = LoadImageFunc::default();
        let mut section = LoadImageSection::default();
        image.open_symbols();
        assert!(image.get_next_symbol(&mut symbol));
        image.open_section_info();
        while image.get_next_section(&mut section) {}
        assert!(image.get_next_symbol(&mut symbol));
        assert_eq!(symbol.address.get_offset(), image.layout.functions[1].addr);
    }

    #[test]
    fn regions_are_code_then_strings() {
        let chunk = LuaChunk {
            header: header(LuaVersion::V53),
            main_upvalues: 0,
            main: main_proto(vec![0, 0], vec![LuaConstant::String(b"x".to_vec())]),
        };
        let (image, _ram) = loaded(&chunk);
        assert_eq!(image.region_names(), vec!["lua_code", "lua_strings"]);
        assert_eq!(
            image.get_segments(),
            vec![
                (LUA_CODE_BASE, 16, section_flags::CODE),
                (LUA_STRING_BASE, 2, section_flags::READONLY),
            ]
        );
    }
}
