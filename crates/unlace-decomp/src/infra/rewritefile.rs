//! Rewrite rule files: p-code rewrites written as data, compiled into rules of
//! the rule pools (`unlace decompile --rules FILE`, `docs/cli.md`).
//!
//! A file is TOML with one `[[rule]]` table per rule:
//!
//! ```toml
//! [[rule]]
//! name = "orandsum"
//! group = "analysis"
//! match = "INT_ADD(INT_OR(x, y), INT_AND(x, y))"
//! replace = "INT_ADD(x, y)"
//! ```
//!
//! - `name` is the rule's name in the pool, as the action listing shows it:
//!   lower-case letters, digits and `_`, unique in the file and not the name
//!   of a built-in rule.
//! - `group` is where the rule runs: it is registered behind the last
//!   built-in rule of that group and belongs to the group
//!   ([`crate::hooks`], [`rule_groups`]).
//! - `match` is an op: its opcode, and for each input a capture (`x`), a
//!   constant (`0xff`, or `value/mask` for any constant `c` with
//!   `c & mask == value`), or another op, which the input must be written
//!   by. A name used twice is one Varnode, or two constants of one size and
//!   value. `:N` after any node makes it `N` bytes wide. The inputs of a
//!   commutative op match in either order.
//! - `replace` is what the op becomes: an op tree over the captures and
//!   constants, one capture, or one constant.
//!
//! A `[[pattern]]` table (`dag.rs`) is a rewrite over several ops joined by
//! their data flow, loads and stores included, in one block or a short run of
//! blocks; `dagrule.rs` finds and rewrites it, and `packs.rs` runs the
//! pattern files unlace ships.
//!
//! [`parse_rules`] checks a file without a program: the opcodes, the input
//! counts, that every capture of `replace` is bound by `match`, and that the
//! sizes of both sides fit together, with the replacement as wide as the
//! matched op's output. Each refused rule is reported with its name and line.
//! [`register_rules`] adds the rules to an architecture.

mod dag;
mod dagrule;
pub mod packs;
mod pattern;
mod rule;
mod sizes;

use std::collections::BTreeSet;
use std::fmt;
use std::ops::Range;
use std::path::Path;

use toml::Spanned;
use toml::de::{DeTable, DeValue};
use unlace_base::error::UnlaceResult;

use crate::action::RuleState;
use crate::architecture::Architecture;
use crate::hooks::{rule_groups, rule_names};
pub use rule::RewriteRule;
use sizes::{Problem, Side};

/// Why a rule file, or one rule of it, is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewriteError {
    /// The 1-based line of the file the problem is on.
    pub line: usize,
    /// The name of the rule, when the problem is inside one that has a name.
    pub rule: Option<String>,
    /// What is wrong.
    pub message: String,
}

/// The problem without its line: `rule "name": message`.
impl fmt::Display for RewriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.rule {
            Some(rule) => write!(f, "rule \"{rule}\": {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for RewriteError {}

/// Parse and check the text of a rule file. `Err` holds one error per
/// refused rule, in file order, or the one error that stops the file from
/// being read as rules at all.
pub fn parse_rules(source: &str) -> Result<Vec<RewriteRule>, Vec<RewriteError>> {
    // A rule is addressed by its name, so none takes a built-in rule's.
    parse_tables(source, &rule_groups(), rule_names())
}

/// [`parse_rules`] against the given groups, with `names` taken.
fn parse_tables(
    source: &str,
    groups: &[(&'static str, String)],
    mut names: BTreeSet<String>,
) -> Result<Vec<RewriteRule>, Vec<RewriteError>> {
    let line_of = |span: &Range<usize>| 1 + source[..span.start].matches('\n').count();
    let fail = |span: &Range<usize>, message: String| RewriteError {
        line: line_of(span),
        rule: None,
        message,
    };
    let document = DeTable::parse(source).map_err(|error| {
        let span = error.span().unwrap_or(0..0);
        vec![fail(&span, error.message().to_string())]
    })?;
    let mut tables = Vec::new();
    for (key, value) in document.get_ref() {
        match (key.get_ref().as_ref(), value.get_ref()) {
            ("rule", DeValue::Array(rules)) => tables.extend(rules.iter().map(|t| (false, t))),
            ("pattern", DeValue::Array(patterns)) => {
                tables.extend(patterns.iter().map(|t| (true, t)))
            }
            (kind @ ("rule" | "pattern"), _) => {
                let message = format!("`{kind}` is an array of tables: write `[[{kind}]]`");
                return Err(vec![fail(&key.span(), message)]);
            }
            (other, _) => {
                let message = format!(
                    "unknown key `{other}`: a rule file holds `[[rule]]` and `[[pattern]]` tables"
                );
                return Err(vec![fail(&key.span(), message)]);
            }
        }
    }
    // The tables come back in file order, whichever kind each is.
    tables.sort_by_key(|(_, table)| table.span().start);
    let mut rules = Vec::new();
    let mut errors = Vec::new();
    for (is_pattern, table) in tables {
        let checked = if is_pattern {
            pattern_of(table, groups, &mut names)
                .map(|(name, group, program)| RewriteRule::pattern(name, group, program))
        } else {
            rule_of(table, groups, &mut names)
                .map(|(name, group, program)| RewriteRule::new(name, group, program))
        };
        match checked {
            Ok(rule) => rules.push(rule),
            Err(refusal) => errors.push(RewriteError {
                line: line_of(&refusal.span),
                rule: refusal.rule,
                message: refusal.message,
            }),
        }
    }
    if errors.is_empty() {
        Ok(rules)
    } else {
        Err(errors)
    }
}

/// One refused rule, before its span is turned into a line.
struct Refusal {
    span: Range<usize>,
    rule: Option<String>,
    message: String,
}

type Checked = (String, String, sizes::Program);

type Fields<'a, 'i> = &'a toml::de::DeTable<'i>;

/// The table's fields, its checked name and group, after checking that it
/// has only the `known` keys.
fn header<'a, 'i>(
    table: &'a Spanned<DeValue<'i>>,
    kind: &str,
    known: &[&str],
    groups: &[(&'static str, String)],
    names: &mut BTreeSet<String>,
) -> Result<(Fields<'a, 'i>, String, String), Refusal> {
    let refuse = |span: Range<usize>, rule: Option<&str>, message: String| Refusal {
        span,
        rule: rule.map(str::to_string),
        message,
    };
    let DeValue::Table(fields) = table.get_ref() else {
        let message = format!("a {kind} is a table: write `[[{kind}]]`");
        return Err(refuse(table.span(), None, message));
    };
    let text = |key: &str| match fields.get(key) {
        Some(value) => match value.get_ref() {
            DeValue::String(text) => Ok((text.as_ref(), value.span())),
            other => Err((
                value.span(),
                format!("`{key}` is a string, not {}", other.type_str()),
            )),
        },
        None => Err((table.span(), format!("missing key `{key}`"))),
    };
    let (name, name_span) = text("name").map_err(|(span, message)| refuse(span, None, message))?;
    let refuse = |span: Range<usize>, message: String| refuse(span, Some(name), message);
    let named = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    if name.is_empty() || !name.chars().all(named) {
        let message = format!("a {kind} name is lower-case letters, digits and `_`");
        return Err(refuse(name_span, message));
    }
    if !names.insert(name.to_string()) {
        let message = "a built-in rule or another rule of the file has this name".to_string();
        return Err(refuse(name_span, message));
    }
    for (key, _) in fields {
        if !known.contains(&key.get_ref().as_ref()) {
            let keys: Vec<String> = known.iter().map(|k| format!("`{k}`")).collect();
            let (last, rest) = keys.split_last().expect("a table kind has keys");
            let message = format!(
                "unknown key `{}`: a {kind} has {} and {last}",
                key.get_ref(),
                rest.join(", ")
            );
            return Err(refuse(key.span(), message));
        }
    }
    let (group, group_span) = text("group").map_err(|(span, message)| refuse(span, message))?;
    if !groups.iter().any(|(_, known)| known == group) {
        let known: Vec<&str> = groups.iter().map(|(_, group)| group.as_str()).collect();
        let message = format!(
            "unknown group `{group}`: the groups are {}",
            known.join(", ")
        );
        return Err(refuse(group_span, message));
    }
    Ok((fields, name.to_string(), group.to_string()))
}

/// Check one `[[pattern]]` table.
fn pattern_of(
    table: &Spanned<DeValue<'_>>,
    groups: &[(&'static str, String)],
    names: &mut BTreeSet<String>,
) -> Result<(String, String, dag::DagProgram), Refusal> {
    let known = ["name", "group", "ops", "where", "blocks", "replace"];
    let (fields, name, group) = header(table, "pattern", &known, groups, names)?;
    let refuse = |span: Range<usize>, message: String| Refusal {
        span,
        rule: Some(name.clone()),
        message,
    };
    let strings = |key: &str, required: bool| -> Result<(Vec<&str>, Range<usize>), Refusal> {
        let Some(value) = fields.get(key) else {
            if required {
                return Err(refuse(table.span(), format!("missing key `{key}`")));
            }
            return Ok((Vec::new(), table.span()));
        };
        let DeValue::Array(items) = value.get_ref() else {
            let message = format!("`{key}` is an array of strings");
            return Err(refuse(value.span(), message));
        };
        let mut out = Vec::new();
        for item in items.iter() {
            match item.get_ref() {
                DeValue::String(text) => out.push(text.as_ref()),
                other => {
                    let message = format!("`{key}` holds strings, not {}", other.type_str());
                    return Err(refuse(item.span(), message));
                }
            }
        }
        Ok((out, value.span()))
    };
    let (ops, ops_span) = strings("ops", true)?;
    let (checks, where_span) = strings("where", false)?;
    let (replace, replace_span) = strings("replace", true)?;
    let (blocks, blocks_span) = match fields.get("blocks") {
        None => (1, table.span()),
        Some(value) => match value.get_ref() {
            DeValue::Integer(n) => {
                let digits = n.as_str().replace('_', "");
                let parsed = i64::from_str_radix(&digits, n.radix()).unwrap_or(0);
                (parsed, value.span())
            }
            other => {
                let message = format!("`blocks` is an integer, not {}", other.type_str());
                return Err(refuse(value.span(), message));
            }
        },
    };
    let program = dag::compile(&ops, &checks, blocks, &replace).map_err(|problem| {
        let span = match problem.key {
            "ops" => ops_span.clone(),
            "where" => where_span.clone(),
            "blocks" => blocks_span.clone(),
            _ => replace_span.clone(),
        };
        refuse(span, format!("{}: {}", problem.key, problem.message))
    })?;
    Ok((name, group, program))
}

/// Check one `[[rule]]` table.
fn rule_of(
    table: &Spanned<DeValue<'_>>,
    groups: &[(&'static str, String)],
    names: &mut BTreeSet<String>,
) -> Result<Checked, Refusal> {
    let known = ["name", "group", "match", "replace"];
    let (fields, name, group) = header(table, "rule", &known, groups, names)?;
    let name = name.as_str();
    let refuse = |span: Range<usize>, message: String| Refusal {
        span,
        rule: Some(name.to_string()),
        message,
    };
    let field = |key: &str| match fields.get(key) {
        Some(value) => match value.get_ref() {
            DeValue::String(text) => Ok((text.as_ref(), value.span())),
            other => Err(refuse(
                value.span(),
                format!("`{key}` is a string, not {}", other.type_str()),
            )),
        },
        None => Err(refuse(table.span(), format!("missing key `{key}`"))),
    };
    let (pattern, pattern_span) = field("match")?;
    let (replacement, replacement_span) = field("replace")?;
    let parsed = |key: &str, text: &str, span: &Range<usize>| {
        pattern::parse(text).map_err(|error| {
            let message = format!(
                "{key}: {} at character {} of `{text}`",
                error.message,
                error.at + 1
            );
            refuse(span.clone(), message)
        })
    };
    let pattern_expr = parsed("match", pattern, &pattern_span)?;
    let replacement_expr = parsed("replace", replacement, &replacement_span)?;
    let program = sizes::compile((pattern, &pattern_expr), (replacement, &replacement_expr))
        .map_err(|Problem { side, message }| match side {
            Side::Match => refuse(pattern_span.clone(), format!("match: {message}")),
            Side::Replace => refuse(replacement_span.clone(), format!("replace: {message}")),
        })?;
    Ok((name.to_string(), group, program))
}

/// Read and check the rule file at `path`. The error is one line per
/// problem, each starting with the path.
pub fn read_rules(path: &Path) -> Result<Vec<RewriteRule>, String> {
    let source = std::fs::read_to_string(path)
        .map_err(|error| format!("{}: cannot read the rule file: {error}", path.display()))?;
    rules_of(path, &source)
}

/// [`parse_rules`] for the text of the file at `path`. The error is one line
/// per problem, each starting with the path and the line.
pub fn rules_of(path: &Path, source: &str) -> Result<Vec<RewriteRule>, String> {
    parse_rules(source).map_err(|errors| {
        let lines: Vec<String> = errors
            .iter()
            .map(|error| format!("{}:{}: {error}", path.display(), error.line))
            .collect();
        lines.join("\n")
    })
}

/// Add `rules` to the default pipeline of `arch`, in order, each behind the
/// last rule of its group ([`Architecture::add_rule`]). A rule whose name is
/// already registered refuses the whole list before any rule is added.
pub fn register_rules(arch: &mut Architecture, rules: Vec<RewriteRule>) -> UnlaceResult<()> {
    let hooks = arch.unlace_tables.get::<crate::hooks::HookRegistry>();
    let mut names = BTreeSet::new();
    if let Some(taken) = rules
        .iter()
        .find(|rule| hooks.has_rule(rule.name()) || !names.insert(rule.name()))
    {
        return Err(unlace_base::error::UnlaceError::lowlevel(format!(
            "A rule is already named: {}",
            taken.name()
        )));
    }
    for mut rule in rules {
        rule.bind_helpers(&mut arch.userops);
        let state = RuleState::new(rule.group(), 0, rule.name());
        let group = rule.group().to_string();
        arch.add_rule(&group, state, Box::new(rule))?;
    }
    Ok(())
}

/// [`read_rules`] then [`register_rules`]: what `--rules FILE` does to a load.
pub fn register_file(arch: &mut Architecture, path: &Path) -> Result<(), String> {
    let rules = read_rules(path)?;
    register_rules(arch, rules).map_err(|error| format!("{}: {}", path.display(), error.explain()))
}

#[cfg(test)]
mod tests;
