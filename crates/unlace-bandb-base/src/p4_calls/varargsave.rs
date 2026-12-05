//! (unlace) `varargsave` — the System V x86-64 register save area of a variadic
//! function.
//!
//! A variadic function compiled for System V x86-64 opens by spilling every
//! argument register its named parameters do not use into a 176-byte register
//! save area, so that `va_arg` can find them:
//!
//! ```text
//!   mov [save+8],rsi ... mov [save+40],r9     ; rdi..r9 at save+8*i
//!   test al,al                                ; al = number of vector args
//!   je 1f
//!   movaps [save+48],xmm0 ... [save+160],xmm7 ; xmm0..7 at save+48+16*j
//! 1:
//! ```
//!
//! Every one of those stores reads an argument register, so input recovery
//! gives the function all six integer and eight vector registers as
//! parameters, and the body opens with fourteen copies of them and an
//! `if (al)` on an undefined byte. IDA models the area with its `va_list`
//! adapter (hexx64.so `x64_va_adapter`) and prints `f(const char *fmt, ...)`.
//!
//! Before SSA this pass matches that exact layout: the stores of a suffix
//! `rdi..r9` of the integer argument registers at `base+8*i` in the entry
//! block, which ends in a conditional branch around a block that stores a
//! suffix `xmmN..xmm7` at `base+48+16*j` and rejoins, and in the join block the
//! four `va_start` stores of a `va_list` (`gp_offset` = 8 per named integer
//! register, `fp_offset` = 48 + 16 per named vector register, the overflow
//! area, and the save area's address as `reg_save_area`; clang writes the two
//! offsets as one 8-byte store). The save-area stores are removed, the branch
//! is made to skip the vector block, the `va_list` set-up becomes
//! `va_start(&ap)` on a `__va_list_tag`, and the prototype is marked variadic,
//! so the named parameters are the registers before the saved ones.
//!
//! Raw ops are read before heritage, where a read is not linked to its writer
//! and every instruction reuses the same temporaries, so each block is walked
//! in order and every write is resolved to "register's entry value plus a
//! constant", a constant or unknown when it happens (a raw CALL leaves the
//! stack pointer 8 lower until the callee's `ret`, which the walk adds back).
//!
//! It declines, leaving the code as compiled, when the function reads its own
//! save area (an inlined `va_arg`): when the save area's address reaches
//! anything but the `reg_save_area` store or stays in a register past the
//! block, or when any other load or store addresses the area. gcc then keeps
//! `gp_offset` in a register and splits the loop, so there is no `va_arg`
//! operation left to name. A `-O0` spill of named arguments stores in the
//! opposite order with no vector block, so it does not match.
//!
//! clang at `-O0` opens with the vector-count test and spills the integer
//! registers in the block after it (`test al,al; je 1f; movaps ...; 1: mov
//! [save+40],r9 ...`); the match takes the save area's slot from the vector
//! stores and the integer run from the join block. The `va_list` set-up is
//! looked for in the join block and then in every other block, because a body
//! may check its named arguments before it starts the list.

pub use crate::architecture::Regs;
use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::overrides::SaveArea;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;
use unlace_num::pcoderaw::VarnodeData;

const GP: [&[u8]; 6] = [b"RDI", b"RSI", b"RDX", b"RCX", b"R8", b"R9"];
const XMM: [&[u8]; 8] = [
    b"XMM0", b"XMM1", b"XMM2", b"XMM3", b"XMM4", b"XMM5", b"XMM6", b"XMM7",
];

/// The key of the caller-saved register `name` in `regs`.
fn named(regs: &Regs, name: &[u8]) -> Option<Key> {
    key_of(
        regs.caller_saved
            .iter()
            .find(|(n, _)| n.as_slice() == name)?
            .1
            .as_ref()?,
    )
}

pub fn regs(arch: &crate::architecture::Architecture) -> Option<Regs> {
    let id = arch.get_description();
    if !arch.unlace_options.get::<crate::varargsave::VarargSave>().0
        || !id.starts_with("x86:LE:64")
        || crate::fastfailnoreturn::archid_is_windows(id)
    {
        return None;
    }
    let get = |names: &[&[u8]]| {
        names
            .iter()
            .map(|n| arch.get_register_varnode(n).ok())
            .collect::<Option<Vec<_>>>()
    };
    let caller_saved = CALLER_SAVED
        .iter()
        .map(|n| (n.to_vec(), arch.get_register_varnode(n).ok()))
        .collect();
    Some(Regs {
        sp: arch.get_register_varnode(b"RSP").ok()?,
        gp: get(&GP)?,
        xmm: get(&XMM)?,
        caller_saved,
    })
}

type Key = (int4, u64, i32);

fn key(data: &Funcdata, id: VarnodeId) -> Option<Key> {
    let v = data.vbank().get(id)?;
    Some((
        v.get_addr().get_space()?.get_index(),
        v.get_offset(),
        v.get_size(),
    ))
}

fn key_of(v: &VarnodeData) -> Option<Key> {
    Some((v.space.as_ref()?.get_index(), v.offset, v.size as i32))
}

/// What a storage location holds at a point in a block, resolved when it is
/// written: before heritage a read is not linked to its writer, and SLEIGH
/// reuses the same temporaries in every instruction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Value {
    /// The incoming value of a register (or of a storage nothing wrote here).
    Reg(Key),
    /// A base register's incoming value plus a constant.
    Slot(Key, i64),
    Const(u64),
    Other,
}

#[derive(Clone)]
struct Defs(std::collections::HashMap<Key, Value>, Option<Key>);

impl Defs {
    /// `sp` is the stack pointer, which a raw CALL leaves 8 bytes lower than
    /// the callee's `ret` does.
    fn new(sp: Option<Key>) -> Defs {
        Defs(std::collections::HashMap::new(), sp)
    }

    /// The register state at the end of `block`, to seed its successors.
    fn exit_of(data: &Funcdata, block: crate::context::BlockId, sp: Option<Key>) -> Defs {
        let mut defs = Defs::new(sp);
        for id in data.bb_ops(block) {
            defs.record(data, id);
        }
        let unique = |k: &Key| {
            data.get_arch()
                .manage()
                .get_space(k.0)
                .is_some_and(|s| s.get_type() == unlace_base::space::spacetype::IPTR_INTERNAL)
        };
        defs.0.retain(|k, _| !unique(k));
        defs
    }

    fn value(&self, data: &Funcdata, vn: VarnodeId) -> Value {
        let Some(v) = data.vbank().get(vn) else {
            return Value::Other;
        };
        if v.is_constant() {
            return Value::Const(v.get_offset());
        }
        let Some(k) = key(data, vn) else {
            return Value::Other;
        };
        if let Some(&val) = self.0.get(&k) {
            return val;
        }
        let reg = data
            .get_arch()
            .manage()
            .get_space(k.0)
            .is_some_and(|s| s.get_type() == unlace_base::space::spacetype::IPTR_PROCESSOR);
        if reg { Value::Reg(k) } else { Value::Other }
    }

    fn record(&mut self, data: &Funcdata, id: OpId) {
        let Some(op) = data.obank().get(id) else {
            return;
        };
        if matches!(op.code(), OpCode::CPUI_CALL | OpCode::CPUI_CALLIND) {
            if let Some(sp) = self.1 {
                let popped = match self.0.get(&sp).copied().unwrap_or(Value::Reg(sp)) {
                    Value::Reg(r) => Value::Slot(r, 8),
                    Value::Slot(r, o) => Value::Slot(r, o + 8),
                    other => other,
                };
                self.0.insert(sp, popped);
            }
            return;
        }
        let Some(k) = op.get_out().and_then(|o| key(data, o)) else {
            return;
        };
        let input = |i: int4| {
            op.get_in(i)
                .map(|v| self.value(data, v))
                .unwrap_or(Value::Other)
        };
        let signed = |c: u64, size: int4| {
            let bits = 64 - 8 * size.clamp(1, 8) as u32;
            ((c << bits) as i64) >> bits
        };
        let size = data
            .vbank()
            .get(op.get_out().unwrap())
            .map(|v| v.get_size())
            .unwrap_or(8);
        let val = match op.code() {
            OpCode::CPUI_COPY => input(0),
            OpCode::CPUI_INT_ADD | OpCode::CPUI_INT_SUB => {
                let sub = op.code() == OpCode::CPUI_INT_SUB;
                match (input(0), input(1)) {
                    (Value::Reg(r), Value::Const(c)) => Value::Slot(
                        r,
                        if sub {
                            -signed(c, size)
                        } else {
                            signed(c, size)
                        },
                    ),
                    (Value::Slot(r, o), Value::Const(c)) => Value::Slot(
                        r,
                        o + if sub {
                            -signed(c, size)
                        } else {
                            signed(c, size)
                        },
                    ),
                    (Value::Const(c), Value::Reg(r)) if !sub => Value::Slot(r, signed(c, size)),
                    (Value::Const(c), Value::Slot(r, o)) if !sub => {
                        Value::Slot(r, o + signed(c, size))
                    }
                    _ => Value::Other,
                }
            }
            _ => Value::Other,
        };
        self.0.insert(k, val);
    }

    fn slot(&self, data: &Funcdata, vn: VarnodeId) -> Option<(Key, i64)> {
        match self.value(data, vn) {
            Value::Reg(r) => Some((r, 0)),
            Value::Slot(r, o) => Some((r, o)),
            _ => None,
        }
    }
}

/// A raw STORE: its op, width, where it writes and what it writes.
struct RawStore {
    op: OpId,
    size: int4,
    at: Option<(Key, i64)>,
    value_key: Option<Key>,
    value_slot: Option<(Key, i64)>,
    value_const: Option<u64>,
}

fn raw_stores(data: &Funcdata, block: crate::context::BlockId, seed: &Defs) -> Vec<RawStore> {
    let mut defs = seed.clone();
    let mut out = Vec::new();
    for id in data.bb_ops(block) {
        let Some(op) = data.obank().get(id) else {
            continue;
        };
        if op.code() == OpCode::CPUI_STORE
            && let (Some(ptr), Some(value)) = (op.get_in(1), op.get_in(2))
        {
            let v = defs.value(data, value);
            out.push(RawStore {
                op: id,
                size: data.vbank().get(value).map(|v| v.get_size()).unwrap_or(0),
                at: defs.slot(data, ptr),
                value_key: match v {
                    Value::Reg(k) => Some(k),
                    _ => None,
                },
                value_slot: match v {
                    Value::Slot(r, o) => Some((r, o)),
                    _ => None,
                },
                value_const: match v {
                    Value::Const(c) => Some(c),
                    _ => None,
                },
            });
        }
        defs.record(data, id);
    }
    out
}

/// Raw STOREs in `block` of one of `regs`, as `(register index, op, slot)`.
fn stores_of(
    data: &Funcdata,
    block: crate::context::BlockId,
    regs: &[VarnodeData],
    seed: &Defs,
) -> Vec<(usize, OpId, (Key, i64))> {
    let keys: Vec<_> = regs.iter().map(key_of).collect();
    raw_stores(data, block, seed)
        .into_iter()
        .filter_map(|s| {
            let i = keys.iter().position(|r| r.is_some() && *r == s.value_key)?;
            Some((i, s.op, s.at?))
        })
        .collect()
}

const CALLER_SAVED: [&[u8]; 9] = [
    b"RAX", b"RCX", b"RDX", b"RSI", b"RDI", b"R8", b"R9", b"R10", b"R11",
];

/// The `va_start` stores of one `va_list` in `block`: `gp_offset` (4 bytes,
/// the named integer registers times 8) at `A`, `fp_offset` (48 plus 16 per
/// named vector register; optional) at `A+4`, or both in one 8-byte store,
/// `overflow_arg_area` at `A+8` and `reg_save_area` (the save area's address)
/// at `A+16`. Returns the ops, the one at `A` first.
fn va_start_stores(
    data: &Funcdata,
    block: crate::context::BlockId,
    save: (Key, i64),
    first_gp: usize,
    first_xmm: usize,
    seed: &Defs,
) -> Option<Vec<OpId>> {
    let stores = raw_stores(data, block, seed);
    let reg_save = stores
        .iter()
        .find(|s| s.size == 8 && s.value_slot == Some(save))?;
    let (base, a) = reg_save.at?;
    let a = a - 16;
    let at = |off: i64, size: int4| {
        stores
            .iter()
            .find(|s| s.at == Some((base, a + off)) && s.size == size)
    };
    let (gp_offset, fp_offset) = (8 * first_gp as u64, 48 + 16 * first_xmm as u64);
    let overflow = at(8, 8)?;
    if let Some(both) = at(0, 8) {
        // clang writes both offsets with one 8-byte store.
        return (both.value_const == Some(fp_offset << 32 | gp_offset))
            .then(|| vec![both.op, overflow.op, reg_save.op]);
    }
    let gp = at(0, 4).filter(|s| s.value_const == Some(gp_offset))?;
    let mut ops = vec![gp.op, overflow.op, reg_save.op];
    if let Some(fp) = at(4, 4) {
        if fp.value_const != Some(fp_offset) {
            return None;
        }
        ops.push(fp.op);
    }
    Some(ops)
}

/// Does the save area's address reach anything in `block` but the
/// `reg_save_area` store, or stay in a register past the block? A function
/// that reads the save area itself (an inlined `va_arg`) needs the stores.
fn save_address_escapes(
    data: &Funcdata,
    block: crate::context::BlockId,
    save: (Key, i64),
    keep: OpId,
    seed: &Defs,
) -> bool {
    let caller_saved: Vec<Key> = CALLER_SAVED
        .iter()
        .filter_map(|n| named(data.get_arch().vararg_regs.as_ref()?, n))
        .collect();
    let mut defs = seed.clone();
    let mut holders: std::collections::HashSet<Key> = std::collections::HashSet::new();
    for id in data.bb_ops(block) {
        let Some(op) = data.obank().get(id) else {
            continue;
        };
        let copy = op.code() == OpCode::CPUI_COPY;
        let reads = (0..op.num_input())
            .filter_map(|i| op.get_in(i))
            .filter_map(|v| key(data, v))
            .any(|k| holders.contains(&k));
        if reads && !copy && id != keep {
            return true;
        }
        if matches!(op.code(), OpCode::CPUI_CALL | OpCode::CPUI_CALLIND) {
            holders.retain(|k| !caller_saved.contains(k));
        }
        defs.record(data, id);
        if let Some(k) = op.get_out().and_then(|o| key(data, o)) {
            if defs.0.get(&k) == Some(&Value::Slot(save.0, save.1)) {
                holders.insert(k);
            } else {
                holders.remove(&k);
            }
        }
    }
    let unique = |k: &Key| {
        data.get_arch()
            .manage()
            .get_space(k.0)
            .is_some_and(|s| s.get_type() == unlace_base::space::spacetype::IPTR_INTERNAL)
    };
    holders.iter().any(|k| !unique(k))
}

/// Does any raw LOAD or STORE outside `matched` address the save area
/// `[origin, origin+176)` through a constant offset from its base?
fn save_area_touched(
    data: &Funcdata,
    base: Key,
    origin: i64,
    matched: &[OpId],
    seed: &Defs,
) -> bool {
    let entry = data.bblocks_get_block(0);
    for i in 0..data.bblocks_get_size() {
        let block = data.bblocks_get_block(i);
        let mut defs = if block == entry {
            Defs::new(seed.1)
        } else {
            seed.clone()
        };
        for id in data.bb_ops(block) {
            let Some(op) = data.obank().get(id) else {
                continue;
            };
            if matches!(op.code(), OpCode::CPUI_LOAD | OpCode::CPUI_STORE) && !matched.contains(&id)
            {
                let at = op.get_in(1).and_then(|p| defs.slot(data, p));
                if at.is_some_and(|(b, off)| b == base && off >= origin && off < origin + 176) {
                    return true;
                }
            }
            defs.record(data, id);
        }
    }
    false
}

/// A matched register save area: the spills, the vector-count guard and where it sits.
struct SaveAreaMatch {
    /// The integer register spills, `(register index, store, slot)`.
    gp: Vec<(usize, OpId, (Key, i64))>,
    /// The vector register spills.
    xmm: Vec<(usize, OpId, (Key, i64))>,
    /// Whether the vector block is the branch's taken side.
    vector_taken: bool,
    /// The block both sides of the guard reach.
    join: crate::context::BlockId,
    /// The first integer register the spills cover (the named ones come before it).
    first: usize,
    /// The first vector register the spills cover.
    first_xmm: usize,
    /// The save area's slot: `(base register, offset)`.
    save: (Key, i64),
}

/// The run of integer register spills at stride 8 that ends at `r9` in `all`,
/// as `(first register, its stores)`: a named register spilled elsewhere (`rdi`
/// at `-O0`) is not part of it.
#[allow(clippy::type_complexity)]
fn gp_run(
    all: Vec<(usize, OpId, (Key, i64))>,
    base: Key,
    origin: i64,
) -> Option<(usize, Vec<(usize, OpId, (Key, i64))>)> {
    let at = |i: usize| {
        all.iter()
            .filter(|g| g.0 == i && g.2 == (base, origin + 8 * i as i64))
            .map(|g| g.1)
            .next()
    };
    at(5)?;
    let first = (0..6)
        .rev()
        .take_while(|&i| at(i).is_some())
        .last()
        .unwrap_or(5);
    let run: Vec<_> = all
        .into_iter()
        .filter(|g| g.0 >= first && g.2 == (base, origin + 8 * g.0 as i64))
        .collect();
    (run.len() == 6 - first).then_some((first, run))
}

/// Match the save area's spills around the entry block's vector-count branch.
///
/// gcc spills the integer registers in the entry block, before the branch;
/// clang at `-O0` tests `al` first and spills them in the block the two sides
/// join. Either way the vector block is one side of the branch and holds a
/// complete suffix of the vector registers at stride 16 from `base+48`.
fn find_save_area(
    data: &Funcdata,
    entry: crate::context::BlockId,
    regs: &Regs,
    seed: &Defs,
) -> Option<SaveAreaMatch> {
    let sp = key_of(&regs.sp);
    let gp_entry = stores_of(data, entry, &regs.gp, &Defs::new(sp));
    let b = data.bblocks_ref().block(entry);
    if b.size_out() != 2 {
        return None;
    }
    let (fall, taken) = (b.get_out(0), b.get_out(1));
    let vector = |origin: Option<(Key, i64)>| {
        [(fall, taken, false), (taken, fall, true)]
            .into_iter()
            .find_map(|(v, join, is_taken)| {
                let vb = data.bblocks_ref().block(v);
                if vb.size_out() != 1 || vb.get_out(0) != join || vb.size_in() != 1 {
                    return None;
                }
                let xmm = stores_of(data, v, &regs.xmm, seed);
                let first_xmm = xmm.iter().map(|x| x.0).min()?;
                let (base, origin) = match origin {
                    Some(o) => o,
                    None => {
                        let &(j, _, (base, at)) = xmm.iter().find(|x| x.0 == first_xmm)?;
                        (base, at - 48 - 16 * j as i64)
                    }
                };
                let complete = xmm.len() == 8 - first_xmm
                    && (first_xmm..8).all(|j| {
                        xmm.iter()
                            .any(|x| x.0 == j && x.2 == (base, origin + 48 + 16 * j as i64))
                    });
                complete.then_some((xmm, is_taken, join, first_xmm, base, origin))
            })
    };
    // spills before the branch
    let r9 = gp_entry.iter().find(|g| g.0 == 5).map(|&(_, _, slot)| slot);
    if let Some((base, last)) = r9 {
        let origin = last - 40;
        if let Some((first, gp)) = gp_run(gp_entry, base, origin)
            && let Some((xmm, vector_taken, join, first_xmm, ..)) = vector(Some((base, origin)))
        {
            return Some(SaveAreaMatch {
                gp,
                xmm,
                vector_taken,
                join,
                first,
                first_xmm,
                save: (base, origin),
            });
        }
        return None;
    }
    // spills after it
    let (xmm, vector_taken, join, first_xmm, base, origin) = vector(None)?;
    let (first, gp) = gp_run(stores_of(data, join, &regs.gp, seed), base, origin)?;
    Some(SaveAreaMatch {
        gp,
        xmm,
        vector_taken,
        join,
        first,
        first_xmm,
        save: (base, origin),
    })
}

/// Remove a matched register save area, mark the function variadic and turn
/// its `va_list` set-up into `va_start(&ap)`.
pub fn strip(data: &mut Funcdata, replace: bool) {
    let Some(regs) = data.get_arch().vararg_regs.clone() else {
        return;
    };
    if data.bblocks_get_size() < 3 {
        return;
    }
    let entry = data.bblocks_get_block(0);
    let Some(&branch) = data.bb_ops(entry).last() else {
        return;
    };
    if data.obank().get(branch).map(|o| o.code()) != Some(OpCode::CPUI_CBRANCH) {
        return;
    }
    let sp = key_of(&regs.sp);
    let seed = Defs::exit_of(data, entry, sp);
    let Some(SaveAreaMatch {
        gp,
        xmm,
        vector_taken,
        join,
        first,
        first_xmm,
        save,
    }) = find_save_area(data, entry, &regs, &seed)
    else {
        return;
    };
    let (base, origin) = save;
    // The `va_list` set-up is in the join block, or in a later one when the body
    // first checks its named arguments (`va-arg-4`'s `f` compares a struct).
    let blocks: Vec<_> = std::iter::once(join)
        .chain(
            (0..data.bblocks_get_size())
                .map(|i| data.bblocks_get_block(i))
                .filter(|&b| b != join && b != entry),
        )
        .collect();
    let Some((va_block, va)) = blocks.into_iter().find_map(|block| {
        va_start_stores(data, block, save, first, first_xmm, &seed).map(|va| (block, va))
    }) else {
        return;
    };
    if save_address_escapes(data, va_block, save, va[2], &seed) {
        return;
    }
    let matched: Vec<OpId> = gp
        .iter()
        .map(|g| g.1)
        .chain(xmm.iter().map(|x| x.1))
        .chain(va.iter().copied())
        .collect();
    if save_area_touched(data, base, origin, &matched, &seed) {
        return;
    }
    // `vastart` folds the prologue later when it can, and its `va_list` stays
    // promoted for `vaarg`; unless the caller asks, this pass replaces the area
    // only on the restart a function left with no `va_start` asks for.
    if !replace && data.get_override().save_area() != SaveArea::Replace {
        let Some(at) = data.obank().get(branch).map(|o| o.get_addr().get_offset()) else {
            return;
        };
        data.get_override_mut().set_save_area(SaveArea::Found(at));
        return;
    }
    for (_, op, _) in gp.into_iter().chain(xmm) {
        data.op_destroy(op);
    }
    for &op in &va[1..] {
        data.op_destroy(op);
    }
    let Some(ptr) = data.obank().get(va[0]).and_then(|o| o.get_in(1)) else {
        return;
    };
    let id = data.new_constant(4, u64::from(crate::userop::BUILTIN_VA_START));
    // `va_start(ap, last)` reads the last named argument register, so input
    // recovery keeps every named register before the saved ones: the C that
    // recompiles this function sets `gp_offset` from its own named count.
    let last = if first > 0 {
        Some(&regs.gp[first - 1])
    } else if first_xmm > 0 {
        Some(&regs.xmm[first_xmm - 1])
    } else {
        None
    };
    let mut inputs = vec![id, ptr];
    if let Some(r) = last
        && let Some(space) = r.space.clone()
    {
        // The whole register: a named argument the function hands on to a
        // callee unread (`g(s, f, ap)`) is only as wide as this read makes it.
        // Its value on entry: gcc loads the callee's first argument into `rdi`
        // before it sets up the `va_list` (`vfprintf(stderr, fmt, ap)`).
        let size = if first > 0 { r.size as int4 } else { 8 };
        let Some(&head) = data.bb_ops(entry).first() else {
            return;
        };
        let at = data.obank().get(head).map(|o| o.get_addr().clone());
        let Some(at) = at else {
            return;
        };
        let copy = data.new_op(1, at);
        data.op_set_opcode(copy, crate::typeop::type_op_for(OpCode::CPUI_COPY));
        let reg = data.new_varnode(
            size,
            &unlace_base::address::Address::new(space, r.offset),
            None,
        );
        let Ok(value) = data.new_unique_out(size, copy) else {
            return;
        };
        if data.op_set_input(copy, reg, 0).is_err() {
            return;
        }
        data.op_insert_begin(copy, entry);
        inputs.push(value);
    }
    if data.op_set_all_input(va[0], &inputs).is_err() {
        return;
    }
    data.op_set_opcode(va[0], crate::typeop::type_op_for(OpCode::CPUI_CALLOTHER));
    let skip = data.new_constant(1, u64::from(!vector_taken));
    if data.op_set_input(branch, skip, 1).is_err() {
        return;
    }
    data.get_func_proto_mut().set_dotdotdot(true);
}

/// (unlace `varargsave`) A vector-count guard whose block only spills vector
/// registers runs unconditionally.
///
/// A variadic function opens with `test al,al; je 1f` around a block of
/// `movaps [slot],xmmN` spills. When the body names no `va_list` field the
/// full prologue above is not there (gcc keeps only the spills that are read
/// back, often just `xmm0` for a named `double`), but the guard is: the body
/// reads the spill slot, and with the guard kept as a condition on the
/// uninitialized `al` the slot is "sometimes unwritten", which prints as
/// `if (al) v = a0;` and reads `v` after it. The caller of a variadic function
/// sets `al` to at least the number of vector registers it passes, so a spill
/// the body reads back is always executed: the branch is made to enter the
/// block, which leaves the spill an ordinary store of the argument register.
///
/// Matches before heritage, after [`strip`] had its turn: the entry block ends
/// in a CBRANCH whose block reads `al`, one successor has the entry as its only
/// predecessor and the other as its only successor, holds nothing but stores of
/// vector registers (and the address arithmetic for them) and has no call. A
/// save area `strip` left for `vastart` to fold is not touched.
pub fn run_vector_guard(data: &mut Funcdata) {
    let Some(regs) = data.get_arch().vararg_regs.clone() else {
        return;
    };
    if data.bblocks_get_size() < 3 || data.get_override().save_area() != SaveArea::None {
        return;
    }
    let entry = data.bblocks_get_block(0);
    let ops = data.bb_ops(entry);
    let Some(&branch) = ops.last() else {
        return;
    };
    let Some(cond) = data.obank().get(branch).and_then(|o| {
        (o.code() == OpCode::CPUI_CBRANCH)
            .then(|| o.get_in(1))
            .flatten()
    }) else {
        return;
    };
    if data.vbank().get(cond).is_none_or(|c| c.is_constant()) {
        return;
    }
    // `al` is the low byte of `rax` (little endian)
    let Some(al) = named(&regs, b"RAX").map(|(space, offset, _)| (space, offset, 1)) else {
        return;
    };
    let tests_al = ops.iter().any(|&id| {
        data.obank().get(id).is_some_and(|op| {
            (0..op.num_input())
                .filter_map(|i| op.get_in(i))
                .any(|v| key(data, v) == Some(al))
        })
    });
    if !tests_al {
        return;
    }
    let b = data.bblocks_ref().block(entry);
    if b.size_out() != 2 {
        return;
    }
    let (fall, taken) = (b.get_out(0), b.get_out(1));
    let sp = key_of(&regs.sp);
    let seed = Defs::exit_of(data, entry, sp);
    let vector_taken = [(fall, taken, false), (taken, fall, true)]
        .into_iter()
        .find_map(|(v, join, is_taken)| {
            let vb = data.bblocks_ref().block(v);
            if vb.size_out() != 1 || vb.get_out(0) != join || vb.size_in() != 1 {
                return None;
            }
            let mut stores = 0;
            for id in data.bb_ops(v) {
                match data.obank().get(id)?.code() {
                    OpCode::CPUI_STORE => stores += 1,
                    OpCode::CPUI_CALL | OpCode::CPUI_CALLIND | OpCode::CPUI_CALLOTHER => {
                        return None;
                    }
                    _ => {}
                }
            }
            let spilled = stores_of(data, v, &regs.xmm, &seed);
            (stores > 0 && spilled.len() == stores).then_some(is_taken)
        });
    let Some(vector_taken) = vector_taken else {
        return;
    };
    let enter = data.new_constant(1, u64::from(vector_taken));
    let _ = data.op_set_input(branch, enter, 1);
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.varargsave_regs = Some(regs);
}

crate::unlace_flag!(
    /// (unlace) Remove a System V x86-64 register save area and mark the function
    /// variadic (option `varargsave`).
    VarargSave,
    "varargsave",
    "System V register save area of variadic functions",
    unset: false,
    shipped: true
);
