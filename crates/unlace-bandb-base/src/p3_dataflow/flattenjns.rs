//! P3 sign-test add flattening (unlace `flattenjns`, Hex-Rays `FLATTEN_JNS`).
//!
//! `if (x < 0) x += c;` lifts as a branch on the sign of `x` and a MULTIEQUAL
//! of `x` and `x + c` at the join; an x86 `cmovns` lifts to the same graph
//! (`v = x + c; if (0 <= x) v = x;`).  Hex-Rays' block rule `FLATTEN_JNS`
//! (hexx64 `sub_18BE40`) moves the add above the branch as
//! `x + (-(x < 0) & c)`, so no branch is left and the in-block rules see the
//! whole computation.  [`RuleFlattenJns`] does the same to the MULTIEQUAL: it
//! becomes `x + ((x s>> (n-1)) & c)`, built at the head of the join, and the
//! arm and the branch die with it.  When `c = 2^k - 1` the mask is written as
//! `(x s>> (n-1)) >> (n-k)`, the sign-mask form `pow2select` reads as a
//! division when the sum is shifted right by `k`.
//!
//! The select is taken only when the branch of the join's immediate dominator
//! sends every non-negative `x` to the `x` input and every negative `x` to the
//! `x + c` input (`selectdiv::select_condition`, `selectdiv::x_set`).

use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule};
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::rangeutil::CircleRange;
use crate::selectdiv::{constant, def_of, input, same, select_condition, size, source, x_set};

/// Flatten a sign-selected `x + c` into `x + ((x s>> (n-1)) & c)`.
pub struct RuleFlattenJns {
    group: String,
}

impl RuleFlattenJns {
    pub fn new(group: impl Into<String>) -> RuleFlattenJns {
        RuleFlattenJns {
            group: group.into(),
        }
    }
}

/// `(x, c)` when `vn` is `x + c` for a nonzero constant `c`.
fn plus_constant(data: &Funcdata, vn: VarnodeId) -> Option<(VarnodeId, uintb)> {
    let add = def_of(data, vn, OpCode::CPUI_INT_ADD)?;
    (0..2).find_map(|slot| {
        let c = constant(data, input(data, add, 1 - slot)?)?;
        (c != 0)
            .then(|| input(data, add, slot))
            .flatten()
            .map(|x| (x, c))
    })
}

/// `(x, c, pos)` when the MULTIEQUAL `phi` takes `x` (input `pos`) for every
/// non-negative `x` and `x + c` for every negative `x`.
pub(crate) fn sign_select(data: &Funcdata, phi: OpId) -> Option<(VarnodeId, uintb, usize)> {
    let (cond, values) = select_condition(data, phi)?;
    for pos in 0..2 {
        let x = input(data, phi, pos as int4)?;
        let Some((y, c)) = plus_constant(data, input(data, phi, 1 - pos as int4)?) else {
            continue;
        };
        if !same(data, x, y) {
            continue;
        }
        let n = size(data, x);
        if !(1..=8).contains(&n) {
            return None;
        }
        let half: uintb = 1 << (n * 8 - 1);
        let nonneg = CircleRange::new(0, half, n, 1);
        let negative = CircleRange::new(half, 0, n, 1);
        let (Some(p), Some(q)) = (
            x_set(data, cond, values[pos], x),
            x_set(data, cond, values[1 - pos], x),
        ) else {
            continue;
        };
        if nonneg.contains(&p) && negative.contains(&q) {
            return Some((source(data, x), c, pos));
        }
    }
    None
}

impl Rule for RuleFlattenJns {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_MULTIEQUAL]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        grouplist.contains(&self.group).then(|| {
            Box::new(RuleFlattenJns {
                group: self.group.clone(),
            }) as Box<dyn Rule>
        })
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        if !data.get_arch().unlace_options.get::<FlattenJns>().0 {
            return 0;
        }
        let Some((x, c, pos)) = sign_select(data, op) else {
            return 0;
        };
        let Some(tested) = input(data, op, pos as int4) else {
            return 0;
        };
        if !crate::setnz::phi_redefinable(data, op, tested) {
            return 0;
        }
        let n = size(data, x);
        let bits = n as uintb * 8;
        let addr = data.obank().get(op).unwrap().get_addr().clone();

        let sign = data.new_op(2, addr.clone());
        data.op_set_opcode(sign, crate::typeop::type_op_for(OpCode::CPUI_INT_SRIGHT));
        let sign_out = data.new_unique_out(n, sign).expect("flattenjns: sign");
        let top = data.new_constant(4, bits - 1);
        data.op_set_input(sign, x, 0)
            .expect("flattenjns: sign input");
        data.op_set_input(sign, top, 1)
            .expect("flattenjns: sign shift");

        let mask = data.new_op(2, addr);
        let pow2 = c & c.wrapping_add(1) == 0 && c < (1 << (bits - 1));
        let (opc, amount) = if pow2 {
            let k = (c + 1).trailing_zeros() as uintb;
            (OpCode::CPUI_INT_RIGHT, data.new_constant(4, bits - k))
        } else {
            (OpCode::CPUI_INT_AND, data.new_constant(n, c))
        };
        data.op_set_opcode(mask, crate::typeop::type_op_for(opc));
        let mask_out = data.new_unique_out(n, mask).expect("flattenjns: mask");
        data.op_set_input(mask, sign_out, 0)
            .expect("flattenjns: mask input");
        data.op_set_input(mask, amount, 1)
            .expect("flattenjns: mask amount");
        crate::setnz::redefine_phi(
            data,
            op,
            OpCode::CPUI_INT_ADD,
            &[x, mask_out],
            &[sign, mask],
        );
        1
    }
}

crate::unlace_flag!(
    /// (unlace) Flatten `if (x < 0) x += c;` into `x + ((x s>> (n-1)) & c)` before structuring, Hex-Rays FLATTEN_JNS. (option `flattenjns`).
    FlattenJns,
    "flattenjns",
    "sign-test add flattening",
    unset: false,
    shipped: false
);
