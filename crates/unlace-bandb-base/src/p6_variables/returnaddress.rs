//! (unlace `returnaddress`) A read of the return address or of the caller's frame
//! pointer is `__builtin_return_address(0)` or `__builtin_frame_address(1)`.
//!
//! x86 code that asks for its own return address (`__builtin_return_address(0)`)
//! loads it from the stack slot the `call` pushed, `mov rax,[rsp]` or, with a
//! frame pointer, `mov rax,[rbp+8]`. The caller's frame
//! (`__builtin_frame_address(1)`, and `__builtin_return_address(1)` through it,
//! `[[rbp]+8]`) is the incoming value of `rbp`: `push rbp` stores it where the
//! frame chain finds it. Both are inputs the function never writes, so they
//! printed as uninitialized locals, `unsigned long v1; return v1;`, and a
//! function that leaves `rbp` for the caller to restore printed `rbp` as a
//! variable read at entry.
//!
//! This pass defines each such input by a `__builtin_return_address(0)` or
//! `__builtin_frame_address(1)` call at the function's entry and reads that value
//! in place of the input. It acts only on an input some operation other than a
//! plain copy, merge or return really reads: a callee-saved `rbp` the function
//! saves with `push` and restores with `pop` is only copied, and keeps printing
//! as nothing. The return address read by the RETURN itself is left alone.

use std::collections::HashSet;
use std::rc::Rc;

use unlace_base::types::uintb;
use unlace_num::opcodes::OpCode;

use crate::action::{Action, ActionBase, ActionContext, ActionGroupList, ApplyResult};
use crate::architecture::Architecture;
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::userop::{BUILTIN_FRAME_ADDRESS, BUILTIN_RETURN_ADDRESS};
use crate::varnode::varnode_flags;

/// The builtin and its level argument for the input `vn`, when it is the return
/// address or the incoming frame pointer of an x86 function.
fn builtin_for(fd: &Funcdata, arch: &Architecture, vn: VarnodeId) -> Option<(u32, uintb)> {
    let v = fd.vbank().get(vn)?;
    if !v.is_input() || !v.is_unaffected() {
        return None;
    }
    if v.is_return_address() {
        return Some((BUILTIN_RETURN_ADDRESS, 0));
    }
    let ptr = arch.manage().get_default_data_space()?.get_addr_size();
    if i64::from(v.get_size()) != i64::from(ptr) {
        return None;
    }
    let name = arch
        .translate()
        .get_register_name(v.get_space(), v.get_offset(), v.get_size());
    matches!(name.as_str(), "RBP" | "EBP").then_some((BUILTIN_FRAME_ADDRESS, 1))
}

/// Does an operation other than a copy, a merge, a call's carry-over or the
/// RETURN's own address operand read `vn`, directly or through those?
fn really_read(fd: &Funcdata, vn: VarnodeId) -> bool {
    let mut seen: HashSet<VarnodeId> = HashSet::new();
    let mut work = vec![vn];
    while let Some(cur) = work.pop() {
        if !seen.insert(cur) {
            continue;
        }
        let Some(v) = fd.vbank().get(cur) else {
            continue;
        };
        for op in v.descend_iter() {
            let Some(o) = fd.obank().get(op) else {
                continue;
            };
            match o.code() {
                OpCode::CPUI_COPY | OpCode::CPUI_MULTIEQUAL | OpCode::CPUI_INDIRECT => {
                    if let Some(out) = o.get_out() {
                        work.push(out);
                    }
                }
                OpCode::CPUI_RETURN => {
                    if (1..o.num_input()).any(|s| o.get_in(s) == Some(cur)) {
                        return true;
                    }
                }
                _ => return true,
            }
        }
    }
    false
}

/// Define the returned-address and frame-pointer inputs by their builtins.
pub struct ActionReturnAddress {
    base: ActionBase,
}

impl ActionReturnAddress {
    pub fn boxed(group: &str) -> Box<dyn Action> {
        Box::new(Self {
            base: ActionBase::new(0, "returnaddress", group),
        })
    }
}

/// Read the builtin's value in place of `vn` everywhere but the RETURN's address
/// operand, defining it at the head of the entry block.
fn rewrite(fd: &mut Funcdata, vn: VarnodeId, id: u32, level: uintb) -> Option<()> {
    let size = fd.vbank().get(vn)?.get_size();
    let readers: Vec<(OpId, i32)> = fd
        .descend_snapshot(vn)
        .into_iter()
        .flat_map(|op| {
            let o = fd.obank().get(op);
            let slots: Vec<i32> = o.map_or_else(Vec::new, |o| {
                (0..o.num_input())
                    .filter(|&s| o.get_in(s) == Some(vn))
                    .filter(|&s| !(o.code() == OpCode::CPUI_RETURN && s == 0))
                    .collect()
            });
            slots.into_iter().map(move |s| (op, s))
        })
        .collect();
    if readers.is_empty() {
        return None;
    }
    let entry = fd.bblocks_get_block(0);
    let at = fd.get_address().clone();
    let op = fd.new_op(2, at);
    fd.op_set_opcode_code(op, OpCode::CPUI_CALLOTHER);
    let id_vn = fd.new_constant(4, uintb::from(id));
    fd.op_set_input(op, id_vn, 0).ok()?;
    let arg = fd.new_constant(4, level);
    fd.op_set_input(op, arg, 1).ok()?;
    let out = fd.new_unique_out(size, op).ok()?;
    fd.op_insert_begin(op, entry);
    for (reader, slot) in readers {
        fd.op_set_input(reader, out, slot).ok()?;
    }
    Some(())
}

impl Action for ActionReturnAddress {
    fn base(&self) -> &ActionBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut ActionBase {
        &mut self.base
    }
    fn clone_filtered(&self, groups: &ActionGroupList) -> Option<Box<dyn Action>> {
        let group = self.get_group().to_string();
        groups.contains(&group).then(|| Self::boxed(&group))
    }
    fn apply(&mut self, fd: &mut Funcdata, _ctx: &mut ActionContext) -> ApplyResult {
        let arch: Rc<Architecture> = Rc::clone(fd.get_arch());
        if !arch.archid.starts_with("x86:LE:") {
            return 0;
        }
        let inputs: Vec<VarnodeId> = fd.vbank().iter_def_flag(varnode_flags::input).collect();
        let mut changed = 0;
        for vn in inputs {
            let Some((id, level)) = builtin_for(fd, &arch, vn) else {
                continue;
            };
            if really_read(fd, vn) && rewrite(fd, vn, id, level).is_some() {
                changed += 1;
            }
        }
        self.base.count += changed;
        0
    }
}
