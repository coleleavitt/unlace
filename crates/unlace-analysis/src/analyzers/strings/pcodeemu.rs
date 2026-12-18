//! (unlace `pcodeemu`) A bounded p-code emulator over a loaded image, the engine
//! behind `unlace strings --decoded` ([`super::emustrings`]).
//!
//! It runs the SLEIGH p-code of one function at a time on a sparse machine:
//!
//! - **Values know what they do not know.** Every byte of a register, a `unique`
//!   temporary or memory is either known or unknown. An operation over unknown
//!   bytes yields unknown bytes (bitwise operations keep the bytes they can, and
//!   `x ^ x`, `x - x`, `x == x` are known for any `x`), so a result is never a guess.
//!   An unknown value read from one place keeps a symbol naming that place, so a
//!   stack-protector compare of a canary with its saved copy still decides.
//! - **The image is mapped copy-on-write.** A read of a byte nobody wrote comes from
//!   the load image; a write goes to an overlay that remembers which decoder wrote it.
//!   A byte outside the image (the stack, a fresh heap buffer) that nobody wrote is
//!   unknown.
//! - **Arguments are unknown inputs.** The first argument may instead be a concrete
//!   value (an enum tag); when left unknown it is *tainted*, so a run that stops on a
//!   branch the first argument decides says so and the caller can enumerate it.
//! - **Calls are followed or modeled.** A call into the image is followed (to a depth
//!   limit); a call to an import is answered by a small model when one exists
//!   (`memcpy`, `memmove`, `memset`, `strlen`, `strcpy`, `strcat`, `malloc`, `calloc`,
//!   retain/release no-ops, Swift `String.uppercased()`/`lowercased()`), and otherwise
//!   returns unknown values.
//! - **Everything is bounded and deterministic.** A run stops after a step budget, on
//!   a branch whose condition is unknown, on an indirect jump to an unknown target, or
//!   on an instruction that does not decode. Nothing reads the clock.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use unlace_base::address::Address;
use unlace_base::space::{AddrSpace, AddrSpaceManager, spacetype};
use unlace_decomp::fasthash::{FxHashMap, FxHashSet};
use unlace_num::float::FloatFormat;
use unlace_num::opbehavior::{FloatFormatProvider, OpBehavior, register_instructions};
use unlace_num::opcodes::OpCode;
use unlace_num::pcoderaw::VarnodeData;
use unlace_sleigh::loadimage::{ImageBytes, LoadImage};
use unlace_sleigh::translate::{PcodeEmit, Translate};

/// The widest value the machine tracks byte by byte; a wider varnode reads unknown.
const MAX_VAL: usize = 64;
/// Where the synthetic stack, heap and thread-local block live: far above any
/// image this tool loads, below the canonical-address hole.
pub const STACK_TOP: u64 = 0x7ffe_0000_0000;
const STACK_SIZE: u64 = 0x10_0000;
pub const HEAP_BASE: u64 = 0x7f00_0000_0000;
const TLS_BASE: u64 = 0x7ff8_0000_0000;
/// The return address a top-level run starts with.
pub const RET_SENTINEL: u64 = 0x7fff_dead_0000;
/// The largest block a model copies, sets or allocates.
const MAX_BLOCK: u64 = 1 << 20;
/// The instruction cache is dropped when it grows past this many entries.
const INSN_CACHE_MAX: usize = 1 << 18;

// --- values ------------------------------------------------------------------

/// A value of up to [`MAX_VAL`] bytes, least significant byte first, with a mask of
/// the bytes that are known.
#[derive(Clone, Copy, Debug)]
pub struct Val {
    pub b: [u8; MAX_VAL],
    pub known: u64,
    pub size: u8,
    /// Derived from the tainted (first) argument.
    pub taint: bool,
    /// For a wholly unknown value: the place it was read from, so two reads of the
    /// same place compare equal. `0` when there is no such place.
    pub sym: u64,
}

fn mask(size: usize) -> u64 {
    if size >= 64 { !0 } else { (1u64 << size) - 1 }
}

impl Val {
    pub fn known(v: u64, size: usize) -> Val {
        let size = size.min(MAX_VAL);
        let mut b = [0u8; MAX_VAL];
        for (i, slot) in b.iter_mut().enumerate().take(size.min(8)) {
            *slot = (v >> (8 * i)) as u8;
        }
        Val {
            b,
            known: mask(size),
            size: size as u8,
            taint: false,
            sym: 0,
        }
    }

    pub fn unknown(size: usize, taint: bool, sym: u64) -> Val {
        Val {
            b: [0; MAX_VAL],
            known: 0,
            size: size.min(MAX_VAL) as u8,
            taint,
            sym,
        }
    }

    pub fn is_known(&self) -> bool {
        self.known == mask(self.size as usize)
    }

    /// The value as an integer, when it fits and every byte is known.
    pub fn get(&self) -> Option<u64> {
        if self.size as usize > 8 || !self.is_known() {
            return None;
        }
        let mut v = 0u64;
        for i in 0..self.size as usize {
            v |= u64::from(self.b[i]) << (8 * i);
        }
        Some(v)
    }

    fn byte(&self, i: usize) -> Option<u8> {
        (i < self.size as usize && self.known & (1 << i) != 0).then(|| self.b[i])
    }

    fn set_byte(&mut self, i: usize, v: Option<u8>) {
        match v {
            Some(v) => {
                self.b[i] = v;
                self.known |= 1 << i;
            }
            None => {
                self.b[i] = 0;
                self.known &= !(1 << i);
            }
        }
    }

    fn resized(mut self, size: usize) -> Val {
        let size = size.min(MAX_VAL);
        for i in self.size as usize..size {
            self.set_byte(i, None);
        }
        self.size = size as u8;
        self.known &= mask(size);
        self
    }
}

// --- memory cells --------------------------------------------------------------

const KNOWN: u16 = 0x100;
const TAINT: u16 = 0x200;

fn cell(v: Option<u8>, taint: bool) -> u16 {
    match v {
        Some(b) => KNOWN | u16::from(b),
        None if taint => TAINT,
        None => 0,
    }
}

fn cell_byte(c: u16) -> Option<u8> {
    (c & KNOWN != 0).then_some(c as u8)
}

/// One byte of the memory overlay: its value and which decoder (if any) wrote it.
#[derive(Clone, Copy, Debug)]
pub struct RamByte {
    cell: u16,
    /// The entry of the innermost decoder frame active at the write, `0` if none.
    pub decoder: u64,
    /// The call instruction of the run's root frame the write happened under (the
    /// writing instruction itself when the root frame wrote it).
    pub site: u64,
}

impl RamByte {
    pub fn value(&self) -> Option<u8> {
        cell_byte(self.cell)
    }
}

// --- the image --------------------------------------------------------------------

const PAGE: u64 = 4096;

struct Page {
    bytes: Box<[u8; PAGE as usize]>,
    /// One bit per mapped byte.
    mapped: Box<[u64; (PAGE / 64) as usize]>,
}

enum ImageSrc {
    Shared(Arc<dyn ImageBytes>),
    Loader(Rc<RefCell<Box<dyn LoadImage>>>, Rc<AddrSpace>),
}

/// The load image, read a page at a time and cached.
pub struct Image {
    src: ImageSrc,
    pages: RefCell<FxHashMap<u64, Option<Rc<Page>>>>,
}

impl Image {
    pub fn new(loader: Rc<RefCell<Box<dyn LoadImage>>>, data_space: Rc<AddrSpace>) -> Image {
        let shared = loader.borrow().shared_bytes();
        let src = match shared {
            Some(bytes) => ImageSrc::Shared(bytes),
            None => ImageSrc::Loader(loader, data_space),
        };
        Image {
            src,
            pages: RefCell::new(FxHashMap::default()),
        }
    }

    fn fill(&self, dst: &mut [u8], at: u64) -> bool {
        match &self.src {
            ImageSrc::Shared(bytes) => bytes.fill_span(dst, at) == 0,
            ImageSrc::Loader(loader, spc) => loader
                .borrow_mut()
                .load_fill(dst, &Address::new(Rc::clone(spc), at))
                .is_ok(),
        }
    }

    fn covers(&self, lo: u64, hi: u64) -> bool {
        match &self.src {
            ImageSrc::Shared(bytes) => bytes.mapped_covers(lo, hi),
            ImageSrc::Loader(..) => {
                let mut one = [0u8; 1];
                (lo..hi).all(|a| self.fill(&mut one, a))
            }
        }
    }

    /// The page at `base`. The last page of the address space ends at 2^64, which
    /// a `u64` cannot hold: it is read byte by byte, and its last byte, whose end
    /// is that bound, counts as unmapped. A run reaches it through a junk pointer.
    fn load_page(&self, base: u64) -> Option<Rc<Page>> {
        let mut bytes = Box::new([0u8; PAGE as usize]);
        let mut mapped = Box::new([0u64; (PAGE / 64) as usize]);
        if base
            .checked_add(PAGE)
            .is_some_and(|end| self.covers(base, end))
        {
            if !self.fill(&mut bytes[..], base) {
                return None;
            }
            mapped.iter_mut().for_each(|w| *w = !0);
        } else {
            let mut any = false;
            for i in 0..PAGE {
                let mut one = [0u8; 1];
                let at = base + i;
                if at.checked_add(1).is_some_and(|end| self.covers(at, end))
                    && self.fill(&mut one, at)
                {
                    bytes[i as usize] = one[0];
                    mapped[(i / 64) as usize] |= 1 << (i % 64);
                    any = true;
                }
            }
            if !any {
                return None;
            }
        }
        Some(Rc::new(Page { bytes, mapped }))
    }

    /// The image byte at `addr`, `None` where nothing is mapped.
    pub fn byte(&self, addr: u64) -> Option<u8> {
        let base = addr & !(PAGE - 1);
        let page = {
            let mut pages = self.pages.borrow_mut();
            pages
                .entry(base)
                .or_insert_with(|| self.load_page(base))
                .clone()
        }?;
        let i = (addr - base) as usize;
        (page.mapped[i / 64] & (1 << (i % 64)) != 0).then(|| page.bytes[i])
    }
}

// --- lifted instructions -------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Const,
    Ram,
    Reg,
    Unique,
    Other,
}

/// A varnode, reduced to what the machine needs.
#[derive(Clone, Copy, Debug)]
pub struct Vn {
    kind: Kind,
    space: u8,
    off: u64,
    size: u32,
    be: bool,
}

#[derive(Debug)]
pub struct Op {
    opc: OpCode,
    out: Option<Vn>,
    ins: Vec<Vn>,
}

#[derive(Debug)]
pub struct Insn {
    pub len: u32,
    ops: Vec<Op>,
}

impl Vn {
    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn is_const(&self) -> bool {
        self.kind == Kind::Const
    }

    /// Memory the instruction names directly (an absolute operand).
    pub fn is_ram(&self) -> bool {
        self.kind == Kind::Ram
    }

    /// A key naming the storage (space and offset), whatever the width.
    pub fn key(&self) -> (u8, u8, u64) {
        (self.kind as u8, self.space, self.off)
    }
}

impl Op {
    pub fn opcode(&self) -> OpCode {
        self.opc
    }

    pub fn output(&self) -> Option<&Vn> {
        self.out.as_ref()
    }

    pub fn inputs(&self) -> &[Vn] {
        &self.ins
    }

    pub fn input(&self, i: usize) -> Option<&Vn> {
        self.ins.get(i)
    }

    /// The code address a direct branch or call names (not a p-code-relative one).
    pub fn code_target(&self) -> Option<u64> {
        let t = self.ins.first()?;
        (t.kind != Kind::Const).then_some(t.off)
    }
}

impl Insn {
    pub fn ops(&self) -> &[Op] {
        &self.ops
    }
}

struct SpaceInfo {
    kind: Kind,
    be: bool,
}

struct Capture<'a> {
    spaces: &'a [SpaceInfo],
    ops: Vec<Op>,
}

fn vn_of(spaces: &[SpaceInfo], vd: &VarnodeData) -> Vn {
    let (kind, space, be) = match &vd.space {
        Some(spc) => {
            let idx = spc.get_index();
            match spaces.get(idx as usize) {
                Some(info) => (info.kind, idx as u8, info.be),
                None => (Kind::Other, idx as u8, false),
            }
        }
        None => (Kind::Const, 0, false),
    };
    Vn {
        kind,
        space,
        off: vd.offset,
        size: vd.size,
        be,
    }
}

impl PcodeEmit for Capture<'_> {
    fn dump(
        &mut self,
        _addr: &Address,
        opc: OpCode,
        outvar: Option<&VarnodeData>,
        vars: &[VarnodeData],
    ) {
        self.ops.push(Op {
            opc,
            out: outvar.map(|v| vn_of(self.spaces, v)),
            ins: vars.iter().map(|v| vn_of(self.spaces, v)).collect(),
        });
    }
}

struct Formats(Vec<FloatFormat>);

impl FloatFormatProvider for Formats {
    fn get_float_format(&self, size: i32) -> Option<&FloatFormat> {
        self.0.iter().find(|f| f.get_size() == size)
    }
}

// --- calling conventions and models ----------------------------------------------

/// Where a function's arguments and results live.
pub struct CallConv {
    pub sp: Vn,
    /// Integer argument registers in order; empty when arguments are on the stack.
    pub args: Vec<Vn>,
    /// Integer result registers in order (the second is the high word / pair half).
    pub rets: Vec<Vn>,
    /// The link register a call writes, if the ISA has one.
    pub link: Option<Vn>,
    /// A register to set to [`TLS_BASE`] (the x86 `FS_OFFSET`).
    pub tls: Option<Vn>,
    /// A call pushes its return address (x86).
    pub pushes_return: bool,
    pub ptr: u8,
    pub big_endian: bool,
    /// The instruction width when every instruction has it (AArch64: 4), else `0`.
    pub insn_align: u32,
}

/// What a call to a known external does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Memcpy,
    Memset,
    Strlen,
    Strcpy,
    Strcat,
    Malloc,
    Calloc,
    /// `swift_allocObject(metadata, size, align)`.
    SwiftAlloc,
    /// Returns its first argument unchanged (retain/release/free).
    ReturnArg0,
    SwiftUpper,
    SwiftLower,
    /// The run cannot continue (`__stack_chk_fail`, `abort`).
    Fatal,
    /// An import with no model: its results are unknown.
    External,
}

/// The model a symbol name selects, `None` for a name with none (followed if it is
/// in the image, external otherwise).
pub fn model_for(name: &str) -> Option<Model> {
    let base = name.split('@').next().unwrap_or(name);
    let base = base.trim_start_matches('_');
    let base = base.strip_suffix("_chk").unwrap_or(base);
    let base = base.trim_end_matches('_');
    Some(match base {
        "memcpy" | "memmove" | "mempcpy" | "bcopy_swapped" => Model::Memcpy,
        "memset" => Model::Memset,
        "strlen" => Model::Strlen,
        "strcpy" | "stpcpy" => Model::Strcpy,
        "strcat" => Model::Strcat,
        "malloc" | "Znwm" | "Znam" | "Znwj" | "Znaj" | "operator.new" | "operator new"
        | "swift_slowAlloc" => Model::Malloc,
        "calloc" => Model::Calloc,
        "swift_allocObject" => Model::SwiftAlloc,
        "free"
        | "swift_retain"
        | "swift_release"
        | "swift_bridgeObjectRetain"
        | "swift_bridgeObjectRelease"
        | "swift_unknownObjectRetain"
        | "swift_unknownObjectRelease"
        | "objc_retain"
        | "objc_release"
        | "objc_autorelease"
        | "objc_retainAutoreleasedReturnValue"
        | "swift_slowDealloc"
        | "ZdlPv"
        | "ZdaPv" => Model::ReturnArg0,
        "Swift.String.uppercased()" | "$sSS9uppercasedSSyF" => Model::SwiftUpper,
        "Swift.String.lowercased()" | "$sSS9lowercasedSSyF" => Model::SwiftLower,
        "stack_chk_fail" | "abort" | "exit" | "Exit" | "swift_once" | "fatalError"
        | "assert_rtn" | "assert_fail" | "cxa_throw" => Model::Fatal,
        _ => return None,
    })
}

// --- the machine --------------------------------------------------------------------

/// Why a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The root frame returned.
    Returned,
    /// The step budget ran out.
    Budget,
    /// A conditional branch on an unknown value; `true` when the first argument
    /// decided it.
    UnknownBranch(bool),
    /// An indirect jump or call to an unknown target; `true` as above.
    UnknownTarget(bool),
    /// An instruction did not decode.
    Decode,
    /// A call to a model that ends the program.
    Fatal,
    /// A computed jump of a selector run landed in the middle of a block: the
    /// selector indexed past its jump table.
    BadTarget,
}

impl Stop {
    pub fn tainted(self) -> bool {
        matches!(self, Stop::UnknownBranch(true) | Stop::UnknownTarget(true))
    }
}

/// How a run starts.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    /// A concrete first argument; `None` leaves it unknown and tainted.
    pub arg0: Option<u64>,
    pub max_steps: u64,
    pub max_depth: usize,
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    ret: u64,
    entry: u64,
}

/// The state a run leaves behind.
pub struct Outcome {
    pub stop: Stop,
    pub steps: u64,
    /// The result registers at the end ([`CallConv::rets`]).
    pub rets: Vec<Val>,
    state: State,
}

#[derive(Default)]
struct State {
    regs: FxHashMap<(u8, u64), u16>,
    uniq: FxHashMap<u64, u16>,
    ram: FxHashMap<u64, RamByte>,
    syms: FxHashMap<(u8, u64), (u64, u32)>,
    frames: Vec<Frame>,
    heap_next: u64,
    site: u64,
    pc: u64,
}

enum Flow {
    Next,
    Rel(i64),
    Goto(u64),
    Done,
    Stop(Stop),
}

/// The emulator: the translator, the image and the caches shared by every run.
pub struct Machine<'a> {
    translate: &'a dyn Translate,
    code_space: Rc<AddrSpace>,
    data_space: u8,
    spaces: Vec<SpaceInfo>,
    behaviors: Vec<Option<Rc<dyn OpBehavior>>>,
    pub image: Image,
    insns: FxHashMap<u64, Option<Rc<Insn>>>,
    pub conv: CallConv,
    /// Call targets answered by a model instead of being followed.
    pub models: BTreeMap<u64, Model>,
    /// Entries whose writes are recorded as decoded output.
    pub decoders: FxHashSet<u64>,
    /// Can `addr` start code the machine should follow?
    pub followable: Box<dyn Fn(u64) -> bool + 'a>,
}

fn space_info(mgr: &AddrSpaceManager, data_index: i32) -> Vec<SpaceInfo> {
    (0..mgr.num_spaces())
        .map(|i| match mgr.get_space(i) {
            Some(spc) => {
                let kind = match spc.get_type() {
                    spacetype::IPTR_CONSTANT => Kind::Const,
                    spacetype::IPTR_INTERNAL => Kind::Unique,
                    _ if i == data_index => Kind::Ram,
                    _ if spc.get_name() == "register" => Kind::Reg,
                    _ => Kind::Other,
                };
                SpaceInfo {
                    kind,
                    be: spc.is_big_endian(),
                }
            }
            None => SpaceInfo {
                kind: Kind::Other,
                be: false,
            },
        })
        .collect()
}

impl<'a> Machine<'a> {
    /// A machine over `translate`'s program. `conv_regs` names the convention's
    /// registers ([`Machine::register`] resolves names).
    pub fn new(
        translate: &'a dyn Translate,
        mgr: &AddrSpaceManager,
        image: Image,
        conv: CallConv,
    ) -> Result<Machine<'a>, String> {
        let code_space = mgr
            .get_default_code_space()
            .cloned()
            .ok_or("the program has no code space")?;
        let data = mgr
            .get_default_data_space()
            .cloned()
            .unwrap_or_else(|| Rc::clone(&code_space));
        let spaces = space_info(mgr, data.get_index());
        let provider: Rc<dyn FloatFormatProvider> =
            Rc::new(Formats(translate.float_formats().to_vec()));
        let mut behaviors = Vec::new();
        register_instructions(&mut behaviors, &provider);
        Ok(Machine {
            translate,
            code_space,
            data_space: data.get_index() as u8,
            spaces,
            behaviors,
            image,
            insns: FxHashMap::default(),
            conv,
            models: BTreeMap::new(),
            decoders: FxHashSet::default(),
            followable: Box::new(|_| true),
        })
    }

    /// The varnode of register `name`, `None` if the language has no such register.
    pub fn register(translate: &dyn Translate, mgr: &AddrSpaceManager, name: &str) -> Option<Vn> {
        let data = mgr.get_default_data_space()?.get_index();
        let spaces = space_info(mgr, data);
        let vd = translate.get_register_data(name).ok()?;
        Some(vn_of(&spaces, &vd))
    }

    /// The p-code of the instruction at `addr`, cached.
    pub fn lift(&mut self, addr: u64) -> Option<Rc<Insn>> {
        if let Some(hit) = self.insns.get(&addr) {
            return hit.clone();
        }
        if self.insns.len() >= INSN_CACHE_MAX {
            self.insns.clear();
        }
        let insn = self.lift_uncached(addr).map(Rc::new);
        self.insns.insert(addr, insn.clone());
        insn
    }

    /// [`Machine::lift`] without filling the cache, for a one-pass static scan.
    pub fn peek(&self, addr: u64) -> Option<Rc<Insn>> {
        match self.insns.get(&addr) {
            Some(hit) => hit.clone(),
            None => self.lift_uncached(addr).map(Rc::new),
        }
    }

    fn lift_uncached(&self, addr: u64) -> Option<Insn> {
        self.image.byte(addr)?;
        let mut cap = Capture {
            spaces: &self.spaces,
            ops: Vec::new(),
        };
        let at = Address::new(Rc::clone(&self.code_space), addr);
        let len = self.translate.one_instruction(&mut cap, &at).ok()?;
        (len > 0).then(|| Insn {
            len: len as u32,
            ops: cap.ops,
        })
    }

    /// Run the function at `entry` until it returns or a bound stops it.
    pub fn run(&mut self, entry: u64, setup: &Setup) -> Outcome {
        let mut st = State {
            heap_next: HEAP_BASE,
            ..State::default()
        };
        let sp = self.conv.sp;
        let mut sp_val = STACK_TOP - 0x100;
        if self.conv.pushes_return {
            sp_val -= u64::from(self.conv.ptr);
            let ret = Val::known(RET_SENTINEL, self.conv.ptr as usize);
            self.store_ram(&mut st, sp_val, &ret, self.conv.big_endian);
        }
        self.write(&mut st, &sp, Val::known(sp_val, sp.size as usize));
        if let Some(link) = self.conv.link {
            self.write(&mut st, &link, Val::known(RET_SENTINEL, link.size as usize));
        }
        if let Some(tls) = self.conv.tls {
            self.write(&mut st, &tls, Val::known(TLS_BASE, tls.size as usize));
        }
        if let Some(a0) = self.conv.args.first().copied() {
            let v = match setup.arg0 {
                Some(v) => Val::known(v, a0.size as usize),
                None => Val::unknown(a0.size as usize, true, 0),
            };
            self.write(&mut st, &a0, v);
        }
        st.frames.push(Frame { ret: 0, entry });
        let mut steps = 0u64;
        let mut pc = entry;
        let stop = 'run: loop {
            if steps >= setup.max_steps {
                break Stop::Budget;
            }
            steps += 1;
            let Some(insn) = self.lift(pc) else {
                break Stop::Decode;
            };
            st.uniq.clear();
            st.pc = pc;
            if st.frames.len() == 1 {
                st.site = pc;
            }
            let fall = pc.wrapping_add(u64::from(insn.len));
            let mut i = 0usize;
            while i < insn.ops.len() {
                match self.exec(&mut st, &insn.ops[i], fall, setup) {
                    Flow::Next => i += 1,
                    Flow::Rel(d) => {
                        let j = i as i64 + d;
                        if j < 0 || j as usize > insn.ops.len() {
                            break 'run Stop::Decode;
                        }
                        i = j as usize;
                    }
                    Flow::Goto(t) => {
                        pc = t;
                        continue 'run;
                    }
                    Flow::Done => break 'run Stop::Returned,
                    Flow::Stop(s) => break 'run s,
                }
            }
            pc = fall;
        };
        let rets = self
            .conv
            .rets
            .clone()
            .iter()
            .map(|r| self.read(&mut st, r))
            .collect();
        Outcome {
            stop,
            steps,
            rets,
            state: st,
        }
    }

    // --- reading and writing ---

    fn read_cells(map: &FxHashMap<(u8, u64), u16>, vn: &Vn) -> Val {
        let size = (vn.size as usize).min(MAX_VAL);
        let mut v = Val::unknown(size, false, 0);
        for i in 0..size {
            let at = if vn.be {
                vn.off + (vn.size as u64 - 1 - i as u64)
            } else {
                vn.off + i as u64
            };
            let c = map.get(&(vn.space, at)).copied().unwrap_or(0);
            v.set_byte(i, cell_byte(c));
            v.taint |= c & TAINT != 0;
        }
        v
    }

    fn read(&self, st: &mut State, vn: &Vn) -> Val {
        let mut v = match vn.kind {
            Kind::Const => return Val::known(vn.off, vn.size as usize),
            Kind::Ram => self.load_ram(st, vn.off, vn.size as usize, vn.be),
            Kind::Unique => {
                let size = (vn.size as usize).min(MAX_VAL);
                let mut v = Val::unknown(size, false, 0);
                for i in 0..size {
                    let at = if vn.be {
                        vn.off + (vn.size as u64 - 1 - i as u64)
                    } else {
                        vn.off + i as u64
                    };
                    let c = st.uniq.get(&at).copied().unwrap_or(0);
                    v.set_byte(i, cell_byte(c));
                    v.taint |= c & TAINT != 0;
                }
                v
            }
            Kind::Reg | Kind::Other => Self::read_cells(&st.regs, vn),
        };
        if v.known == 0 && vn.kind != Kind::Ram {
            v.sym = match st.syms.get(&(vn.space, vn.off)) {
                Some(&(sym, size)) if size == vn.size => sym,
                _ if vn.kind == Kind::Reg && !v.taint => {
                    0x1000_0000_0000_0000 | (vn.off << 8) | u64::from(vn.size)
                }
                _ => 0,
            };
        }
        v
    }

    fn write(&self, st: &mut State, vn: &Vn, v: Val) {
        let v = v.resized(vn.size as usize);
        match vn.kind {
            Kind::Const => {}
            Kind::Ram => self.store_ram(st, vn.off, &v, vn.be),
            Kind::Unique | Kind::Reg | Kind::Other => {
                for i in 0..(vn.size as usize).min(MAX_VAL) {
                    let at = if vn.be {
                        vn.off + (vn.size as u64 - 1 - i as u64)
                    } else {
                        vn.off + i as u64
                    };
                    let c = cell(v.byte(i), v.taint);
                    if vn.kind == Kind::Unique {
                        st.uniq.insert(at, c);
                    } else {
                        st.regs.insert((vn.space, at), c);
                    }
                }
                Self::note_sym(st, vn.space, vn.off, vn.size, &v);
            }
        }
    }

    fn note_sym(st: &mut State, space: u8, off: u64, size: u32, v: &Val) {
        if !st.syms.is_empty() {
            // Overlap modulo 2^64: a write wraps past the top of memory as the
            // bytes it stores do, so a symbol at u64::MAX - 1 overlaps a write at 0.
            st.syms.retain(|&(s, o), &mut (_, sz)| {
                s != space
                    || (o.wrapping_sub(off) >= u64::from(size)
                        && off.wrapping_sub(o) >= u64::from(sz))
            });
        }
        if v.known == 0 && v.sym != 0 {
            st.syms.insert((space, off), (v.sym, size));
        }
    }

    fn ram_byte(&self, st: &State, addr: u64) -> Option<u8> {
        match st.ram.get(&addr) {
            Some(b) => b.value(),
            None => self.image.byte(addr),
        }
    }

    fn load_ram(&self, st: &State, addr: u64, size: usize, be: bool) -> Val {
        let size = size.min(MAX_VAL);
        let mut v = Val::unknown(size, false, 0);
        let mut untouched = true;
        for i in 0..size {
            let at = if be {
                addr.wrapping_add((size - 1 - i) as u64)
            } else {
                addr.wrapping_add(i as u64)
            };
            match st.ram.get(&at) {
                Some(b) => {
                    untouched = false;
                    v.set_byte(i, b.value());
                    v.taint |= b.cell & TAINT != 0;
                }
                None => v.set_byte(i, self.image.byte(at)),
            }
        }
        if v.known == 0 {
            let ram = self.data_space;
            v.sym = match st.syms.get(&(ram, addr)) {
                Some(&(sym, sz)) if sz as usize == size => sym,
                _ if untouched => 0x2000_0000_0000_0000 ^ addr.rotate_left(8) ^ size as u64,
                _ => 0,
            };
        }
        v
    }

    fn store_ram(&self, st: &mut State, addr: u64, v: &Val, be: bool) {
        let size = v.size as usize;
        let decoder = st
            .frames
            .iter()
            .rev()
            .find(|f| self.decoders.contains(&f.entry))
            .map_or(0, |f| f.entry);
        for i in 0..size {
            let at = if be {
                addr.wrapping_add((size - 1 - i) as u64)
            } else {
                addr.wrapping_add(i as u64)
            };
            st.ram.insert(
                at,
                RamByte {
                    cell: cell(v.byte(i), v.taint),
                    decoder,
                    site: st.site,
                },
            );
        }
        Self::note_sym(st, self.data_space, addr, size as u32, v);
    }

    fn space_of_const(&self, vn: &Vn) -> Option<(u8, bool, Kind)> {
        let info = self.spaces.get(vn.off as usize)?;
        Some((vn.off as u8, info.be, info.kind))
    }

    // --- one op ---

    fn exec(&self, st: &mut State, op: &Op, fall: u64, setup: &Setup) -> Flow {
        use OpCode::*;
        match op.opc {
            CPUI_COPY => {
                let v = self.read(st, &op.ins[0]);
                if let Some(out) = &op.out {
                    self.write(st, out, v);
                }
            }
            CPUI_LOAD => {
                let Some(out) = op.out else { return Flow::Next };
                let addr = self.read(st, &op.ins[1]);
                let v = match (addr.get(), self.space_of_const(&op.ins[0])) {
                    (Some(a), Some((spc, be, Kind::Ram))) if spc == self.data_space => {
                        self.load_ram(st, a, out.size as usize, be)
                    }
                    (Some(a), Some((spc, be, kind))) if kind != Kind::Ram => {
                        let vn = Vn {
                            kind,
                            space: spc,
                            off: a,
                            size: out.size,
                            be,
                        };
                        self.read(st, &vn)
                    }
                    _ => Val::unknown(out.size as usize, addr.taint, 0),
                };
                self.write(st, &out, v);
            }
            CPUI_STORE => {
                let addr = self.read(st, &op.ins[1]);
                let v = self.read(st, &op.ins[2]);
                match (addr.get(), self.space_of_const(&op.ins[0])) {
                    (Some(a), Some((_, be, Kind::Ram))) => self.store_ram(st, a, &v, be),
                    (Some(a), Some((spc, be, kind))) => {
                        let vn = Vn {
                            kind,
                            space: spc,
                            off: a,
                            size: op.ins[2].size,
                            be,
                        };
                        self.write(st, &vn, v);
                    }
                    _ => {}
                }
            }
            CPUI_BRANCH => return self.branch_to(&op.ins[0]),
            CPUI_CBRANCH => {
                let c = self.read(st, &op.ins[1]);
                match c.get() {
                    Some(0) => {}
                    Some(_) => return self.branch_to(&op.ins[0]),
                    None => return Flow::Stop(Stop::UnknownBranch(c.taint)),
                }
            }
            CPUI_BRANCHIND => {
                let t = self.read(st, &op.ins[0]);
                let Some(t) = t.get() else {
                    return Flow::Stop(Stop::UnknownTarget(t.taint));
                };
                if setup.arg0.is_some() && !self.is_return_target(st, t) && self.mid_block(t) {
                    return Flow::Stop(Stop::BadTarget);
                }
                return self.ret_or_goto(st, t, false);
            }
            CPUI_RETURN => {
                let t = self.read(st, &op.ins[0]).get().unwrap_or(0);
                return self.ret_or_goto(st, t, true);
            }
            CPUI_CALL => {
                let t = op.ins[0].off;
                return self.call(st, t, fall, setup);
            }
            CPUI_CALLIND => {
                let t = self.read(st, &op.ins[0]);
                let Some(t) = t.get() else {
                    return Flow::Stop(Stop::UnknownTarget(t.taint));
                };
                return self.call(st, t, fall, setup);
            }
            CPUI_CALLOTHER => {
                if let Some(out) = op.out {
                    let taint = op.ins[1..].iter().any(|i| self.read(st, i).taint);
                    self.write(st, &out, Val::unknown(out.size as usize, taint, 0));
                }
            }
            _ => {
                if let Some(out) = op.out {
                    let v = self.arith(st, op, &out);
                    self.write(st, &out, v);
                }
            }
        }
        Flow::Next
    }

    fn branch_to(&self, target: &Vn) -> Flow {
        if target.kind == Kind::Const {
            Flow::Rel(target.off as i64)
        } else {
            Flow::Goto(target.off)
        }
    }

    fn is_return_target(&self, st: &State, target: u64) -> bool {
        target == RET_SENTINEL
            || (st.frames.len() > 1 && st.frames.last().is_some_and(|f| f.ret == target))
    }

    /// Is the instruction just before `target` straight-line code (no branch, call
    /// or return)? A switch case starts after the jump that dispatches, after the
    /// end of another case or after a call it shares a continuation with, so a
    /// computed jump to such an address entered a case mid-sequence. A return is
    /// the exception: a case whose result the dispatch already loaded jumps straight
    /// to the `ret` another case ends in (a Swift enum's first case, its string set
    /// before the switch). Answered only on an ISA of fixed instruction width.
    pub fn mid_block(&self, target: u64) -> bool {
        let w = self.conv.insn_align;
        if w == 0 || target < u64::from(w) {
            return false;
        }
        let Some(prev) = self.peek(target - u64::from(w)) else {
            return false;
        };
        let returns = self
            .peek(target)
            .is_some_and(|t| t.ops.iter().any(|op| op.opc == OpCode::CPUI_RETURN));
        prev.len == w && straight_line(&prev) && !returns
    }

    fn ret_or_goto(&self, st: &mut State, target: u64, is_return: bool) -> Flow {
        let top = st.frames.last().copied();
        let returning = is_return
            || target == RET_SENTINEL
            || (st.frames.len() > 1 && top.is_some_and(|f| f.ret == target));
        if !returning {
            return Flow::Goto(target);
        }
        if st.frames.len() <= 1 {
            return Flow::Done;
        }
        let f = st.frames.pop().expect("a frame");
        Flow::Goto(f.ret)
    }

    fn call(&self, st: &mut State, target: u64, fall: u64, setup: &Setup) -> Flow {
        let model = self.models.get(&target).copied();
        let follow =
            model.is_none() && st.frames.len() <= setup.max_depth && (self.followable)(target);
        if follow {
            st.frames.push(Frame {
                ret: fall,
                entry: target,
            });
            return Flow::Goto(target);
        }
        match self.apply_model(st, model.unwrap_or(Model::External)) {
            Ok(()) => {}
            Err(stop) => return Flow::Stop(stop),
        }
        if self.conv.pushes_return {
            let sp = self.conv.sp;
            let spv = self.read(st, &sp);
            if let Some(s) = spv.get() {
                let top = self.load_ram(st, s, self.conv.ptr as usize, self.conv.big_endian);
                if top.get() == Some(fall) {
                    let n = s.wrapping_add(u64::from(self.conv.ptr));
                    self.write(st, &sp, Val::known(n, sp.size as usize));
                }
            }
        }
        Flow::Goto(fall)
    }

    fn arg(&self, st: &mut State, i: usize) -> Val {
        if let Some(r) = self.conv.args.get(i) {
            return self.read(st, r);
        }
        let ptr = u64::from(self.conv.ptr);
        let sp = self.read(st, &self.conv.sp);
        match sp.get() {
            Some(s) => self.load_ram(
                st,
                s.wrapping_add(ptr * (i as u64 + 1)),
                ptr as usize,
                self.conv.big_endian,
            ),
            None => Val::unknown(ptr as usize, sp.taint, 0),
        }
    }

    fn set_ret(&self, st: &mut State, i: usize, v: Val) {
        if let Some(r) = self.conv.rets.get(i).copied() {
            self.write(st, &r, v);
        }
    }

    fn unknown_rets(&self, st: &mut State, taint: bool) {
        for r in self.conv.rets.clone() {
            self.write(st, &r, Val::unknown(r.size as usize, taint, 0));
        }
    }

    fn alloc(&self, st: &mut State, size: u64) -> u64 {
        let p = st.heap_next;
        st.heap_next = (p + size.clamp(16, MAX_BLOCK) + 15) & !15;
        p
    }

    fn put_bytes(&self, st: &mut State, at: u64, bytes: &[Option<u8>]) {
        for (i, b) in bytes.iter().enumerate() {
            let mut v = Val::unknown(1, false, 0);
            v.set_byte(0, *b);
            self.store_ram(st, at.wrapping_add(i as u64), &v, false);
        }
    }

    fn get_bytes(&self, st: &State, at: u64, n: u64) -> Vec<Option<u8>> {
        (0..n)
            .map(|i| self.ram_byte(st, at.wrapping_add(i)))
            .collect()
    }

    /// The NUL-terminated string at `at`, `None` if a byte before the NUL is unknown.
    pub fn c_string(&self, out: &Outcome, at: u64, max: usize) -> Option<Vec<u8>> {
        c_string_in(self, &out.state, at, max)
    }

    /// `n` bytes at `at` as the run left them.
    pub fn bytes(&self, out: &Outcome, at: u64, n: u64) -> Vec<Option<u8>> {
        self.get_bytes(&out.state, at, n)
    }

    /// Is the byte at `addr` still what the image holds?
    pub fn untouched(&self, out: &Outcome, addr: u64) -> bool {
        out.state
            .ram
            .get(&addr)
            .is_none_or(|b| b.value().is_some() && b.value() == self.image.byte(addr))
    }

    /// Every byte the run wrote, address-ordered.
    pub fn written(&self, out: &Outcome) -> Vec<(u64, RamByte)> {
        let mut v: Vec<(u64, RamByte)> = out.state.ram.iter().map(|(a, b)| (*a, *b)).collect();
        v.sort_unstable_by_key(|(a, _)| *a);
        v
    }

    /// The Swift `String` in the two words `(count, object)`, as the run left memory.
    pub fn swift_string(&self, out: &Outcome, count: u64, object: u64) -> Option<SwiftStr> {
        swift_string_in(self, &out.state, count, object)
    }

    fn apply_model(&self, st: &mut State, model: Model) -> Result<(), Stop> {
        match model {
            Model::Fatal => return Err(Stop::Fatal),
            Model::External => self.unknown_rets(st, false),
            Model::ReturnArg0 => {
                let a = self.arg(st, 0);
                self.set_ret(st, 0, a);
            }
            Model::Memcpy | Model::Memset => {
                let dst = self.arg(st, 0);
                let src = self.arg(st, 1);
                let n = self.arg(st, 2);
                match (dst.get(), n.get()) {
                    (Some(d), Some(n)) if n <= MAX_BLOCK => {
                        let bytes = if model == Model::Memcpy {
                            match src.get() {
                                Some(s) => self.get_bytes(st, s, n),
                                None => vec![None; n as usize],
                            }
                        } else {
                            vec![src.byte(0); n as usize]
                        };
                        self.put_bytes(st, d, &bytes);
                    }
                    _ => {}
                }
                self.set_ret(st, 0, dst);
            }
            Model::Strlen => {
                let s = self.arg(st, 0);
                let r = s
                    .get()
                    .and_then(|s| c_string_in(self, st, s, MAX_BLOCK as usize))
                    .map(|b| Val::known(b.len() as u64, self.conv.ptr as usize))
                    .unwrap_or_else(|| Val::unknown(self.conv.ptr as usize, s.taint, 0));
                self.set_ret(st, 0, r);
            }
            Model::Strcpy | Model::Strcat => {
                let dst = self.arg(st, 0);
                let src = self.arg(st, 1);
                if let (Some(d), Some(s)) = (dst.get(), src.get()) {
                    let at = if model == Model::Strcat {
                        c_string_in(self, st, d, MAX_BLOCK as usize).map(|b| append_at(d, b.len()))
                    } else {
                        Some(d)
                    };
                    if let (Some(at), Some(mut b)) =
                        (at, c_string_in(self, st, s, MAX_BLOCK as usize))
                    {
                        b.push(0);
                        let b: Vec<Option<u8>> = b.into_iter().map(Some).collect();
                        self.put_bytes(st, at, &b);
                    }
                }
                self.set_ret(st, 0, dst);
            }
            Model::Malloc | Model::Calloc | Model::SwiftAlloc => {
                let n = match model {
                    Model::Calloc => {
                        let a = self.arg(st, 0).get();
                        let b = self.arg(st, 1).get();
                        a.zip(b).map(|(a, b)| a.saturating_mul(b))
                    }
                    Model::SwiftAlloc => self.arg(st, 1).get(),
                    _ => self.arg(st, 0).get(),
                }
                .unwrap_or(4096)
                .min(MAX_BLOCK);
                let p = self.alloc(st, n);
                if model == Model::Calloc {
                    self.put_bytes(st, p, &vec![Some(0); n as usize]);
                }
                self.set_ret(st, 0, Val::known(p, self.conv.ptr as usize));
            }
            Model::SwiftUpper | Model::SwiftLower => {
                let c = self.arg(st, 0);
                let o = self.arg(st, 1);
                let s = c
                    .get()
                    .zip(o.get())
                    .and_then(|(c, o)| swift_string_in(self, st, c, o));
                match s {
                    Some(s) => {
                        let bytes: Vec<u8> = if model == Model::SwiftUpper {
                            s.bytes.to_ascii_uppercase()
                        } else {
                            s.bytes.to_ascii_lowercase()
                        };
                        let (cw, ow) = self.make_swift_string(st, &bytes);
                        self.set_ret(st, 0, Val::known(cw, 8));
                        self.set_ret(st, 1, Val::known(ow, 8));
                    }
                    None => self.unknown_rets(st, c.taint || o.taint),
                }
            }
        }
        Ok(())
    }

    /// The two words of a Swift `String` holding `bytes`: a small string up to 15
    /// bytes, otherwise an immortal one over a fresh heap buffer.
    fn make_swift_string(&self, st: &mut State, bytes: &[u8]) -> (u64, u64) {
        let ascii = bytes.is_ascii();
        if bytes.len() <= 15 {
            let mut raw = [0u8; 16];
            raw[..bytes.len()].copy_from_slice(bytes);
            let cw = u64::from_le_bytes(raw[..8].try_into().expect("8 bytes"));
            let mut ow = u64::from_le_bytes(raw[8..].try_into().expect("8 bytes"));
            let disc = if ascii { 0xe0u64 } else { 0xa0 } | bytes.len() as u64;
            ow = (ow & 0x00ff_ffff_ffff_ffff) | (disc << 56);
            return (cw, ow);
        }
        let p = self.alloc(st, 32 + bytes.len() as u64 + 1);
        let mut payload: Vec<Option<u8>> = bytes.iter().copied().map(Some).collect();
        payload.push(Some(0));
        self.put_bytes(st, p + 32, &payload);
        let flags = if ascii { 0xd000u64 } else { 0x1000 };
        (
            (flags << 48) | bytes.len() as u64,
            0x8000_0000_0000_0000 | p,
        )
    }

    // --- arithmetic ---

    fn arith(&self, st: &mut State, op: &Op, out: &Vn) -> Val {
        use OpCode::*;
        let ins: Vec<Val> = op.ins.iter().map(|i| self.read(st, i)).collect();
        let osize = out.size as usize;
        let taint = ins.iter().any(|v| v.taint);
        // Bytewise forms first: they keep the bytes they can at any width.
        match op.opc {
            CPUI_PIECE if ins.len() == 2 => {
                let (hi, lo) = (ins[0], ins[1]);
                let mut v = Val::unknown(osize, taint, 0);
                for i in 0..(lo.size as usize).min(MAX_VAL) {
                    v.set_byte(i, lo.byte(i));
                }
                for i in 0..hi.size as usize {
                    let j = lo.size as usize + i;
                    if j < MAX_VAL {
                        v.set_byte(j, hi.byte(i));
                    }
                }
                return v;
            }
            CPUI_SUBPIECE if ins.len() == 2 => {
                let shift = op.ins[1].off as usize;
                let mut v = Val::unknown(osize, ins[0].taint, 0);
                for i in 0..osize.min(MAX_VAL) {
                    v.set_byte(i, ins[0].byte(i + shift));
                }
                return v;
            }
            CPUI_INT_ZEXT => {
                let mut v = Val::unknown(osize, taint, 0);
                for i in 0..osize.min(MAX_VAL) {
                    v.set_byte(
                        i,
                        if i < ins[0].size as usize {
                            ins[0].byte(i)
                        } else {
                            Some(0)
                        },
                    );
                }
                if v.known != mask(osize.min(MAX_VAL)) {
                    v.taint = taint;
                }
                return v;
            }
            CPUI_INT_XOR | CPUI_INT_AND | CPUI_INT_OR if ins.len() == 2 => {
                let (a, b) = (ins[0], ins[1]);
                if op.opc == CPUI_INT_XOR && same(&op.ins[0], &op.ins[1]) {
                    return Val::known(0, osize).resized(osize);
                }
                if op.opc == CPUI_INT_XOR
                    && a.known == 0
                    && b.known == 0
                    && a.sym != 0
                    && a.sym == b.sym
                {
                    return Val::known(0, osize).resized(osize);
                }
                let mut v = Val::unknown(osize, false, 0);
                for i in 0..osize.min(MAX_VAL) {
                    let r = match (op.opc, a.byte(i), b.byte(i)) {
                        (_, Some(x), Some(y)) => Some(match op.opc {
                            CPUI_INT_XOR => x ^ y,
                            CPUI_INT_AND => x & y,
                            _ => x | y,
                        }),
                        (CPUI_INT_AND, Some(0), _) | (CPUI_INT_AND, _, Some(0)) => Some(0),
                        (CPUI_INT_OR, Some(0xff), _) | (CPUI_INT_OR, _, Some(0xff)) => Some(0xff),
                        _ => None,
                    };
                    v.set_byte(i, r);
                }
                if !v.is_known() {
                    v.taint = taint;
                }
                return v;
            }
            CPUI_INT_NEGATE => {
                let mut v = Val::unknown(osize, taint, 0);
                for i in 0..osize.min(MAX_VAL) {
                    v.set_byte(i, ins[0].byte(i).map(|x| !x));
                }
                return v;
            }
            _ => {}
        }
        // Two unknown reads of the same place.
        if ins.len() == 2
            && ins[0].known == 0
            && ins[1].known == 0
            && ins[0].sym != 0
            && ins[0].sym == ins[1].sym
        {
            let r = match op.opc {
                CPUI_INT_EQUAL | CPUI_INT_LESSEQUAL | CPUI_INT_SLESSEQUAL | CPUI_FLOAT_EQUAL => {
                    Some(1)
                }
                CPUI_INT_NOTEQUAL | CPUI_INT_LESS | CPUI_INT_SLESS | CPUI_INT_SUB
                | CPUI_INT_SBORROW | CPUI_INT_XOR => Some(0),
                _ => None,
            };
            if let Some(r) = r {
                return Val::known(r, osize);
            }
        }
        if osize > 8 || ins.iter().any(|v| v.size > 8 || !v.is_known()) {
            return Val::unknown(osize, taint, 0);
        }
        let Some(behave) = self.behaviors.get(op.opc as usize).and_then(|b| b.as_ref()) else {
            return Val::unknown(osize, taint, 0);
        };
        let insize = op.ins.first().map_or(0, |v| v.size as i32);
        let r = match ins.len() {
            1 => behave.evaluate_unary(osize as i32, insize, ins[0].get().unwrap_or(0)),
            2 => behave.evaluate_binary(
                osize as i32,
                insize,
                ins[0].get().unwrap_or(0),
                ins[1].get().unwrap_or(0),
            ),
            _ => return Val::unknown(osize, taint, 0),
        };
        match r {
            Ok(v) => Val::known(v, osize),
            Err(_) => Val::unknown(osize, taint, 0),
        }
    }
}

/// Where `strcat` appends to the `len`-byte string at `d`: past its end, wrapping
/// past the top of memory as the string's bytes do.
fn append_at(d: u64, len: usize) -> u64 {
    d.wrapping_add(len as u64)
}

/// Does `insn` neither branch, call nor return (an intra-instruction p-code
/// branch does not count)?
pub fn straight_line(insn: &Insn) -> bool {
    !insn.ops.iter().any(|op| match op.opc {
        OpCode::CPUI_BRANCH | OpCode::CPUI_CBRANCH => {
            op.ins.first().is_some_and(|t| t.kind != Kind::Const)
        }
        OpCode::CPUI_BRANCHIND | OpCode::CPUI_RETURN | OpCode::CPUI_CALL | OpCode::CPUI_CALLIND => {
            true
        }
        _ => false,
    })
}

fn same(a: &Vn, b: &Vn) -> bool {
    a.kind == b.kind
        && a.space == b.space
        && a.off == b.off
        && a.size == b.size
        && a.kind != Kind::Const
}

fn c_string_in(m: &Machine, st: &State, at: u64, max: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for i in 0..max as u64 {
        match m.ram_byte(st, at.wrapping_add(i))? {
            0 => return Some(out),
            b => out.push(b),
        }
    }
    None
}

/// A Swift string's bytes and where its payload lives (`None` for a small string).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwiftStr {
    pub bytes: Vec<u8>,
    pub payload: Option<u64>,
}

/// Decode the Swift `String` `(count, object)`: a small string from the words
/// themselves, a tail-allocated one (immortal literal or native buffer) from the
/// 32-byte-biased payload its object word points at.
fn swift_string_in(m: &Machine, st: &State, count: u64, object: u64) -> Option<SwiftStr> {
    let disc = (object >> 56) as u8;
    if disc & 0xb0 == 0xa0 {
        let n = (disc & 0xf) as usize;
        let mut raw = [0u8; 15];
        raw[..8].copy_from_slice(&count.to_le_bytes());
        raw[8..].copy_from_slice(&object.to_le_bytes()[..7]);
        if raw[n..].iter().any(|&b| b != 0) {
            return None;
        }
        let bytes = raw[..n].to_vec();
        let ascii = (object >> 62) & 1 != 0;
        if ascii != bytes.is_ascii() || std::str::from_utf8(&bytes).is_err() {
            return None;
        }
        return Some(SwiftStr {
            bytes,
            payload: None,
        });
    }
    // Large: the count word's tail-allocated flag (bit 60), a count, and an object
    // word whose discriminator is immortal (8) or native (0).
    if count & (1 << 60) == 0 || !matches!(object >> 60, 0 | 8) {
        return None;
    }
    let n = count & 0xffff_ffff_ffff;
    if n == 0 || n > 0x10000 {
        return None;
    }
    let payload = (object & 0x0fff_ffff_ffff_ffff).wrapping_add(32);
    let mut bytes = Vec::with_capacity(n as usize);
    for i in 0..n {
        bytes.push(m.ram_byte(st, payload.wrapping_add(i))?);
    }
    let ascii = count >> 63 != 0;
    if ascii != bytes.is_ascii() || std::str::from_utf8(&bytes).is_err() {
        return None;
    }
    Some(SwiftStr {
        bytes,
        payload: Some(payload),
    })
}

/// The synthetic region `addr` falls in, for reporting where a string ended up.
pub fn region(addr: u64) -> Option<&'static str> {
    if (STACK_TOP - STACK_SIZE..=STACK_TOP).contains(&addr) {
        Some("stack")
    } else if (HEAP_BASE..HEAP_BASE + (1 << 40)).contains(&addr) {
        Some("heap")
    } else if (TLS_BASE..TLS_BASE + PAGE * 16).contains(&addr) {
        Some("tls")
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
