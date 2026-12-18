//! A `stack <func>::<offset> <decl>` local whose slot the decompile promoted
//! into registers.
//!
//! The directive maps a name-locked Symbol over the slot before the decompile
//! (`assertions::apply_stack`), which names the variable whenever a varnode
//! still lives there. When simplification forwarded every store into the slot
//! to its loads, no varnode is left to link: the Symbol is declared, no
//! variable carries it, and the name was dropped without a word. The value
//! lives on in a variable whose stack homes (`varsources::high_stack_homes`,
//! the storage simplification removed included) still list the slot, so that
//! variable takes the name. A slot no variable holds, or several hold, is
//! reported instead.

use unlace_base::types::int4;
use unlace_decomp::context::HighVariableId;
use unlace_decomp::funcdata::Funcdata;

/// What became of a `stack` directive's local after a decompile.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Binding {
    /// A variable carries the declared name: the Symbol linked.
    Linked,
    /// No variable carries it, and the one variable holding the slot's value
    /// prints under this name.
    Promoted(String),
    /// Nothing can carry it; the reason.
    Unbound(String),
}

/// How the local `name` declared at the signed stack `offset` bound in `fd`.
pub(crate) fn binding(fd: &Funcdata, offset: i64, name: &str) -> Binding {
    let highs: Vec<HighVariableId> = fd.high_bank().iter().map(|(id, _)| id).collect();
    if highs
        .iter()
        .any(|&id| fd.high_bank().get(id).and_then(|h| h.unlace_name()) == Some(name))
    {
        return Binding::Linked;
    }
    let holders: Vec<(HighVariableId, Vec<(i64, int4)>)> = highs
        .into_iter()
        .filter(|&id| !name_locked(fd, id))
        .map(|id| (id, unlace_decomp::varsources::high_stack_homes(fd, id)))
        .filter(|(_, homes)| homes.iter().any(|(off, _)| *off == offset))
        .collect();
    let chosen: Vec<HighVariableId> = match holders.len() {
        0 => {
            return Binding::Unbound(format!(
                "no variable of this function lives at stack {}: the slot is unused here, or \
                 its value never reaches a printed variable",
                signed(offset)
            ));
        }
        1 => vec![holders[0].0],
        _ => holders
            .iter()
            .filter(|(_, homes)| homes.len() == 1)
            .map(|(id, _)| *id)
            .collect(),
    };
    match chosen.as_slice() {
        [high] => match printed(fd, *high) {
            Some(printed) => Binding::Promoted(printed),
            None => Binding::Unbound("the variable holding the slot has no printed name".into()),
        },
        _ => {
            let names: Vec<String> = holders
                .iter()
                .filter_map(|(id, _)| printed(fd, *id))
                .collect();
            Binding::Unbound(format!(
                "the slot at stack {} holds {} variables ({}); name the one meant with `name`",
                signed(offset),
                holders.len(),
                names.join(", ")
            ))
        }
    }
}

/// Is any instance of `high` name-locked (a local another directive or the
/// debug info named)?
fn name_locked(fd: &Funcdata, high: HighVariableId) -> bool {
    let Some(h) = fd.high_bank().get(high) else {
        return true;
    };
    (0..h.num_instances()).any(|i| {
        fd.vbank()
            .get(h.get_instance(i))
            .is_none_or(|v| v.is_name_lock())
    })
}

/// The name `high` prints under.
fn printed(fd: &Funcdata, high: HighVariableId) -> Option<String> {
    unlace_decomp::libcnames::shown_number(fd, high)
        .or_else(|| fd.high_bank().get(high).and_then(|h| h.unlace_name()))
        .map(str::to_string)
}

fn signed(offset: i64) -> String {
    if offset < 0 {
        format!("-{:#x}", offset.unsigned_abs())
    } else {
        format!("{offset:#x}")
    }
}
