//! Callee-saved register stashes in a function's prologue.
//!
//! A prologue stores each callee-saved register's entry value into a stack slot. Those slots
//! are not locals, so the frame-slot recorder tags them `SavedRegister`. The entry value is
//! the register's input varnode, and the callee-saved set is the prototype's UNAFFECTED
//! effects, so no register list is hard-coded here.

use std::rc::Rc;

use unlace_base::address::sign_extend;
use unlace_base::space::spacetype;
use unlace_num::opcodes::OpCode;

use crate::fspec::effect_type;
use crate::funcdata::Funcdata;

/// Frame offsets (stack-space coordinates, sign-extended) of every STORE whose value is a
/// callee-saved register's entry value. Sorted and without duplicates.
pub fn callee_saved_stash_offsets(fd: &Funcdata) -> Vec<i64> {
    let Some(stack) = fd.get_arch().manage().get_stack_space().map(Rc::clone) else {
        return Vec::new();
    };
    let saved: Vec<(Rc<unlace_base::space::AddrSpace>, u64, i32)> = fd
        .get_func_proto()
        .effect_list()
        .iter()
        .filter(|effect| effect.get_type() == effect_type::UNAFFECTED)
        .filter_map(|effect| {
            let address = effect.get_address();
            let space = address.get_space().map(Rc::clone)?;
            (space.get_type() == spacetype::IPTR_PROCESSOR)
                .then(|| (space, address.get_offset(), effect.get_size()))
        })
        .collect();
    if saved.is_empty() {
        return Vec::new();
    }
    let sign_bit = stack.get_addr_size() as i32 * 8 - 1;
    let mut offsets: Vec<i64> = Vec::new();
    for (_, id) in fd.obank().iter_all() {
        let Some(op) = fd.obank().get(id) else {
            continue;
        };
        if op.code() != OpCode::CPUI_STORE {
            continue;
        }
        let (Some(pointer), Some(value)) = (op.get_in(1), op.get_in(2)) else {
            continue;
        };
        let Some(vn) = fd.vbank().get(value) else {
            continue;
        };
        if !vn.is_input() {
            continue;
        }
        let stashes_entry_value = saved.iter().any(|(space, offset, size)| {
            Rc::ptr_eq(space, vn.get_space())
                && *offset == vn.get_offset()
                && *size == vn.get_size()
        });
        if !stashes_entry_value {
            continue;
        }
        let Some(address) = crate::stackranges::frame_address(fd, pointer) else {
            continue;
        };
        let Some((start, _)) = address.extent(vn.get_size()) else {
            continue;
        };
        let offset = sign_extend(start as i64, sign_bit);
        if !offsets.contains(&offset) {
            offsets.push(offset);
        }
    }
    offsets.sort_unstable();
    offsets
}
