//! (unlace #871) Option `callargalias`: a stack slot that a call's pointer argument may
//! reach stays aliased up to the next mapped stack symbol above that pointer.
//!
//! The per-call INDIRECT on an unmapped field survives only when the alias test says the
//! slot is reachable. The window test alone ignores pointers, so a struct whose address is
//! passed to a call loses the guard. The callee's access extent is not in the binary, so the
//! pointed-to object is taken to end at the next mapped local symbol: a heuristic. Default off.

use unlace_base::error::UnlaceResult;

/// (unlace) Option `callargalias`: keep a call-argument pointer's unmapped slots aliased
/// (default off).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallArgAlias(pub bool);

impl crate::optionset::UnlaceOption for CallArgAlias {
    const NAME: &'static str = "callargalias";
    crate::unlace_option_id!();

    fn unset() -> Self {
        CallArgAlias(false)
    }

    fn shipped() -> Self {
        CallArgAlias(false)
    }

    fn parse(value: &str) -> UnlaceResult<(Self, String)> {
        let on = crate::options::on_or_off(value)?;
        let state = if on { "on" } else { "off" };
        Ok((
            CallArgAlias(on),
            format!("Call-argument stack alias turned {state}"),
        ))
    }
}
