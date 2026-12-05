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

use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// The value of option `retshareduse`: upstream's test, branches only, or branches, loads
/// and stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetSharedUse {
    Off,
    Branch,
    On,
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
            "branch" => (RetSharedUse::Branch, "keeps one a branch tests"),
            "on" => (RetSharedUse::On, "keeps one a branch, a load or a store uses"),
            other => {
                return Err(unlace_base::error::UnlaceError::parse(format!(
                    "retshareduse: expected off, branch or on, got {other:?}"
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
    match obank.get(op).map(|o| o.code()) {
        Some(OpCode::CPUI_CBRANCH) => true,
        Some(OpCode::CPUI_LOAD | OpCode::CPUI_STORE) => level == RetSharedUse::On,
        _ => false,
    }
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.retshareduse_shared_use = Some(shared_use);
}
