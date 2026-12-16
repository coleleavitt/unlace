//! (original unlace `loader/eh_frame.rs`, `derive_cfa_rule`) Reads each FDE's
//! `.eh_frame` CFA rule, the candidate that `dwarfcfacalib` calibrates DWARF
//! stack-local offsets with: the constant of a frame-pointer function's
//! `CFA = RBP + k` (x86-64 SysV, DWARF register 6).
//!
//! Only the section bytes are read here. The caller supplies the section, its
//! address, the endianness and the address size, so the rule is testable without a
//! binary. Consumers gate on the architecture: the register number is x86-64 only.

use std::collections::BTreeMap;

use gimli::{BaseAddresses, RunTimeEndian, UnwindSection};
use object::{Object, ObjectSection};

/// DWARF register number of the frame pointer (RBP) on x86-64 SysV.
pub const X86_64_DWARF_RBP: u16 = 6;

/// One `CFA = register + offset` rule, with the DWARF register number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CfaRule {
    pub reg: u16,
    pub offset: i64,
}

/// The representative rule of one unwind table: the first RBP rule when any row
/// sets one (the steady state of a frame-pointer body), else the last
/// register-relative rule (the CIE default, typically `RSP + 8`). `None` when the
/// table has no register-relative rule (opaque expression rules only).
pub fn representative_rule(rows: impl IntoIterator<Item = CfaRule>) -> Option<CfaRule> {
    let mut fallback = None;
    for row in rows {
        if row.reg == X86_64_DWARF_RBP {
            return Some(row);
        }
        fallback = Some(row);
    }
    fallback
}

/// Every FDE of an `.eh_frame` section (`section`, loaded at `section_addr`), keyed
/// by its start address, with its representative CFA rule. An FDE whose unwind
/// table cannot be built or read to its end, or whose rows are all expressions,
/// is absent. A corrupt
/// entry ends the walk and keeps the FDEs read before it.
pub fn cfa_rules(
    section: &[u8],
    section_addr: u64,
    text_addr: Option<u64>,
    got_addr: Option<u64>,
    endian: RunTimeEndian,
    address_size: u8,
) -> BTreeMap<u64, CfaRule> {
    let mut eh = gimli::EhFrame::new(section, endian);
    eh.set_address_size(address_size);
    let mut bases = BaseAddresses::default().set_eh_frame(section_addr);
    if let Some(text) = text_addr {
        bases = bases.set_text(text);
    }
    if let Some(got) = got_addr {
        bases = bases.set_got(got);
    }
    let mut out = BTreeMap::new();
    let mut ctx = gimli::UnwindContext::new();
    let mut entries = eh.entries(&bases);
    loop {
        let entry = match entries.next() {
            Ok(Some(entry)) => entry,
            Ok(None) | Err(_) => break,
        };
        let gimli::CieOrFde::Fde(partial) = entry else {
            continue;
        };
        let Ok(fde) = partial.parse(|_, bases, o| eh.cie_from_offset(bases, o)) else {
            continue;
        };
        let start = fde.initial_address();
        let Ok(mut table) = gimli::UnwindTable::new(&eh, &bases, &mut ctx, &fde) else {
            continue;
        };
        let mut rows = Vec::new();
        let complete = loop {
            match table.next_row() {
                Ok(Some(row)) => {
                    if let gimli::CfaRule::RegisterAndOffset { register, offset } = row.cfa() {
                        rows.push(CfaRule {
                            reg: register.0,
                            offset: *offset,
                        });
                    }
                }
                Ok(None) => break true,
                Err(_) => break false,
            }
        };
        if !complete {
            continue;
        }
        if let Some(rule) = representative_rule(rows) {
            out.insert(start, rule);
        }
    }
    out
}

/// `cfa_rules` for a parsed object file. Empty when the file has no `.eh_frame`
/// section (a non-ELF file, or one stripped of unwind data).
pub fn cfa_rules_of_file(file: &object::File<'_>) -> BTreeMap<u64, CfaRule> {
    let Some(section) = file.section_by_name(".eh_frame") else {
        return BTreeMap::new();
    };
    let Ok(data) = section.data() else {
        return BTreeMap::new();
    };
    let endian = if file.is_little_endian() {
        RunTimeEndian::Little
    } else {
        RunTimeEndian::Big
    };
    let address_size = if file.is_64() { 8 } else { 4 };
    let text = file.section_by_name(".text").map(|s| s.address());
    let got = file.section_by_name(".got").map(|s| s.address());
    cfa_rules(data, section.address(), text, got, endian, address_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(reg: u16, offset: i64) -> CfaRule {
        CfaRule { reg, offset }
    }

    #[test]
    fn rbp_row_wins_over_later_rsp_rows() {
        let rows = [rule(7, 8), rule(6, 16), rule(7, 8)];
        assert_eq!(representative_rule(rows), Some(rule(6, 16)));
    }

    #[test]
    fn without_rbp_the_last_register_rule_stands() {
        let rows = [rule(7, 8), rule(7, 16)];
        assert_eq!(representative_rule(rows), Some(rule(7, 16)));
    }

    #[test]
    fn no_register_rule_is_none() {
        assert_eq!(representative_rule(Vec::new()), None);
    }

    #[test]
    fn empty_section_has_no_rules() {
        let rules = cfa_rules(&[], 0, None, None, RunTimeEndian::Little, 8);
        assert!(rules.is_empty());
    }

    /// A CIE (`CFA = RSP + 8`) and an FDE at 0x1000 that sets `CFA = RBP + 16`
    /// and then hits `tail`.
    fn eh_frame(tail: u8) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(12u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend([1, 0, 1, 0x78, 0x10, 0x0c, 0x07, 0x08]);
        b.extend(28u32.to_le_bytes());
        b.extend(20u32.to_le_bytes());
        b.extend(0x1000u64.to_le_bytes());
        b.extend(0x10u64.to_le_bytes());
        b.extend([0x41, 0x0c, 0x06, 0x10, 0x41, tail, 0, 0]);
        b.extend(0u32.to_le_bytes());
        b
    }

    #[test]
    fn a_table_that_fails_midway_gives_no_rule() {
        let good = cfa_rules(&eh_frame(0), 0, None, None, RunTimeEndian::Little, 8);
        assert_eq!(good.get(&0x1000), Some(&rule(6, 16)));
        let bad = cfa_rules(&eh_frame(0x3f), 0, None, None, RunTimeEndian::Little, 8);
        assert!(bad.is_empty());
    }

    #[test]
    fn fixture_rules_are_rsp_or_rbp_based() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cet_pie_x86_64");
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let Ok(file) = object::File::parse(bytes.as_slice()) else {
            return;
        };
        for rule in cfa_rules_of_file(&file).values() {
            assert!(
                rule.reg == 6 || rule.reg == 7,
                "x86-64 CFA is RBP or RSP based, got reg {}",
                rule.reg
            );
        }
    }
}
