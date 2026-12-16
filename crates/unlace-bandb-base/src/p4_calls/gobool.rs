//! **gobool** — narrow a Go boolean return's stale-high concatenation
//! (`docs/multilang.md` W4, the Go pack's return-ABI reading).
//!
//! ```text
//!   v2 = CONCAT71((undefined7)(v2 >> 8), a0[2] == '_');   -->  return a0[2] == '_';
//!   return v2 & 0xffffffff;
//! ```
//!
//! Go's ABI materializes a `bool` result as 0/1 in the LOW BYTE of the return
//! register and leaves the upper bytes unspecified: the compiler emits a bare
//! `SETcc AL` with no zeroing `XOR`, so the lifted dataflow is a
//! `PIECE(stale7, bool1)` feeding the `RETURN` — printed as the `CONCAT71`
//! artifact above. `SubvariableFlow::try_return_pull` rightly refuses to
//! narrow it (nothing proves the high bytes zero), and rustc never triggers
//! this because it zeroes first. The option asserts the ABI fact instead: a
//! RETURN whose value is a 7+1 concatenation whose low byte is a boolean
//! definition returns THAT BOOLEAN, so the value is rewritten to
//! `ZEXT(bool)` and the stale concatenation dies to ordinary dead code.
//!
//! The high bytes' content is deliberately overwritten (zeroed) — the
//! declared, documented intent of the option, mirroring `rustabi`'s reading
//! of the ScalarPair ABI: at `auto` (the default) the rule acts only when the
//! image's source language is Go or C, where those bytes are unspecified by the
//! ABI (the SysV x86-64 ABI likewise fixes only the low byte of a `_Bool`
//! return); `always` drops the language test (no-signal corpora, the stage test);
//! `off` keeps the faithful concatenation.
//!
//! A function with several returns usually reaches one RETURN through a
//! `MULTIEQUAL` of the constant returns and the concatenation. When the phi
//! feeds only the RETURN and each input is `0`, `1` or such a concatenation,
//! each concatenation input becomes `ZEXT(bool)` at the end of its
//! predecessor block (`narrow_phi`).
//!
//! C compilers leave the same shape at any return width. gcc's `setle al` over
//! a count still in `eax` is `PIECE(stale3, bool1)` returned in four bytes, and
//! reaches the RETURN or phi through a `COPY`, or as the `ZEXT` to `rax` of a
//! 32-bit write. clang's `mov al, 1` into a register it never cleared is the
//! concatenation over a constant, `PIECE(stale7, 1)`, which the rules may fold
//! to `(x & ~0xff) | 1`. Such a constant low byte is narrowed to the constant
//! only when another return of the function leaves a boolean over stale bytes
//! too, since nothing else says the high bytes are stale. A zero-extended
//! comparison, also the concatenation over the constant 0 that `xor %eax,%eax;
//! setle %al` leaves, is no such evidence: a `long` function returns one as
//! well, and gcc builds its `(x & ~0xff) | 1` with `xor dil,dil; or $1,%rdi`.
//! A concatenation over another constant high part is a value, not stale bytes,
//! and is left alone, as is one over a high part computed from constants until
//! the folding rules make it a constant.

use unlace_num::opcodes::OpCode;

use unlace_base::address::Address;
use unlace_base::types::int4;

use crate::action::{ActionGroupList, Rule};
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// Whether the rule has narrowed a boolean over stale bytes in the function:
/// the evidence [`returns_stale_boolean`] can no longer see once it is a `ZEXT`.
#[derive(Default)]
struct NarrowedStale(bool);
crate::unlace_func_state!(NarrowedStale, keep_across_clear: false);

/// The three-valued `gobool` gate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GoBoolMode {
    /// Keep the faithful concatenation.
    Off,
    /// Narrow when the image's source language is Go or C (the shipped default).
    #[default]
    Auto,
    /// Narrow whatever the detected language.
    Always,
}

impl crate::optionset::UnlaceOption for GoBoolMode {
    const NAME: &'static str = "gobool";
    crate::unlace_option_id!();

    fn unset() -> Self {
        GoBoolMode::Auto
    }

    fn shipped() -> Self {
        GoBoolMode::Auto
    }

    fn parse(value: &str) -> unlace_base::error::UnlaceResult<(Self, String)> {
        parse_gobool_mode(value).map_err(unlace_base::error::UnlaceError::parse)
    }
}

impl GoBoolMode {
    /// The catalog `current` token.
    pub fn as_str(self) -> &'static str {
        match self {
            GoBoolMode::Off => "off",
            GoBoolMode::Auto => "auto",
            GoBoolMode::Always => "always",
        }
    }
}

/// Parse an `option gobool` value.
pub fn parse_gobool_mode(value: &str) -> Result<(GoBoolMode, String), String> {
    let mode = match value.trim().to_ascii_lowercase().as_str() {
        "off" | "0" | "false" => GoBoolMode::Off,
        "auto" | "" => GoBoolMode::Auto,
        "always" | "on" | "1" | "true" => GoBoolMode::Always,
        other => {
            return Err(format!(
                "unknown gobool value {other:?} (expected off, auto or always)"
            ));
        }
    };
    Ok((
        mode,
        format!("Go boolean-return narrowing set to {}", mode.as_str()),
    ))
}

/// Is `code` an opcode whose output is a genuine boolean (0/1) byte?
fn produces_boolean(code: OpCode) -> bool {
    matches!(
        code,
        OpCode::CPUI_INT_EQUAL
            | OpCode::CPUI_INT_NOTEQUAL
            | OpCode::CPUI_INT_LESS
            | OpCode::CPUI_INT_SLESS
            | OpCode::CPUI_INT_LESSEQUAL
            | OpCode::CPUI_INT_SLESSEQUAL
            | OpCode::CPUI_INT_CARRY
            | OpCode::CPUI_INT_SCARRY
            | OpCode::CPUI_INT_SBORROW
            | OpCode::CPUI_BOOL_NEGATE
            | OpCode::CPUI_BOOL_XOR
            | OpCode::CPUI_BOOL_AND
            | OpCode::CPUI_BOOL_OR
            | OpCode::CPUI_FLOAT_EQUAL
            | OpCode::CPUI_FLOAT_NOTEQUAL
            | OpCode::CPUI_FLOAT_LESS
            | OpCode::CPUI_FLOAT_LESSEQUAL
            | OpCode::CPUI_FLOAT_NAN
    )
}

/// (unlace) `RuleGoBoolReturn` — rewrite `RETURN(PIECE(staleN-1, bool1))` into
/// `RETURN(ZEXT(bool1))` (option `gobool`, default auto).
pub struct RuleGoBoolReturn {
    /// Unit-test OR-override of the mode gate (the scheduled instance
    /// registers `false` and reads the live mode off the ArchContext).
    enabled: bool,
    /// Rule group (C++ `Rule::basegroup`).
    group: String,
}

impl RuleGoBoolReturn {
    /// Construct in group `g`; `enabled` forces the rule on (unit tests).
    pub fn with_group(enabled: bool, g: impl Into<String>) -> RuleGoBoolReturn {
        RuleGoBoolReturn {
            enabled,
            group: g.into(),
        }
    }
}

/// Is the narrowing live for this function?
pub fn live(data: &Funcdata) -> bool {
    match data.get_arch().unlace_options.get::<GoBoolMode>() {
        GoBoolMode::Off => false,
        GoBoolMode::Auto => {
            let lang = data.get_arch().source_lang;
            lang.is_go() || lang == crate::sourcelang::SourceLang::C
        }
        GoBoolMode::Always => true,
    }
}

impl Rule for RuleGoBoolReturn {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_RETURN]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(&self.group) {
            return None;
        }
        Some(Box::new(RuleGoBoolReturn {
            enabled: self.enabled,
            group: self.group.clone(),
        }))
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        if !self.enabled && !live(data) {
            return 0;
        }
        // RETURN carries the value in slot 1 (slot 0 is the return address).
        let Some(o) = data.obank().get(op) else {
            return 0;
        };
        if o.num_input() < 2 {
            return 0;
        }
        let Some(ret_vn) = o.get_in(1) else { return 0 };
        let Some(rv) = data.vbank().get(ret_vn) else {
            return 0;
        };
        if rv.get_size() < 2 || !rv.is_written() {
            return 0;
        }
        let Some(def) = rv.get_def() else { return 0 };
        let Some(d) = data.obank().get(def) else {
            return 0;
        };
        if d.code() == OpCode::CPUI_MULTIEQUAL {
            return narrow_phi(data, op, ret_vn, def);
        }
        let size = rv.get_size();
        let at = data.obank().get(op).expect("return op").get_addr().clone();
        let value = match stale_low(data, ret_vn) {
            // RETURN reads ZEXT(bool); the concatenation loses its reader and
            // dies to ordinary dead code, taking the stale high bytes with it.
            Some(Low::Bool { lo, stale }) => {
                let Some(storage) = return_storage(data, ret_vn) else {
                    return 0;
                };
                let Some((zext, out)) = new_zext(data, lo, size, at, &storage) else {
                    return 0;
                };
                data.op_insert_before(zext, op);
                if stale {
                    data.unlace_state_mut::<NarrowedStale>().0 = true;
                }
                out
            }
            // A constant low byte is a `return true`/`return false` only when
            // another return of the function shows the boolean result.
            Some(Low::Const(c)) if returns_stale_boolean(data) => data.new_constant(size, c),
            _ => return 0,
        };
        if data.op_set_input(op, value, 1).is_err() {
            return 0;
        }
        1
    }
}

/// The low byte of a stale concatenation: a genuine boolean definition, or the
/// constant `0` or `1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Low {
    /// `stale` is false when the high part is the constant 0 (`xor %eax,%eax;
    /// setle %al`): a zero-extended comparison, which says nothing of the
    /// function's other returns.
    Bool {
        lo: VarnodeId,
        stale: bool,
    },
    Const(u64),
}

/// The low byte of `vn` when only that byte is the value and the rest are stale:
/// `PIECE(staleN-1, low1)`, `(x & ~0xff) | c` (the same concatenation over a
/// constant, folded), or the zero extension of either (a 32-bit write of the
/// return register clears its top half), where the low byte is a one-byte
/// boolean definition or the constant `0` or `1`.
fn stale_low(data: &Funcdata, vn: VarnodeId) -> Option<Low> {
    stale_low_at(data, vn, 0)
}

/// [`stale_low`] below `depth` copies and extensions.
fn stale_low_at(data: &Funcdata, vn: VarnodeId, depth: u32) -> Option<Low> {
    const MAX_DEPTH: u32 = 4;
    let v = data.vbank().get(vn)?;
    let size = v.get_size();
    if size < 2 || !v.is_written() || depth > MAX_DEPTH {
        return None;
    }
    let p = data.obank().get(v.get_def()?)?;
    let constant = |vn: VarnodeId| {
        let c = data.vbank().get(vn)?;
        c.is_constant().then(|| c.get_offset())
    };
    match p.code() {
        // A copy of the value, or its extension to the wider return register.
        OpCode::CPUI_COPY | OpCode::CPUI_INT_ZEXT => stale_low_at(data, p.get_in(0)?, depth + 1),
        OpCode::CPUI_PIECE => {
            // PIECE(most-significant, least-significant).
            let (hi, lo) = (p.get_in(0)?, p.get_in(1)?);
            if data.vbank().get(hi)?.get_size() != size - 1 {
                return None;
            }
            // A high part computed from constants is no stale bytes: `xor
            // %eax,%eax` leaves `SUBPIECE(0:8, 1)` until the folding rules run.
            let high = constant(hi);
            if constant_valued(data, hi, MAX_DEPTH) && high != Some(0) {
                return None;
            }
            let lv = data.vbank().get(lo)?;
            if lv.get_size() != 1 {
                return None;
            }
            if let Some(c) = constant(lo) {
                return (c <= 1).then_some(Low::Const(c));
            }
            let ld = data.obank().get(lv.get_def()?)?;
            produces_boolean(ld.code()).then_some(Low::Bool {
                lo,
                stale: high.is_none(),
            })
        }
        OpCode::CPUI_INT_OR => {
            let c = constant(p.get_in(1)?)?;
            let and = data
                .obank()
                .get(data.vbank().get(p.get_in(0)?)?.get_def()?)?;
            let mask = unlace_base::address::calc_mask(size) & !0xff;
            let masked = and.code() == OpCode::CPUI_INT_AND && constant(and.get_in(1)?)? == mask;
            (masked && c <= 1).then_some(Low::Const(c))
        }
        _ => None,
    }
}

/// Is `vn` a constant, or computed from constants only by ops the folding rules
/// collapse (below `depth` ops)?
fn constant_valued(data: &Funcdata, vn: VarnodeId, depth: u32) -> bool {
    if data.vbank().get(vn).is_some_and(|v| v.is_constant()) {
        return true;
    }
    let Some(p) = def_op(data, vn) else {
        return false;
    };
    let folds = p.code() == OpCode::CPUI_COPY
        || (p.get_flags() & crate::op::pcodeop_flags::nocollapse == 0 && p.is_assignment());
    depth > 0
        && folds
        && p.num_input() > 0
        && (0..p.num_input()).all(|i| {
            p.get_in(i)
                .is_some_and(|x| constant_valued(data, x, depth - 1))
        })
}

/// Is `vn` the constant `0` or `1`, directly or as a copy?
fn boolean_constant(data: &Funcdata, vn: VarnodeId) -> bool {
    let small = |vn: VarnodeId| {
        data.vbank()
            .get(vn)
            .is_some_and(|v| v.is_constant() && v.get_offset() <= 1)
    };
    if small(vn) {
        return true;
    }
    let Some(copy) = def_op(data, vn).filter(|d| d.code() == OpCode::CPUI_COPY) else {
        return false;
    };
    copy.get_in(0).is_some_and(small)
}

/// The op that defines `vn`, if it is written.
fn def_op(data: &Funcdata, vn: VarnodeId) -> Option<&crate::op::PcodeOp> {
    data.obank().get(data.vbank().get(vn)?.get_def()?)
}

/// Is `vn` a boolean definition under high bytes the function left stale?
fn stale_boolean(data: &Funcdata, vn: VarnodeId) -> bool {
    matches!(stale_low(data, vn), Some(Low::Bool { stale: true, .. }))
}

/// Does some RETURN of the function return a boolean over stale bytes
/// ([`stale_boolean`]), directly or as an input of the phi it reads, or has the
/// rule narrowed one already?
fn returns_stale_boolean(data: &Funcdata) -> bool {
    if data.unlace_state::<NarrowedStale>().0 {
        return true;
    }
    data.obank().iter_code(OpCode::CPUI_RETURN).any(|id| {
        let Some(o) = data.obank().get(id) else {
            return false;
        };
        let Some(vn) = o.get_in(1).filter(|_| !o.is_dead()) else {
            return false;
        };
        if stale_boolean(data, vn) {
            return true;
        }
        def_op(data, vn).is_some_and(|p| {
            p.code() == OpCode::CPUI_MULTIEQUAL
                && (0..p.num_input()).any(|i| p.get_in(i).is_some_and(|x| stale_boolean(data, x)))
        })
    })
}

/// The storage of `ret_vn`, the value a RETURN reads, when it is not a unique.
///
/// The narrowed value is created there: a RETURN reading a unique would make the
/// recovered prototype's output storage a unique (`updateOutputTypes` takes the RETURN
/// varnode's address), which `callbacktype` then reads as a return wider than the slot
/// declares. A RETURN that already reads a unique is left alone.
fn return_storage(data: &Funcdata, ret_vn: VarnodeId) -> Option<Address> {
    let addr = data.vbank().get(ret_vn)?.get_addr().clone();
    let space = addr.get_space()?;
    (space.get_type() != unlace_base::space::spacetype::IPTR_INTERNAL).then_some(addr)
}

/// A new `INT_ZEXT` op at `at` reading `lo` into `size` bytes at `storage`: the op and
/// its output, not yet inserted.
fn new_zext(
    data: &mut Funcdata,
    lo: VarnodeId,
    size: int4,
    at: Address,
    storage: &Address,
) -> Option<(OpId, VarnodeId)> {
    let zext = data.new_op(1, at);
    data.op_set_opcode_code(zext, OpCode::CPUI_INT_ZEXT);
    data.op_set_input(zext, lo, 0).ok()?;
    let out = data.new_varnode_out_unlaned(size, storage, zext).ok()?;
    Some((zext, out))
}

/// The phi form: the RETURN `op` reads only the `MULTIEQUAL` `phi` (output `ret_vn`),
/// whose every input is the constant `0` or `1` or a `PIECE(stale7, bool1)`, at least
/// one of them a concatenation. Each concatenation input becomes `ZEXT(bool)`, placed at
/// the end of the input's predecessor block, so the merged value is the boolean on every
/// path. A phi read by anything else, or with any other input, is left alone.
fn narrow_phi(data: &mut Funcdata, op: OpId, ret_vn: VarnodeId, phi: OpId) -> int4 {
    if data.lone_descend(ret_vn) != Some(op) {
        return 0;
    }
    let Some(p) = data.obank().get(phi) else {
        return 0;
    };
    let Some(parent) = p.get_parent() else {
        return 0;
    };
    let Some(size) = data.vbank().get(ret_vn).map(|v| v.get_size()) else {
        return 0;
    };
    let Some(storage) = return_storage(data, ret_vn) else {
        return 0;
    };
    let mut lows = Vec::new();
    for slot in 0..p.num_input() {
        let Some(vn) = p.get_in(slot) else {
            return 0;
        };
        if let Some(low) = stale_low(data, vn) {
            lows.push((slot, low));
            continue;
        }
        if !boolean_constant(data, vn) {
            return 0;
        }
    }
    let has_stale = lows
        .iter()
        .any(|(_, low)| matches!(low, Low::Bool { stale: true, .. }));
    let has_const = lows.iter().any(|(_, low)| matches!(low, Low::Const(_)));
    if lows.is_empty() || (has_const && !has_stale && !returns_stale_boolean(data)) {
        return 0;
    }
    if has_stale {
        data.unlace_state_mut::<NarrowedStale>().0 = true;
    }
    for (slot, low) in lows {
        let value = match low {
            Low::Bool { lo, .. } => {
                let bl = data.bblocks_ref().block(parent).get_in(slot);
                let at = match data.bb_op_tail(bl).and_then(|t| data.obank().get(t)) {
                    Some(t) => t.get_addr().clone(),
                    None => data.obank().get(phi).expect("phi op").get_addr().clone(),
                };
                let Some((zext, out)) = new_zext(data, lo, size, at, &storage) else {
                    return 0;
                };
                data.op_insert_end(zext, bl);
                out
            }
            Low::Const(c) => data.new_constant(size, c),
        };
        if data.op_set_input(phi, value, slot).is_err() {
            return 0;
        }
    }
    1
}

#[cfg(test)]
#[path = "gobool/tests.rs"]
mod tests;
