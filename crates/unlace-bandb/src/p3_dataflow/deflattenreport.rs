//! Report-only action for option `deflatten`: prints the state-to-case map of each
//! flattened (OLLVM / Themida) dispatcher in a function.
//!
//! Runs in the schedule right after `ActionSccpFold`, so after heritage. The warning
//! logic lives in `unlace_middle::deflatten::warn`. This action only keeps it to one
//! report per function: the schedule may repeat the `unreachable` group, and a
//! function must not print its dispatcher twice. Changes no block, op or varnode.

use std::collections::BTreeSet;

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::funcdata::Funcdata;

/// The action. `reported` holds the entry address of every function already reported.
pub struct ActionDeflattenReport {
    base: ActionBase,
    reported: BTreeSet<u64>,
}

impl ActionDeflattenReport {
    pub fn boxed(g: impl Into<String>) -> Box<dyn Action> {
        Box::new(ActionDeflattenReport {
            base: ActionBase::new(0, "deflattenreport", g),
            reported: BTreeSet::new(),
        })
    }
}

impl Action for ActionDeflattenReport {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Action>> {
        if !grouplist.contains(self.get_group()) {
            return None;
        }
        Some(Box::new(ActionDeflattenReport {
            base: self.base.clone(),
            reported: self.reported.clone(),
        }))
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        let entry = data.get_address().get_offset();
        if !self.reported.insert(entry) {
            return 0;
        }
        unlace_middle::deflatten::warn(data);
        0
    }
}
