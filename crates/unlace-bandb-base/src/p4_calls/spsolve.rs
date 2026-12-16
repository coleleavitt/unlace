//! (unlace `spsolve`) Solve an x86-32 function's stack-pointer deltas for the
//! calls that pop arguments or do not return.
//!
//! # The gap
//!
//! Under a compiler spec whose default model states its extrapop
//! (`x86gcc.cspec`'s `__cdecl`, extrapop 4), `ActionExtraPopSetup` adds that
//! constant after every call and nothing checks it. Two kinds of call break it:
//!
//! * a callee that pops more than its return address: a function returning an
//!   aggregate pops the hidden result pointer (`ret 4`), and a `stdcall` or
//!   `fastcall` callee pops its arguments;
//! * a callee that does not return and is not known as such. The code after
//!   the call is another path's, laid out there because nothing falls into it,
//!   and it expects the stack pointer that path left.
//!
//! Either way two paths reach a block with different stack pointers, or a
//! return is reached with the stack pointer away from the return address. The
//! stack pointer then stays a variable (`// esp`), stack arguments are read
//! through it (`*(int *)&v5[-4] = v1`), and every stack reference after the
//! call is displaced.
//!
//! # The mechanism
//!
//! Before the constants are planted, the raw p-code is walked block by block
//! with the stack pointer, and every register or temporary holding a stack
//! address, as a linear form over the entry stack pointer: a constant plus one
//! unknown per call (what the call moves the stack pointer by, beyond its
//! model's extrapop) and one per place the stack pointer is set to something
//! the walk cannot read (an alignment mask, a runtime reservation). The forms
//! give one equation per constraint:
//!
//! * a block reached from two predecessors has one stack pointer on entry;
//! * the stack pointer of a return, or of a jump that leaves the function,
//!   is the entry stack pointer;
//! * a direct callee whose own returns prove its extrapop
//!   ([`crate::calleepurge`]) contributes that constant.
//! * a user pin on an instruction (`Override::stack_pin`): the stack pointer
//!   entering it is the entry one plus the pinned delta. Pins come from the
//!   function's own override, and only an instruction the walk reaches is pinned.
//!
//! The system is first checked with every call unknown at zero. When that
//! holds the model is consistent and only the proven extrapops are applied.
//! Otherwise each call is one of two kinds:
//!
//! * code of its own block follows it, so it returned, and its unknown is a
//!   pop: zero or more. When the callee's reached returns were read and pop
//!   only the return address, it is zero;
//! * it ends its block and falls into a block with another predecessor, so it
//!   may not have returned.
//!
//! A call of the second kind is marked no-return when the system has no
//! solution in which it returned, that is with its unknown zero or more (zero,
//! when its callee's returns pop only the return address) and every pop zero
//! or more. The other unknowns are eliminated over the rationals and the
//! first phase of the simplex method decides what is left. The call sites are
//! recorded on the function's override and the function is flowed again
//! without their fall-through.
//!
//! The remaining system is then solved by elimination, with one rule the sign
//! adds: pops that sum to nothing are each nothing. A call whose unknown has
//! exactly one value, a positive multiple of the stack slot that the callee's
//! reached returns do not contradict, pops that much.
//!
//! A direct callee with no reachable return is not followed at all
//! ([`callee_never_returns`]).
//!
//! The verdicts are verified before they are returned: the equations must
//! still hold with each pop fixed at its value ([`verified`]). That is the
//! check on the pops that `spread` copies between calls of one callee.
//!
//! # The write-back
//!
//! An unknown of an instruction that sets the stack pointer to something the
//! walk cannot read ([`Var::Free`]) that the system pins is that instruction's
//! stack-pointer delta: the stack pointer after it, relative to the entry stack
//! pointer. With `option spsolvewrite` on those deltas are recorded on the
//! function's override ([`Override::insert_stack_writeback`]), and the function
//! is flowed again once when that changes the record. The next solve reads the
//! record back: each instruction it names has its stack pointer seeded as that
//! known constant instead of as an unknown ([`Tracker::fresh`]), so the system
//! has fewer unknowns and the pops that depended on them can be read.
//!
//! # What it will not do
//!
//! * A call that ends its block and whose callee's code is not available (an
//!   import, a call through a pointer) may pop its arguments or not return;
//!   when a pop explains the system it is left alone.
//! * An unknown with more than one solution is left at zero.
//! * A call that returned with a value no callee pops says the model is wrong
//!   in a way the unknowns do not cover; no pop of the function is applied.
//! * A software interrupt is lifted as a call through a user-defined
//!   operation that pushes nothing; its stack pointer is not solved.
//! * A model whose extrapop is unknown (`x86win.cspec`) keeps
//!   `ActionStackPtrFlow`'s own solve and guesses.

use std::collections::BTreeMap;
use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_base::space::{AddrSpace, spacetype};
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::architecture::Architecture;
use crate::calleepurge::{Effect, summary};
use crate::context::{OpId, VarnodeId};
use crate::fasthash::FxHashMap as HashMap;
use crate::fspec::{EXTRAPOP_UNKNOWN, effect_type};
use crate::funcdata::Funcdata;

/// How many levels of nested direct calls a callee walk reads.
const DEPTH: u8 = 3;
/// Blocks a function may have and still be solved.
const MAX_BLOCKS: usize = 1 << 13;
/// Unknowns a system may have.
const MAX_VARS: usize = 1 << 10;
/// Passes of the register fixpoint.
const MAX_PASSES: usize = 8;
/// Term updates one elimination may make.
const MAX_WORK: usize = 1 << 22;
/// Rows, columns and pivots of one feasibility test, and the calls tested.
const MAX_LP_ROWS: usize = 128;
const MAX_LP_COLS: usize = 256;
const MAX_LP_STEPS: usize = 4096;
const MAX_TESTS: usize = 64;
/// The most a callee is taken to pop above its return address.
const MAX_POP: i64 = 0x400;

pub use crate::calleefacts::CalleeReturns;

/// (unlace `sppin`) The user's stack-pointer pins, by instruction offset in the
/// default code space. They are copied onto each function's override before its
/// solve, where `solve_calls` reads them as fixed equations.
#[derive(Default)]
pub struct StackPins(pub BTreeMap<u64, int4>);
crate::unlace_arch_table!(StackPins);

/// Parse `addr:delta[,addr:delta...]`: hexadecimal instruction addresses (with or
/// without `0x`) and signed decimal deltas. Empty text and `off` mean no pins.
pub fn parse_stack_pins(text: &str) -> UnlaceResult<BTreeMap<u64, int4>> {
    let mut pins = BTreeMap::new();
    let text = text.trim();
    if text.is_empty() || text == "off" {
        return Ok(pins);
    }
    for item in text.split(',') {
        let item = item.trim();
        let Some((at, delta)) = item.split_once(':') else {
            return Err(UnlaceError::parse(format!(
                "sppin: expected addr:delta, got `{item}`"
            )));
        };
        let digits = at.trim();
        let digits = digits
            .strip_prefix("0x")
            .or_else(|| digits.strip_prefix("0X"))
            .unwrap_or(digits);
        let Ok(addr) = u64::from_str_radix(digits, 16) else {
            return Err(UnlaceError::parse(format!("sppin: bad address `{at}`")));
        };
        let Ok(delta) = delta.trim().parse::<int4>() else {
            return Err(UnlaceError::parse(format!("sppin: bad delta `{delta}`")));
        };
        pins.insert(addr, delta);
    }
    Ok(pins)
}

/// `option spsolve` on its target: a loaded x86-32 ELF under a default model
/// that states its extrapop.
pub fn applies(arch: &Architecture) -> bool {
    let user = arch.unlace_options.get::<crate::coreoptions::SpSolve>().0;
    let elf = arch.image_elf;
    let x86_32 = arch.archid.starts_with("x86:LE:32:");
    let extrapop = arch.default_fp().map(|m| m.get_extra_pop());
    let known = extrapop.is_some_and(|e| e != EXTRAPOP_UNKNOWN);
    let on = user && elf && x86_32 && known;
    if unlace_base::env::var_os("UNLACE_SPSOLVE_TRACE").is_some() {
        static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        ONCE.get_or_init(|| {
            eprintln!(
                "spsolve gate: user={user} image_elf={elf} x86_32={x86_32} archid={} extrapop={extrapop:?} known={known} applies={on}",
                arch.archid
            )
        });
    }
    on
}

/// What the returns of the direct call target `entry` do, when its code says.
pub fn callee_returns(arch: &Architecture, entry: &Address) -> Option<CalleeReturns> {
    if !applies(arch) || entry.is_invalid() {
        return None;
    }
    let s = summary(arch, entry, DEPTH);
    let proven = match s.effect {
        Effect::Balanced(ep) => Some(ep),
        _ => None,
    };
    (proven.is_some() || s.ret_pops.is_some()).then_some(CalleeReturns {
        proven,
        most: s.ret_pops,
    })
}

/// Does the direct call target `entry` have no reachable return?
pub fn callee_never_returns(arch: &Architecture, entry: &Address) -> bool {
    applies(arch) && !entry.is_invalid() && summary(arch, entry, DEPTH).effect == Effect::NoReturn
}

/// A rational number in lowest terms with a positive denominator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rat {
    n: i64,
    d: i64,
}

impl Rat {
    const ZERO: Rat = Rat { n: 0, d: 1 };

    fn new(n: i128, d: i128) -> Option<Rat> {
        if d == 0 {
            return None;
        }
        let g = gcd(n.unsigned_abs(), d.unsigned_abs()) as i128;
        let (n, d) = if d < 0 {
            (-(n / g), -(d / g))
        } else {
            (n / g, d / g)
        };
        Some(Rat {
            n: i64::try_from(n).ok()?,
            d: i64::try_from(d).ok()?,
        })
    }

    fn int(n: i64) -> Rat {
        Rat { n, d: 1 }
    }

    fn is_zero(self) -> bool {
        self.n == 0
    }

    fn mul(self, o: Rat) -> Option<Rat> {
        Rat::new(
            i128::from(self.n) * i128::from(o.n),
            i128::from(self.d) * i128::from(o.d),
        )
    }

    fn sub(self, o: Rat) -> Option<Rat> {
        let n = i128::from(self.n) * i128::from(o.d) - i128::from(o.n) * i128::from(self.d);
        Rat::new(n, i128::from(self.d) * i128::from(o.d))
    }

    fn less(self, o: Rat) -> bool {
        i128::from(self.n) * i128::from(o.d) < i128::from(o.n) * i128::from(self.d)
    }

    fn div(self, o: Rat) -> Option<Rat> {
        Rat::new(
            i128::from(self.n) * i128::from(o.d),
            i128::from(self.d) * i128::from(o.n),
        )
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// `c + sum(coefficient * unknown)`, relative to the entry stack pointer.
/// Terms are sorted by unknown and never zero.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Form {
    c: i64,
    terms: Vec<(u32, i64)>,
}

impl Form {
    fn var(v: u32) -> Form {
        Form {
            c: 0,
            terms: vec![(v, 1)],
        }
    }

    fn shift(mut self, k: i64) -> Option<Form> {
        self.c = self.c.checked_add(k)?;
        Some(self)
    }

    fn add_var(&mut self, v: u32, k: i64) -> Option<()> {
        match self.terms.binary_search_by_key(&v, |t| t.0) {
            Ok(i) => {
                self.terms[i].1 = self.terms[i].1.checked_add(k)?;
                if self.terms[i].1 == 0 {
                    self.terms.remove(i);
                }
            }
            Err(i) => self.terms.insert(i, (v, k)),
        }
        Some(())
    }

    fn minus(&self, o: &Form) -> Option<Form> {
        let mut out = Form {
            c: self.c.checked_sub(o.c)?,
            terms: self.terms.clone(),
        };
        for &(v, k) in &o.terms {
            out.add_var(v, k.checked_neg()?)?;
        }
        Some(out)
    }

    fn is_zero(&self) -> bool {
        self.c == 0 && self.terms.is_empty()
    }
}

/// One equation `sum(terms) = rhs`, terms sorted by unknown and never zero.
#[derive(Clone, Debug)]
struct Row {
    terms: Vec<(u32, Rat)>,
    rhs: Rat,
}

impl Row {
    fn of(form: &Form) -> Option<Row> {
        let terms = form.terms.iter().map(|&(v, k)| (v, Rat::int(k))).collect();
        Some(Row {
            terms,
            rhs: Rat::int(form.c.checked_neg()?),
        })
    }

    fn coefficient(&self, v: u32) -> Option<Rat> {
        self.terms
            .binary_search_by_key(&v, |t| t.0)
            .ok()
            .map(|i| self.terms[i].1)
    }

    /// Divide the equation by `k`.
    fn scale(&mut self, k: Rat) -> Option<()> {
        for t in &mut self.terms {
            t.1 = t.1.div(k)?;
        }
        self.rhs = self.rhs.div(k)?;
        Some(())
    }

    /// `self -= k * other`.
    fn reduce(&mut self, k: Rat, other: &Row) -> Option<()> {
        let mut out = Vec::with_capacity(self.terms.len() + other.terms.len());
        let (mut i, mut j) = (0, 0);
        while i < self.terms.len() || j < other.terms.len() {
            let a = self.terms.get(i).copied();
            let b = other.terms.get(j).copied();
            let (v, x) = match (a, b) {
                (Some((va, xa)), Some((vb, _))) if va < vb => {
                    i += 1;
                    (va, xa)
                }
                (Some((va, xa)), Some((vb, xb))) if va == vb => {
                    i += 1;
                    j += 1;
                    (va, xa.sub(k.mul(xb)?)?)
                }
                (Some((va, xa)), None) => {
                    i += 1;
                    (va, xa)
                }
                (_, Some((vb, xb))) => {
                    j += 1;
                    (vb, Rat::ZERO.sub(k.mul(xb)?)?)
                }
                (None, None) => break,
            };
            if !x.is_zero() {
                out.push((v, x));
            }
        }
        self.terms = out;
        self.rhs = self.rhs.sub(k.mul(other.rhs)?)?;
        Some(())
    }
}

/// Solve `form = 0` for every form over `nvars` unknowns by elimination: the
/// value of each unknown the system pins to one, or `None` when the system has
/// no solution or the work or the arithmetic runs out.
fn eliminate(forms: &[Form], nvars: usize) -> Option<Vec<Option<Rat>>> {
    let mut rows: Vec<Row> = Vec::new();
    let mut pivot: Vec<Option<usize>> = vec![None; nvars];
    let mut work = 0usize;
    for form in forms {
        let mut row = Row::of(form)?;
        while let Some(&(v, k)) = row
            .terms
            .iter()
            .find(|t| pivot.get(t.0 as usize).is_some_and(Option::is_some))
        {
            let other = &rows[pivot[v as usize]?];
            work = work.checked_add(row.terms.len() + other.terms.len())?;
            row.reduce(k, other)?;
        }
        let Some(&(p, k)) = row.terms.first() else {
            if !row.rhs.is_zero() {
                return None;
            }
            continue;
        };
        row.scale(k)?;
        for old in &mut rows {
            if let Some(k) = old.coefficient(p) {
                work = work.checked_add(old.terms.len() + row.terms.len())?;
                old.reduce(k, &row)?;
            }
        }
        if work > MAX_WORK {
            return None;
        }
        *pivot.get_mut(p as usize)? = Some(rows.len());
        rows.push(row);
    }
    Some(
        pivot
            .iter()
            .map(|p| {
                p.map(|i| &rows[i])
                    .filter(|r| r.terms.len() == 1)
                    .map(|r| r.rhs)
            })
            .collect(),
    )
}

/// The equation a user pin adds: `sp`, a form over the entry stack pointer,
/// equals the entry one plus `delta`.
fn pin_form(sp: &Form, delta: int4) -> Option<Form> {
    sp.minus(&Form {
        c: i64::from(delta),
        terms: Vec::new(),
    })
}

/// What a tracked location holds.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Val {
    Const(i64),
    Stack(Form),
}

/// The stack pointer and the registers holding a constant or a stack address,
/// sorted by register offset.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    sp: Form,
    regs: Vec<(u64, Val)>,
    /// The stack pointer before a call no instruction has followed yet. A
    /// return reached in that state is the one the flow planted after a jump
    /// out of the function that it made a call.
    tail: Option<Form>,
}

/// What one unknown stands for.
#[derive(Clone, Copy)]
enum Var {
    /// What the call spec at this index moves the stack pointer by, beyond its
    /// model's extrapop.
    Call(int4),
    /// A stack pointer the walk cannot read.
    Free,
}

struct Tracker<'a> {
    data: &'a Funcdata,
    reg: Rc<AddrSpace>,
    sp: u64,
    size: int4,
    sites: Vec<Site>,
    /// Are the calls that are not [`Site::Fixed`] given an unknown?
    symbolic: bool,
    vars: Vec<Var>,
    var_of: HashMap<OpId, u32>,
    overflow: bool,
    /// User pins from the function's override: the instruction address and the
    /// stack-pointer delta the stack pointer entering it must have.
    pins: Vec<(Address, int4)>,
    /// The equations the pins added during the last walk that collects them.
    pin_eqs: Vec<Form>,
    /// The stack-pointer deltas recorded by an earlier solve (`spsolvewrite`),
    /// by instruction address; empty when the option is off.
    seeds: BTreeMap<Address, int4>,
    /// `spsolveloop`: may a loop head start from a fresh stack pointer?
    loops: bool,
}

impl Tracker<'_> {
    fn var(&mut self, op: OpId, kind: Var) -> u32 {
        if let Some(&v) = self.var_of.get(&op) {
            return v;
        }
        if self.vars.len() >= MAX_VARS {
            self.overflow = true;
            return 0;
        }
        let v = self.vars.len() as u32;
        self.vars.push(kind);
        self.var_of.insert(op, v);
        v
    }

    /// A fresh unknown the solve ties to no call: the stack pointer a loop head
    /// starts from when its back edge moves the stack pointer by a constant.
    fn loop_unknown(&mut self) -> Option<Form> {
        if self.vars.len() >= MAX_VARS {
            self.overflow = true;
            return None;
        }
        let v = self.vars.len() as u32;
        self.vars.push(Var::Free);
        Some(Form::var(v))
    }

    /// The stack pointer after an instruction the walk cannot read: a recorded
    /// delta when an earlier solve pinned it, else a new unknown.
    fn fresh(&mut self, op: OpId) -> Form {
        let seeded = self
            .data
            .obank()
            .get(op)
            .and_then(|o| self.seeds.get(o.get_addr()).copied());
        match seeded {
            Some(delta) => Form {
                c: i64::from(delta),
                terms: Vec::new(),
            },
            None => Form::var(self.var(op, Var::Free)),
        }
    }

    fn eval(&self, st: &State, tmps: &[(u64, Val)], vn: Option<VarnodeId>) -> Option<Val> {
        let v = self.data.vbank().get(vn?)?;
        if v.is_constant() {
            return Some(Val::Const(sign_extend(v.get_offset(), v.get_size())));
        }
        if v.get_size() != self.size {
            return None;
        }
        let off = v.get_offset();
        if Rc::ptr_eq(v.get_space(), &self.reg) {
            if off == self.sp {
                return Some(Val::Stack(st.sp.clone()));
            }
            return st.regs.iter().find(|r| r.0 == off).map(|r| r.1.clone());
        }
        if v.get_space().get_type() == spacetype::IPTR_INTERNAL {
            return tmps.iter().find(|t| t.0 == off).map(|t| t.1.clone());
        }
        None
    }

    fn value(&self, st: &State, tmps: &[(u64, Val)], op: OpId) -> Option<Val> {
        let o = self.data.obank().get(op)?;
        let a = self.eval(st, tmps, o.get_in(0));
        match o.code() {
            OpCode::CPUI_COPY => a,
            OpCode::CPUI_INT_ADD | OpCode::CPUI_INT_SUB => {
                let b = self.eval(st, tmps, o.get_in(1))?;
                let sub = o.code() == OpCode::CPUI_INT_SUB;
                match (a?, b) {
                    (Val::Stack(f), Val::Const(k)) => Some(Val::Stack(f.shift(if sub {
                        k.checked_neg()?
                    } else {
                        k
                    })?)),
                    (Val::Const(k), Val::Stack(f)) if !sub => Some(Val::Stack(f.shift(k)?)),
                    (Val::Const(x), Val::Const(y)) => {
                        let r = if sub {
                            x.wrapping_sub(y)
                        } else {
                            x.wrapping_add(y)
                        };
                        Some(Val::Const(sign_extend(r as u64, self.size)))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn assign(
        &mut self,
        st: &mut State,
        tmps: &mut Vec<(u64, Val)>,
        op: OpId,
        out: VarnodeId,
        val: Option<Val>,
    ) {
        let Some(v) = self.data.vbank().get(out) else {
            return;
        };
        let (off, size) = (v.get_offset(), v.get_size().max(0) as u64);
        let whole = v.get_size() == self.size;
        if Rc::ptr_eq(v.get_space(), &self.reg) {
            let overlaps =
                |o: u64| o < off.saturating_add(size) && off < o.saturating_add(self.size as u64);
            if overlaps(self.sp) {
                st.sp = match val {
                    Some(Val::Stack(f)) if whole && off == self.sp => f,
                    _ => self.fresh(op),
                };
                return;
            }
            st.regs.retain(|r| !overlaps(r.0));
            if let (true, Some(val)) = (whole, val) {
                let at = st.regs.partition_point(|r| r.0 < off);
                st.regs.insert(at, (off, val));
            }
        } else if v.get_space().get_type() == spacetype::IPTR_INTERNAL {
            tmps.retain(|t| t.0 != off);
            if let (true, Some(val)) = (whole, val) {
                tmps.push((off, val));
            }
        }
    }

    fn call(&mut self, st: &mut State, op: OpId) {
        let Some(i) = self.data.get_call_specs_index(op) else {
            st.regs.clear();
            st.sp = self.fresh(op);
            return;
        };
        let fc = self.data.get_call_specs(i);
        let (reg, size) = (&self.reg, self.size);
        st.regs.retain(|r| {
            fc.proto().has_effect(&Address::new(reg.clone(), r.0), size) == effect_type::UNAFFECTED
        });
        let site = self.sites.get(i as usize).copied().unwrap_or(Site::Opaque);
        let moved = match site {
            Site::Opaque => None,
            Site::Fixed(extrapop) => st.sp.clone().shift(extrapop),
            Site::Join { model, .. } | Site::Open { model } => st.sp.clone().shift(model),
        };
        let Some(mut sp) = moved else {
            st.sp = self.fresh(op);
            return;
        };
        if self.symbolic && !matches!(site, Site::Fixed(_)) {
            let v = self.var(op, Var::Call(i));
            if sp.add_var(v, 1).is_none() {
                self.overflow = true;
            }
        }
        st.sp = sp;
    }

    /// A pin on the instruction at `addr` is one equation on the stack pointer
    /// entering it. Its overflow is the same refusal as any other form.
    fn pin_at_instruction(&mut self, addr: &Address, sp: &Form) {
        let Some(&(_, delta)) = self.pins.iter().find(|p| &p.0 == addr) else {
            return;
        };
        match pin_form(sp, delta) {
            Some(eq) => {
                if !eq.is_zero() {
                    self.pin_eqs.push(eq);
                }
            }
            None => self.overflow = true,
        }
    }

    /// Run the block starting at `head` from `st`. With `anchors`, the stack
    /// pointer each return starts from is pushed onto it, and the pins are
    /// collected as equations.
    fn block(
        &mut self,
        head: Option<OpId>,
        mut st: State,
        mut anchors: Option<&mut Vec<Form>>,
    ) -> State {
        let mut tmps: Vec<(u64, Val)> = Vec::new();
        let mut at: Option<Address> = None;
        let mut start = st.sp.clone();
        let mut userop = false;
        let mut cur = head;
        while let Some(id) = cur {
            let Some(o) = self.data.obank().get(id) else {
                break;
            };
            cur = o.basic_neighbours().1;
            if at.as_ref() != Some(o.get_addr()) {
                at = Some(o.get_addr().clone());
                tmps.clear();
                start = st.sp.clone();
                userop = false;
                if anchors.is_some() && !self.pins.is_empty() {
                    let addr = o.get_addr().clone();
                    self.pin_at_instruction(&addr, &st.sp);
                }
            }
            match o.code() {
                OpCode::CPUI_CALL | OpCode::CPUI_CALLIND => {
                    tmps.clear();
                    let before = st.sp.clone();
                    self.call(&mut st, id);
                    st.tail = Some(before);
                }
                OpCode::CPUI_CALLOTHER => {
                    userop = true;
                    st.tail = None;
                    if let Some(out) = o.get_out() {
                        self.assign(&mut st, &mut tmps, id, out, None);
                    }
                }
                OpCode::CPUI_RETURN => {
                    if let (0, false, Some(anchors)) =
                        (o.get_halt_type(), userop, anchors.as_deref_mut())
                    {
                        anchors.push(st.tail.take().unwrap_or_else(|| start.clone()));
                    }
                }
                _ => {
                    st.tail = None;
                    if let Some(out) = o.get_out() {
                        let val = self.value(&st, &tmps, id);
                        self.assign(&mut st, &mut tmps, id, out, val);
                    }
                }
            }
        }
        st
    }

    /// The equations of the function, each a form that is zero; `None` when
    /// the function is too large or its registers do not settle.
    fn equations(&mut self, symbolic: bool) -> Option<Vec<Form>> {
        self.symbolic = symbolic;
        let data = self.data;
        let n = usize::try_from(data.bblocks_get_size()).ok()?;
        if n == 0 || n > MAX_BLOCKS {
            return None;
        }
        let ids: Vec<_> = (0..n).map(|i| data.bblocks_get_block(i as int4)).collect();
        let index: HashMap<_, usize> = ids.iter().enumerate().map(|(i, &b)| (b, i)).collect();
        let graph = data.bblocks_ref();
        let succs: Vec<Vec<usize>> = ids
            .iter()
            .map(|&b| {
                let bl = graph.block(b);
                (0..bl.size_out())
                    .filter_map(|j| index.get(&bl.get_out(j)).copied())
                    .collect()
            })
            .collect();
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (b, out) in succs.iter().enumerate() {
            for &s in out {
                preds[s].push(b);
            }
        }
        let (order, parent) = spanning_order(&succs);
        let mut pos = vec![usize::MAX; n];
        for (i, &b) in order.iter().enumerate() {
            pos[b] = i;
        }
        // A loop head whose back edge moves the stack pointer by a constant
        // per trip has no one entry stack pointer; it starts from a fresh unknown
        // and takes no equation on its incoming edges (`SpSolveLoop` only).
        let mut heads: Vec<Option<Form>> = vec![None; n];
        let mut ins: Vec<Option<State>> = vec![None; n];
        let mut outs: Vec<Option<State>> = vec![None; n];
        for round in 0..2 {
            ins = vec![None; n];
            outs = vec![None; n];
            let mut settled = false;
            for _ in 0..MAX_PASSES {
                let mut changed = false;
                for &b in &order {
                    let Some(mut incoming) = entry_state(b, &parent, &preds[b], &outs) else {
                        continue;
                    };
                    if let Some(sp) = &heads[b] {
                        incoming.sp = sp.clone();
                    }
                    if ins[b].as_ref() == Some(&incoming) {
                        continue;
                    }
                    changed = true;
                    outs[b] = Some(self.block(data.bb_op_head(ids[b]), incoming.clone(), None));
                    ins[b] = Some(incoming);
                }
                if self.overflow {
                    return None;
                }
                if !changed {
                    settled = true;
                    break;
                }
            }
            if !settled {
                return None;
            }
            if round == 1 || !self.loops {
                break;
            }
            for &b in &order {
                let Some(incoming) = ins[b].clone() else {
                    continue;
                };
                for &p in &preds[b] {
                    if pos[p] == usize::MAX || pos[p] < pos[b] || heads[b].is_some() {
                        continue;
                    }
                    let Some(out) = &outs[p] else {
                        continue;
                    };
                    let moves = match out.sp.minus(&incoming.sp) {
                        Some(d) => !d.is_zero(),
                        None => true,
                    };
                    if moves {
                        heads[b] = Some(self.loop_unknown()?);
                    }
                }
            }
            if heads.iter().all(Option::is_none) {
                break;
            }
        }
        let mut eqs = Vec::new();
        for &b in &order {
            let Some(incoming) = ins[b].clone() else {
                continue;
            };
            if heads[b].is_none() {
                for &p in &preds[b] {
                    if let Some(out) = &outs[p] {
                        let diff = out.sp.minus(&incoming.sp)?;
                        if !diff.is_zero() {
                            eqs.push(diff);
                        }
                    }
                }
            }
            let mut anchors = Vec::new();
            self.block(data.bb_op_head(ids[b]), incoming, Some(&mut anchors));
            eqs.extend(anchors.into_iter().filter(|f| !f.is_zero()));
        }
        eqs.extend(std::mem::take(&mut self.pin_eqs));
        (!self.overflow).then_some(eqs)
    }
}

/// The blocks reachable from block 0 in reverse postorder, and for each the
/// predecessor it was first reached from.
fn spanning_order(succs: &[Vec<usize>]) -> (Vec<usize>, Vec<Option<usize>>) {
    let n = succs.len();
    let mut parent: Vec<Option<usize>> = vec![None; n];
    let mut seen = vec![false; n];
    let mut post = Vec::with_capacity(n);
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    seen[0] = true;
    while let Some(&mut (b, ref mut next)) = stack.last_mut() {
        match succs[b].get(*next) {
            Some(&s) => {
                *next += 1;
                if !seen[s] {
                    seen[s] = true;
                    parent[s] = Some(b);
                    stack.push((s, 0));
                }
            }
            None => {
                post.push(b);
                stack.pop();
            }
        }
    }
    post.reverse();
    (post, parent)
}

/// The state block `b` starts from: the stack pointer its spanning-tree
/// predecessor left, and the registers every walked predecessor agrees on.
fn entry_state(
    b: usize,
    parent: &[Option<usize>],
    preds: &[usize],
    outs: &[Option<State>],
) -> Option<State> {
    let Some(p) = parent[b] else {
        return (b == 0).then(|| State {
            sp: Form::default(),
            regs: Vec::new(),
            tail: None,
        });
    };
    let first = outs[p].as_ref()?;
    let mut regs = first.regs.clone();
    for out in preds.iter().filter_map(|&q| outs[q].as_ref()) {
        regs.retain(|r| out.regs.contains(r));
    }
    let tail = first.tail.clone().filter(|_| preds.len() == 1);
    Some(State {
        sp: first.sp.clone(),
        regs,
        tail,
    })
}

fn sign_extend(val: u64, size: int4) -> i64 {
    if size <= 0 || size >= 8 {
        return val as i64;
    }
    let shift = 64 - 8 * size as u32;
    ((val << shift) as i64) >> shift
}

/// What is known of one call before the solve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Site {
    /// Its model states no extrapop.
    Opaque,
    /// It moves the stack pointer by this much: the callee's returns prove
    /// it, or code of the same block follows the call and the callee's
    /// reached returns pop only the return address.
    Fixed(i64),
    /// It ends its block and falls into a block with another predecessor, so
    /// it may not return. `plain`: the callee's reached returns pop only the
    /// return address.
    Join { model: i64, plain: bool },
    /// Code of the same block follows it and nothing says what its callee
    /// pops.
    Open { model: i64 },
}

fn classify(data: &Funcdata) -> Vec<Site> {
    (0..data.num_calls())
        .map(|i| {
            let fc = data.get_call_specs(i);
            let model = fc.get_extra_pop();
            if model == EXTRAPOP_UNKNOWN || calls_through_userop(data, fc.get_op()) {
                return Site::Opaque;
            }
            if stated(data, i) {
                return Site::Fixed(i64::from(model));
            }
            let returns = fc.callee_returns();
            if let Some(ep) = returns.and_then(|r| r.proven) {
                return Site::Fixed(i64::from(ep));
            }
            let model = i64::from(model);
            let plain = returns
                .and_then(|r| r.most)
                .is_some_and(|m| i64::from(m) == model);
            match (falls_into_join(data, fc.get_op()), plain) {
                (true, plain) => Site::Join { model, plain },
                (false, true) => Site::Fixed(model),
                (false, false) => Site::Open { model },
            }
        })
        .collect()
}

/// Has `option extrapop <n> <name>` stated the extrapop of the callee of call
/// spec `i`, or a prototype override declared this call site's? The call spec
/// already carries it (`ActionDefaultParams`, `ArchContext::query_function`,
/// the override's prototype), and the solve keeps it.
fn stated(data: &Funcdata, i: int4) -> bool {
    let fc = data.get_call_specs(i);
    let entry = fc.get_entry_address();
    let declared = !entry.is_invalid() && data.get_arch().query_function_extra_pop(entry).is_some();
    declared
        || data.obank().get(fc.get_op()).is_some_and(|o| {
            data.get_override()
                .find_proto_override(o.get_addr())
                .is_some()
        })
}

/// Is `op` an indirect call whose target a user-defined p-code operation of
/// the same instruction produced, as a software interrupt is lifted? Such a
/// call pushes no return address and nothing says where it goes.
fn calls_through_userop(data: &Funcdata, op: OpId) -> bool {
    let Some(o) = data
        .obank()
        .get(op)
        .filter(|o| o.code() == OpCode::CPUI_CALLIND)
    else {
        return false;
    };
    let storage = |vn: Option<VarnodeId>| {
        vn.and_then(|v| data.vbank().get(v))
            .map(|v| (v.get_addr().clone(), v.get_size()))
    };
    let Some(target) = storage(o.get_in(0)) else {
        return false;
    };
    let mut cur = o.basic_neighbours().0;
    while let Some(prev) = cur
        .and_then(|id| data.obank().get(id))
        .filter(|p| p.get_addr() == o.get_addr())
    {
        if storage(prev.get_out()).as_ref() == Some(&target) {
            return prev.code() == OpCode::CPUI_CALLOTHER;
        }
        cur = prev.basic_neighbours().0;
    }
    false
}

/// Does the call `op` end its block and fall into a block with another
/// predecessor?
fn falls_into_join(data: &Funcdata, op: OpId) -> bool {
    let Some(o) = data.obank().get(op) else {
        return false;
    };
    if o.basic_neighbours().1.is_some() {
        return false;
    }
    let Some(parent) = o.get_parent() else {
        return false;
    };
    let graph = data.bblocks_ref();
    let bl = graph.block(parent);
    bl.size_out() == 1 && graph.block(bl.get_out(0)).size_in() >= 2
}

/// Has `rows` a solution in which every unknown marked in `nonneg` is zero or
/// more? The other unknowns are eliminated, and what is left is decided by
/// the first phase of the simplex method with Bland's rule. `None` when the
/// system is too large or the arithmetic runs out.
fn feasible(rows: &[Row], nonneg: &[bool]) -> Option<bool> {
    let mut pivots: Vec<Row> = Vec::new();
    let mut pivot_of: Vec<Option<usize>> = vec![None; nonneg.len()];
    let mut bounded: Vec<Row> = Vec::new();
    for row in rows {
        let mut row = row.clone();
        while let Some(&(v, k)) = row
            .terms
            .iter()
            .find(|t| pivot_of.get(t.0 as usize).is_some_and(Option::is_some))
        {
            row.reduce(k, &pivots[pivot_of[v as usize]?])?;
        }
        let free = row
            .terms
            .iter()
            .find(|t| !nonneg.get(t.0 as usize).copied().unwrap_or(false))
            .copied();
        match free {
            Some((p, k)) => {
                row.scale(k)?;
                for old in &mut pivots {
                    if let Some(k) = old.coefficient(p) {
                        old.reduce(k, &row)?;
                    }
                }
                *pivot_of.get_mut(p as usize)? = Some(pivots.len());
                pivots.push(row);
            }
            None if row.terms.is_empty() => {
                if !row.rhs.is_zero() {
                    return Some(false);
                }
            }
            None => bounded.push(row),
        }
    }
    simplex(&bounded)
}

/// Has `rows` a solution with every unknown zero or more?
fn simplex(rows: &[Row]) -> Option<bool> {
    let mut cols: Vec<u32> = rows
        .iter()
        .flat_map(|r| r.terms.iter().map(|t| t.0))
        .collect();
    cols.sort_unstable();
    cols.dedup();
    let (m, n) = (rows.len(), cols.len());
    if m > MAX_LP_ROWS || n > MAX_LP_COLS {
        return None;
    }
    let mut tab: Vec<Vec<Rat>> = Vec::with_capacity(m);
    for row in rows {
        let flip = row.rhs.n < 0;
        let mut line = vec![Rat::ZERO; n + 1];
        for &(v, k) in &row.terms {
            let j = cols.binary_search(&v).ok()?;
            line[j] = if flip { Rat::ZERO.sub(k)? } else { k };
        }
        line[n] = if flip {
            Rat::ZERO.sub(row.rhs)?
        } else {
            row.rhs
        };
        tab.push(line);
    }
    let mut cost = vec![Rat::ZERO; n + 1];
    for line in &tab {
        for (c, x) in cost.iter_mut().zip(line) {
            *c = c.sub(*x)?;
        }
    }
    let mut basis: Vec<usize> = (n..n + m).collect();
    for _ in 0..MAX_LP_STEPS {
        let Some(enter) = (0..n).find(|&j| cost[j].n < 0) else {
            return Some(cost[n].is_zero());
        };
        let mut leave: Option<(usize, Rat)> = None;
        for (i, line) in tab.iter().enumerate() {
            if line[enter].n <= 0 {
                continue;
            }
            let ratio = line[n].div(line[enter])?;
            let better = match leave {
                None => true,
                Some((l, best)) => ratio.less(best) || (ratio == best && basis[i] < basis[l]),
            };
            if better {
                leave = Some((i, ratio));
            }
        }
        let (row, _) = leave?;
        let k = tab[row][enter];
        for x in &mut tab[row] {
            *x = x.div(k)?;
        }
        let pivot = tab[row].clone();
        for (i, line) in tab.iter_mut().enumerate() {
            if i != row && !line[enter].is_zero() {
                let k = line[enter];
                for (x, p) in line.iter_mut().zip(&pivot) {
                    *x = x.sub(k.mul(*p)?)?;
                }
            }
        }
        let k = cost[enter];
        for (x, p) in cost.iter_mut().zip(&pivot) {
            *x = x.sub(k.mul(*p)?)?;
        }
        basis[row] = enter;
    }
    None
}

/// [`eliminate`], with what the sign of a pop adds: when every unknown left
/// in an equation is marked in `nonneg`, their coefficients share a sign and
/// the constant is zero, each of them is zero.
fn eliminate_signed(forms: &[Form], nonneg: &[bool]) -> Option<Vec<Option<Rat>>> {
    let mut forms = forms.to_vec();
    let base = forms.len();
    loop {
        let solved = eliminate(&forms, nonneg.len())?;
        let mut zeros: Vec<u32> = Vec::new();
        for form in &forms[..base] {
            let mut rest = Rat::int(form.c);
            let mut open: Vec<(u32, i64)> = Vec::new();
            for &(v, k) in &form.terms {
                match solved.get(v as usize).copied().flatten() {
                    Some(x) => rest = rest.sub(Rat::ZERO.sub(Rat::int(k).mul(x)?)?)?,
                    None => open.push((v, k)),
                }
            }
            let one_sign = open.iter().all(|t| t.1 > 0) || open.iter().all(|t| t.1 < 0);
            if rest.is_zero()
                && one_sign
                && open
                    .iter()
                    .all(|t| nonneg.get(t.0 as usize).copied().unwrap_or(false))
            {
                zeros.extend(open.iter().map(|t| t.0));
            }
        }
        zeros.sort_unstable();
        zeros.dedup();
        if zeros.is_empty() {
            return Some(solved);
        }
        forms.extend(zeros.into_iter().map(Form::var));
    }
}

/// What the solve reads off one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// Nothing to change.
    Keep,
    /// The callee pops this much beyond the model's extrapop.
    Pop(i64),
    /// The call does not return.
    NoReturn,
}

/// Is `v` what a callee can pop beyond its return address?
fn is_pop(v: Rat, slot: i64) -> bool {
    v.d == 1 && v.n > 0 && v.n % slot == 0 && v.n <= MAX_POP
}

/// Say on stderr what a solve of `data` decided, when `UNLACE_SPSOLVE_TRACE` is set.
fn trace_note(data: &Funcdata, what: &str) {
    if unlace_base::env::var_os("UNLACE_SPSOLVE_TRACE").is_some() {
        eprintln!(
            "spsolve: {} at {:?}: {what}",
            data.get_name(),
            data.get_address()
        );
    }
}

/// Say on stderr that a solve of `data` was dropped, when `UNLACE_SPSOLVE_TRACE`
/// is set. Output is unchanged; this only reports.
fn trace_drop(data: &Funcdata, why: &str) {
    if unlace_base::env::var_os("UNLACE_SPSOLVE_TRACE").is_some() {
        eprintln!(
            "spsolve: dropped {} at {:?}: {why}",
            data.get_name(),
            data.get_address()
        );
    }
}

/// The verdict for every call spec of `data` and the stack-pointer deltas the
/// solve pins at its free instructions, or `None` when the model is consistent
/// as it stands or the system has no solution.
fn solve_calls(
    data: &Funcdata,
    sp: &Address,
    size: int4,
) -> Option<(Vec<Verdict>, Vec<(Address, int4)>)> {
    let mut tracker = Tracker {
        data,
        reg: sp.get_space()?.clone(),
        sp: sp.get_offset(),
        size,
        sites: classify(data),
        symbolic: false,
        vars: Vec::new(),
        var_of: HashMap::default(),
        overflow: false,
        pins: data
            .get_override()
            .stack_pins()
            .map(|(a, d)| (a.clone(), *d))
            .collect(),
        pin_eqs: Vec::new(),
        loops: data
            .get_arch()
            .unlace_options
            .get::<crate::coreoptions::SpSolveLoop>()
            .0,
        seeds: if data
            .get_arch()
            .unlace_options
            .get::<crate::coreoptions::SpSolveWrite>()
            .0
        {
            data.get_override()
                .stack_writeback()
                .map(|(a, d)| (a.clone(), *d))
                .collect()
        } else {
            BTreeMap::new()
        },
    };
    let eqs = tracker.equations(false)?;
    if eqs.is_empty() {
        trace_note(data, "consistent with every call at zero: nothing to solve");
        return None;
    }
    if let Some(solved) = eliminate(&eqs, tracker.vars.len()) {
        // No call needs a correction, but the stack pointers the walk could not
        // read that the system pins are still recorded.
        let writeback = stack_writeback(data, &tracker.var_of, &tracker.vars, &solved);
        trace_note(data, "consistent with every call at zero: nothing to solve");
        return (!writeback.is_empty())
            .then(|| (vec![Verdict::Keep; data.num_calls() as usize], writeback));
    }
    tracker.vars.clear();
    tracker.var_of.clear();
    let mut eqs = tracker.equations(true)?;
    let Tracker {
        sites,
        vars,
        var_of,
        ..
    } = tracker;
    let calls: Vec<(usize, usize, Site)> = vars
        .iter()
        .enumerate()
        .filter_map(|(v, kind)| match *kind {
            Var::Call(i) => Some((v, i as usize, *sites.get(i as usize)?)),
            Var::Free => None,
        })
        .collect();
    let mut nonneg = vec![false; vars.len()];
    for &(v, _, site) in &calls {
        nonneg[v] = matches!(site, Site::Open { .. });
    }
    let rows: Vec<Row> = eqs.iter().map(Row::of).collect::<Option<_>>()?;
    if !feasible(&rows, &nonneg)? {
        trace_drop(data, "the system has no solution");
        return None;
    }
    let mut verdicts = vec![Verdict::Keep; sites.len()];
    let mut pinned = vec![false; sites.len()];
    for &(v, i, site) in calls
        .iter()
        .filter(|c| matches!(c.2, Site::Join { .. }))
        .take(MAX_TESTS)
    {
        let returns = if matches!(site, Site::Join { plain: true, .. }) {
            let mut with = rows.clone();
            with.push(Row::of(&Form::var(v as u32))?);
            feasible(&with, &nonneg)
        } else {
            nonneg[v] = true;
            let returns = feasible(&rows, &nonneg);
            nonneg[v] = false;
            returns
        };
        if returns == Some(false) {
            verdicts[i] = Verdict::NoReturn;
            pinned[i] = true;
        }
    }
    for &(v, i, site) in &calls {
        match site {
            Site::Join { plain: true, .. } if verdicts[i] == Verdict::Keep => {
                eqs.push(Form::var(v as u32))
            }
            Site::Join { plain: false, .. } => nonneg[v] = verdicts[i] == Verdict::Keep,
            _ => {}
        }
    }
    let solved = eliminate_signed(&eqs, &nonneg);
    if let Some(pops) = solved
        .as_deref()
        .and_then(|solved| read_pops(data, &calls, solved, size))
    {
        for (i, extra) in pops {
            if verdicts[i] == Verdict::Keep {
                verdicts[i] = Verdict::Pop(extra);
                pinned[i] = true;
            }
        }
    }
    spread(data, &mut verdicts, &pinned);
    if !verified(&eqs, &calls, &verdicts, &nonneg) {
        trace_drop(data, "the pops contradict the equations");
        return None;
    }
    let writeback = solved
        .map(|solved| stack_writeback(data, &var_of, &vars, &solved))
        .unwrap_or_default();
    trace_note(
        data,
        &format!(
            "solved: unknowns={} free={} calls_not_keep={} recorded={} pinned_calls={}",
            vars.len(),
            vars.iter().filter(|v| matches!(v, Var::Free)).count(),
            verdicts.iter().filter(|v| **v != Verdict::Keep).count(),
            writeback.len(),
            pinned.iter().filter(|p| **p).count()
        ),
    );
    Some((verdicts, writeback))
}

/// The stack-pointer deltas the solve pins at the instructions that set the
/// stack pointer to something the walk cannot read: the value of such an
/// unknown is the stack pointer after its instruction, relative to the entry
/// stack pointer. Only whole values that fit the stack pointer are kept, sorted
/// by address.
fn stack_writeback(
    data: &Funcdata,
    var_of: &HashMap<OpId, u32>,
    vars: &[Var],
    solved: &[Option<Rat>],
) -> Vec<(Address, int4)> {
    let mut out: Vec<(Address, int4)> = var_of
        .iter()
        .filter(|(_, v)| matches!(vars.get(**v as usize), Some(Var::Free)))
        .filter_map(|(op, v)| {
            let value = solved.get(*v as usize).copied().flatten()?;
            if value.d != 1 {
                return None;
            }
            let delta = int4::try_from(value.n).ok()?;
            let at = data.obank().get(*op)?.get_addr().clone();
            Some((at, delta))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Do the equations still hold with every pop the verdicts state fixed at its
/// value? `spread` gives a callee's pop to its other direct calls, and a call
/// that the system keeps at zero, or at another value, contradicts it. A solve
/// the system refutes is dropped whole, so no pop or no-return verdict of the
/// function is applied. A pop on a call with no unknown of its own cannot be
/// checked here and is left to the rest of the solve.
fn verified(
    eqs: &[Form],
    calls: &[(usize, usize, Site)],
    verdicts: &[Verdict],
    nonneg: &[bool],
) -> bool {
    let mut forms = eqs.to_vec();
    for &(v, i, _) in calls {
        let Verdict::Pop(extra) = verdicts[i] else {
            continue;
        };
        let Some(fixed) = extra
            .checked_neg()
            .and_then(|k| Form::var(v as u32).shift(k))
        else {
            return false;
        };
        forms.push(fixed);
    }
    eliminate_signed(&forms, nonneg).is_some()
}

/// The pops the solved values state, by call spec; `None` when a call that
/// returned has a value no callee pops, which says the model is wrong in a
/// way the unknowns do not cover.
fn read_pops(
    data: &Funcdata,
    calls: &[(usize, usize, Site)],
    solved: &[Option<Rat>],
    size: int4,
) -> Option<Vec<(usize, i64)>> {
    let mut pops = Vec::new();
    for &(v, i, site) in calls {
        let (Site::Open { model }
        | Site::Join {
            model,
            plain: false,
        }) = site
        else {
            continue;
        };
        let Some(value) = solved.get(v).copied().flatten().filter(|x| !x.is_zero()) else {
            continue;
        };
        let most = data
            .get_call_specs(i as int4)
            .callee_returns()
            .and_then(|r| r.most)
            .map(i64::from);
        let agrees = is_pop(value, i64::from(size)) && most.is_none_or(|m| m - model == value.n);
        match site {
            Site::Open { .. } if !agrees => return None,
            Site::Join { .. } if !agrees || most.is_none() => {}
            _ => pops.push((i, value.n)),
        }
    }
    Some(pops)
}

/// A callee's pop and its not returning are the callee's, so the other direct
/// calls to it take what the calls the system pinned agree on.
#[allow(clippy::mutable_key_type)]
fn spread(data: &Funcdata, verdicts: &mut [Verdict], pinned: &[bool]) {
    let direct = |i: usize| {
        let fc = data.get_call_specs(i as int4);
        let call = data
            .obank()
            .get(fc.get_op())
            .is_some_and(|o| o.code() == OpCode::CPUI_CALL);
        (call && !fc.get_entry_address().is_invalid()).then(|| fc.get_entry_address().clone())
    };
    // A pop is relative to its own call's model extrapop, which a call-site
    // prototype can change: what the callee does is the model plus the pop.
    let model = |i: usize| i64::from(data.get_call_specs(i as int4).get_extra_pop());
    let mut by_callee: BTreeMap<Address, Option<Verdict>> = BTreeMap::new();
    for i in (0..verdicts.len()).filter(|&i| pinned[i]) {
        if let Some(entry) = direct(i) {
            let effect = match verdicts[i] {
                Verdict::Pop(extra) => Verdict::Pop(model(i) + extra),
                v => v,
            };
            by_callee
                .entry(entry)
                .and_modify(|seen| *seen = seen.filter(|s| *s == effect))
                .or_insert(Some(effect));
        }
    }
    for i in (0..verdicts.len()).filter(|&i| !pinned[i]) {
        if let Some(Some(agreed)) = direct(i).and_then(|entry| by_callee.get(&entry)) {
            verdicts[i] = match *agreed {
                Verdict::Pop(total) => Verdict::Pop(total - model(i)),
                v => v,
            };
        }
    }
}

/// Settle the extrapop of every call of `data` before `ActionExtraPopSetup`
/// plants it. `sp` and `size` are the stack pointer's storage. Returns `true`
/// when calls that do not return were found and a restart was requested.
pub fn settle(data: &mut Funcdata, sp: &Address, size: int4) -> bool {
    let option = data
        .get_arch()
        .unlace_options
        .get::<crate::coreoptions::SpSolve>()
        .0;
    if unlace_base::env::var_os("UNLACE_SPSOLVE_TRACE").is_some() {
        eprintln!(
            "spsolve settle: {} option={option} jumptable={} calls={}",
            data.get_name(),
            data.is_jumptable_recovery_on(),
            data.num_calls()
        );
    }
    if !option || data.is_jumptable_recovery_on() || data.num_calls() == 0 {
        return false;
    }
    let solved = solve_calls(data, sp, size);
    let (verdicts, writeback) = match solved {
        Some((verdicts, writeback)) => (Some(verdicts), writeback),
        None => (None, Vec::new()),
    };
    let mut restart = false;
    if data
        .get_arch()
        .unlace_options
        .get::<crate::coreoptions::SpSolveWrite>()
        .0
    {
        for (at, delta) in writeback {
            restart |= data.get_override_mut().insert_stack_writeback(at, delta);
        }
    }
    for i in 0..data.num_calls() {
        let fc = data.get_call_specs(i);
        let model = fc.get_extra_pop();
        if model == EXTRAPOP_UNKNOWN || stated(data, i) {
            continue;
        }
        let proven = fc.callee_returns().and_then(|r| r.proven);
        let verdict = verdicts
            .as_ref()
            .and_then(|v| v.get(i as usize))
            .copied()
            .unwrap_or(Verdict::Keep);
        let extrapop = match (proven, verdict) {
            (_, Verdict::NoReturn) => {
                let at = data.obank().get(fc.get_op()).map(|o| o.get_addr().clone());
                if let Some(at) = at {
                    restart |= data.get_override_mut().insert_no_return_call(at);
                }
                None
            }
            (Some(ep), _) => Some(ep),
            (None, Verdict::Pop(extra)) => int4::try_from(extra)
                .ok()
                .and_then(|e| model.checked_add(e)),
            (None, Verdict::Keep) => None,
        };
        if let Some(ep) = extrapop.filter(|ep| *ep != model) {
            data.get_call_specs_mut(i).proto_mut().set_extra_pop(ep);
        }
    }
    if restart {
        data.set_restart_pending(true);
        data.unlace_set_restart_now();
    }
    restart
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.spsolve_applies = Some(applies);
}

#[cfg(test)]
mod tests;
