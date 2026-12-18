//! `[[pattern]]` tables: a rewrite over several ops joined by their data flow,
//! in one block or a short run of blocks.
//!
//! ```toml
//! [[pattern]]
//! name = "listinit"
//! group = "analysis"
//! ops = ["STORE(OFFSET(h:8, 0), h)", "STORE(OFFSET(h, 8), h)"]
//! replace = ["call InitializeListHead(h)"]
//! ```
//!
//! - `ops` are the ops to find, each `[x =] OPCODE(input, ...)`. An input is
//!   an expression as in a `[[rule]]` ([`super::pattern`]), or
//!   `OFFSET(expr, N)`, a pointer that is `expr` plus `N` bytes through
//!   copies, casts, constant additions and constant pointer steps. `x =`
//!   names the op's output; a capture used in several ops is one Varnode, so
//!   the ops are joined by their data flow. `LOAD(ptr)` and `STORE(ptr, value)`
//!   leave out the address space.
//! - `where` (optional) are checks on the captures: `const(x)`,
//!   `nonconst(x)`, `distinct(x, y)`, and comparisons of constant captures
//!   and numbers (`n == 8`, `hi > lo + 4`).
//! - `blocks` (optional, 1 to 4, default 1) is how many blocks the ops may
//!   span: a run where each block's only predecessor is the one before, and
//!   every other successor of the one before ends the function without
//!   returning.
//! - `replace` are what the ops become, in order: `call NAME(args)` (a call
//!   of the helper `NAME`, placed after the last op found), `x = call
//!   NAME(args)` or `x = expr` (the op that wrote `x` computes this instead).
//!
//! Checks without a program: the opcodes and their inputs, that every
//! capture the checks and the replacement read is one the ops name, that an
//! op output is named once, and the statement syntax.

use std::collections::BTreeMap;

use unlace_num::opcodes::OpCode;

use super::pattern::{self, Expr, Kind, Number};
use super::sizes::Shape;

/// The most ops one pattern finds, and the most statements it writes.
const MAX_LINES: usize = 16;

/// The longest run of blocks a pattern may span.
pub(super) const MAX_BLOCKS: usize = 4;

/// One input of a pattern op: what the Varnode there must be.
#[derive(Clone, Debug)]
pub(super) enum Node {
    Capture {
        slot: usize,
        size: Option<i32>,
    },
    Const {
        value: Number,
        size: Option<i32>,
    },
    Masked {
        value: u64,
        mask: u64,
        size: Option<i32>,
    },
    /// The Varnode is written by an op of this opcode, over these inputs.
    Op {
        code: OpCode,
        inputs: Vec<Node>,
        size: Option<i32>,
    },
    /// The Varnode is the base plus this many bytes.
    Offset {
        base: Box<Node>,
        bytes: i64,
    },
}

/// One op of the pattern.
#[derive(Clone, Debug)]
pub(super) struct Line {
    /// The capture its output is, when named.
    pub(super) out: Option<usize>,
    pub(super) code: OpCode,
    pub(super) inputs: Vec<Node>,
    pub(super) size: Option<i32>,
}

/// A value the replacement builds.
#[derive(Clone, Debug)]
pub(super) enum Value {
    Capture {
        slot: usize,
        size: Option<i32>,
    },
    Const {
        value: Number,
        size: Option<i32>,
    },
    Op {
        code: OpCode,
        shape: Shape,
        inputs: Vec<Value>,
        size: Option<i32>,
    },
}

/// A call of a helper: its name and arguments.
#[derive(Clone, Debug)]
pub(super) struct Call {
    pub(super) helper: String,
    pub(super) args: Vec<Value>,
}

/// One statement of the replacement.
#[derive(Clone, Debug)]
pub(super) enum Stmt {
    /// A call placed after the last op found.
    Call(Call),
    /// The op that wrote the capture becomes this call.
    SetCall { slot: usize, call: Call },
    /// The op that wrote the capture computes this value.
    Set { slot: usize, value: Value },
}

/// One side of a comparison: a constant capture's value plus a number, or a
/// number.
#[derive(Clone, Copy, Debug)]
pub(super) struct Term {
    pub(super) slot: Option<usize>,
    pub(super) add: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// One `where` check.
#[derive(Clone, Debug)]
pub(super) enum Check {
    Const(usize),
    NonConst(usize),
    Distinct(usize, usize),
    Compare { lhs: Term, cmp: Cmp, rhs: Term },
}

/// A checked pattern.
#[derive(Clone, Debug)]
pub(super) struct DagProgram {
    pub(super) lines: Vec<Line>,
    pub(super) slots: Vec<String>,
    pub(super) checks: Vec<Check>,
    pub(super) blocks: usize,
    pub(super) replace: Vec<Stmt>,
}

impl DagProgram {
    /// Every helper name the replacement calls, once each, in order.
    pub(super) fn helpers(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for stmt in &self.replace {
            let call = match stmt {
                Stmt::Call(call) | Stmt::SetCall { call, .. } => call,
                Stmt::Set { .. } => continue,
            };
            if !names.contains(&call.helper) {
                names.push(call.helper.clone());
            }
        }
        names
    }
}

/// Which key a problem is in, and what it is.
pub(super) struct DagProblem {
    pub(super) key: &'static str,
    pub(super) message: String,
}

fn problem(key: &'static str, message: String) -> DagProblem {
    DagProblem { key, message }
}

/// How many inputs a pattern writes for `code`, or `None` when a pattern
/// cannot use it.
fn pattern_inputs(code: OpCode) -> Option<usize> {
    use OpCode::*;
    match code {
        CPUI_LOAD | CPUI_COPY | CPUI_CAST => Some(1),
        CPUI_STORE | CPUI_PTRSUB => Some(2),
        CPUI_PTRADD => Some(3),
        _ => Shape::of(code).map(Shape::inputs),
    }
}

/// Check one pattern: its `ops`, `where`, `blocks` and `replace`.
pub(super) fn compile(
    ops: &[&str],
    checks: &[&str],
    blocks: i64,
    replace: &[&str],
) -> Result<DagProgram, DagProblem> {
    if ops.is_empty() || ops.len() > MAX_LINES {
        return Err(problem(
            "ops",
            format!("a pattern finds 1 to {MAX_LINES} ops"),
        ));
    }
    if replace.is_empty() || replace.len() > MAX_LINES {
        return Err(problem(
            "replace",
            format!("a pattern writes 1 to {MAX_LINES} statements"),
        ));
    }
    if !(1..=MAX_BLOCKS as i64).contains(&blocks) {
        return Err(problem(
            "blocks",
            format!("a pattern spans 1 to {MAX_BLOCKS} blocks"),
        ));
    }
    let mut slots = Slots::default();
    let mut lines = Vec::new();
    for text in ops {
        lines.push(line(text, &mut slots).map_err(|message| problem("ops", message))?);
    }
    let anchor = lines.last().map(|line| line.code);
    if anchor == Some(OpCode::CPUI_COPY) {
        return Err(problem(
            "ops",
            "the last op is the one the pattern is tried at, and it is not a COPY".to_string(),
        ));
    }
    let checks = checks
        .iter()
        .map(|text| check(text, &slots).map_err(|message| problem("where", message)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut set = Vec::new();
    let mut statements = Vec::new();
    for text in replace {
        let stmt =
            statement(text, &slots, &lines).map_err(|message| problem("replace", message))?;
        if let Stmt::Set { slot, .. } | Stmt::SetCall { slot, .. } = &stmt {
            if set.contains(slot) {
                let message = format!("`{}` is set twice in `{text}`", slots.names[*slot]);
                return Err(problem("replace", message));
            }
            set.push(*slot);
        }
        statements.push(stmt);
    }
    Ok(DagProgram {
        lines,
        slots: slots.names,
        checks,
        blocks: blocks as usize,
        replace: statements,
    })
}

#[derive(Default)]
struct Slots {
    names: Vec<String>,
    index: BTreeMap<String, usize>,
    /// The captures an op output is: each is named so once.
    outputs: Vec<usize>,
}

impl Slots {
    fn slot(&mut self, name: &str) -> usize {
        if let Some(&slot) = self.index.get(name) {
            return slot;
        }
        let slot = self.names.len();
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), slot);
        slot
    }

    fn bound(&self, name: &str, text: &str) -> Result<usize, String> {
        self.index
            .get(name)
            .copied()
            .ok_or_else(|| format!("unbound capture `{name}` in `{text}`: no op names it"))
    }
}

fn syntax(text: &str, error: pattern::SyntaxError) -> String {
    format!(
        "{} at character {} of `{text}`",
        error.message,
        error.at + 1
    )
}

/// `name = rest` with `name` a capture, or `(None, text)`.
fn assignment(text: &str) -> (Option<&str>, &str) {
    let Some((lhs, rhs)) = text.split_once('=') else {
        return (None, text);
    };
    let name = lhs.trim();
    let capture = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if capture && !rhs.starts_with('=') {
        (Some(name), rhs.trim())
    } else {
        (None, text)
    }
}

fn line(text: &str, slots: &mut Slots) -> Result<Line, String> {
    let (out, body) = assignment(text);
    let expr = pattern::parse_dag(body).map_err(|error| syntax(body, error))?;
    let Kind::Op(code, inputs) = &expr.kind else {
        return Err(format!("`{body}` is not an op: each entry of `ops` is one"));
    };
    let code = *code;
    let inputs = op_inputs(code, inputs, body, slots)?;
    if code == OpCode::CPUI_STORE && (out.is_some() || expr.size.is_some()) {
        return Err(format!("a STORE has no output, in `{text}`"));
    }
    let out = match out {
        Some(name) => {
            let slot = slots.slot(name);
            if slots.outputs.contains(&slot) {
                return Err(format!("`{name}` names the output of two ops, in `{text}`"));
            }
            slots.outputs.push(slot);
            Some(slot)
        }
        None => None,
    };
    Ok(Line {
        out,
        code,
        inputs,
        size: expr.size,
    })
}

fn op_inputs(
    code: OpCode,
    inputs: &[Expr],
    text: &str,
    slots: &mut Slots,
) -> Result<Vec<Node>, String> {
    let name = unlace_num::opcodes::get_opname(code);
    let Some(count) = pattern_inputs(code) else {
        return Err(format!(
            "a pattern cannot use {name}: it finds data flow, loads and stores, not control flow, calls or joins"
        ));
    };
    if inputs.len() != count {
        return Err(format!(
            "{name} takes {count} input{} in a pattern, in `{text}`",
            if count == 1 { "" } else { "s" }
        ));
    }
    inputs
        .iter()
        .map(|input| node(input, text, slots))
        .collect()
}

fn node(expr: &Expr, text: &str, slots: &mut Slots) -> Result<Node, String> {
    let size = expr.size;
    Ok(match &expr.kind {
        Kind::Capture(name) => Node::Capture {
            slot: slots.slot(name),
            size,
        },
        Kind::Const(value) => Node::Const {
            value: *value,
            size,
        },
        Kind::Masked { value, mask } => {
            if value & !mask != 0 {
                return Err(format!(
                    "a masked constant has value bits outside its mask, in `{text}`"
                ));
            }
            Node::Masked {
                value: *value,
                mask: *mask,
                size,
            }
        }
        Kind::Op(code, inputs) => {
            if *code == OpCode::CPUI_STORE {
                return Err(format!("a STORE has no output to read, in `{text}`"));
            }
            Node::Op {
                code: *code,
                inputs: op_inputs(*code, inputs, text, slots)?,
                size,
            }
        }
        Kind::Offset(base, bytes) => {
            if size.is_some() {
                return Err(format!(
                    "OFFSET is as wide as its pointer: size the pointer, in `{text}`"
                ));
            }
            let magnitude = i64::try_from(bytes.magnitude)
                .map_err(|_| format!("OFFSET bytes out of range, in `{text}`"))?;
            Node::Offset {
                base: Box::new(node(base, text, slots)?),
                bytes: if bytes.negative {
                    -magnitude
                } else {
                    magnitude
                },
            }
        }
    })
}

fn value(expr: &Expr, text: &str, slots: &Slots) -> Result<Value, String> {
    let size = expr.size;
    Ok(match &expr.kind {
        Kind::Capture(name) => Value::Capture {
            slot: slots.bound(name, text)?,
            size,
        },
        Kind::Const(value) => {
            if let Some(size) = size {
                value
                    .bits(size)
                    .ok_or_else(|| format!("a constant does not fit {size} bytes, in `{text}`"))?;
            }
            Value::Const {
                value: *value,
                size,
            }
        }
        Kind::Masked { .. } => {
            return Err(format!(
                "a masked constant matches many values, so a replacement cannot hold it, in `{text}`"
            ));
        }
        Kind::Offset(..) => {
            return Err(format!("OFFSET is written only in `ops`, in `{text}`"));
        }
        Kind::Op(code, inputs) => {
            let name = unlace_num::opcodes::get_opname(*code);
            let Some(shape) = Shape::of(*code) else {
                return Err(format!(
                    "a replacement cannot use {name}: only ops whose effect is their output, in `{text}`"
                ));
            };
            if inputs.len() != shape.inputs() {
                return Err(format!(
                    "{name} takes {} input{}, in `{text}`",
                    shape.inputs(),
                    if shape.inputs() == 1 { "" } else { "s" }
                ));
            }
            Value::Op {
                code: *code,
                shape,
                inputs: inputs
                    .iter()
                    .map(|input| value(input, text, slots))
                    .collect::<Result<_, _>>()?,
                size,
            }
        }
    })
}

fn call(body: &str, text: &str, slots: &Slots) -> Result<Call, String> {
    let (helper, args) = pattern::parse_call(body).map_err(|error| syntax(body, error))?;
    if unlace_num::opcodes::get_opcode(&helper).is_some() {
        return Err(format!(
            "`{helper}` is an opcode, not a helper: a call names a function, in `{text}`"
        ));
    }
    let args = args
        .iter()
        .map(|arg| value(arg, text, slots))
        .collect::<Result<_, _>>()?;
    Ok(Call { helper, args })
}

fn statement(text: &str, slots: &Slots, lines: &[Line]) -> Result<Stmt, String> {
    let (target, body) = assignment(text);
    let body = body.trim();
    let called = body
        .strip_prefix("call")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map(str::trim);
    let Some(name) = target else {
        let Some(rest) = called else {
            return Err(format!(
                "`{text}` is not a statement: write `call NAME(args)`, `x = call NAME(args)` or `x = expr`"
            ));
        };
        return Ok(Stmt::Call(call(rest, text, slots)?));
    };
    let slot = slots.bound(name, text)?;
    if !lines.iter().any(|line| line.out == Some(slot)) {
        return Err(format!(
            "`{name}` is not the output of an op of the pattern, so nothing writes it to change, in `{text}`"
        ));
    }
    match called {
        Some(rest) => Ok(Stmt::SetCall {
            slot,
            call: call(rest, text, slots)?,
        }),
        None => {
            let expr = pattern::parse(body).map_err(|error| syntax(body, error))?;
            Ok(Stmt::Set {
                slot,
                value: value(&expr, text, slots)?,
            })
        }
    }
}

fn check(text: &str, slots: &Slots) -> Result<Check, String> {
    let text_trim = text.trim();
    let predicate = |name: &str| {
        text_trim
            .strip_prefix(name)
            .and_then(|rest| rest.trim().strip_prefix('('))
            .and_then(|rest| rest.strip_suffix(')'))
            .map(|args| args.split(',').map(str::trim).collect::<Vec<_>>())
    };
    if let Some(args) = predicate("nonconst") {
        let [x] = args[..] else {
            return Err(format!("nonconst takes one capture, in `{text}`"));
        };
        return Ok(Check::NonConst(slots.bound(x, text)?));
    }
    if let Some(args) = predicate("const") {
        let [x] = args[..] else {
            return Err(format!("const takes one capture, in `{text}`"));
        };
        return Ok(Check::Const(slots.bound(x, text)?));
    }
    if let Some(args) = predicate("distinct") {
        let [x, y] = args[..] else {
            return Err(format!("distinct takes two captures, in `{text}`"));
        };
        return Ok(Check::Distinct(
            slots.bound(x, text)?,
            slots.bound(y, text)?,
        ));
    }
    const CMPS: [(&str, Cmp); 6] = [
        ("==", Cmp::Eq),
        ("!=", Cmp::Ne),
        ("<=", Cmp::Le),
        (">=", Cmp::Ge),
        ("<", Cmp::Lt),
        (">", Cmp::Gt),
    ];
    for (spelling, cmp) in CMPS {
        if let Some((lhs, rhs)) = text_trim.split_once(spelling) {
            return Ok(Check::Compare {
                lhs: term(lhs, text, slots)?,
                cmp,
                rhs: term(rhs, text, slots)?,
            });
        }
    }
    Err(format!(
        "`{text}` is not a check: write const(x), nonconst(x), distinct(x, y) or a comparison"
    ))
}

fn number(text: &str) -> Option<i64> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest.trim()),
        None => (false, text),
    };
    let magnitude = match digits.strip_prefix("0x") {
        Some(hex) => i64::from_str_radix(hex, 16).ok()?,
        None => digits.parse::<i64>().ok()?,
    };
    Some(if negative { -magnitude } else { magnitude })
}

fn term(side: &str, text: &str, slots: &Slots) -> Result<Term, String> {
    let side = side.trim();
    if let Some(add) = number(side) {
        return Ok(Term { slot: None, add });
    }
    let split = side.find(['+', '-']);
    let (name, add) = match split {
        Some(at) => {
            let rest = side[at + 1..].trim();
            let n = number(rest).ok_or_else(|| format!("`{rest}` is not a number, in `{text}`"))?;
            (
                side[..at].trim(),
                if &side[at..=at] == "-" { -n } else { n },
            )
        }
        None => (side, 0),
    };
    Ok(Term {
        slot: Some(slots.bound(name, text)?),
        add,
    })
}
