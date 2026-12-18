//! (unlace `swiftstr`) A Swift string literal as one value: both words of a
//! `Swift.String` become the literal.
//!
//! ```text
//!   v25._1 = (unsigned long)"meaning_guess";        -->  return "meaning_guess";
//!   v25._0 = 0x5f676e696e61656d;
//!   return v25;
//!   v71 = 0x636172745f72;                           -->  return "character_trace";
//!   v39._1 = v71 | 0xef65000000000000;
//!   v39._0 = 0x6574636172616863;
//!   (p->label)._countAndFlagsBits = 0x...;          -->  p->label = "dialogue_tap";
//!   (p->label)._object = 0xec0000007061745f;
//! ```
//!
//! [`RuleSwiftString`](crate::swiftstr::RuleSwiftString) replaces a literal's
//! object word and leaves its count word, so a returned or stored string still
//! reads as two assignments. This rule takes the pair as a whole: the two
//! 8-byte halves of a 16-byte `PIECE` (a two-word return, high half the
//! object word), or two 8-byte `STORE`s eight bytes apart in one block with
//! no memory access between them (count word below). It evaluates both words
//! along every way into the pair: through copies, constant arithmetic (`|`,
//! `&`, `^`, `+`, shifts, extensions, a narrower `PIECE`, pointer offsets) and
//! the `MULTIEQUAL`s on the way, taking the same incoming edge for both words
//! at each join. The words a compiler builds in pieces (`r | 0xef65…` after a
//! join of the low bytes) are constants on each edge. Every way must decode to
//! a literal ([`decode_pair`]): a small string from the two words, an
//! immortal one from its count word and the read-only payload its object word
//! points at, or a literal the object rewrite already made with a count word
//! that agrees.
//!
//! When the two words wait on different two-way joins, the joins must be the
//! `csel` pair of one branch condition ([`arm_condition`], [`same_arm`], as
//! the object rewrite pairs them): each edge of the later join fixes the
//! matching edge of the earlier one. Once the earlier join's `MULTIEQUAL`s
//! are gone its diamond decides nothing, so its empty arm and branch are
//! removed ([`fold_empty_diamond`]) instead of printing as an empty `if`.
//!
//! The pair is then replaced by one 16-byte value typed `Swift.String`: a
//! `BUILTIN_STRINGDATA` user op of the literal (printed as the literal) where
//! the words are the same on every way, else a 16-byte `MULTIEQUAL` at the
//! join of such values, each computed at the end of its edge's predecessor
//! (a pure op, where the code computed the two words). The `PIECE` becomes
//! that value (or its copy); the two stores become one 16-byte store at the
//! count word's address (the whole field's, when that address is the field's
//! first word). The ops that computed only the old words are removed. A join
//! nested in an edge is split only when it dominates the edge's predecessor,
//! and no join twice; the evaluation is bounded ([`MAX_WAYS`], [`MAX_STEPS`]).
//! A `RETURN` of such a value returns `Swift.String` ([`is_whole_string`]),
//! so the literal prints without a cast to the two-word pair.
//!
//! Part of `option swiftstr` (live under the same test, [`crate::swiftstr::live`]).

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::action::{ActionGroupList, Rule};
use crate::context::{BlockId, OpId, VarnodeId};
use crate::dtype::{Datatype, TypeField, type_metatype};
use crate::funcdata::Funcdata;
use crate::swiftstr::{
    MAX_SCAN, address_parts, arm_condition, decode_small, immortal_count, immortal_payload, live,
    read_immortal, same_arm, small_count,
};
use crate::userop::BUILTIN_STRINGDATA;

/// The structure a whole Swift string is typed as.
pub const STRING_NAME: &str = "Swift.String";

/// The most ways (leaves of the split joins) one pair is evaluated along.
pub const MAX_WAYS: usize = 64;

/// The most ops one word's evaluation along one way visits.
pub const MAX_STEPS: usize = 64;

/// A word's value along one way: a constant, or a literal the object rewrite
/// already put in place of an object word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Word {
    Const(u64),
    Text(Vec<u8>),
}

/// Why a word has no value on the way chosen so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    /// It depends on a join (this `MULTIEQUAL` of this block) whose edge is
    /// not chosen yet.
    Split(BlockId, OpId),
    /// It is not a constant on any way.
    Fail,
}

/// The incoming edge taken at each join split so far.
type Choice = Vec<(BlockId, int4)>;

/// How one pair's literal is built: one literal, or a join of the literals
/// each incoming edge carries.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Leaf(Vec<u8>),
    /// The join split, the earlier join of the same condition its edges
    /// also decide, and the plan of each edge.
    Join(BlockId, Option<BlockId>, Vec<Plan>),
}

impl Plan {
    /// The earlier joins the plan decides through a later one.
    fn correlated(&self, out: &mut Vec<BlockId>) {
        if let Plan::Join(_, also, arms) = self {
            out.extend(*also);
            for arm in arms {
                arm.correlated(out);
            }
        }
    }
}

/// The UTF-8 bytes a `BUILTIN_STRINGDATA` op stands for.
fn stringdata_text(data: &Funcdata, op: OpId) -> Option<Vec<u8>> {
    let o = data.obank().get(op)?;
    let id = data.vbank().get(o.get_in(0)?)?;
    if o.code() != OpCode::CPUI_CALLOTHER
        || !id.is_constant()
        || id.get_offset() != u64::from(BUILTIN_STRINGDATA)
    {
        return None;
    }
    let key = data.vbank().get(o.get_in(1)?)?.get_addr().clone();
    let strings = data.get_arch().internal_strings.clone()?;
    let strings = strings.borrow();
    let mut bytes = strings.base.get_string_data_cached(&key).to_vec();
    if bytes.last() == Some(&0) {
        bytes.pop();
    }
    Some(bytes)
}

fn mask(value: u64, size: int4) -> u64 {
    if size >= 8 {
        value
    } else {
        value & ((1u64 << (8 * size.max(0))) - 1)
    }
}

/// The value of `vn` along the way `choice` describes.
fn word(data: &Funcdata, vn: VarnodeId, choice: &Choice, steps: &mut usize) -> Result<Word, Stop> {
    *steps += 1;
    if *steps > MAX_STEPS {
        return Err(Stop::Fail);
    }
    let v = data.vbank().get(vn).ok_or(Stop::Fail)?;
    let size = v.get_size();
    if size > 8 {
        return Err(Stop::Fail);
    }
    if v.is_constant() {
        return Ok(Word::Const(mask(v.get_offset(), size)));
    }
    let def = v
        .get_def()
        .and_then(|d| data.obank().get(d))
        .ok_or(Stop::Fail)?;
    let input = |i: int4| def.get_in(i).ok_or(Stop::Fail);
    let constant = |i: int4, steps: &mut usize| match word(data, input(i)?, choice, steps)? {
        Word::Const(c) => Ok(c),
        Word::Text(_) => Err(Stop::Fail),
    };
    let value = match def.code() {
        OpCode::CPUI_COPY | OpCode::CPUI_CAST => {
            return match word(data, input(0)?, choice, steps)? {
                Word::Const(c) => Ok(Word::Const(mask(c, size))),
                text => Ok(text),
            };
        }
        OpCode::CPUI_CALLOTHER => {
            return stringdata_text(data, v.get_def().ok_or(Stop::Fail)?)
                .map(Word::Text)
                .ok_or(Stop::Fail);
        }
        OpCode::CPUI_MULTIEQUAL => {
            let block = def.get_parent().ok_or(Stop::Fail)?;
            return match choice.iter().find(|(b, _)| *b == block) {
                Some(&(_, edge)) => word(data, input(edge)?, choice, steps),
                None => Err(Stop::Split(block, v.get_def().ok_or(Stop::Fail)?)),
            };
        }
        OpCode::CPUI_INT_OR => constant(0, steps)? | constant(1, steps)?,
        OpCode::CPUI_INT_AND => constant(0, steps)? & constant(1, steps)?,
        OpCode::CPUI_INT_XOR => constant(0, steps)? ^ constant(1, steps)?,
        OpCode::CPUI_INT_ADD | OpCode::CPUI_PTRSUB => {
            constant(0, steps)?.wrapping_add(constant(1, steps)?)
        }
        OpCode::CPUI_PTRADD => {
            let base = constant(0, steps)?;
            let index = constant(1, steps)?;
            base.wrapping_add(index.wrapping_mul(constant(2, steps)?))
        }
        OpCode::CPUI_INT_LEFT | OpCode::CPUI_INT_RIGHT => {
            let x = constant(0, steps)?;
            let by = constant(1, steps)?;
            match (by < 64, def.code() == OpCode::CPUI_INT_LEFT) {
                (false, _) => 0,
                (true, true) => x << by,
                (true, false) => x >> by,
            }
        }
        OpCode::CPUI_INT_ZEXT => constant(0, steps)?,
        OpCode::CPUI_PIECE => {
            let low_size = data
                .vbank()
                .get(input(1)?)
                .map(|l| l.get_size())
                .ok_or(Stop::Fail)?;
            if !(1..8).contains(&low_size) {
                return Err(Stop::Fail);
            }
            (constant(0, steps)? << (8 * low_size)) | constant(1, steps)?
        }
        _ => return Err(Stop::Fail),
    };
    Ok(Word::Const(mask(value, size)))
}

/// The count word a small string of `bytes` carries: its first eight bytes.
fn small_count_word(bytes: &[u8]) -> u64 {
    let mut word = [0u8; 8];
    let n = bytes.len().min(8);
    word[..n].copy_from_slice(&bytes[..n]);
    u64::from_le_bytes(word)
}

/// The literal `(object, count)` spells: a small string's two words, an
/// immortal object word with a count word that states the payload's length
/// and ASCII flag, or an object word already rewritten to its literal whose
/// count word agrees with it.
pub fn decode_pair(data: &Funcdata, object: &Word, count: &Word, at: &Address) -> Option<Vec<u8>> {
    let Word::Const(count) = *count else {
        return None;
    };
    match object {
        Word::Const(object) if small_count(*object).is_some() => {
            decode_small(count, *object).map(|l| l.bytes)
        }
        Word::Const(object) => {
            let payload = immortal_payload(*object)?;
            let stated = immortal_count(count)?;
            read_immortal(data, payload, Some(stated), at).map(|l| l.bytes)
        }
        Word::Text(bytes) => text_agrees(bytes, count).then(|| bytes.clone()),
    }
}

/// Does `count` state the literal `bytes`: a small string's first eight bytes
/// (up to 15 bytes), else an immortal count of their length and ASCII flag?
fn text_agrees(bytes: &[u8], count: u64) -> bool {
    if core::str::from_utf8(bytes).is_err() {
        return false;
    }
    if bytes.len() <= 15 {
        return count == small_count_word(bytes);
    }
    immortal_count(count) == Some((bytes.len() as u64, bytes.is_ascii()))
}

/// Does `block` end in an indirect branch? A switch's edge straight to a
/// join carries the words the switch block built for some cases, and a
/// table read past its end adds edges no execution takes.
fn ends_in_switch(data: &Funcdata, block: BlockId) -> bool {
    data.bb_op_tail(block)
        .and_then(|t| data.obank().get(t))
        .is_some_and(|o| o.code() == OpCode::CPUI_BRANCHIND)
}

/// For each edge of the two-way join of `later`, the edge of the two-way
/// join of `earlier` the same branch condition takes ([`arm_condition`],
/// [`same_arm`]): the `csel` pairs that pick a string's two words apart.
fn correlated_edges(data: &Funcdata, earlier: OpId, later: OpId) -> Option<[int4; 2]> {
    let mut edges = [0; 2];
    for (j, edge) in edges.iter_mut().enumerate() {
        let arm = arm_condition(data, later, j as int4)?;
        *edge = (0..2).find(|&i| {
            arm_condition(data, earlier, i).is_some_and(|other| same_arm(data, arm, other))
        })?;
    }
    (edges[0] != edges[1]).then_some(edges)
}

/// The plan for the pair `(object, count)` along the ways `choice` leaves
/// open; `feeds` is the block whose end a leaf is computed at (`None`: where
/// the pair is). `ways` counts the leaves made so far.
fn plan(
    data: &Funcdata,
    object: VarnodeId,
    count: VarnodeId,
    choice: &mut Choice,
    feeds: Option<BlockId>,
    at: &Address,
    ways: &mut usize,
) -> Option<Plan> {
    let mut steps = 0usize;
    let o = word(data, object, choice, &mut steps);
    let mut steps = 0usize;
    let c = word(data, count, choice, &mut steps);
    // The join split here, and the earlier one its edges decide too.
    let (split, also) = match (&o, &c) {
        (Ok(o), Ok(c)) => {
            *ways += 1;
            if *ways > MAX_WAYS || feeds.is_some_and(|p| ends_in_switch(data, p)) {
                return None;
            }
            return decode_pair(data, o, c, at).map(Plan::Leaf);
        }
        (Err(Stop::Fail), _) | (_, Err(Stop::Fail)) => return None,
        (Err(Stop::Split(a, pa)), Err(Stop::Split(b, pb))) if a != b => {
            let graph = data.bblocks_ref();
            let (later, earlier, pl, pe) = if graph.dominates(*a, Some(*b)) {
                (*b, *a, *pb, *pa)
            } else if graph.dominates(*b, Some(*a)) {
                (*a, *b, *pa, *pb)
            } else {
                return None;
            };
            (later, Some((earlier, correlated_edges(data, pe, pl)?)))
        }
        (Err(Stop::Split(a, _)), _) | (_, Err(Stop::Split(a, _))) => (*a, None),
    };
    if choice
        .iter()
        .any(|(b, _)| *b == split || also.is_some_and(|(e, _)| *b == e))
    {
        return None;
    }
    if let Some(p) = feeds
        && !data.bblocks_ref().dominates(split, Some(p))
    {
        return None;
    }
    let graph = data.bblocks_ref();
    let join = graph.block(split);
    let n = join.size_in();
    if n < 2 {
        return None;
    }
    let preds: Vec<BlockId> = (0..n).map(|i| join.get_in(i)).collect();
    if preds.contains(&split) {
        return None;
    }
    let mut arms = Vec::with_capacity(preds.len());
    for (i, pred) in preds.into_iter().enumerate() {
        if let Some((earlier, edges)) = also {
            choice.push((earlier, edges[i]));
        }
        choice.push((split, i as int4));
        let arm = plan(data, object, count, choice, Some(pred), at, ways);
        choice.pop();
        if also.is_some() {
            choice.pop();
        }
        arms.push(arm?);
    }
    Some(Plan::Join(split, also.map(|(e, _)| e), arms))
}

/// `Swift.String`: the count-and-flags word and the string object, the
/// layout the metadata pass declares when it finds the type.
fn string_type(data: &Funcdata) -> Option<Rc<Datatype>> {
    let types = data.get_arch().types()?;
    if let Ok(Some(t)) = types.find_by_name(STRING_NAME) {
        return (t.get_metatype() == type_metatype::TYPE_STRUCT && t.get_size() == 16).then_some(t);
    }
    let word = types.get_base(8, type_metatype::TYPE_UINT).ok()?;
    let ws = data
        .get_arch()
        .manage()
        .get_default_data_space()
        .map(|s| s.get_word_size())
        .unwrap_or(1);
    let ptr = types
        .get_type_void()
        .and_then(|v| types.get_type_pointer(8, v, ws))
        .ok()?;
    let fields = vec![
        TypeField::new(0, 0, "_countAndFlagsBits", word),
        TypeField::new(1, 8, "_object", ptr),
    ];
    let shell = types.get_type_struct(STRING_NAME).ok()?;
    types
        .set_fields_struct_raw(&shell, fields, Vec::new(), 16, 8, 0)
        .ok()
}

/// Register `bytes` as an internal string keyed at `addr`: the hash a
/// `BUILTIN_STRINGDATA` op names it by.
fn register(data: &Funcdata, addr: &Address, bytes: &[u8]) -> Option<u64> {
    let ch = data.get_arch().types()?.get_type_char(1).ok()?;
    // The empty literal is registered as its terminator alone.
    let bytes: Vec<u8> = if bytes.is_empty() {
        vec![0]
    } else {
        bytes.to_vec()
    };
    let strings = data.get_arch().internal_strings.clone()?;
    let hash = strings.borrow_mut().base.register_internal_string_data(
        addr,
        &bytes,
        bytes.len() as int4,
        &ch,
        data.get_arch().manage(),
    );
    (hash != 0).then_some(hash)
}

/// Turn `op` into the `BUILTIN_STRINGDATA` op of the string `hash` names
/// (its output kept) and type its output `ty`.
fn set_literal(data: &mut Funcdata, op: OpId, hash: u64, ty: &Rc<Datatype>) -> Option<()> {
    let id = data.new_constant(4, u64::from(BUILTIN_STRINGDATA));
    let key = data.new_constant(8, hash);
    data.op_set_opcode_code(op, OpCode::CPUI_CALLOTHER);
    data.op_set_all_input(op, &[id, key]).ok()?;
    if let Some(o) = data.obank_mut().get_mut(op) {
        o.clear_flag(crate::op::pcodeop_flags::call);
    }
    let out = data.obank().get(op)?.get_out()?;
    data.vbank_mut()
        .get_mut(out)?
        .update_type_locked(Rc::clone(ty), true, false);
    Some(())
}

/// Where a new op goes: before an op, or at the end of a block.
#[derive(Clone, Copy)]
enum Place {
    Before(OpId),
    End(BlockId),
}

/// The 16-byte value `plan` describes, its ops placed at `place` (a join at
/// its own block).
fn materialize(
    data: &mut Funcdata,
    plan: &Plan,
    place: Place,
    addr: &Address,
    ty: &Rc<Datatype>,
) -> Option<VarnodeId> {
    match plan {
        Plan::Leaf(bytes) => {
            let at = match place {
                Place::Before(op) => data.obank().get(op)?.get_addr().clone(),
                Place::End(b) => data
                    .bb_op_tail(b)
                    .and_then(|t| data.obank().get(t))
                    .map_or_else(|| addr.clone(), |o| o.get_addr().clone()),
            };
            let hash = register(data, &at, bytes)?;
            let op = data.new_op(2, at);
            data.op_set_opcode_code(op, OpCode::CPUI_COPY);
            let out = data.new_unique_out(16, op).ok()?;
            set_literal(data, op, hash, ty)?;
            match place {
                Place::Before(follow) => data.op_insert_before(op, follow),
                Place::End(b) => data.op_insert_end(op, b),
            }
            Some(out)
        }
        Plan::Join(block, _, arms) => {
            let at = data
                .bb_op_head(*block)
                .and_then(|h| data.obank().get(h))
                .map_or_else(|| addr.clone(), |o| o.get_addr().clone());
            let phi = data.new_op(arms.len() as int4, at);
            data.op_set_opcode_code(phi, OpCode::CPUI_MULTIEQUAL);
            let out = data.new_unique_out(16, phi).ok()?;
            data.vbank_mut()
                .get_mut(out)?
                .update_type_locked(Rc::clone(ty), true, false);
            for (i, arm) in arms.iter().enumerate() {
                let pred = data.bblocks_ref().block(*block).get_in(i as int4);
                let vn = materialize(data, arm, Place::End(pred), addr, ty)?;
                data.op_set_input(phi, vn, i as int4).ok()?;
            }
            data.op_insert_begin(phi, *block);
            Some(out)
        }
    }
}

/// Remove the ops that computed `vn` once nothing reads it.
fn drop_dead(data: &mut Funcdata, vn: VarnodeId) {
    let Some(v) = data.vbank().get(vn) else {
        return;
    };
    if v.is_constant()
        || !v.is_written()
        || !v.has_no_descend()
        || v.is_auto_live()
        || v.is_addr_tied()
        || v.is_persist()
    {
        return;
    }
    let Some(def) = v.get_def() else {
        return;
    };
    let mut scratch = Vec::new();
    data.op_destroy_recursive(def, &mut scratch);
}

/// Is `v` a whole string value this rule made (16 bytes, its type locked to
/// `Swift.String`)? A `RETURN` of one returns that type.
pub fn is_whole_string(v: &crate::varnode::Varnode) -> bool {
    v.get_size() == 16 && v.is_type_lock() && v.get_type().get_name() == STRING_NAME
}

/// Fold the `csel` diamond whose join `join` lost its last `MULTIEQUAL` to
/// the rewrite: its empty arm block goes, and with it the branch to it, so
/// the condition does not print as an empty `if`.
fn fold_empty_diamond(data: &mut Funcdata, join: BlockId) {
    let multiequal = data
        .bb_op_head(join)
        .and_then(|h| data.obank().get(h))
        .is_some_and(|o| o.code() == OpCode::CPUI_MULTIEQUAL);
    let graph = data.bblocks_ref();
    let j = graph.block(join);
    if multiequal || j.size_in() != 2 {
        return;
    }
    let (a, b) = (j.get_in(0), j.get_in(1));
    let arm = |e: BlockId, h: BlockId| {
        let eb = graph.block(e);
        eb.size_in() == 1 && eb.size_out() == 1 && eb.get_in(0) == h
    };
    let (header, empty) = if arm(a, b) {
        (b, a)
    } else if arm(b, a) {
        (a, b)
    } else {
        return;
    };
    let h = graph.block(header);
    let branches = data
        .bb_op_tail(header)
        .and_then(|t| data.obank().get(t))
        .is_some_and(|o| o.code() == OpCode::CPUI_CBRANCH);
    if !branches || h.size_out() != 2 || !data.bb_is_do_nothing(empty) {
        return;
    }
    if data.remove_do_nothing_block(empty).is_err() {
        return;
    }
    let h = data.bblocks_ref().block(header);
    if h.size_out() == 2 && h.get_out(0) == join && h.get_out(1) == join {
        let _ = data.remove_branch(header, 1);
    }
}

fn fold_diamonds(data: &mut Funcdata, plan: &Plan) {
    let mut joins = Vec::new();
    plan.correlated(&mut joins);
    for join in joins {
        fold_empty_diamond(data, join);
    }
}

/// The pair a 16-byte `PIECE` of two words joins: `(object, count)`.
fn piece_pair(data: &Funcdata, op: OpId) -> Option<(VarnodeId, VarnodeId)> {
    let o = data.obank().get(op)?;
    let out = data.vbank().get(o.get_out()?)?;
    let (hi, lo) = (o.get_in(0)?, o.get_in(1)?);
    let eight = |vn: VarnodeId| data.vbank().get(vn).is_some_and(|v| v.get_size() == 8);
    (out.get_size() == 16 && eight(hi) && eight(lo)).then_some((hi, lo))
}

/// The address of the whole string the count word's address `addr` starts:
/// the pointer a `PTRSUB(p, 0)` takes the first field of when `p` points at
/// a 16-byte type (a `Swift.String` field), else `addr` itself.
fn whole_address(data: &Funcdata, addr: VarnodeId) -> VarnodeId {
    let base = data
        .vbank()
        .get(addr)
        .and_then(|v| v.get_def())
        .and_then(|d| data.obank().get(d))
        .filter(|d| d.code() == OpCode::CPUI_PTRSUB)
        .filter(|d| {
            d.get_in(1)
                .and_then(|c| data.vbank().get(c))
                .is_some_and(|c| c.is_constant() && c.get_offset() == 0)
        })
        .and_then(|d| d.get_in(0));
    match base {
        Some(b)
            if data.vbank().get(b).is_some_and(|v| {
                let t = v.get_type();
                t.get_metatype() == type_metatype::TYPE_PTR
                    && t.get_ptr_to().is_some_and(|p| p.get_size() == 16)
            }) =>
        {
            b
        }
        _ => addr,
    }
}

/// Can an op between two stores of one string run between them without
/// reading or writing memory?
fn quiet(code: OpCode) -> bool {
    !matches!(
        code,
        OpCode::CPUI_LOAD
            | OpCode::CPUI_STORE
            | OpCode::CPUI_CALL
            | OpCode::CPUI_CALLIND
            | OpCode::CPUI_CALLOTHER
            | OpCode::CPUI_INDIRECT
            | OpCode::CPUI_NEW
            | OpCode::CPUI_BRANCH
            | OpCode::CPUI_CBRANCH
            | OpCode::CPUI_BRANCHIND
            | OpCode::CPUI_RETURN
    )
}

/// The two 8-byte stores of one string around `op`: `(count store, object
/// store, earlier, later)`, both in `op`'s block within [`MAX_SCAN`] ops,
/// to one space, eight bytes apart from one base, with only [`quiet`] ops
/// between them.
fn store_pair(data: &Funcdata, op: OpId) -> Option<(OpId, OpId, OpId, OpId)> {
    let o = data.obank().get(op)?;
    let value = data.vbank().get(o.get_in(2)?)?;
    if value.get_size() != 8 {
        return None;
    }
    let space = o.get_in(0)?;
    let (base, offset) = address_parts(data, o.get_in(1)?);
    let block = o.get_parent()?;
    for forward in [true, false] {
        let mut cur = if forward {
            data.op_next_op(op)
        } else {
            data.op_previous_op(op)
        };
        for _ in 0..MAX_SCAN {
            let Some(id) = cur else { break };
            let Some(p) = data.obank().get(id) else { break };
            if p.get_parent() != Some(block) {
                break;
            }
            if p.code() == OpCode::CPUI_STORE {
                let other = p.get_in(2).and_then(|v| data.vbank().get(v));
                let same_space = p
                    .get_in(0)
                    .and_then(|s| data.vbank().get(s))
                    .map(|s| s.get_offset())
                    == data.vbank().get(space).map(|s| s.get_offset());
                let (b, off) = match p.get_in(1) {
                    Some(a) => address_parts(data, a),
                    None => break,
                };
                if same_space
                    && b == base
                    && other.is_some_and(|v| v.get_size() == 8)
                    && off.wrapping_sub(offset).unsigned_abs() == 8
                {
                    let (count, object) = if off < offset { (id, op) } else { (op, id) };
                    let (earlier, later) = if forward { (op, id) } else { (id, op) };
                    return Some((count, object, earlier, later));
                }
                break;
            }
            if !quiet(p.code()) {
                break;
            }
            cur = if forward {
                data.op_next_op(id)
            } else {
                data.op_previous_op(id)
            };
        }
    }
    None
}

/// (unlace) `RuleSwiftStringWhole` — a Swift string's two words, returned
/// or stored together, become the literal (option `swiftstr`).
pub struct RuleSwiftStringWhole {
    group: String,
}

impl RuleSwiftStringWhole {
    pub fn with_group(g: impl Into<String>) -> RuleSwiftStringWhole {
        RuleSwiftStringWhole { group: g.into() }
    }

    fn apply_piece(op: OpId, data: &mut Funcdata) -> Option<()> {
        let (object, count) = piece_pair(data, op)?;
        let addr = data.obank().get(op)?.get_addr().clone();
        let plan = plan(data, object, count, &mut Vec::new(), None, &addr, &mut 0)?;
        let ty = string_type(data)?;
        match &plan {
            Plan::Leaf(bytes) => {
                let hash = register(data, &addr, bytes)?;
                set_literal(data, op, hash, &ty)?;
            }
            Plan::Join(..) => {
                let value = materialize(data, &plan, Place::Before(op), &addr, &ty)?;
                data.op_set_opcode_code(op, OpCode::CPUI_COPY);
                data.op_set_all_input(op, &[value]).ok()?;
                let out = data.obank().get(op)?.get_out()?;
                data.vbank_mut()
                    .get_mut(out)?
                    .update_type_locked(Rc::clone(&ty), true, false);
            }
        }
        drop_dead(data, object);
        drop_dead(data, count);
        fold_diamonds(data, &plan);
        Some(())
    }

    fn apply_store(op: OpId, data: &mut Funcdata) -> Option<()> {
        let (count_store, object_store, earlier, later) = store_pair(data, op)?;
        let input = |s: OpId, i: int4| data.obank().get(s).and_then(|o| o.get_in(i));
        let (object, count) = (input(object_store, 2)?, input(count_store, 2)?);
        let (count_addr, later_addr) = (input(count_store, 1)?, input(later, 1)?);
        let earlier_addr = input(earlier, 1)?;
        let addr = data.obank().get(later)?.get_addr().clone();
        let plan = plan(data, object, count, &mut Vec::new(), None, &addr, &mut 0)?;
        let ty = string_type(data)?;
        let value = materialize(data, &plan, Place::Before(later), &addr, &ty)?;
        data.op_set_input(later, whole_address(data, count_addr), 1)
            .ok()?;
        data.op_set_input(later, value, 2).ok()?;
        data.op_destroy(earlier);
        let mut olds = vec![object, count, later_addr, earlier_addr, count_addr];
        olds.sort_unstable();
        olds.dedup();
        for vn in olds {
            drop_dead(data, vn);
        }
        fold_diamonds(data, &plan);
        Some(())
    }
}

impl Rule for RuleSwiftStringWhole {
    fn get_op_list(&self) -> Vec<OpCode> {
        vec![OpCode::CPUI_PIECE, OpCode::CPUI_STORE]
    }

    fn clone_rule(&self, grouplist: &ActionGroupList) -> Option<Box<dyn Rule>> {
        if !grouplist.contains(&self.group) {
            return None;
        }
        Some(Box::new(RuleSwiftStringWhole {
            group: self.group.clone(),
        }))
    }

    fn walks_far(&self) -> bool {
        true
    }

    fn apply_op(&mut self, op: OpId, data: &mut Funcdata) -> int4 {
        if !live(data)
            || data
                .get_arch()
                .manage()
                .get_default_data_space()
                .is_none_or(|s| s.get_addr_size() != 8)
        {
            return 0;
        }
        let applied = match data.obank().get(op).map(|o| o.code()) {
            Some(OpCode::CPUI_PIECE) => Self::apply_piece(op, data),
            Some(OpCode::CPUI_STORE) => Self::apply_store(op, data),
            _ => None,
        };
        i32::from(applied.is_some())
    }
}

#[cfg(test)]
mod tests;
