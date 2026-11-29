//! `unlace flirt make --validate`: match a built `.sig` back against the
//! functions it was built from, and name the ones it does not name.
//!
//! The walk is the pass's own trie-and-CRC match ([`modules_at`]) over each
//! function's bytes, with variable bytes read as zero. The reference rounds of
//! the pass are not run, so a module that names a function only through a
//! reference still counts as naming it when its bytes and CRC agree.

use std::collections::BTreeSet;

use flirt_sig::{Endian, Matcher, Signature};

use super::flirtpat::{FuncPattern, PATTERN_LEN};
use super::modules_at;

/// The outcome of matching a signature against the library it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// How many library functions were counted.
    pub total: usize,
    /// The counted names that no module of the signature names, in library order.
    pub unmatched: Vec<String>,
}

impl Validation {
    /// How many of the counted functions the signature names.
    pub fn matched(&self) -> usize {
        self.total - self.unmatched.len()
    }
}

/// Match each pattern of `patterns` against `sig_bytes`. A pattern is named
/// when a module its own bytes reach carries its first public name. `counted`
/// is the set of names the report is about; each one no pattern names is
/// unmatched, a function left out of the signature included.
pub fn validate_sig(
    sig_bytes: &[u8],
    patterns: &[FuncPattern],
    counted: &[String],
    little_endian: bool,
) -> Result<Validation, String> {
    let sig = Signature::parse(sig_bytes)
        .map_err(|e| format!("cannot read the built .sig back: {e:?}"))?;
    let endian = if little_endian {
        Endian::Little
    } else {
        Endian::Big
    };
    let matcher = Matcher::new(&sig, endian);
    let mut named: BTreeSet<&str> = BTreeSet::new();
    for pattern in patterns {
        let Some(name) = pattern.publics.first() else {
            continue;
        };
        let code: Vec<u8> = pattern.bytes.iter().map(|b| b.unwrap_or(0)).collect();
        let hit = modules_at(&matcher, &code, PATTERN_LEN)
            .iter()
            .any(|m| m.publics.iter().any(|n| n.name == name.as_bytes()));
        if hit {
            named.insert(name.as_str());
        }
    }
    let unmatched = counted
        .iter()
        .filter(|n| !named.contains(n.as_str()))
        .cloned()
        .collect();
    Ok(Validation {
        total: counted.len(),
        unmatched,
    })
}

#[cfg(test)]
mod tests;
