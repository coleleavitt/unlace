//! (unlace `ctcheck`) Report-only constant-time check: a secret value reaches a
//! conditional branch, a memory address or a shift amount.
//!
//! Modelled on the archived research decompiler's `ct_violation.rs`
//! (`detect_ct_violations`). The secret sources are the function's parameters whose name
//! contains `key`, `secret`, `nonce` or `priv`, plus any parameter names given in the
//! option value. Taint flows forward over the live ops as in [`crate::taintcheck`], and a
//! tainted input at a sink gets a warning comment at that op.
//!
//! Limits: memory is not tracked, the seed is the parameter's entry value only, and a hit
//! is a candidate for review rather than a proven timing leak. The check changes no code or
//! type, only adds warnings, and runs only under option `ctcheck` (default off).

use std::collections::BTreeMap;

use unlace_base::address::Address;
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_num::opcodes::OpCode;

use crate::context::VarnodeId;
use crate::funcdata::Funcdata;
use crate::optionset::UnlaceOption;

/// (unlace) Report secret-dependent branches, addresses and shifts (option `ctcheck`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CtCheck {
    /// Whether the check runs at all: `on`, or a name list (which implies `on`).
    pub enabled: bool,
    /// Parameter names the user declares secret, on top of the name heuristic.
    pub names: Vec<String>,
}

impl UnlaceOption for CtCheck {
    const NAME: &'static str = "ctcheck";
    crate::unlace_option_id!();

    fn unset() -> Self {
        CtCheck {
            enabled: false,
            names: Vec::new(),
        }
    }

    fn shipped() -> Self {
        CtCheck::unset()
    }

    fn parse(value: &str) -> UnlaceResult<(Self, String)> {
        let text = value.trim();
        let (enabled, names) = match text.to_ascii_lowercase().as_str() {
            "off" | "0" | "false" => (false, Vec::new()),
            "" | "on" | "1" | "true" => (true, Vec::new()),
            _ => {
                let mut names = Vec::new();
                for raw in text.split(',') {
                    let name = raw.trim();
                    let valid = !name.is_empty()
                        && name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$'));
                    if !valid {
                        return Err(UnlaceError::lowlevel(format!(
                            "ctcheck: expected `off`, `on` or a comma-separated list of parameter names, got `{text}`"
                        )));
                    }
                    names.push(name.to_string());
                }
                (true, names)
            }
        };
        let state = if !enabled {
            "off"
        } else if names.is_empty() {
            "on"
        } else {
            "on, with named secret parameters"
        };
        Ok((
            CtCheck { enabled, names },
            format!("ctcheck turned {state}"),
        ))
    }
}

/// Name fragments that mark a parameter as secret.
const SECRET_STEMS: &[&str] = &["key", "secret", "nonce", "priv"];

/// Is the parameter `name` a secret source: an exact match of a listed name, or a name whose
/// lower-case form contains a secret stem.
pub fn is_secret_name(name: &str, listed: &[String]) -> bool {
    if listed.iter().any(|l| l == name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    SECRET_STEMS.iter().any(|stem| lower.contains(stem))
}

/// One live op as the check reads it: the sink it feeds (a description and the input slot
/// that is sensitive), its output, and its inputs in slot order.
pub struct CtStep<'a, V> {
    pub sink: Option<(&'static str, usize)>,
    pub out: Option<V>,
    pub ins: &'a [Option<V>],
}

/// A secret-to-sink flow: the sink op's index, the parameter it traces to and what it feeds.
#[derive(Debug, PartialEq, Eq)]
pub struct CtReach<'a> {
    pub step: usize,
    pub source: &'a str,
    pub sink: &'static str,
}

/// Propagation rounds before the fixed point is assumed; origins only grow, so this bounds
/// the work on a pathological def-use chain.
const MAX_PASSES: usize = 64;

/// Every sink op whose sensitive input traces to a seed, in step order.
pub fn reach<'a, V: Copy + Ord>(
    steps: &[CtStep<'_, V>],
    seeds: &[(V, &'a str)],
) -> Vec<CtReach<'a>> {
    let mut origin: BTreeMap<V, &'a str> = BTreeMap::new();
    for &(v, name) in seeds {
        origin.entry(v).or_insert(name);
    }
    for _ in 0..MAX_PASSES {
        let mut changed = false;
        for s in steps {
            let Some(out) = s.out else { continue };
            if origin.contains_key(&out) {
                continue;
            }
            if let Some(name) = s.ins.iter().flatten().find_map(|v| origin.get(v).copied()) {
                origin.insert(out, name);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut found = Vec::new();
    for (step, s) in steps.iter().enumerate() {
        let Some((sink, slot)) = s.sink else { continue };
        let tainted = s
            .ins
            .get(slot)
            .copied()
            .flatten()
            .and_then(|v| origin.get(&v).copied());
        if let Some(source) = tainted {
            found.push(CtReach { step, source, sink });
        }
    }
    found
}

type LiveOp = (
    Address,
    Option<(&'static str, usize)>,
    Option<VarnodeId>,
    Vec<Option<VarnodeId>>,
);

/// The warnings for one function: the sink op's address and its text.
pub fn findings(data: &Funcdata, listed: &[String]) -> Vec<(Address, String)> {
    let proto = data.get_func_proto();
    let mut seeds: Vec<(VarnodeId, &str)> = Vec::new();
    for i in 0..proto.num_params() {
        let Some(param) = proto.get_param(i) else {
            continue;
        };
        let name = param.get_name();
        if !is_secret_name(name, listed) {
            continue;
        }
        if let Some(vn) = data
            .vbank()
            .find_input(param.get_size(), &param.get_address())
        {
            seeds.push((vn, name));
        }
    }
    let mut live: Vec<LiveOp> = Vec::new();
    for id in data.obank().iter_alive() {
        let Some(op) = data.obank().get(id) else {
            continue;
        };
        let sink = match op.code() {
            OpCode::CPUI_CBRANCH => Some(("a conditional branch", 1)),
            OpCode::CPUI_LOAD | OpCode::CPUI_STORE => Some(("a memory address", 1)),
            OpCode::CPUI_INT_LEFT | OpCode::CPUI_INT_RIGHT | OpCode::CPUI_INT_SRIGHT => {
                Some(("a shift amount", 1))
            }
            _ => None,
        };
        let ins = (0..op.num_input()).map(|slot| op.get_in(slot)).collect();
        live.push((op.get_addr().clone(), sink, op.get_out(), ins));
    }
    let steps: Vec<CtStep<'_, VarnodeId>> = live
        .iter()
        .map(|(_, sink, out, ins)| CtStep {
            sink: *sink,
            out: *out,
            ins: ins.as_slice(),
        })
        .collect();
    reach(&steps, &seeds)
        .into_iter()
        .map(|r| {
            let addr = live[r.step].0.clone();
            let text = format!(
                "ctcheck: secret parameter {} reaches {} (report only)",
                r.source, r.sink
            );
            (addr, text)
        })
        .collect()
}

/// Emit the constant-time warnings for a function when option `ctcheck` is on.
pub fn warn(data: &mut Funcdata) {
    let option = data.get_arch().unlace_options.get::<CtCheck>();
    if !option.enabled {
        return;
    }
    for (addr, text) in findings(data, &option.names) {
        data.warning(&text, &addr);
    }
}

#[cfg(test)]
mod tests;
