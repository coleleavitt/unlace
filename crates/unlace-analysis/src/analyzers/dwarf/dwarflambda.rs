//! (unlace `dwarflambda`) Name a DWARF C++ lambda's call operator after the function it is in.
//!
//! GCC emits a lambda's closure class with no `DW_AT_name`, and its call operator as
//! `operator()`, so a `-g` binary prints the lambda's function as a bare `operator()`.
//! The symbol-table name of the same function is `run(int)::{lambda(int)#1}::operator()`,
//! which `cpplambda` can rename; the DWARF name carries no such text. With the option on,
//! a nameless class type with an `operator()` member is read as a closure, spelled
//! `lambda`, and placed under the function that declares it: `run::lambda::operator()`.
//! The default is off and keeps the bare `operator()`. A load-time env bridge
//! (`UNLACE_DWARFLAMBDA`), read by the DWARF pass at `load file`.

#[cfg(test)]
mod tests;

use super::DieSnap;
use std::collections::BTreeMap;

/// The scope component a closure class takes in a qualified name.
pub(super) const CLOSURE_SCOPE: &str = "lambda";

/// Is the option on? `LoadOptions::dwarflambda` for the load in progress, else off
/// unless the bridge says `on`.
pub(super) fn enabled() -> bool {
    use unlace_decomp::loadoptions::{env, scoped};
    scoped(|o| o.dwarflambda).unwrap_or_else(env::dwarflambda)
}

/// Is `die` a lambda's closure class: a nameless class type that declares an
/// `operator()` member?
pub(super) fn is_closure_class(die: &DieSnap, dies: &BTreeMap<usize, DieSnap>) -> bool {
    die.tag == gimli::DW_TAG_class_type
        && die.name.is_empty()
        && die.children.iter().any(|c| {
            dies.get(c)
                .is_some_and(|m| m.tag == gimli::DW_TAG_subprogram && m.name == "operator()")
        })
}
