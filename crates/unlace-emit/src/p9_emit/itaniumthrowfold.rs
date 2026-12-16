//! (unlace `itaniumthrowfold`) `throw T(args)`: a C++ throw of a fresh object with its
//! allocate and constructor calls folded into the throw.
//!
//! `throw T(a);` compiles to `p = __cxa_allocate_exception(sizeof T)`, a call of the
//! constructor `T::T(p, a)`, and `__cxa_throw(p, &typeinfo for T, dtor)`. [`pairs`] finds
//! each throw whose object is such an allocation, with its constructor call in the same
//! basic block and nothing else reading the object in between. The printer drops the
//! allocate and constructor statements and prints the throw as `throw T(args)`, the
//! constructor's arguments after the object in their own order. The class comes from the
//! constructor's own name (`T::T`, `ns::T::T`), so a stripped or mangled constructor name
//! folds nothing.

use std::collections::HashMap;

use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

use super::itaniumthrow::{is_cxa_allocate_callee, is_cxa_throw_callee};

/// One throw whose allocate and constructor calls fold into it.
#[derive(Clone, Debug)]
pub struct ThrowFold {
    /// The `__cxa_allocate_exception` call, whose statement is dropped.
    pub alloc_op: OpId,
    /// The constructor call on the object, whose statement is dropped.
    pub ctor_op: OpId,
    /// The class the constructor names, `T` or `ns::T`.
    pub class: String,
}

crate::unlace_flag!(
    /// (unlace `itaniumthrowfold`) Print a C++ throw of a fresh object as
    /// `throw T(args)`, folding its allocate and constructor calls into it.
    ItaniumThrowFold,
    "itaniumthrowfold",
    "C++ throw T(args) folded from the allocate, construct and throw calls",
    unset: false,
    shipped: false
);

fn callee_name(fd: &Funcdata, op: OpId) -> String {
    fd.get_call_specs_index(op)
        .map(|idx| fd.get_call_specs(idx).get_name().to_string())
        .unwrap_or_default()
}

fn def_of(fd: &Funcdata, vn: VarnodeId) -> Option<OpId> {
    fd.vbank()
        .get(vn)
        .filter(|v| v.is_written())
        .and_then(|v| v.get_def())
}

fn is_cxa_allocate(fd: &Funcdata, op: OpId) -> bool {
    fd.obank()
        .get(op)
        .is_some_and(|o| o.code() == OpCode::CPUI_CALL)
        && is_cxa_allocate_callee(&callee_name(fd, op))
}

/// The class a constructor's name spells: `ns::T::T` gives `ns::T`. A name whose last two
/// segments differ (a plain function, a destructor, a mangled or stripped name, or a
/// template whose `<...>` splits the name) gives nothing.
pub fn ctor_class(name: &str) -> Option<String> {
    let name = name.split('(').next()?.trim();
    let parts: Vec<&str> = name.split("::").collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let (class, ctor) = (parts[parts.len() - 2], parts[parts.len() - 1]);
    if class != ctor {
        return None;
    }
    Some(parts[..parts.len() - 1].join("::"))
}

/// The constructor call on `object` after `alloc` and before `throw`, in their block. Any
/// other op that reads the object first ends the search: the object then reaches something
/// a plain `throw T(args)` would not show.
fn constructor_of(fd: &Funcdata, alloc: OpId, throw: OpId, object: VarnodeId) -> Option<OpId> {
    let mut cur = fd.bb_op_next(alloc);
    while let Some(op) = cur {
        if op == throw {
            return None;
        }
        let o = fd.obank().get(op)?;
        if o.code() == OpCode::CPUI_CALL && o.get_in(1) == Some(object) {
            return Some(op);
        }
        if (0..o.num_input()).any(|k| o.get_in(k) == Some(object)) {
            return None;
        }
        cur = fd.bb_op_next(op);
    }
    None
}

/// Whether every op that reads `vn` is one of `readers`: the folded throw drops the
/// allocation's statement, so any other reader would name an undeclared variable.
fn only_read_by(fd: &Funcdata, vn: VarnodeId, readers: &[OpId]) -> bool {
    fd.vbank()
        .get(vn)
        .is_some_and(|v| v.descend_iter().all(|op| readers.contains(&op)))
}

/// Whether the constructor `ctor`'s arguments still hold their values at `throw`, where
/// the folded `throw T(args)` prints them: no op in between calls, stores, or writes
/// the storage of an argument.
fn arguments_hold_until(fd: &Funcdata, ctor: OpId, throw: OpId) -> bool {
    let Some(c) = fd.obank().get(ctor) else {
        return false;
    };
    let storage = |vn: VarnodeId| {
        let v = fd.vbank().get(vn)?;
        let space = v.get_addr().get_space()?.get_index();
        Some((space, v.get_offset(), v.get_size() as u64))
    };
    let args: Vec<(i32, u64, u64)> = (2..c.num_input())
        .filter_map(|k| c.get_in(k))
        .filter(|&vn| fd.vbank().get(vn).is_some_and(|v| !v.is_constant()))
        .filter_map(storage)
        .collect();
    let mut cur = fd.bb_op_next(ctor);
    while let Some(op) = cur {
        if op == throw {
            return true;
        }
        let Some(o) = fd.obank().get(op) else {
            return false;
        };
        match o.code() {
            OpCode::CPUI_INDIRECT => {}
            OpCode::CPUI_STORE
            | OpCode::CPUI_CALL
            | OpCode::CPUI_CALLIND
            | OpCode::CPUI_CALLOTHER
            | OpCode::CPUI_NEW => return false,
            _ => {
                if let Some((space, offset, size)) = o.get_out().and_then(storage)
                    && args.iter().any(|&(s, o, n)| {
                        s == space && offset < o.wrapping_add(n) && o < offset.wrapping_add(size)
                    })
                {
                    return false;
                }
            }
        }
        cur = fd.bb_op_next(op);
    }
    false
}

/// Every `__cxa_throw` whose object is a fresh allocation constructed in the same block,
/// keyed by the throw.
pub fn pairs(fd: &Funcdata) -> HashMap<OpId, ThrowFold> {
    let mut out = HashMap::new();
    for i in 0..fd.num_calls() {
        let throw = fd.get_call_specs(i).get_op();
        let Some(t) = fd.obank().get(throw) else {
            continue;
        };
        if t.code() != OpCode::CPUI_CALL
            || t.num_input() != 4
            || !is_cxa_throw_callee(&callee_name(fd, throw))
        {
            continue;
        }
        let Some(object) = t.get_in(1) else {
            continue;
        };
        let Some(alloc) = def_of(fd, object).filter(|&d| is_cxa_allocate(fd, d)) else {
            continue;
        };
        let Some(ctor) = constructor_of(fd, alloc, throw, object)
            .filter(|&ctor| arguments_hold_until(fd, ctor, throw))
            .filter(|&ctor| only_read_by(fd, object, &[ctor, throw]))
        else {
            continue;
        };
        let Some(class) = ctor_class(&callee_name(fd, ctor)) else {
            continue;
        };
        out.insert(
            throw,
            ThrowFold {
                alloc_op: alloc,
                ctor_op: ctor,
                class,
            },
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::ctor_class;

    #[test]
    fn constructor_names_give_their_class() {
        assert_eq!(ctor_class("MyErr::MyErr").as_deref(), Some("MyErr"));
        assert_eq!(
            ctor_class("ns::MyErr::MyErr(int)").as_deref(),
            Some("ns::MyErr")
        );
        assert_eq!(ctor_class("MyErr::~MyErr"), None);
        assert_eq!(ctor_class("FUN_00401234"), None);
        assert_eq!(ctor_class("_ZN5MyErrC1Ei"), None);
        assert_eq!(ctor_class("Box<ns::T>::Box"), None);
        assert_eq!(ctor_class("::T::T"), None);
    }
}
