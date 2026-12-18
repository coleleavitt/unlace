//! P3 set-on-condition recovery through edge facts (unlace `setnz`, Hex-Rays
//! `RECOGNIZE_SETNZ`/`RECOGNIZE_SETX`).
//!
//! `if (x) x = 1;` lifts as a branch on `x == 0` and a MULTIEQUAL of `x` (the
//! edge where `x == 0`) and `1`; `-O0` code keeps the variable in a stack slot
//! and so keeps the branch.  `RuleConditionalMove` folds a MULTIEQUAL of the
//! constants 0 and 1 into the branch condition, but this one holds `x`, whose
//! value is known only along its edge.  Hex-Rays' block rules
//! `RECOGNIZE_SETNZ` (hexx64 `sub_18DE60`) and `RECOGNIZE_SETX` (`sub_18E2D0`)
//! turn the triangle into `x = x != 0` before structuring.
//!
//! [`RuleSetNz`] reads each input of a two-input MULTIEQUAL as the constant it
//! is, or as the single value the branch of the join's immediate dominator
//! allows it on that edge (`selectdiv::x_set`).  When the two values are 0 and
//! 1 the MULTIEQUAL becomes the zero extension of a copy of the branch
//! condition (negated when 1 arrives on the false edge), built at the head of
//! the join.  A MULTIEQUAL of two constants is left to `RuleConditionalMove`.

use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule};
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::selectdiv::{constant, input, select_condition, size, source, x_set};

/// Fold a MULTIEQUAL whose inputs are 0 and 1 along their edges into the
/// branch condition.
pub struct RuleSetNz {
    group: String,
}

impl RuleSetNz {
    pub fn new(group: impl Into<String>) -> RuleSetNz {
        RuleSetNz {
            group: group.into(),
        }
    }
}

/// The value `vn` holds on the edge where the branch condition `cond` is
/// `value`, and whether it is a constant varnode.
fn edge_value(
    data: &Funcdata,
    cond: VarnodeId,
    value: bool,
    vn: VarnodeId,
) -> Option<(uintb, bool)> {
    if let Some(c) = constant(data, source(data, vn)) {
        return Some((c, true));
    }
    let range = x_set(data, cond, value, vn)?;
    range.is_single().then(|| (range.get_min(), false))
}

/// Turn the MULTIEQUAL `phi` into `opc(inputs)` in place, after the join's
/// other MULTIEQUALs, so its output keeps its storage; then insert `before`
/// (already built, in order) ahead of it.
pub(crate) fn redefine_phi(
    data: &mut Funcdata,
    phi: OpId,
    opc: OpCode,
    inputs: &[VarnodeId],
    before: &[OpId],
) {
    let bl = data.obank().get(phi).and_then(|o| o.get_parent()).unwrap();
    data.op_uninsert(phi);
    data.op_set_opcode(phi, crate::typeop::type_op_for(opc));
    while data.obank().get(phi).unwrap().num_input() > inputs.len() as int4 {
        let last = data.obank().get(phi).unwrap().num_input() - 1;
        data.op_remove_input(phi, last);
    }
    for (slot, &vn) in inputs.iter().enumerate() {
        data.op_set_input(phi, vn, slot as int4)
            .expect("redefine_phi: input");
    }
    data.op_insert_begin(phi, bl);
    for &op in before {
        data.op_insert_before(op, phi);
    }
}

/// May the MULTIEQUAL `phi` be redefined from values read at the join?  Its
/// output must not be persistent, and an address-tied input other than the
/// one the branch tests (`tested`) must be read by `phi` alone, so the arm
/// that writes it dies and no other version of the storage is live at the join.
pub(crate) fn phi_redefinable(data: &Funcdata, phi: OpId, tested: VarnodeId) -> bool {
    let Some(o) = data.obank().get(phi) else {
        return false;
    };
    if o.get_out()
        .and_then(|v| data.vbank().get(v))
        .is_none_or(|v| v.is_persist())
    {
        return false;
    }
    (0..o.num_input()).all(|s| {
        let Some(vn) = o.get_in(s) else {
            return false;
        };
        let Some(v) = data.vbank().get(vn) else {
            return false;
        };
        !v.is_addr_tied()
            || crate::selectdiv::same(data, vn, tested)
            || v.descend_iter().all(|d| d == phi)
    })
}

/// Can the op defining `cond` be copied to the join?
fn copyable(data: &Funcdata, cond: VarnodeId) -> Option<OpId> {
    let def = data.vbank().get(cond)?.get_def()?;
    let o = data.obank().get(def)?;
    let ok = matches!(
        o.code(),
        OpCode::CPUI_INT_EQUAL
            | OpCode::CPUI_INT_NOTEQUAL
            | OpCode::CPUI_INT_LESS
            | OpCode::CPUI_INT_LESSEQUAL
            | OpCode::CPUI_INT_SLESS
            | OpCode::CPUI_INT_SLESSEQUAL
            | OpCode::CPUI_BOOL_NEGATE
    );
    let plain = (0..o.num_input()).all(|s| {
        o.get_in(s)
            .and_then(|v| data.vbank().get(v))
            .is_some_and(|v| v.is_constant() || !(v.is_free() || v.is_persist()))
    });
    (ok && plain).then_some(def)
}

/// The value the op `def` compares against a constant, or its first input.
fn tested_value(data: &Funcdata, def: OpId) -> Option<VarnodeId> {
    let o = data.obank().get(def)?;
    (0..o.num_input())
        .filter_map(|s| o.get_in(s))
        .find(|&v| constant(data, v).is_none())
}

/// `(cond, one_on_true)` when the MULTIEQUAL `phi` is `cond ? 1 : 0` or
/// `cond ? 0 : 1` through the edge facts, with at least one input not a
/// constant.
pub(crate) fn set_on_condition(data: &Funcdata, phi: OpId) -> Option<(VarnodeId, bool)> {
    let (cond, values) = select_condition(data, phi)?;
    let mut known = [(0, false); 2];
    for (i, k) in known.iter_mut().enumerate() {
        *k = edge_value(data, cond, values[i], input(data, phi, i as int4)?)?;
    }
    if known[0].1 && known[1].1 {
        return None;
    }
    let one = match (known[0].0, known[1].0) {
        (1, 0) => 0,
        (0, 1) => 1,
        _ => return None,
    };
    Some((cond, values[one]))
}

impl Rule for RuleSetNz {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_MULTIEQUAL]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        grouplist.contains(&self.group).then(|| {
            Box::new(RuleSetNz {
                group: self.group.clone(),
            }) as Box<dyn Rule>
        })
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        if !data.get_arch().unlace_options.get::<SetNz>().0 {
            return 0;
        }
        let Some((cond, one_on_true)) = set_on_condition(data, op) else {
            return 0;
        };
        let Some(def) = copyable(data, cond) else {
            return 0;
        };
        let Some(tested) = tested_value(data, def) else {
            return 0;
        };
        if !phi_redefinable(data, op, tested) {
            return 0;
        }
        let Some(out) = data.obank().get(op).and_then(|o| o.get_out()) else {
            return 0;
        };
        let n = size(data, out);
        let addr = data.obank().get(op).unwrap().get_addr().clone();

        let (code, inputs) = {
            let o = data.obank().get(def).unwrap();
            let ins: Vec<VarnodeId> = (0..o.num_input()).filter_map(|s| o.get_in(s)).collect();
            (o.code(), ins)
        };
        let test = data.new_op(inputs.len() as int4, addr.clone());
        data.op_set_opcode(test, crate::typeop::type_op_for(code));
        let test_out = data.new_unique_out(1, test).expect("setnz: test");
        for (slot, vn) in inputs.into_iter().enumerate() {
            data.op_set_input(test, vn, slot as int4)
                .expect("setnz: test input");
        }
        let mut built = vec![test];
        let bit = if one_on_true {
            test_out
        } else {
            let neg = data.new_op(1, addr);
            data.op_set_opcode(neg, crate::typeop::type_op_for(OpCode::CPUI_BOOL_NEGATE));
            let neg_out = data.new_unique_out(1, neg).expect("setnz: negate");
            data.op_set_input(neg, test_out, 0)
                .expect("setnz: negate input");
            built.push(neg);
            neg_out
        };
        let ext = if n > 1 {
            OpCode::CPUI_INT_ZEXT
        } else {
            OpCode::CPUI_COPY
        };
        redefine_phi(data, op, ext, &[bit], &built);
        1
    }
}

crate::unlace_flag!(
    /// (unlace) Fold `if (x) x = 1;` and kin, a MULTIEQUAL that is 0 and 1 along its edges, into the branch condition, Hex-Rays RECOGNIZE_SETNZ. (option `setnz`).
    SetNz,
    "setnz",
    "set-on-condition recovery",
    unset: false,
    shipped: false
);
