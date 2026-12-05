//! (unlace) A return value the function also branches on, indexes with or stores (option
//! `retshareduse`, P4).
//!
//! `Funcdata::onlyOpUse` (funcdata_varnode.cc:1851) scores a RETURN trial by walking every
//! use of the register's value forward, and a branch, a LOAD or a STORE anywhere on that walk
//! refuses the trial: a register the function also branches on, addresses memory with or
//! writes to memory is taken for a scratch value, not for something returned. Optimized code
//! returns exactly such values. A counter that is compared to end its loop and then returned
//! (`for (i = 0; i < n; i++) if (a[i] == -1) break; return i;`), a running maximum compared
//! at every step (`if (a[i] > m) m = a[i]; return m;`), a value loaded, incremented and
//! stored back (`return a[3]++;`) and an accumulator that also indexes all fail the test,
//! and the function prints `void` with its result dropped.
//!
//! `branch` lets a branch that tests the value (a compare of it, read by a CBRANCH) stand;
//! `on` also lets a LOAD or a STORE read it. Either way only a RETURN trial is scored so:
//! an argument trial keeps every refusal, and a value that reaches a CALL, or is not
//! realistic at the RETURN (`AncestorRealistic`), still fails. The price is a `void`
//! function whose scratch register happens to survive to the RETURN printing a return value
//! nothing reads; the other choice drops a real result, which a caller reads.

use unlace_base::space::spacetype;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// The value of option `retshareduse`: upstream's test, branches only, or branches, loads
/// and stores; each of the last two on register-allocated functions only, or on every
/// function (`-all`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetSharedUse {
    Off,
    Branch,
    On,
    BranchAll,
    OnAll,
}

impl crate::optionset::UnlaceOption for RetSharedUse {
    const NAME: &'static str = "retshareduse";
    crate::unlace_option_id!();

    fn unset() -> Self {
        RetSharedUse::Off
    }

    fn shipped() -> Self {
        RetSharedUse::Off
    }

    fn parse(value: &str) -> unlace_base::error::UnlaceResult<(Self, String)> {
        let (choice, what) = match value.trim() {
            "off" => (RetSharedUse::Off, "refuses"),
            "branch" => (RetSharedUse::Branch, "of a register-allocated function keeps one a branch tests"),
            "on" => (RetSharedUse::On, "of a register-allocated function keeps one a branch, a load or a store uses"),
            "branch-all" => (RetSharedUse::BranchAll, "keeps one a branch tests"),
            "on-all" => (RetSharedUse::OnAll, "keeps one a branch, a load or a store uses"),
            other => {
                return Err(unlace_base::error::UnlaceError::parse(format!(
                    "retshareduse: expected off, branch, on, branch-all or on-all, got {other:?}"
                )));
            }
        };
        Ok((choice, format!("a return value also used by the function {what}")))
    }
}

/// Whether the option exempts `op`, a use of `vn` met by the walk that scores `opmatch`'s
/// trial, from refusing it.
#[doc(hidden)]
pub fn shared_use(data: &Funcdata, opmatch: OpId, op: OpId, _vn: VarnodeId) -> bool {
    let level = data.get_arch().unlace_options.get::<RetSharedUse>();
    if level == RetSharedUse::Off {
        return false;
    }
    let obank = data.obank();
    if obank.get(opmatch).map(|o| o.code()) != Some(OpCode::CPUI_RETURN) {
        return false;
    }
    let wide = matches!(level, RetSharedUse::On | RetSharedUse::OnAll);
    let applies = match obank.get(op).map(|o| o.code()) {
        Some(OpCode::CPUI_CBRANCH) => true,
        Some(OpCode::CPUI_LOAD | OpCode::CPUI_STORE) => wide,
        _ => false,
    };
    applies && (matches!(level, RetSharedUse::BranchAll | RetSharedUse::OnAll) || register_allocated(data))
}

/// Whether `data` keeps its values in registers: nothing it stores to the stack is more
/// than an input register put aside (an argument spilled, a callee-saved register
/// pushed). A function compiled without optimization keeps every local in a stack
/// slot (`mov dword [rbp-4], 0`) and leaves whatever it computed last in the return
/// register, so a value there that it also branches on or stores says nothing of a
/// return; optimized code leaves the register only to return it, or for want of
/// another use.
fn register_allocated(data: &Funcdata) -> bool {
    let (obank, vbank) = (data.obank(), data.vbank());
    if std::env::var_os("UNLACE_RETREC_TRACE").is_some() {
        let stores = obank.iter_code(OpCode::CPUI_STORE).count();
        let copies = obank
            .iter_code(OpCode::CPUI_COPY)
            .filter(|&op| {
                obank
                    .get(op)
                    .and_then(|o| o.get_out())
                    .and_then(|out| vbank.get(out))
                    .is_some_and(|v| v.get_space().get_type() == spacetype::IPTR_SPACEBASE)
            })
            .count();
        eprintln!("retshared {} stores {stores} stackcopies {copies}", data.get_name());
        for op in obank.iter_code(OpCode::CPUI_STORE) {
            let Some(o) = obank.get(op) else { continue };
            let mut chain = String::new();
            let mut cur = o.get_in(1);
            for _ in 0..8 {
                let Some(v) = cur.and_then(|c| vbank.get(c)) else { break };
                chain += &format!(
                    "[{} in={} sb={} const={}]",
                    v.get_size(),
                    v.is_input(),
                    v.is_spacebase(),
                    v.is_constant()
                );
                let Some(d) = v.get_def().and_then(|d| obank.get(d)) else { break };
                chain += &format!(" <-{:?}- ", d.code());
                cur = d.get_in(0);
            }
            eprintln!("retshared store addr {chain}");
        }
    }
    let input_register = |vn: VarnodeId| vbank.get(vn).is_some_and(|v| v.is_input() && !v.is_constant());
    for op in obank.iter_code(OpCode::CPUI_STORE) {
        let Some(o) = obank.get(op).filter(|o| !o.is_dead()) else {
            continue;
        };
        if let (Some(addr), Some(value)) = (o.get_in(1), o.get_in(2))
            && stack_address(data, addr, 8)
            && !input_register(value)
        {
            return false;
        }
    }
    for op in obank.iter_code(OpCode::CPUI_COPY) {
        let Some(o) = obank.get(op).filter(|o| !o.is_dead()) else {
            continue;
        };
        let in_stack = o
            .get_out()
            .and_then(|out| vbank.get(out))
            .is_some_and(|v| v.get_space().get_type() == spacetype::IPTR_SPACEBASE);
        if in_stack && !o.get_in(0).is_some_and(input_register) {
            return false;
        }
    }
    true
}

/// Whether `vn` is the entry stack pointer plus other terms, through at most `depth` ops.
fn stack_address(data: &Funcdata, vn: VarnodeId, depth: u32) -> bool {
    let Some(v) = data.vbank().get(vn) else {
        return false;
    };
    if v.is_spacebase() && v.is_input() {
        return true;
    }
    if depth == 0 {
        return false;
    }
    let Some(def) = v.get_def().and_then(|d| data.obank().get(d)) else {
        return false;
    };
    match def.code() {
        OpCode::CPUI_INT_ADD | OpCode::CPUI_PTRADD | OpCode::CPUI_PTRSUB | OpCode::CPUI_INT_SUB => {
            (0..def.num_input())
                .filter_map(|i| def.get_in(i))
                .any(|i| stack_address(data, i, depth - 1))
        }
        OpCode::CPUI_COPY | OpCode::CPUI_CAST => def
            .get_in(0)
            .is_some_and(|i| stack_address(data, i, depth - 1)),
        _ => false,
    }
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.retshareduse_shared_use = Some(shared_use);
}
