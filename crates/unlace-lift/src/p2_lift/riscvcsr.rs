//! (unlace `riscvcsr`) One RISC-V CSR access as one of the seven `riscv_*_csr`
//! user ops IDA names, with the CSR number as the first operand.
//!
//! `riscv.csr.sinc` writes the CSR directly: `csrrs rd,csr,rs1` is
//! `oldcsr = csr; csr = oldcsr | rs1; rd = oldcsr`, and `csrr` is `rd = csr`.
//! The `csreg` space has no CALLOTHER to rename, so `rewrite` groups the
//! instruction's ops by their reads and writes of `csreg`, classifies the group
//! with `classify`, and rewrites it in place: the op that writes the CSR (or,
//! for a read-only access, the op that writes rd) becomes the CALLOTHER. The
//! `riscvcsr` option turns it on; the default leaves the csreg reads and writes
//! as they lift. Rows that depend on rd = x0 use register offset 0 as x0, which a
//! run on a riscv64 binary has to confirm.

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::userop::{
    BUILTIN_RISCV_CLEAR_CSR, BUILTIN_RISCV_READ_CLEAR_CSR, BUILTIN_RISCV_READ_CSR,
    BUILTIN_RISCV_READ_SET_CSR, BUILTIN_RISCV_READ_WRITE_CSR, BUILTIN_RISCV_SET_CSR,
    BUILTIN_RISCV_WRITE_CSR,
};
use unlace_base::types::uint4;
use unlace_num::opcodes::OpCode;

crate::unlace_flag!(
    /// (unlace `riscvcsr`) On RISC-V, lift each CSR access as one `riscv_*_csr`
    /// user op with the CSR number first, rather than as its csreg reads and writes.
    RiscvCsr,
    "riscvcsr",
    "RISC-V CSR user ops",
    unset: false,
    shipped: false
);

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

/// The effects of one CSR instruction's ops, as the grouping reads them.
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
/// not a CSR access (no CSR write and no read into rd).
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

fn in_space(fd: &Funcdata, vn: Option<VarnodeId>, space: &str) -> bool {
    vn.and_then(|v| fd.vbank().get(v))
        .is_some_and(|v| v.get_space().get_name() == space)
}

/// The op that defines `vn` within the instruction's ops, if one does.
fn def_in(fd: &Funcdata, ops: &[OpId], vn: VarnodeId) -> Option<OpId> {
    ops.iter()
        .copied()
        .find(|&id| fd.obank().get(id).is_some_and(|o| o.get_out() == Some(vn)))
}

/// How the value a CSR writer stores was combined with the old CSR value: the
/// writer's value is followed back through copies, and an OR is a set, an AND a
/// clear. Returns the mode and the combining op, when there is one.
fn combine(fd: &Funcdata, ops: &[OpId], writer: OpId) -> (CsrWrite, Option<OpId>) {
    let mut cur = writer;
    for _ in 0..ops.len() {
        let Some(op) = fd.obank().get(cur) else {
            break;
        };
        match op.code() {
            OpCode::CPUI_COPY => match op.get_in(0).and_then(|vn| def_in(fd, ops, vn)) {
                Some(def) => cur = def,
                None => return (CsrWrite::Replace, None),
            },
            OpCode::CPUI_INT_OR => return (CsrWrite::Set, Some(cur)),
            OpCode::CPUI_INT_AND => return (CsrWrite::Clear, Some(cur)),
            _ => break,
        }
    }
    (CsrWrite::Replace, None)
}

/// Rewrite the CSR group of one instruction in place when the `riscvcsr` option is
/// on. `ops` is the instruction's op list; an op the rewrite destroys is removed
/// from it. Returns false, changing nothing, when the group is not a CSR access.
pub fn rewrite(fd: &mut Funcdata, ops: &mut Vec<OpId>) -> bool {
    if !fd.get_arch().unlace_options.get::<RiscvCsr>().0 {
        return false;
    }
    let mut csr_reads = 0usize;
    let mut csr_writer: Option<OpId> = None;
    let mut csr_vn: Option<VarnodeId> = None;
    let mut rd_writer: Option<OpId> = None;
    let mut rd_out: Option<VarnodeId> = None;
    let mut csr_temps: Vec<VarnodeId> = Vec::new();
    for &id in ops.iter() {
        let Some(op) = fd.obank().get(id) else {
            return false;
        };
        let out = op.get_out();
        let csr_in = (0..op.num_input())
            .filter_map(|slot| op.get_in(slot))
            .find(|&vn| in_space(fd, Some(vn), "csreg"));
        if csr_in.is_some() {
            csr_reads += 1;
            csr_vn = csr_vn.or(csr_in);
        }
        if in_space(fd, out, "csreg") {
            csr_writer = Some(id);
            csr_vn = csr_vn.or(out);
        } else if csr_in.is_some() {
            csr_temps.extend(out);
        }
        let rd = out.filter(|_| in_space(fd, out, "register"));
        if rd
            .and_then(|v| fd.vbank().get(v))
            .is_some_and(|v| v.get_offset() != 0)
        {
            rd_writer = Some(id);
            rd_out = rd;
        }
    }
    if csr_reads == 0 && csr_writer.is_none() {
        return false;
    }
    let Some((csr_offset, csr_size)) = csr_vn
        .and_then(|v| fd.vbank().get(v))
        .map(|v| (v.get_offset(), v.get_size()))
    else {
        return false;
    };
    // The csreg space holds each CSR at its number times the register size.
    let csr_number = csr_offset / csr_size.max(1) as u64;
    let (mode, combining) = match csr_writer {
        Some(w) => combine(fd, ops, w),
        None => (CsrWrite::Replace, None),
    };
    let effects = CsrEffects {
        writes_csr: csr_writer.is_some(),
        rd_gets_old: rd_writer.is_some() && csr_reads > 0,
        write: mode,
    };
    let Some(form) = classify(effects) else {
        return false;
    };
    let Some(target) = csr_writer.or(rd_writer) else {
        return false;
    };
    if csr_writer.is_some() && rd_writer.is_some() && rd_writer == ops.first().copied() {
        return false;
    }
    // The operand: for a set or clear, the combining op's input that is not the
    // old CSR value (through ~x for a clear, which is the csrc argument x).
    // Otherwise the writer's first input that is not csreg or an old-value copy.
    let operand = match (csr_writer, combining) {
        (_, Some(c)) => fd.obank().get(c).and_then(|cop| {
            (0..cop.num_input())
                .filter_map(|slot| cop.get_in(slot))
                .find(|&vn| !csr_temps.contains(&vn) && !in_space(fd, Some(vn), "csreg"))
        }),
        (Some(w), None) => fd.obank().get(w).and_then(|wop| {
            (0..wop.num_input())
                .filter_map(|slot| wop.get_in(slot))
                .find(|&vn| !csr_temps.contains(&vn) && !in_space(fd, Some(vn), "csreg"))
        }),
        (None, None) => None,
    }
    .map(
        |vn| match (mode, def_in(fd, ops, vn).and_then(|d| fd.obank().get(d))) {
            (CsrWrite::Clear, Some(def)) if def.code() == OpCode::CPUI_INT_NEGATE => {
                def.get_in(0).unwrap_or(vn)
            }
            _ => vn,
        },
    );
    let id_vn = fd.new_constant(4, u64::from(builtin(form)));
    let csr_const = fd.new_constant(4, csr_number);
    let mut inputs = vec![id_vn, csr_const];
    inputs.extend(operand);
    let mut destroyed = None;
    if let Some(w) = csr_writer {
        if let Some(r) = rd_writer {
            fd.op_unset_output(r);
            fd.op_destroy(r);
            destroyed = Some(r);
        }
        fd.op_unset_output(w);
        fd.op_set_opcode_code(w, OpCode::CPUI_CALLOTHER);
        if fd.op_set_all_input(w, &inputs).is_err() {
            return false;
        }
        if let Some(out) = rd_out
            && fd.op_set_output(w, out).is_err()
        {
            return false;
        }
    } else {
        fd.op_set_opcode_code(target, OpCode::CPUI_CALLOTHER);
        if fd.op_set_all_input(target, &inputs).is_err() {
            return false;
        }
    }
    if let Some(r) = destroyed {
        ops.retain(|&o| o != r);
    }
    true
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
