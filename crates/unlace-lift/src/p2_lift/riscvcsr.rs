//! (unlace `riscvcsr`) Classify one RISC-V CSR instruction by its effect on the
//! `csreg` space, as one of the seven `riscv_*_csr` forms IDA names.
//!
//! `riscv.csr.sinc` writes the CSR directly: `csrrs rd,csr,rs1` is
//! `oldcsr = csr; csr = oldcsr | rs1; rd = oldcsr`, and `csrr` is `rd = csr`. There
//! is no CALLOTHER to rename, so a rewrite has to group one instruction's ops
//! and read its effects off them. This module is the pure table from those
//! effects to the form and the user-op id; the grouping itself is not wired
//! yet, and the classification still needs a run on a riscv64 binary to confirm
//! the `csreg` varnode offsets and which register holds rd = x0 after lifting.

use crate::userop::{
    BUILTIN_RISCV_CLEAR_CSR, BUILTIN_RISCV_READ_CLEAR_CSR, BUILTIN_RISCV_READ_CSR,
    BUILTIN_RISCV_READ_SET_CSR, BUILTIN_RISCV_READ_WRITE_CSR, BUILTIN_RISCV_SET_CSR,
    BUILTIN_RISCV_WRITE_CSR,
};
use unlace_base::types::uint4;

/// How the instruction's write to the CSR combines with the value it held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsrWrite {
    /// The new CSR value is the operand alone (`csrrw`).
    Replace,
    /// The new CSR value is the old one OR-ed with the operand (`csrrs`).
    Set,
    /// The new CSR value is the old one AND-ed with the complement of the operand (`csrrc`).
    Clear,
}

/// The effects of one CSR instruction's ops, as the grouping pass reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CsrEffects {
    /// The group writes the `csreg` varnode.
    pub writes_csr: bool,
    /// The group writes rd from the value the CSR held before the instruction.
    pub rd_gets_old: bool,
    /// How the write combines with the old value; ignored when `writes_csr` is false.
    pub write: CsrWrite,
}

/// The seven forms of a CSR access, as IDA names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsrForm {
    /// `csrr`: reads the CSR into rd, no write.
    Read,
    /// `csrw`: writes the CSR, rd is not a read result.
    Write,
    /// `csrrw`: reads the CSR into rd and writes it.
    ReadWrite,
    /// `csrrs` with a read: reads into rd and sets bits.
    ReadSet,
    /// `csrs`: sets bits, rd is not a read result.
    Set,
    /// `csrrc` with a read: reads into rd and clears bits.
    ReadClear,
    /// `csrc`: clears bits, rd is not a read result.
    Clear,
}

/// Every form, in the order `CsrForm` declares them.
pub const ALL_CSR_FORMS: [CsrForm; 7] = [
    CsrForm::Read,
    CsrForm::Write,
    CsrForm::ReadWrite,
    CsrForm::ReadSet,
    CsrForm::Set,
    CsrForm::ReadClear,
    CsrForm::Clear,
];

/// The form of an instruction with these effects, or `None` when the effects are
/// not a CSR access (no CSR write and no read into rd, or a set or clear that
/// writes no CSR).
pub fn classify(effects: CsrEffects) -> Option<CsrForm> {
    match (effects.writes_csr, effects.rd_gets_old, effects.write) {
        (false, true, _) => Some(CsrForm::Read),
        (true, false, CsrWrite::Replace) => Some(CsrForm::Write),
        (true, true, CsrWrite::Replace) => Some(CsrForm::ReadWrite),
        (true, true, CsrWrite::Set) => Some(CsrForm::ReadSet),
        (true, false, CsrWrite::Set) => Some(CsrForm::Set),
        (true, true, CsrWrite::Clear) => Some(CsrForm::ReadClear),
        (true, false, CsrWrite::Clear) => Some(CsrForm::Clear),
        (false, false, _) => None,
    }
}

/// The user-op id a form lifts to; the CSR number is its first operand.
pub const fn builtin(form: CsrForm) -> uint4 {
    match form {
        CsrForm::Read => BUILTIN_RISCV_READ_CSR,
        CsrForm::Write => BUILTIN_RISCV_WRITE_CSR,
        CsrForm::ReadWrite => BUILTIN_RISCV_READ_WRITE_CSR,
        CsrForm::ReadSet => BUILTIN_RISCV_READ_SET_CSR,
        CsrForm::Set => BUILTIN_RISCV_SET_CSR,
        CsrForm::ReadClear => BUILTIN_RISCV_READ_CLEAR_CSR,
        CsrForm::Clear => BUILTIN_RISCV_CLEAR_CSR,
    }
}

/// The IDA name of a form, as the `riscv_*_csr` callee the printer spells.
pub const fn name(form: CsrForm) -> &'static str {
    match form {
        CsrForm::Read => "riscv_read_csr",
        CsrForm::Write => "riscv_write_csr",
        CsrForm::ReadWrite => "riscv_read_write_csr",
        CsrForm::ReadSet => "riscv_read_set_csr",
        CsrForm::Set => "riscv_set_csr",
        CsrForm::ReadClear => "riscv_read_clear_csr",
        CsrForm::Clear => "riscv_clear_csr",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn fx(writes_csr: bool, rd_gets_old: bool, write: CsrWrite) -> CsrEffects {
        CsrEffects {
            writes_csr,
            rd_gets_old,
            write,
        }
    }

    #[test]
    fn each_form_has_its_effects() {
        let cases = [
            (fx(false, true, CsrWrite::Replace), CsrForm::Read),
            (fx(true, false, CsrWrite::Replace), CsrForm::Write),
            (fx(true, true, CsrWrite::Replace), CsrForm::ReadWrite),
            (fx(true, true, CsrWrite::Set), CsrForm::ReadSet),
            (fx(true, false, CsrWrite::Set), CsrForm::Set),
            (fx(true, true, CsrWrite::Clear), CsrForm::ReadClear),
            (fx(true, false, CsrWrite::Clear), CsrForm::Clear),
        ];
        for (effects, form) in cases {
            assert_eq!(classify(effects), Some(form), "{effects:?}");
        }
    }

    #[test]
    fn non_csr_effects_classify_to_none() {
        assert_eq!(classify(fx(false, false, CsrWrite::Replace)), None);
        assert_eq!(classify(fx(false, false, CsrWrite::Set)), None);
        assert_eq!(classify(fx(false, false, CsrWrite::Clear)), None);
    }

    #[test]
    fn write_mode_is_ignored_for_a_read_only_group() {
        let a = classify(fx(false, true, CsrWrite::Replace));
        let b = classify(fx(false, true, CsrWrite::Clear));
        assert_eq!(a, Some(CsrForm::Read));
        assert_eq!(a, b);
    }

    #[test]
    fn builtin_ids_are_distinct_and_in_the_csr_range() {
        let mut ids: Vec<uint4> = ALL_CSR_FORMS.iter().map(|f| builtin(*f)).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ALL_CSR_FORMS.len());
        assert!(
            ids.iter()
                .all(|id| (0x1000_0080..=0x1000_0086).contains(id))
        );
    }

    #[test]
    fn names_match_ida_and_are_distinct() {
        let mut names: Vec<&str> = ALL_CSR_FORMS.iter().map(|f| name(*f)).collect();
        assert!(
            names
                .iter()
                .all(|n| n.starts_with("riscv_") && n.ends_with("_csr"))
        );
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL_CSR_FORMS.len());
    }
}
