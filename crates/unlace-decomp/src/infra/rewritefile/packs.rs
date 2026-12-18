//! Pattern packs that ship with unlace: `[[pattern]]` files compiled into the
//! binary, run by one rule of the default pools behind an option.
//!
//! `listidioms` (`packs/listidioms.toml`) finds the inline doubly-linked list
//! operations of Windows and Linux and prints each as the call the source
//! wrote: `InitializeListHead(h)`, `RemoveEntryList(e)`,
//! `InsertHeadList(h, e)` and `InsertTailList(h, e)` on a Windows target, and
//! `INIT_LIST_HEAD(h)`, `__list_del_entry(e)`, `list_add(e, h)` and
//! `list_add_tail(e, h)` elsewhere.

use std::collections::BTreeSet;

use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use super::{RewriteRule, parse_tables};
use crate::action::{ActionGroupList, Rule};
use crate::context::OpId;
use crate::funcdata::Funcdata;
use crate::userop::PATTERN_HELPERS;

const LISTIDIOMS: &str = include_str!("packs/listidioms.toml");

/// The Windows call of a list idiom and its Linux spelling, which takes the
/// entry before the head.
const LINUX_SPELLING: [(&str, &str); 4] = [
    ("call InitializeListHead(h)", "call INIT_LIST_HEAD(h)"),
    ("call RemoveEntryList(e)", "call __list_del_entry(e)"),
    ("call InsertHeadList(h, e)", "call list_add(e, h)"),
    ("call InsertTailList(h, e)", "call list_add_tail(e, h)"),
];

/// The patterns of a pack file, their helpers bound to the ids the
/// architecture registers ([`PATTERN_HELPERS`]).
fn pack(source: &str, group: &str) -> Vec<RewriteRule> {
    let groups = [("oppool1", group.to_string())];
    let mut rules = parse_tables(source, &groups, BTreeSet::new())
        .unwrap_or_else(|errors| panic!("a shipped pattern pack is refused: {errors:?}"));
    for rule in &mut rules {
        rule.bind_helper_ids(&PATTERN_HELPERS);
    }
    rules
}

/// (unlace) `listidioms`: the inline list operations as calls (option
/// `listidioms`, default off).
#[derive(Clone)]
pub struct RuleListIdioms {
    group: String,
    windows: Vec<RewriteRule>,
    linux: Vec<RewriteRule>,
}

impl RuleListIdioms {
    pub fn new(group: &str) -> Self {
        let mut linux_source = LISTIDIOMS.to_string();
        for (windows, linux) in LINUX_SPELLING {
            linux_source = linux_source.replace(windows, linux);
        }
        RuleListIdioms {
            group: group.to_string(),
            windows: pack(LISTIDIOMS, group),
            linux: pack(&linux_source, group),
        }
    }
}

impl Rule for RuleListIdioms {
    fn get_op_list(&self) -> Vec<OpCode> {
        let mut codes: Vec<OpCode> = self.windows.iter().flat_map(Rule::get_op_list).collect();
        codes.sort_by_key(|code| *code as u32);
        codes.dedup();
        codes
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        grouplist
            .contains(&self.group)
            .then(|| Box::new(self.clone()) as Box<dyn Rule>)
    }

    fn walks_far(&self) -> bool {
        true
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        let arch = data.get_arch();
        if !arch.unlace_options.get::<ListIdioms>().0 {
            return 0;
        }
        let windows = arch.windows_cspec || arch.image_windows_user;
        let rules = if windows {
            &mut self.windows
        } else {
            &mut self.linux
        };
        let code = data.obank().get(op).map(|o| o.code());
        for rule in rules.iter_mut() {
            if rule.get_op_list().first().copied() == code && rule.apply_op(op, data) != 0 {
                return 1;
            }
        }
        0
    }
}

crate::unlace_flag!(
    /// (unlace) Print the inline doubly-linked list operations as the calls
    /// the source wrote (option `listidioms`). See [`crate::rewritefile::packs`].
    ListIdioms,
    "listidioms",
    "inline list operations as calls",
    unset: false,
    shipped: false
);
