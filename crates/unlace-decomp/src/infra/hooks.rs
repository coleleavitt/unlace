//! Embedder hooks into the default pipeline: extra rules for the rule pools
//! and callbacks at phase boundaries.
//!
//! [`HookRegistry`] lives on the [`Architecture`](crate::architecture::Architecture)
//! and is read by [`universal_sched_hooked`](crate::universalaction::universal_sched_hooked)
//! each time the universal tree is built.  An empty registry changes nothing:
//! no rule row and no leaf action is added.  There is no option; the `unlace`
//! crate exposes the registry to a library user as `unlace::unstable::hooks`.
//!
//! A phase boundary is one fixed schedule point per phase:
//!
//! | Phase | Point | Group of the leaf |
//! |---|---|---|
//! | P2 | after `start` (ops lifted, CFG built) | `base` |
//! | P3 | after `fullloop` reaches its fixed point | `analysis` |
//! | P4 | the same point | `protorecovery` |
//! | P5 | the same point | `typerecovery` |
//! | P6 | after `copymarker` (HighVariables merged) | `merge` |
//! | P7 | after the final `blockstructure` | `blockrecovery` |
//! | P8 | after the last structure pass, before `prototypewarnings` | `blockrecovery` |
//!
//! P1 ends before a function exists and P9 is the printer, so neither has a
//! point inside the action tree.  A leaf carries the group of its neighbours,
//! so a root that does not run a phase does not run its callbacks either, and
//! no callback runs on a jump-table recovery partial.  A restart of the
//! universal group runs the callbacks again.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use unlace_base::error::{UnlaceError, UnlaceResult};

use crate::action::{
    Action, ActionBase, ActionContext, ActionGroupList, ApplyResult, Rule, RuleState,
};
use crate::funcdata::Funcdata;
use crate::phases::UnlacePhase;
use crate::universalaction::{RuleRow, SchedNode, universal_sched};

/// A callback run at a phase boundary.
pub type PhaseCallback = Box<dyn FnMut(&mut Funcdata)>;

type PhaseCallbacks = Rc<RefCell<Vec<PhaseCallback>>>;

struct HookRule {
    after_group: String,
    state: RuleState,
    rule: Rc<dyn Rule>,
}

/// The rules and phase callbacks an embedder added to the default pipeline.
#[derive(Default)]
pub struct HookRegistry {
    rules: Vec<HookRule>,
    phases: BTreeMap<UnlacePhase, PhaseCallbacks>,
}

impl HookRegistry {
    /// Whether nothing is registered.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.phases.is_empty()
    }

    /// Whether a registered rule has the name `name`.
    pub fn has_rule(&self, name: &str) -> bool {
        self.rules.iter().any(|hook| hook.state.name == name)
    }

    /// Register `rule` behind the last rule of `after_group`, in the first
    /// pool of the schedule that holds a rule of that group.  `state` names
    /// the rule and gives the group that decides which roots keep it.
    ///
    /// Errors when no pool holds `after_group`, when a rule of the default
    /// tree or a registered one already has the name, or when `rule` does not
    /// clone for its own group.
    pub fn add_rule(
        &mut self,
        after_group: &str,
        state: RuleState,
        rule: Box<dyn Rule>,
    ) -> UnlaceResult<()> {
        let rows = rule_rows();
        if !rows.iter().any(|(_, group, _)| group == after_group) {
            return Err(UnlaceError::lowlevel(format!(
                "No rule pool holds the group: {after_group}"
            )));
        }
        if rows.iter().any(|(_, _, name)| *name == state.name) || self.has_rule(&state.name) {
            return Err(UnlaceError::lowlevel(format!(
                "A rule is already named: {}",
                state.name
            )));
        }
        let own = ActionGroupList::from_names([state.basegroup.as_str()]);
        if rule.clone_rule(&own).is_none() {
            return Err(UnlaceError::lowlevel(format!(
                "Rule {} does not clone for its group {}",
                state.name, state.basegroup
            )));
        }
        self.rules.push(HookRule {
            after_group: after_group.to_string(),
            state,
            rule: Rc::from(rule),
        });
        Ok(())
    }

    /// Register `callback` at the boundary of `phase`; callbacks of one phase
    /// run in registration order.  Errors for a phase with no point inside
    /// the action tree.
    pub fn on_phase(&mut self, phase: UnlacePhase, callback: PhaseCallback) -> UnlaceResult<()> {
        if boundary_group(phase).is_none() {
            return Err(UnlaceError::lowlevel(format!(
                "Phase {} has no boundary inside the action tree",
                phase.code()
            )));
        }
        self.phases
            .entry(phase)
            .or_default()
            .borrow_mut()
            .push(callback);
        Ok(())
    }

    /// Insert the registered rules into `pools`, given in schedule order.
    pub(crate) fn insert_rules(&self, pools: &mut [&mut Vec<RuleRow>]) {
        let mut anchors: Vec<&str> = Vec::new();
        for hook in &self.rules {
            if !anchors.contains(&hook.after_group.as_str()) {
                anchors.push(&hook.after_group);
            }
        }
        for anchor in anchors {
            let Some((pool, last)) = pools.iter_mut().find_map(|pool| {
                pool.iter()
                    .rposition(|row| row.group == anchor)
                    .map(|last| (pool, last))
            }) else {
                continue;
            };
            let rows = self
                .rules
                .iter()
                .filter(|hook| hook.after_group == anchor)
                .map(HookRule::row);
            pool.splice(last + 1..last + 1, rows);
        }
    }

    /// The schedule node for the boundary of `phase`.
    pub(crate) fn boundary(&self, phase: UnlacePhase) -> SchedNode {
        let (Some(group), Some(callbacks)) = (boundary_group(phase), self.phases.get(&phase))
        else {
            return SchedNode::Empty;
        };
        let callbacks = Rc::clone(callbacks);
        SchedNode::Action(Box::new(move || {
            Box::new(ActionPhaseHook {
                base: ActionBase::new(
                    0,
                    format!("phasehook_{}", phase.code().to_ascii_lowercase()),
                    group,
                ),
                callbacks: Rc::clone(&callbacks),
            })
        }))
    }
}

impl HookRule {
    fn row(&self) -> RuleRow {
        let rule = Rc::clone(&self.rule);
        let own = ActionGroupList::from_names([self.state.basegroup.as_str()]);
        RuleRow {
            name: Cow::Owned(self.state.name.clone()),
            group: Cow::Owned(self.state.basegroup.clone()),
            flags: self.state.flags,
            breakpoint: self.state.breakpoint,
            ctor: Rc::new(move || {
                rule.clone_rule(&own)
                    .expect("checked by HookRegistry::add_rule")
            }),
        }
    }
}

/// The group the boundary leaf of `phase` is scheduled under.
fn boundary_group(phase: UnlacePhase) -> Option<&'static str> {
    match phase {
        UnlacePhase::P2 => Some("base"),
        UnlacePhase::P3 => Some("analysis"),
        UnlacePhase::P4 => Some("protorecovery"),
        UnlacePhase::P5 => Some("typerecovery"),
        UnlacePhase::P6 => Some("merge"),
        UnlacePhase::P7 | UnlacePhase::P8 => Some("blockrecovery"),
        UnlacePhase::Infra | UnlacePhase::P0 | UnlacePhase::P1 | UnlacePhase::P9 => None,
    }
}

/// The groups a rule can be added behind, as `(pool, group)` in schedule
/// order: every group of the default tree's rule rows, with the first pool
/// that holds a rule of it, which is the pool [`HookRegistry::add_rule`] picks.
pub fn rule_groups() -> Vec<(&'static str, String)> {
    let mut groups: Vec<(&'static str, String)> = Vec::new();
    for (pool, group, _) in rule_rows() {
        if !groups.iter().any(|(_, known)| *known == group) {
            groups.push((pool, group));
        }
    }
    groups
}

/// The names of the default tree's rules. A rule is addressed by its name
/// (`option togglerule`, a breakpoint), so an added rule takes none of them.
pub fn rule_names() -> BTreeSet<String> {
    rule_rows().into_iter().map(|(_, _, name)| name).collect()
}

/// Every rule row of the default tree as `(pool, group, name)`, in schedule
/// order.
fn rule_rows() -> Vec<(&'static str, String, String)> {
    fn collect(node: &SchedNode, rows: &mut Vec<(&'static str, String, String)>) {
        match node {
            SchedNode::Pool { name, rules, .. } => rows.extend(
                rules
                    .iter()
                    .map(|row| (*name, row.group.to_string(), row.name.to_string())),
            ),
            SchedNode::Group { children, .. } | SchedNode::RestartGroup { children, .. } => {
                for child in children {
                    collect(child, rows);
                }
            }
            SchedNode::Settles(_, node) => collect(node, rows),
            SchedNode::Action(_) | SchedNode::Empty => {}
        }
    }
    let mut rows = Vec::new();
    collect(&universal_sched(None, None, Vec::new(), false), &mut rows);
    rows
}

/// The leaf action that runs the callbacks of one phase boundary.
struct ActionPhaseHook {
    base: ActionBase,
    callbacks: PhaseCallbacks,
}

impl Action for ActionPhaseHook {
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
        Some(Box::new(ActionPhaseHook {
            base: self.base.clone(),
            callbacks: Rc::clone(&self.callbacks),
        }))
    }
    fn apply(&mut self, data: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        if data.is_jumptable_recovery_on() {
            return 0;
        }
        for callback in self.callbacks.borrow_mut().iter_mut() {
            callback(data);
        }
        0
    }
}

crate::unlace_arch_table!(HookRegistry);

/// Register `rule` on the architecture's registry ([`HookRegistry::add_rule`]).
fn add_rule_to(
    tables: &mut crate::archstate::ArchTables,
    after_group: &str,
    state: RuleState,
    rule: Box<dyn Rule>,
) -> UnlaceResult<()> {
    tables
        .get_mut::<HookRegistry>()
        .add_rule(after_group, state, rule)
}

/// Register `callback` on the architecture's registry ([`HookRegistry::on_phase`]).
fn on_phase_of(
    tables: &mut crate::archstate::ArchTables,
    phase: UnlacePhase,
    callback: PhaseCallback,
) -> UnlaceResult<()> {
    tables.get_mut::<HookRegistry>().on_phase(phase, callback)
}

/// Fill this module's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.hooks_add_rule = Some(add_rule_to);
    hooks.hooks_on_phase = Some(on_phase_of);
}
