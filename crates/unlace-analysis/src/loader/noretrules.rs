//! No-return rename rules: the unlace analog of IDA's `cfg/noret.cfg` rename
//! entries. IDA loads the file in `sub_511080`, builds the rule table in
//! `sub_512400`, and compiles each pattern with PCRE2 as `/ptn/x` with
//! `substitute_extended` and `replace=rpl` (the `RX: compiled ptn` message).
//!
//! Each line is `name ptn rpl`, separated by whitespace; `#` starts a comment line.
//! `ptn` is a regular expression in extended form (whitespace ignored). It is searched
//! in the name without an anchor, so `^` and `$` pin it. The first match in the name
//! is replaced by `rpl`, where `$1` names a capture group. Anchor the pattern to
//! rename a whole name. Rules are tried in file order and the first rule whose
//! pattern matches a name renames it; the renamed name is what the no-return name
//! match runs on.
//!
//! The regex crate stands in for PCRE2. Lookaround, backreferences and the
//! `(?&name)` subpattern references that PCRE2 supports are not available. A pattern
//! that matches the empty name would match every function, so it is rejected.

use regex::{Regex, RegexBuilder};
use std::collections::BTreeSet;

/// One parsed rule: `name` identifies it, `ptn` is the regex text, `rpl` the replacement.
#[derive(Clone, Debug)]
pub struct NoRetRule {
    pub name: String,
    pub ptn: String,
    pub rpl: String,
    re: Regex,
}

/// Parse a rule file. Errors name the 1-based line: a line that is not exactly
/// three fields is an invalid entry, a repeated rule name is a duplicate, a pattern
/// that does not compile is rejected, and a pattern that matches the empty name
/// (so every name) is rejected.
pub fn parse_rules(text: &str) -> Result<Vec<NoRetRule>, String> {
    let mut rules = Vec::new();
    let mut names = BTreeSet::new();
    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let &[name, ptn, rpl] = fields.as_slice() else {
            return Err(format!(
                "line {line_no}: contains an invalid entry (expected `name ptn rpl`)"
            ));
        };
        if !names.insert(name) {
            return Err(format!("line {line_no}: duplicated rule name `{name}`"));
        }
        let re = RegexBuilder::new(ptn)
            .ignore_whitespace(true)
            .build()
            .map_err(|e| {
                format!("line {line_no}: pattern `{ptn}` of rule `{name}` does not compile: {e}")
            })?;
        if re.is_match("") {
            return Err(format!(
                "line {line_no}: pattern `{ptn}` of rule `{name}` matches every name"
            ));
        }
        rules.push(NoRetRule {
            name: name.to_string(),
            ptn: ptn.to_string(),
            rpl: rpl.to_string(),
            re,
        });
    }
    Ok(rules)
}

/// The name a function counts as under the first rule (in file order) whose
/// pattern matches `name`: the first match is replaced by the rule's `rpl`, the
/// rest of the name is kept. `None` when no rule matches.
pub fn rename_for_noreturn(name: &str, rules: &[NoRetRule]) -> Option<String> {
    rules
        .iter()
        .find(|rule| rule.re.is_match(name))
        .map(|rule| rule.re.replacen(name, 1, rule.rpl.as_str()).into_owned())
}

#[cfg(test)]
mod tests;
