//! (unlace) At a call set up as variadic, a general-purpose argument register
//! the caller left holding nothing is a hole in the argument list, not its end.
//!
//! # The symptom
//!
//! ```text
//!   char *r = malloc(9);
//!   if (r) sprintf(r, "%08X", ~crc);      // clang -O2, glibc fortify
//!
//!   call malloc
//!   ...
//!   mov  %rax,%rdi
//!   mov  $9,%esi
//!   mov  %ebx,%ecx                       ; ~crc
//!   xor  %eax,%eax
//!   call sprintf                         ; a local copy: (s, objsz, fmt, ...)
//! ```
//!
//! clang emits glibc's fortified `sprintf` as a static function of the image
//! and folds the constant format into it, so the caller never writes `rdx`. Its
//! value at the call is the one `malloc` left, and the callee overwrites it
//! before any read. unlace printed `sprintf(r,9)`, dropped `~crc`, and with it
//! the whole CRC loop as dead code.
//!
//! # Why the argument is lost
//!
//! `calleedeadarg` marks a trial definitely not used when the callee writes the
//! register before reading it and the caller's value is a leftover call
//! result, and so does `checkInputTrialUse` when the value's ancestor is
//! unrealistic (killed by a call, say). `ParamListStandard::forceNoUse` then
//! makes every trial after it inactive. That fits a call whose argument list is fixed. A call set up as
//! variadic (SysV's `xor %eax,%eax`, recorded by
//! [`crate::calleereadarg::record_variadic_setups`]; a call of a function that
//! is variadic itself is not one) passes its variadic values
//! after the named parameters, and a named parameter a static callee does not
//! read is one the compiler leaves unset, which makes exactly this gap.
//!
//! # The rule
//!
//! At such a call, a general-purpose register trial either rule would mark
//! definitely not used is marked inactive
//! instead: a hole that `forceInactiveChain` fills when a later register is
//! active, with the same limit of two empty slots in a row, and drops when
//! nothing after it is. The call keeps its positions (`sprintf(r,9,v4,~crc)`,
//! as IDA prints it). Vector registers are left alone (`al` counts those), as
//! are stack trials and a prototype that is locked.
//!
//! A hole matters only before a register the callee reads, so a dead slot is
//! one only when the callee's body, as `calleedeadarg` probed it, reads one of
//! the call's later general-purpose register trials (`myspr`'s `va_start`
//! saves `rcx` and `r8`). gcc zeroes `al` before a call of a function declared
//! without a prototype too (`void rejected(); ... rejected();`), and there the
//! callee reads none of the registers the caller left holding earlier values,
//! so the list ends at the dead slot as at any other call.

use unlace_base::address::Address;
use unlace_base::types::int4;

use crate::calleedeadarg::FuncdataCalleedeadargExt;
use crate::dtype::type_class;
use crate::fspec::FuncCallSpecs;
use crate::funcdata::Funcdata;

/// Is trial `i` of call spec `idx` a hole of a variadic call rather than the
/// end of its argument list?
pub fn is_hole(data: &Funcdata, idx: int4, i: int4) -> bool {
    let fc = data.get_call_specs(idx);
    if fc.is_input_locked()
        || !fc.proto().has_model()
        || !data.unlace_readarg_vararg_calls().contains(&fc.get_op())
    {
        return false;
    }
    let active = fc.active_input();
    let t = active.get_trial(i);
    let Some(at) = general_position(fc, t.get_address(), t.get_size()) else {
        return false;
    };
    let probe = data
        .unlace_callee_entry_dead(fc.get_entry_address())
        .filter(|d| d.is_complete());
    (0..active.get_num_trials()).any(|j| {
        let u = active.get_trial(j);
        general_position(fc, u.get_address(), u.get_size()).is_some_and(|p| p > at)
            && probe.is_none_or(|d| d.proves_read(u.get_address(), u.get_size()))
    })
}

/// The position of the general-purpose argument register holding `addr` among
/// the model's, or `None` for any other storage.
fn general_position(fc: &FuncCallSpecs, addr: &Address, size: int4) -> Option<usize> {
    if addr.get_space().map(|s| s.get_name()) != Some("register") {
        return None;
    }
    fc.proto()
        .model()
        .input()
        .get_entry()
        .iter()
        .filter(|e| {
            e.get_type() == type_class::TYPECLASS_GENERAL && e.get_space().get_name() == "register"
        })
        .position(|e| e.justified_contain(addr, size) >= 0)
}
