//! (unlace `dwarflambda`) Name a DWARF C++ lambda's call operator after the function it is in.
//!
//! GCC emits a lambda's closure class with no `DW_AT_name`, and its call operator as
//! `operator()`, so a `-g` binary prints the lambda's function as a bare `operator()`.
//! The symbol-table name of the same function is `run(int)::{lambda(int)#1}::operator()`,
//! which `cpplambda` can rename; the DWARF name carries no such text. With the option on,
//! a nameless class or struct type (GCC 13 emits the closure as a `DW_TAG_structure_type`,
//! older GCC as a class) with an `operator()` member is read as a closure, spelled
//! `lambda` and placed under the function that declares it: `run::lambda::operator()`.
//! The closure type itself takes the same name, `run::lambda`, instead of the shared
//! `anon_struct_4_1`, so `run` prints `run::lambda f;` and the call operator's `__closure`
//! parameter has that type. A function with several lambdas names them in declaration
//! order, `lambda` then `lambda_2`, `lambda_3`, as the demangled `{lambda(int)#2}` counts.
//! The default is off and keeps the bare `operator()`. A load-time env bridge
//! (`UNLACE_DWARFLAMBDA`), read by the DWARF pass at `load file`.

#[cfg(test)]
mod tests;

use super::DieSnap;
use std::collections::BTreeMap;

/// The scope component the first closure class of a function takes in a qualified name.
pub(super) const CLOSURE_SCOPE: &str = "lambda";

/// Is the option on? `LoadOptions::dwarflambda` for the load in progress, else off
/// unless the bridge says `on`.
pub(super) fn enabled() -> bool {
    use unlace_decomp::loadoptions::{env, scoped};
    scoped(|o| o.dwarflambda).unwrap_or_else(env::dwarflambda)
}

/// Is `die` a lambda's closure class: a nameless class or struct type that declares an
/// `operator()` member?
pub(super) fn is_closure_class(die: &DieSnap, dies: &BTreeMap<usize, DieSnap>) -> bool {
    matches!(
        die.tag,
        gimli::DW_TAG_class_type | gimli::DW_TAG_structure_type
    ) && die.name.is_empty()
        && die.children.iter().any(|c| {
            dies.get(c)
                .is_some_and(|m| m.tag == gimli::DW_TAG_subprogram && m.name == "operator()")
        })
}

/// The scope component of the closure `die`: `lambda` for the first closure class its parent
/// declares, `lambda_<N>` for the Nth, in the order the DIEs appear.
pub(super) fn closure_scope(die: &DieSnap, dies: &BTreeMap<usize, DieSnap>) -> String {
    let nth = die
        .parent
        .and_then(|p| dies.get(&p))
        .map(|parent| {
            parent
                .children
                .iter()
                .filter_map(|c| dies.get(c))
                .filter(|c| is_closure_class(c, dies))
                .take_while(|c| !std::ptr::eq(*c, die))
                .count()
                + 1
        })
        .unwrap_or(1);
    if nth == 1 {
        CLOSURE_SCOPE.to_string()
    } else {
        format!("{CLOSURE_SCOPE}_{nth}")
    }
}

/// The name of the closure type `die` with the option on: `run::lambda` under the function
/// that declares it, plain `lambda` when no named function does.
pub(super) fn closure_type_name(die: &DieSnap, dies: &BTreeMap<usize, DieSnap>) -> String {
    let scope = closure_scope(die, dies);
    match die.parent.and_then(|p| dies.get(&p)) {
        Some(f) if f.tag == gimli::DW_TAG_subprogram && !f.name.is_empty() => {
            format!("{}::{scope}", super::cppproto::qualified_name(f, dies, true))
        }
        _ => scope,
    }
}

/// Is `die` the `operator()` of a lambda's closure class?
pub(super) fn is_closure_operator(die: &DieSnap, dies: &BTreeMap<usize, DieSnap>) -> bool {
    die.tag == gimli::DW_TAG_subprogram
        && die.name == "operator()"
        && die
            .parent
            .and_then(|p| dies.get(&p))
            .is_some_and(|p| is_closure_class(p, dies))
}
