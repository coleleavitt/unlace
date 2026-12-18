//! (unlace `tilmacros`) The integer value of an object-like C macro of an IDA
//! type library.
//!
//! A library keeps each `#define` as its replacement text, so `WAIT_OBJECT_0`
//! is `((STATUS_WAIT_0 ) + 0 )` and `STATUS_WAIT_0` is `((NTSTATUS)0x00000000L)`.
//! [`Macros::value`] evaluates such a text as a C constant expression: integer
//! literals with their `u`/`l`/`ll`/`i64` suffixes, the unary, arithmetic,
//! shift, bitwise, comparison and logical operators, parentheses, other macros
//! of the library, and casts.
//!
//! A cast to a type of a fixed width (`DWORD`, `NTSTATUS`, `unsigned short`,
//! `uint8_t`) converts the value to that width; a cast to a pointer-sized type
//! (`HANDLE`, `LONG_PTR`, any `T *`) keeps it, the widest any slot takes. A
//! cast to any other type (`long`, whose width depends on the platform, or a
//! name the reader does not know) makes the macro unknown, as do a negative
//! value shifted right, a division by zero, a string, a character, a float, an
//! identifier that is no macro of the library, a cycle and a text nested
//! deeper than the reader follows. A parenthesized name is a cast only when no
//! macro of the library has that name, so `(STATUS_WAIT_0) + 0` adds.
//!
//! The value is the expression's value as a 64-bit pattern; a slot takes as
//! many low bits as it is wide.

use std::collections::HashMap;

const MAX_DEPTH: usize = 32;
const MAX_TOKENS: usize = 512;

/// The object-like macros of one library, evaluated on demand.
pub struct Macros<'m> {
    /// Each name with its text, in library order, the first definition only.
    order: Vec<&'m str>,
    text: HashMap<&'m str, &'m str>,
    memo: HashMap<&'m str, Option<i64>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok<'t> {
    Num(i128),
    Ident(&'t str),
    Op(&'static str),
}

const OPS: &[&str] = &[
    "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "(", ")", "+", "-", "*", "/", "%", "<", ">",
    "&", "|", "^", "~", "!",
];

fn tokens(text: &str) -> Option<Vec<Tok<'_>>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Num(literal(&text[start..i])?));
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Ident(&text[start..i]));
        } else {
            let op = OPS.iter().find(|op| text[i..].starts_with(**op))?;
            out.push(Tok::Op(op));
            i += op.len();
        }
        if out.len() > MAX_TOKENS {
            return None;
        }
    }
    Some(out)
}

/// A decimal, octal or hexadecimal integer literal with its suffix.
fn literal(text: &str) -> Option<i128> {
    let lower = text.to_ascii_lowercase();
    let digits = ["ui64", "i64", "ull", "llu", "ll", "ul", "lu", "u", "l"]
        .iter()
        .find_map(|s| lower.strip_suffix(s))
        .unwrap_or(&lower);
    let value = if let Some(hex) = digits.strip_prefix("0x") {
        u64::from_str_radix(hex, 16).ok()?
    } else if digits.len() > 1 && digits.starts_with('0') {
        u64::from_str_radix(&digits[1..], 8).ok()?
    } else {
        digits.parse::<u64>().ok()?
    };
    Some(i128::from(value))
}

/// What a cast to the type spelled `words` does to a value: `Some(Some((bits,
/// signed)))` converts to that width, `Some(None)` keeps the value, `None`
/// makes the macro unknown.
fn cast(words: &[&str], pointer: bool) -> Option<Option<(u32, bool)>> {
    if pointer {
        return Some(None);
    }
    let spelled = words
        .iter()
        .filter(|w| !matches!(**w, "const" | "volatile"))
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    Some(Some(match spelled.as_str() {
        "BYTE" | "UCHAR" | "UINT8" | "BOOLEAN" | "uint8_t" | "unsigned char" => (8, false),
        "INT8" | "int8_t" | "signed char" => (8, true),
        "WORD" | "USHORT" | "UINT16" | "WCHAR" | "uint16_t" | "unsigned short"
        | "unsigned short int" => (16, false),
        "SHORT" | "INT16" | "int16_t" | "short" | "short int" | "signed short" => (16, true),
        "DWORD" | "DWORD32" | "UINT" | "UINT32" | "ULONG" | "ULONG32" | "uint32_t" | "unsigned"
        | "unsigned int" => (32, false),
        "LONG" | "LONG32" | "INT" | "INT32" | "BOOL" | "NTSTATUS" | "HRESULT" | "LSTATUS"
        | "int32_t" | "int" | "signed" | "signed int" => (32, true),
        "DWORD64"
        | "QWORD"
        | "UINT64"
        | "ULONG64"
        | "ULONGLONG"
        | "DWORDLONG"
        | "uint64_t"
        | "unsigned long long"
        | "unsigned long long int"
        | "unsigned __int64" => (64, false),
        "LONG64" | "INT64" | "LONGLONG" | "int64_t" | "long long" | "long long int"
        | "signed long long" | "__int64" => (64, true),
        "HANDLE" | "LONG_PTR" | "ULONG_PTR" | "INT_PTR" | "UINT_PTR" | "DWORD_PTR" | "SIZE_T"
        | "SSIZE_T" | "size_t" | "ssize_t" | "intptr_t" | "uintptr_t" | "ptrdiff_t" => {
            return Some(None);
        }
        _ => return None,
    }))
}

fn convert(v: i128, bits: u32, signed: bool) -> i128 {
    let bits_pattern = (v as u128) & (u128::MAX >> (128 - bits));
    if signed && bits_pattern >> (bits - 1) & 1 == 1 {
        bits_pattern as i128 - (1i128 << bits)
    } else {
        bits_pattern as i128
    }
}

impl<'m> Macros<'m> {
    /// The library's macros, the first definition of a name winning.
    pub fn new(macros: &'m [(String, String)]) -> Self {
        let mut text = HashMap::with_capacity(macros.len());
        let mut order = Vec::with_capacity(macros.len());
        for (name, body) in macros {
            if let std::collections::hash_map::Entry::Vacant(slot) = text.entry(name.as_str()) {
                slot.insert(body.as_str());
                order.push(name.as_str());
            }
        }
        Macros {
            order,
            text,
            memo: HashMap::new(),
        }
    }

    /// Whether the library defines `name`.
    pub fn defines(&self, name: &str) -> bool {
        self.text.contains_key(name)
    }

    /// The names the library defines, in library order.
    pub fn names(&self) -> impl Iterator<Item = &'m str> + '_ {
        self.order.iter().copied()
    }

    /// The value of the macro `name` as a 64-bit pattern, `None` when it is no
    /// integer constant expression.
    pub fn value(&mut self, name: &str) -> Option<i64> {
        self.eval_name(name, 0).map(|v| v as i64)
    }

    fn eval_name(&mut self, name: &str, depth: usize) -> Option<i128> {
        let (&key, &body) = self.text.get_key_value(name)?;
        if let Some(&known) = self.memo.get(key) {
            return known.map(i128::from);
        }
        if depth > MAX_DEPTH {
            return None;
        }
        // A cycle meets its own entry and reads as unknown.
        self.memo.insert(key, None);
        let value = tokens(body).and_then(|toks| {
            let mut p = Parser {
                toks: &toks,
                pos: 0,
                depth,
            };
            let v = p.expr(self, 0)?;
            (p.pos == toks.len()).then_some(v)
        });
        let value = value.filter(|v| (i128::from(i64::MIN)..=i128::from(u64::MAX)).contains(v));
        let stored = value.map(|v| v as i64);
        self.memo.insert(key, stored);
        stored.map(i128::from)
    }
}

struct Parser<'p, 't> {
    toks: &'p [Tok<'t>],
    pos: usize,
    depth: usize,
}

fn binary(op: &str) -> Option<u8> {
    Some(match op {
        "*" | "/" | "%" => 10,
        "+" | "-" => 9,
        "<<" | ">>" => 8,
        "<" | ">" | "<=" | ">=" => 7,
        "==" | "!=" => 6,
        "&" => 5,
        "^" => 4,
        "|" => 3,
        "&&" => 2,
        "||" => 1,
        _ => return None,
    })
}

impl<'t> Parser<'_, 't> {
    fn peek(&self) -> Option<Tok<'t>> {
        self.toks.get(self.pos).copied()
    }

    fn expr(&mut self, m: &mut Macros<'_>, min: u8) -> Option<i128> {
        let mut lhs = self.unary(m)?;
        while let Some(Tok::Op(op)) = self.peek() {
            let Some(prec) = binary(op).filter(|p| *p > min) else {
                break;
            };
            self.pos += 1;
            let rhs = self.expr(m, prec)?;
            lhs = match op {
                "*" => lhs.checked_mul(rhs)?,
                "/" => lhs.checked_div(rhs)?,
                "%" => lhs.checked_rem(rhs)?,
                "+" => lhs.checked_add(rhs)?,
                "-" => lhs.checked_sub(rhs)?,
                "<<" => {
                    let n = u32::try_from(rhs).ok().filter(|n| *n < 64)?;
                    convert(lhs << n, 64, lhs < 0)
                }
                ">>" if lhs < 0 => return None,
                ">>" => lhs >> u32::try_from(rhs).ok().filter(|n| *n < 64)?,
                "<" => i128::from(lhs < rhs),
                ">" => i128::from(lhs > rhs),
                "<=" => i128::from(lhs <= rhs),
                ">=" => i128::from(lhs >= rhs),
                "==" => i128::from(lhs == rhs),
                "!=" => i128::from(lhs != rhs),
                "&" => lhs & rhs,
                "^" => lhs ^ rhs,
                "|" => lhs | rhs,
                "&&" => i128::from(lhs != 0 && rhs != 0),
                "||" => i128::from(lhs != 0 || rhs != 0),
                _ => return None,
            };
        }
        Some(lhs)
    }

    fn unary(&mut self, m: &mut Macros<'_>) -> Option<i128> {
        let tok = self.peek()?;
        self.pos += 1;
        match tok {
            Tok::Num(v) => Some(v),
            Tok::Ident(name) => m.eval_name(name, self.depth + 1),
            Tok::Op("-") => self.unary(m)?.checked_neg(),
            Tok::Op("+") => self.unary(m),
            Tok::Op("~") => Some(!self.unary(m)?),
            Tok::Op("!") => Some(i128::from(self.unary(m)? == 0)),
            Tok::Op("(") => {
                if let Some((words, pointer, end)) = self.cast_type(m) {
                    self.pos = end;
                    let v = self.unary(m)?;
                    return Some(match cast(&words, pointer)? {
                        Some((bits, signed)) => convert(v, bits, signed),
                        None => v,
                    });
                }
                let v = self.expr(m, 0)?;
                (self.peek() == Some(Tok::Op(")"))).then(|| {
                    self.pos += 1;
                    v
                })
            }
            _ => None,
        }
    }

    /// At the token after a `(`: the type a cast names, whether it is a
    /// pointer, and the position after its `)`, when the parentheses hold
    /// only type words no macro defines and an operand follows them.
    fn cast_type(&self, m: &Macros<'_>) -> Option<(Vec<&'t str>, bool, usize)> {
        let mut words = Vec::new();
        let mut pointer = false;
        let mut i = self.pos;
        loop {
            match self.toks.get(i)? {
                Tok::Ident(w) if !pointer && !m.defines(w) => words.push(*w),
                Tok::Op("*") if !words.is_empty() => pointer = true,
                Tok::Op(")") => break,
                _ => return None,
            }
            i += 1;
        }
        let operand = matches!(
            self.toks.get(i + 1)?,
            Tok::Num(_) | Tok::Ident(_) | Tok::Op("(" | "-" | "+" | "~" | "!")
        );
        (!words.is_empty() && operand).then_some((words, pointer, i + 1))
    }
}

#[cfg(test)]
mod tests;
