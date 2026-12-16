//! (unlace `esprom`) Load an Espressif application image and apply its chip's
//! mask-ROM names and memory map.
//!
//! The image loads as the raw image its segments are
//! ([`unlace_analysis::loader::firmware::esp`]): each one a section with the
//! properties of the memory region it loads into, the header's entry the seed
//! raw discovery widens from. What the chip adds is applied at the analysis
//! commit, where the option is known: every ROM function a named function
//! symbol, every ROM data symbol a named global, every peripheral range
//! volatile. A ROM function is a symbol only, so it names its call sites and
//! is not part of the function inventory.

use std::rc::Rc;

use unlace_analysis::loader::firmware::esp::{self, EspImage};
use unlace_analysis::loader::firmware::esprom::{self, RegionKind};
use unlace_base::address::Address;
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_decomp::dtype::type_metatype::TYPE_UNKNOWN;
use unlace_decomp::esprom::{EspChip, EspRom};
use unlace_decomp::varnode::varnode_flags;
use unlace_sleigh::loadimage::RawLoadImage;

use crate::engine::{ConsoleProgram, ProgramImageMetadata, ProgramSectionMetadata};

/// The file at `path` when it parses as an Espressif application image; the
/// whole file is read only once its first bytes pass the probe.
pub(crate) fn file_esp_image(path: &str) -> Option<EspImage> {
    use std::io::Read as _;
    let mut head = [0u8; 16];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    if !esp::probe(&head) {
        return None;
    }
    esp::parse(&std::fs::read(path).ok()?)
}

/// The segmented raw image of `image`, its base, and the section table a
/// project export prints.
pub(crate) fn raw_image(
    path: &str,
    image: &EspImage,
) -> UnlaceResult<(RawLoadImage, u64, ProgramImageMetadata)> {
    let runs = image
        .segments
        .iter()
        .map(|s| (s.addr, s.bytes.clone(), s.flags))
        .collect();
    let (loader, base) = RawLoadImage::from_segments(path, runs)
        .ok_or_else(|| UnlaceError::lowlevel("ESP application image: its segments overlap"))?;
    let sections = image
        .segments
        .iter()
        .map(|s| ProgramSectionMetadata {
            name: s.region.unwrap_or("SEGMENT").to_string(),
            vma: s.addr,
            size: s.bytes.len() as u64,
            kind: section_kind(s.flags).to_string(),
            file_offset: Some(s.file_offset),
            file_size: Some(s.bytes.len() as u64),
            flags: s.flags,
        })
        .collect();
    Ok((
        loader,
        base,
        ProgramImageMetadata {
            entry: Some(image.entry),
            sections,
            unmapped: Vec::new(),
            command_line: None,
        },
    ))
}

fn section_kind(flags: u32) -> &'static str {
    use unlace_sleigh::loadimage::section_flags::{CODE, READONLY};
    match (flags & CODE != 0, flags & READONLY != 0) {
        (true, _) => "Text",
        (false, true) => "ReadOnlyData",
        (false, false) => "Data",
    }
}

/// The chip in force: the option's, or under `auto` the loaded image's.
fn chip_in_force(prog: &ConsoleProgram) -> Option<EspChip> {
    match prog
        .arch()
        .unlace_options
        .get::<unlace_decomp::esprom::EspRom>()
    {
        EspRom::Auto => *prog
            .arch()
            .unlace_tables
            .get::<unlace_decomp::esprom::ImageChip>(),
        value => value.chip(),
    }
}

/// Apply the chip's ROM names and memory map once, before the commit maps
/// any symbol over the ranges it paints. The names and ranges stay for the
/// loaded file, so a later commit under another chip (or none) is refused
/// rather than mixing two chips' maps; reloading the file applies the new one.
pub(crate) fn apply(prog: &mut ConsoleProgram) -> UnlaceResult<()> {
    let chip = chip_in_force(prog);
    match (prog.esprom_applied, chip) {
        (Some(applied), _) if chip == Some(applied) => return Ok(()),
        (Some(applied), _) => {
            return Err(UnlaceError::lowlevel(format!(
                "esprom: {} was applied to this file; load the file again to apply {}",
                applied.as_str(),
                chip.map_or("no chip", EspChip::as_str),
            )));
        }
        (None, None) => return Ok(()),
        (None, Some(_)) => {}
    }
    let Some(chip) = chip else {
        return Ok(());
    };
    prog.esprom_applied = Some(chip);
    let Some(space) = prog.arch().manage().get_default_code_space().cloned() else {
        return Ok(());
    };
    let highest = space.get_highest();
    let mapped: Vec<(u64, u64)> = prog
        .sections()
        .iter()
        .map(|&(vma, size, _)| (vma, vma.saturating_add(size)))
        .collect();
    for region in esprom::regions(chip)
        .iter()
        .filter(|r| r.kind == RegionKind::Peripheral)
    {
        if region.end - 1 > highest {
            continue;
        }
        for (start, end) in unmapped_pieces(region.start, region.end, &mapped) {
            let first = Address::new(Rc::clone(&space), start);
            let last_open = Address::new(Rc::clone(&space), end);
            prog.arch_mut().symboltab.set_property_range(
                varnode_flags::volatil,
                &first,
                &last_open,
            );
        }
    }
    let symbols: Vec<esprom::RomSymbol> = esprom::symbols(chip)
        .filter(|s| s.addr <= highest)
        .collect();
    for (i, symbol) in symbols.iter().enumerate() {
        let addr = Address::new(Rc::clone(&space), symbol.addr);
        if symbol.function {
            prog.name_external_function(&addr, symbol.name)?;
            continue;
        }
        let room = symbols.get(i + 1).map_or(4, |next| next.addr - symbol.addr);
        let size = if room >= 4 { 4 } else { room.max(1) as i32 };
        name_rom_data(prog, &addr, symbol.name, size)?;
    }
    Ok(())
}

/// The pieces of `[start, end)` no `[lo, hi)` of `mapped` covers: a segment the
/// image loads into a peripheral span (RTC memory on the ESP32) is memory, the
/// registers around it stay volatile.
fn unmapped_pieces(start: u64, end: u64, mapped: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut cover: Vec<(u64, u64)> = mapped
        .iter()
        .filter(|&&(lo, hi)| lo < end && start < hi)
        .map(|&(lo, hi)| (lo.max(start), hi.min(end)))
        .collect();
    cover.sort_unstable();
    let mut out = Vec::new();
    let mut at = start;
    for (lo, hi) in cover {
        if lo > at {
            out.push((at, lo));
        }
        at = at.max(hi);
    }
    if at < end {
        out.push((at, end));
    }
    out
}

#[cfg(test)]
mod tests;

/// A named, untyped global of `size` bytes at `addr`, unless a symbol already
/// covers the address.
fn name_rom_data(
    prog: &mut ConsoleProgram,
    addr: &Address,
    name: &str,
    size: i32,
) -> UnlaceResult<()> {
    let num_spaces = prog.arch().manage().num_spaces();
    let invalid = Address::new_invalid();
    let Some(global) = prog.arch().symboltab.get_global_scope() else {
        return Ok(());
    };
    let symboltab = &prog.arch().symboltab;
    if symboltab.find_function(global, addr).is_some()
        || symboltab
            .find_container(global, addr, size, &invalid)
            .is_some()
    {
        return Ok(());
    }
    let ct = prog.arch().types().get_base(size, TYPE_UNKNOWN)?;
    let arch = prog.arch_mut();
    let (scope, base) = arch
        .symboltab
        .find_create_scope_from_symbol_name(name, "::", None, num_spaces)?;
    let (sid, _) = arch
        .symboltab
        .add_symbol_mapped(scope, &base, ct, addr, &invalid)?;
    arch.symboltab.set_attribute(sid, varnode_flags::namelock);
    Ok(())
}
