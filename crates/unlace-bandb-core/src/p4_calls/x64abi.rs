//! (unlace) The x86-64 integer argument registers and the convention a callee's
//! register reads select: System V (RDI, RSI, RDX, RCX, R8, R9) or Microsoft x64
//! (RCX, RDX, R8, R9). Nothing calls this yet: the register walk in
//! [`calleereginputs`](crate::calleereginputs) tracks only the x86-32 registers,
//! so this is the classification step the x86-64 extension will wire in, default
//! off.
//!
//! # The rule
//!
//! Arguments fill a convention's register table in order, so a callee that takes
//! `n` register arguments reads exactly the first `n` entries, and only those, before
//! writing them. The two tables start with different registers: System V with RDI,
//! Microsoft with RCX. Microsoft never passes an argument in RDI or RSI (both are
//! callee-saved there), so a read set that contains RDI names System V and a read
//! set without RDI or RSI can only name Microsoft. A set that is not exactly a
//! prefix of its convention's table names no convention and is declined.
//!
//! A callee that saves a register (a push or a prologue store) does not read it;
//! the walk must keep those out of the set it passes here, as it already does on
//! x86-32.

/// RDI, the first System V argument.
pub const RDI: u16 = 1 << 0;
/// RSI, the second System V argument.
pub const RSI: u16 = 1 << 1;
/// RDX, the third System V argument and the second Microsoft argument.
pub const RDX: u16 = 1 << 2;
/// RCX, the fourth System V argument and the first Microsoft argument.
pub const RCX: u16 = 1 << 3;
/// R8, the fifth System V argument and the third Microsoft argument.
pub const R8: u16 = 1 << 4;
/// R9, the sixth System V argument and the fourth Microsoft argument.
pub const R9: u16 = 1 << 5;

/// The tracked registers by bit: bit `i` of a read set is `REGISTERS[i]`.
pub const REGISTERS: [&str; 6] = ["RDI", "RSI", "RDX", "RCX", "R8", "R9"];

/// The System V integer argument registers, in argument order.
pub const SYSV_ARGUMENTS: [u16; 6] = [RDI, RSI, RDX, RCX, R8, R9];

/// The Microsoft x64 integer argument registers, in argument order.
pub const MS_ARGUMENTS: [u16; 4] = [RCX, RDX, R8, R9];

/// The calling convention a callee's register reads name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Convention {
    /// The System V AMD64 ABI (gcc and clang on non-Windows targets).
    SysV,
    /// The Microsoft x64 convention (Windows targets).
    Microsoft,
}

/// The convention a callee's read set names, with how many register arguments it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArgumentModel {
    /// The convention the read set is a prefix of.
    pub convention: Convention,
    /// The number of register arguments, between 1 and the table's length.
    pub count: u8,
}

/// The convention and argument count of a callee that reads the registers in
/// `read` (a bit set over [`REGISTERS`]) before writing them. `None` when the set
/// is empty or is not exactly a prefix of either convention's table.
pub fn classify(read: u16) -> Option<ArgumentModel> {
    if read & RDI != 0 {
        prefix_count(read, &SYSV_ARGUMENTS).map(|count| ArgumentModel {
            convention: Convention::SysV,
            count,
        })
    } else {
        prefix_count(read, &MS_ARGUMENTS).map(|count| ArgumentModel {
            convention: Convention::Microsoft,
            count,
        })
    }
}

/// The length of `order`'s leading run that `read` covers, when `read` is exactly
/// that run: no register outside the run, and no gap inside it.
fn prefix_count(read: u16, order: &[u16]) -> Option<u8> {
    let mut mask = 0u16;
    let mut count = 0u8;
    for &reg in order {
        if read & reg == 0 {
            break;
        }
        mask |= reg;
        count += 1;
    }
    (count > 0 && read == mask).then_some(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sysv(count: u8) -> Option<ArgumentModel> {
        Some(ArgumentModel {
            convention: Convention::SysV,
            count,
        })
    }

    fn ms(count: u8) -> Option<ArgumentModel> {
        Some(ArgumentModel {
            convention: Convention::Microsoft,
            count,
        })
    }

    #[test]
    fn system_v_prefixes_are_counted_from_rdi() {
        assert_eq!(classify(RDI), sysv(1));
        assert_eq!(classify(RDI | RSI), sysv(2));
        assert_eq!(classify(RDI | RSI | RDX | RCX), sysv(4));
        assert_eq!(classify(RDI | RSI | RDX | RCX | R8 | R9), sysv(6));
    }

    #[test]
    fn microsoft_prefixes_are_counted_from_rcx() {
        assert_eq!(classify(RCX), ms(1));
        assert_eq!(classify(RCX | RDX), ms(2));
        assert_eq!(classify(RCX | RDX | R8), ms(3));
        assert_eq!(classify(RCX | RDX | R8 | R9), ms(4));
    }

    #[test]
    fn rdi_without_the_full_prefix_names_no_convention() {
        assert_eq!(classify(RDI | RCX), None);
        assert_eq!(classify(RDI | RDX | RCX), None);
    }

    #[test]
    fn gaps_and_non_prefixes_name_no_convention() {
        assert_eq!(classify(0), None);
        assert_eq!(classify(RSI), None);
        assert_eq!(classify(RDX), None);
        assert_eq!(classify(RDI | RDX), None);
        assert_eq!(classify(RCX | R8), None);
        assert_eq!(classify(RCX | RDX | RSI), None);
    }

    #[test]
    fn the_tables_are_disjoint_on_their_first_register() {
        assert_eq!(SYSV_ARGUMENTS[0], RDI);
        assert_eq!(MS_ARGUMENTS[0], RCX);
        assert!(MS_ARGUMENTS.iter().all(|&r| r & (RDI | RSI) == 0));
        assert_eq!(REGISTERS.len(), SYSV_ARGUMENTS.len());
    }
}
