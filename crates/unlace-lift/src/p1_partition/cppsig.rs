//! (unlace `cppsig`) The three-valued gate on applying a DEMANGLED C++ signature.
//!
//! The recovering pass lives in the analyzer tier
//! (`unlace_analysis::demangle::cppsig`); what lives here is the *decision*
//! the option names, because the option is not a plain on/off.
//!
//! Itanium mangling does not distinguish a **static** member function from a
//! **non-static** one — `leveldb::Status::OK()` and
//! `leveldb::TableBuilder::WriteBlock(…)` have the same nested-name shape — so a
//! `this` parameter is sometimes entailed by the mangling and sometimes only
//! inferable. Adding one that is not there does not merely lose precision, it
//! shifts every following parameter by a position. The option exposes exactly
//! that trade:
//!
//! | value | what it applies | measured on google/leveldb |
//! |---|---|---|
//! | `off` | nothing | — |
//! | `proven` | only the shapes the mangling entails: constructors, destructors, cv-/ref-qualified members, unqualified globals, explicit MSVC conventions | precision 1.0000, recall 0.7093 |
//! | `inferred` | additionally decides ambiguous nested names from class evidence in the binary's own symbols | precision 0.9278, recall 0.9978 |
//!
//! (Ghidra 12.1's own `this` decision on the same binary runs at precision 0.85.)

use unlace_base::error::{UnlaceError, UnlaceResult};

/// The resolved `option cppsig off|proven|inferred` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CppSigMode {
    /// Apply nothing; every mangled symbol keeps only its demangled NAME.
    Off,
    /// Apply only the prototypes whose implicit-object-parameter question the
    /// mangling answers on its own.
    #[default]
    Proven,
    /// Also apply the prototypes whose `this`-ness was inferred from class
    /// evidence mined out of the binary's own symbol table.
    Inferred,
}

impl CppSigMode {
    /// Is any demangled signature applied at all?
    pub fn enabled(self) -> bool {
        !matches!(self, CppSigMode::Off)
    }

    /// Should the inferred (class-evidence) tier be applied as well?
    pub fn inferred(self) -> bool {
        matches!(self, CppSigMode::Inferred)
    }

    /// The `option cppsig <p1>` token for this mode.
    pub fn as_str(self) -> &'static str {
        match self {
            CppSigMode::Off => "off",
            CppSigMode::Proven => "proven",
            CppSigMode::Inferred => "inferred",
        }
    }
}

/// Parse the `option cppsig off|proven|inferred` argument, producing the
/// resolved mode plus the confirmation message (the established value-option
/// idiom — cf. `parse_return_pair_form`).
pub fn parse_cppsig_mode(p1: &str) -> UnlaceResult<(CppSigMode, String)> {
    let mode = match p1 {
        "off" => CppSigMode::Off,
        "proven" => CppSigMode::Proven,
        "inferred" => CppSigMode::Inferred,
        _ => return Err(UnlaceError::parse("Must specify off, proven or inferred")),
    };
    Ok((
        mode,
        format!("Demangled C++ signature application set to {p1}"),
    ))
}

impl crate::optionset::UnlaceOption for CppSigMode {
    const NAME: &'static str = "cppsig";
    crate::unlace_option_id!();

    fn unset() -> Self {
        crate::cppsig::CppSigMode::Off
    }

    fn shipped() -> Self {
        crate::cppsig::CppSigMode::Proven
    }

    fn parse(value: &str) -> unlace_base::error::UnlaceResult<(Self, String)> {
        crate::cppsig::parse_cppsig_mode(value)
    }
}

crate::unlace_flag!(
    /// (unlace `cppstlnames`) Name the `this` of a standard-library container member
    /// by the canonical spelling the demangled scope gives (`std::vector<int>`).
    /// See the `cppsig` analyzer's `stl_this_class`.
    CppStlNames,
    "cppstlnames",
    "C++ standard container names",
    unset: false,
    shipped: false
);

crate::unlace_flag!(
    /// (unlace `cppclassargs`) Keep the template arguments of a demangled class
    /// name on the `this` of its member functions. See the `cppsig` analyzer's
    /// `this_class`.
    CppClassArgs,
    "cppclassargs",
    "C++ template class arguments",
    unset: false,
    shipped: false
);

#[cfg(test)]
mod tests;
