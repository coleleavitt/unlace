//! (unlace `riscvcsr`) One RISC-V CSR access as `riscv_*_csr` user ops, with the
//! CSR number as the first operand.
//!
//! `riscv.csr.sinc` writes the CSR directly: `csrrs rd,csr,rs1` is
//! `oldcsr = csr; csr = oldcsr | rs1; rd = oldcsr`, and `csrr` is `rd = csr`.
//! The `csreg` space has no CALLOTHER to rename, so `rewrite` finds the op that
//! reads the CSR and the op that writes it, classifies the access with
//! `classify`, and rewrites both ops in place, without deleting any op:
//!
//! - the read becomes `riscv_read_csr(csr)`, keeping its output (rd or a temporary);
//! - the write becomes a user op with no output, `riscv_write_csr`,
//!   `riscv_set_csr` or `riscv_clear_csr`, with the value it stores (or, for a
//!   set or clear, the mask) as its second operand.
//!
//! So a read-modify-write access (csrrs, csrrc, csrrw) lowers to two user ops, the
//! read and then the write, rather than the single `riscv_read_set_csr` form. The
//! `riscvcsr` option turns this on; the default leaves the csreg reads and writes as
//! they lift.

/// (unlace) With `UNLACE_RISCVCSR_TRACE` set, say on stderr each op the CSR rewrite sees.
macro_rules! trace {
    ($($arg:tt)*) => {
        if unlace_base::env::var_os("UNLACE_RISCVCSR_TRACE").is_some() {
            eprintln!("riscvcsr: {}", format_args!($($arg)*));
        }
    };
}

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

fn describe(fd: &Funcdata, vn: VarnodeId) -> String {
    match fd.vbank().get(vn) {
        Some(v) => format!(
            "{}:{:#x}:{}",
            v.get_space().get_name(),
            v.get_offset(),
            v.get_size()
        ),
        None => String::from("?"),
    }
}

fn in_space(fd: &Funcdata, vn: Option<VarnodeId>, space: &str) -> bool {
    vn.and_then(|v| fd.vbank().get(v))
        .is_some_and(|v| v.get_space().get_name() == space)
}

/// Whether two varnodes name the same location (space, offset and size).
fn same_loc(fd: &Funcdata, a: VarnodeId, b: VarnodeId) -> bool {
    match (fd.vbank().get(a), fd.vbank().get(b)) {
        (Some(x), Some(y)) => {
            x.get_space().get_index() == y.get_space().get_index()
                && x.get_offset() == y.get_offset()
                && x.get_size() == y.get_size()
        }
        _ => false,
    }
}

/// Whether the op-list reads `out` only in ops that write register x0 (offset 0), and
/// at least one reads it, or no op reads a temporary: the read is then dead.
fn feeds_only_x0(fd: &Funcdata, ops: &[OpId], out: VarnodeId) -> bool {
    let mut readers = 0usize;
    for &id in ops {
        let Some(op) = fd.obank().get(id) else {
            return false;
        };
        let reads =
            (0..op.num_input()).any(|slot| op.get_in(slot).is_some_and(|vn| same_loc(fd, vn, out)));
        if !reads {
            continue;
        }
        readers += 1;
        let x0 = op.get_out().is_some_and(|o| {
            in_space(fd, Some(o), "register")
                && fd.vbank().get(o).is_some_and(|v| v.get_offset() == 0)
        });
        if !x0 {
            return false;
        }
    }
    if readers == 0 {
        // A temporary no op of the instruction reads never leaves it: the read is dead.
        return in_space(fd, Some(out), "unique");
    }
    true
}

/// The last op of the instruction that defines the location of `vn`.
fn def_in(fd: &Funcdata, ops: &[OpId], vn: VarnodeId) -> Option<OpId> {
    ops.iter().copied().rev().find(|&id| {
        fd.obank()
            .get(id)
            .and_then(|o| o.get_out())
            .is_some_and(|out| same_loc(fd, out, vn))
    })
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

/// Rewrite the CSR access of one instruction in place when the `riscvcsr` option is
/// on: the op that reads the CSR becomes `riscv_read_csr` and keeps its output, and
/// the op that writes it becomes a no-output write user op. Nothing is deleted, so
/// the instruction's op list is unchanged. Returns false, changing nothing, when the
/// instruction is not a CSR access this rewrite models.
pub fn rewrite(fd: &mut Funcdata, ops: &[OpId]) -> bool {
    if !fd.get_arch().unlace_options.get::<RiscvCsr>().0 {
        return false;
    }
    if unlace_base::env::var_os("UNLACE_RISCVCSR_TRACE").is_some() {
        for &id in ops {
            if let Some(op) = fd.obank().get(id) {
                let outs = op.get_out().map_or(String::from("-"), |v| describe(fd, v));
                let ins: Vec<String> = (0..op.num_input())
                    .map(|slot| {
                        op.get_in(slot)
                            .map_or(String::from("-"), |v| describe(fd, v))
                    })
                    .collect();
                trace!("{:?} out={} in=[{}]", op.code(), outs, ins.join(", "));
            }
        }
    }
    let mut csr_writer: Option<OpId> = None;
    let mut read_op: Option<OpId> = None;
    let mut csr_vn: Option<VarnodeId> = None;
    for &id in ops {
        let Some(op) = fd.obank().get(id) else {
            return false;
        };
        let out = op.get_out();
        let csr_in = (0..op.num_input())
            .filter_map(|slot| op.get_in(slot))
            .find(|&vn| in_space(fd, Some(vn), "csreg"));
        if in_space(fd, out, "csreg") {
            if csr_writer.is_some() {
                return false;
            }
            csr_writer = Some(id);
            csr_vn = csr_vn.or(out);
        } else if let Some(vn) = csr_in {
            csr_vn = csr_vn.or(Some(vn));
            // A read whose result goes to x0 is the copy csrw lowers to: it is dead,
            // so it stays as it lifted.
            let to_x0 = out.is_some_and(|o| feeds_only_x0(fd, ops, o))
                || (in_space(fd, out, "register")
                    && out
                        .and_then(|o| fd.vbank().get(o))
                        .is_some_and(|v| v.get_offset() == 0));
            if !to_x0 {
                if read_op.is_some() {
                    return false;
                }
                read_op = Some(id);
            }
        }
    }
    if read_op.is_none() && csr_writer.is_none() {
        return false;
    }
    if let (Some(r), Some(w)) = (read_op, csr_writer) {
        // The read must come before the write it feeds.
        let position = |x: OpId| ops.iter().position(|&o| o == x);
        if position(r) >= position(w) {
            return false;
        }
    }
    let Some(csr_vn) = csr_vn else {
        return false;
    };
    let Some((csr_offset, csr_size)) = fd
        .vbank()
        .get(csr_vn)
        .map(|v| (v.get_offset(), v.get_size()))
    else {
        return false;
    };
    // The csreg space holds each CSR at its number times the register size.
    let csr_number = csr_offset / (csr_size.max(1) as u64);
    // The old CSR value, as the read produced it: never the operand of a write.
    let old_value: Vec<VarnodeId> = read_op
        .and_then(|r| fd.obank().get(r))
        .and_then(|o| o.get_out())
        .filter(|&o| !in_space(fd, Some(o), "register"))
        .into_iter()
        .collect();
    // The write must not read the value the read just produced (rd and rs1 share a
    // register, as in csrrw a0, csr, a0): the order is then not modelled, so leave it.
    let (mode, combining) = match csr_writer {
        Some(w) => combine(fd, ops, w),
        None => (CsrWrite::Replace, None),
    };
    let write_form = csr_writer.and_then(|_| {
        classify(CsrEffects {
            writes_csr: true,
            rd_gets_old: false,
            write: mode,
        })
    });
    // The write's operand: for a set or clear, the combining op's input that is
    // not the old value (through ~x for a clear, which is the csrc argument x);
    // otherwise the writer's first input that is not csreg or the old value.
    let f: &Funcdata = fd;
    let operand = match (csr_writer, combining) {
        (_, Some(c)) => f.obank().get(c).and_then(|cop| {
            (0..cop.num_input())
                .filter_map(|slot| cop.get_in(slot))
                .find(|&vn| {
                    !in_space(f, Some(vn), "csreg")
                        && !old_value.iter().any(|&t| same_loc(f, t, vn))
                })
        }),
        (Some(w), None) => f.obank().get(w).and_then(|wop| {
            (0..wop.num_input())
                .filter_map(|slot| wop.get_in(slot))
                .find(|&vn| {
                    !in_space(f, Some(vn), "csreg")
                        && !old_value.iter().any(|&t| same_loc(f, t, vn))
                })
        }),
        (None, None) => None,
    };
    if operand.is_some_and(|v| {
        read_op
            .and_then(|r| fd.obank().get(r))
            .and_then(|o| o.get_out())
            .is_some_and(|t| same_loc(fd, t, v))
    }) {
        return false;
    }
    if let Some(r) = read_op {
        let read_id = fd.new_constant(4, u64::from(builtin(CsrForm::Read)));
        let csr_const = fd.new_constant(4, csr_number);
        fd.op_set_opcode_code(r, OpCode::CPUI_CALLOTHER);
        if fd.op_set_all_input(r, &[read_id, csr_const]).is_err() {
            return false;
        }
    }
    if let (Some(w), Some(form)) = (csr_writer, write_form) {
        let id = fd.new_constant(4, u64::from(builtin(form)));
        let csr_const = fd.new_constant(4, csr_number);
        let mut inputs = vec![id, csr_const];
        inputs.extend(operand);
        fd.op_unset_output(w);
        fd.op_set_opcode_code(w, OpCode::CPUI_CALLOTHER);
        if fd.op_set_all_input(w, &inputs).is_err() {
            return false;
        }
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
