//! (unlace) An x86-64 `long double` comes back in `ST0` (P4).
//!
//! The System V AMD64 psABI returns a value of class X87 -- `long double` --
//! on top of the x87 register stack. The x86-64 compiler specs list only
//! `XMM0`/`XMM1` and `RAX`/`RDX` as output storage, so return recovery never
//! offered `ST0`: `long double sum(..) { .. return s; }` printed `void sum(..)`,
//! and the dead-code pass then removed every operation that computed the result.
//!
//! [`output`] appends a ten-byte float `<pentry>` for `ST0` to an `<output>`
//! list that returns floats in `XMM0_Qa` and `XMM1_Qa` and says nothing of
//! `ST0`, on a language whose `ST0` is the ten-byte x87 register. Only the
//! System V convention returns floats in that pair; the Microsoft x64 one returns
//! them in `XMM0` alone and never in `ST0` (MSVC's `long double` is a `double`,
//! and mingw-w64 returns its 80-bit one through memory), so its models are left
//! alone. The trial is used only where a value reaches `ST0` at a return;
//! `x87depth` retires it where the x87 stack is provably empty there, and
//! `x87return` types what it returns as the ten-byte float.

use std::rc::Rc;

use unlace_base::xml::Element;
use unlace_num::pcoderaw::VarnodeData;

/// The registers System V x86-64 returns the SSE eightbytes of a value in.
const FLOAT_RETURNS: [&[u8]; 2] = [b"XMM0_Qa", b"XMM1_Qa"];
/// The top of the x87 register stack.
const X87_TOP: &[u8] = b"ST0";

/// The register a `<pentry>` names, if any.
fn register_name(entry: &Element) -> Option<&[u8]> {
    entry
        .get_children()
        .iter()
        .find(|c| c.get_name() == "register")
        .and_then(|r| r.get_attribute_value("name").ok())
}

/// `list`, an `<output>` element, with a ten-byte float `ST0` entry after its
/// last `<pentry>`, when it returns floats in `XMM0_Qa` and `XMM1_Qa`, names no
/// `ST0`, and `lookup` finds a ten-byte `ST0`; `None` otherwise.
pub fn output(list: &Element, lookup: &dyn Fn(&[u8]) -> Option<VarnodeData>) -> Option<Element> {
    let entries: Vec<&Rc<Element>> = list
        .get_children()
        .iter()
        .filter(|c| c.get_name() == "pentry")
        .collect();
    let float_return = |reg: &[u8]| {
        entries.iter().any(|e| {
            register_name(e).is_some_and(|n| n.eq_ignore_ascii_case(reg))
                && e.get_attribute_value("metatype")
                    .or_else(|_| e.get_attribute_value("storage"))
                    .is_ok_and(|m| m == b"float")
        })
    };
    if !FLOAT_RETURNS.iter().all(|reg| float_return(reg))
        || entries
            .iter()
            .any(|e| register_name(e).is_some_and(|n| n.eq_ignore_ascii_case(X87_TOP)))
        || lookup(X87_TOP).is_none_or(|st0| st0.size != 10)
    {
        return None;
    }
    let last = list
        .get_children()
        .iter()
        .rposition(|c| c.get_name() == "pentry")?;
    let mut out = Element::new();
    out.set_name(list.get_name());
    for i in 0..list.get_num_attributes() {
        out.add_attribute(list.get_attribute_name(i), list.get_attribute_value_at(i));
    }
    for (i, c) in list.get_children().iter().enumerate() {
        out.add_child(Rc::clone(c));
        if i == last {
            out.add_child(Rc::new(st0_entry()));
        }
    }
    Some(out)
}

fn st0_entry() -> Element {
    let mut register = Element::new();
    register.set_name("register");
    register.add_attribute("name", X87_TOP);
    let mut entry = Element::new();
    entry.set_name("pentry");
    entry.add_attribute("minsize", b"10");
    entry.add_attribute("maxsize", b"10");
    entry.add_attribute("metatype", b"float");
    entry.add_child(Rc::new(register));
    entry
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.x87sysvreturn_output = Some(output);
}

#[cfg(test)]
mod tests;
