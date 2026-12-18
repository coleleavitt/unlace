use std::collections::{HashMap, HashSet};

use super::*;

const TEXT: u64 = 0x1000;
const ALLOC: u64 = 0x9000;
const SWITCH: u64 = 0x9010;
const CALLEE: u64 = 0x8000;

fn adr(rd: u32, from: u64, to: u64) -> u32 {
    let imm = to.wrapping_sub(from) as i64;
    let lo = (imm & 3) as u32;
    let hi = ((imm >> 2) & 0x7ffff) as u32;
    0x1000_0000 | (lo << 29) | (hi << 5) | rd
}

fn b(from: u64, to: u64) -> u32 {
    0x1400_0000 | ((to.wrapping_sub(from) as i64 >> 2) as u32 & 0x03ff_ffff)
}

fn bl(from: u64, to: u64) -> u32 {
    0x9400_0000 | ((to.wrapping_sub(from) as i64 >> 2) as u32 & 0x03ff_ffff)
}

fn cbz(rt: u32, from: u64, to: u64) -> u32 {
    0xb400_0000 | ((((to.wrapping_sub(from) as i64) >> 2) as u32 & 0x7ffff) << 5) | rt
}

/// `str xT, [xN, #off]`
fn str_x(rt: u32, rn: u32, off: u32) -> u32 {
    0xf900_0000 | ((off / 8) << 10) | (rn << 5) | rt
}

/// `ldr xT, [xN, #off]`
fn ldr_x(rt: u32, rn: u32, off: u32) -> u32 {
    0xf940_0000 | ((off / 8) << 10) | (rn << 5) | rt
}

/// `stp xA, xB, [xN]`
fn stp_x(a: u32, b: u32, rn: u32) -> u32 {
    0xa900_0000 | (b << 10) | (rn << 5) | a
}

fn mov(rd: u32, rm: u32) -> u32 {
    0xaa00_03e0 | (rm << 16) | rd
}

const RET: u32 = 0xd65f_03c0;
const MARK: u32 = ASYNC_FRAME_MARK;

/// Assemble `funcs` back to back from `TEXT`; each is built from its own
/// address.
fn image(funcs: &[&dyn Fn(u64) -> Vec<u32>]) -> (Vec<u8>, Vec<u64>) {
    let mut bytes = Vec::new();
    let mut starts = Vec::new();
    for f in funcs {
        let at = TEXT + bytes.len() as u64;
        starts.push(at);
        for w in f(at) {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
    }
    (bytes, starts)
}

fn chains_of(bytes: &[u8], starts: Vec<u64>, symbols: Vec<(u64, String)>) -> Vec<AsyncChainFact> {
    let mut stubs = vec![0u8; 0x20];
    stubs[..4].copy_from_slice(&RET.to_le_bytes());
    let callee = [MARK, RET];
    let callee: Vec<u8> = callee.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut starts = starts;
    starts.extend([CALLEE, ALLOC, SWITCH]);
    starts.sort_unstable();
    Image {
        arm64: true,
        code: vec![(TEXT, bytes), (CALLEE, &callee), (ALLOC, &stubs)],
        starts,
        runtime: HashMap::from([(ALLOC, Runtime::Alloc), (SWITCH, Runtime::Switch)]),
        symbols,
        context_sizes: HashMap::new(),
    }
    .chains()
}

/// The entry awaits `CALLEE` with a fresh context (`stp x22, x8, [x0]`), and
/// its first partial hops executors on one of two paths before the shared
/// branch to `swift_task_switch`, like `completeSession`'s third partial.
fn awaiting_entry() -> (Vec<u8>, Vec<u64>) {
    let entry = |at: u64| {
        vec![
            MARK,
            str_x(0, 22, 0x10),
            bl(at + 8, ALLOC),
            str_x(0, 22, 0x18),
            adr(8, at + 16, at + 0x40),
            stp_x(22, 8, 0),
            mov(22, 0),
            b(at + 28, CALLEE),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ]
    };
    let partial = |at: u64| {
        vec![
            MARK,
            ldr_x(19, 22, 0),
            ldr_x(0, 19, 0x18),
            ldr_x(22, 22, 0),
            cbz(20, at + 16, at + 28),
            adr(0, at + 20, at + 0x40),
            b(at + 24, at + 32),
            adr(0, at + 28, at + 0x50),
            b(at + 32, SWITCH),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ]
    };
    let leaf = |_: u64| vec![MARK, ldr_x(8, 22, 0x10), RET, 0];
    image(&[&entry, &partial, &leaf, &leaf])
}

#[test]
fn an_await_and_an_executor_hop_link_one_chain() {
    let (bytes, starts) = awaiting_entry();
    let chains = chains_of(&bytes, starts, Vec::new());
    assert_eq!(chains.len(), 1);
    let c = &chains[0];
    assert_eq!(c.root, TEXT);
    assert_eq!(c.context_reg, "x22");
    let parts: Vec<(u64, u32, bool)> = c
        .partials
        .iter()
        .map(|p| (p.addr, p.index, p.after_call))
        .collect();
    assert_eq!(
        parts,
        vec![
            (TEXT + 0x40, 1, true),
            (TEXT + 0x80, 2, false),
            (TEXT + 0x90, 3, false),
        ]
    );
    assert_eq!(
        c.sites,
        vec![
            AsyncSiteFact {
                func: TEXT,
                site: TEXT + 28,
                resume: TEXT + 0x40,
                awaits: AsyncAwait::Function(CALLEE),
            },
            AsyncSiteFact {
                func: TEXT + 0x40,
                site: TEXT + 0x40 + 32,
                resume: TEXT + 0x80,
                awaits: AsyncAwait::Executor,
            },
            AsyncSiteFact {
                func: TEXT + 0x40,
                site: TEXT + 0x40 + 32,
                resume: TEXT + 0x90,
                awaits: AsyncAwait::Executor,
            },
        ]
    );
}

#[test]
fn the_frame_is_the_register_or_its_first_word() {
    let (bytes, starts) = awaiting_entry();
    let c = &chains_of(&bytes, starts, Vec::new())[0];
    // 0x10 and 0x18 from the entry's x22, 0x18 again from the first
    // partial's [x22] (x19), 0x10 from the two leaves' x22.
    assert_eq!(c.slots, vec![(0x10, 8), (0x18, 8)]);
}

#[test]
fn kept_symbols_name_and_number_the_partials() {
    let (bytes, starts) = awaiting_entry();
    let symbols = vec![
        (TEXT, "_$s1m1fyyYaF".to_string()),
        (TEXT + 0x40, "_$s1m1fyyYaFTQ0_".to_string()),
        (TEXT + 0x80, "_$s1m1fyyYaFTY2_".to_string()),
        (TEXT + 0x90, "_$s1m1fyyYaFTY1_".to_string()),
    ];
    let c = &chains_of(&bytes, starts, symbols)[0];
    let parts: Vec<(u64, u32, bool)> = c
        .partials
        .iter()
        .map(|p| (p.addr, p.index, p.after_call))
        .collect();
    assert_eq!(
        parts,
        vec![
            (TEXT + 0x40, 1, true),
            (TEXT + 0x90, 2, false),
            (TEXT + 0x80, 3, false),
        ]
    );
}

#[test]
fn a_code_pointer_spilled_to_the_frame_is_no_resume() {
    // `adr x8, f; str x8, [x22, #0x20]; b callee`: a closure kept in the
    // frame, then an ordinary tail call.
    let entry = |at: u64| {
        vec![
            MARK,
            adr(8, at + 4, at + 0x20),
            str_x(8, 22, 0x20),
            bl(at + 12, ALLOC),
            b(at + 16, CALLEE),
            0,
            0,
            0,
        ]
    };
    let other = |_: u64| vec![MARK, RET];
    let (bytes, starts) = image(&[&entry, &other]);
    assert!(chains_of(&bytes, starts, Vec::new()).is_empty());
}

#[test]
fn an_outlined_frame_load_and_epilogue_are_followed() {
    // Duolingo's machine-outlined pieces: `bl` to `ldr x19, [x22]; ret`, and
    // the hop through `b` to an epilogue that ends in `b swift_task_switch`.
    let partial = |at: u64| {
        vec![
            MARK,
            bl(at + 4, at + 0x20),
            ldr_x(0, 19, 0x1c8),
            adr(0, at + 12, at + 0x40),
            b(at + 16, at + 0x30),
            0,
            0,
            0,
            ldr_x(19, 22, 0),
            RET,
            0,
            0,
            // ldr x19, [sp], #0x20
            0xf842_07f3,
            b(at + 0x34, SWITCH),
            0,
            0,
        ]
    };
    let leaf = |_: u64| vec![MARK, RET, 0, 0];
    let (bytes, mut starts) = image(&[&partial, &leaf]);
    starts.extend([TEXT + 0x20, TEXT + 0x30]);
    starts.sort_unstable();
    let chains = chains_of(&bytes, starts, Vec::new());
    assert_eq!(chains.len(), 1);
    assert_eq!(chains[0].root, TEXT);
    assert_eq!(chains[0].partials[0].addr, TEXT + 0x40);
    assert!(!chains[0].partials[0].after_call);
    assert_eq!(chains[0].sites[0].site, TEXT + 16);
    // The entry's own frame is x22; [x22] + 0x1c8 is its caller's.
    assert!(chains[0].slots.is_empty());
}

#[test]
fn an_outlined_frame_load_reads_through_the_first_word() {
    let partial = |at: u64| {
        vec![
            MARK,
            bl(at + 4, at + 0x10),
            ldr_x(0, 19, 0x1c8),
            RET,
            ldr_x(19, 22, 0),
            RET,
        ]
    };
    let (bytes, mut starts) = image(&[&partial]);
    starts.push(TEXT + 0x10);
    let mut code = vec![(TEXT, bytes.as_slice())];
    let stub = RET.to_le_bytes();
    code.push((ALLOC, &stub));
    let img = Image {
        arm64: true,
        code,
        starts,
        runtime: HashMap::from([(ALLOC, Runtime::Alloc)]),
        symbols: Vec::new(),
        context_sizes: HashMap::new(),
    };
    let scan = img.scan_arm64(TEXT, TEXT + 0x10);
    assert_eq!(scan.slots[1].get(&(0x1c8, 8)), Some(&1));
}

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn fixture_chains(name: &str) -> Vec<AsyncChainFact> {
    let bytes = fixture(name);
    let file = object::File::parse(bytes.as_slice()).expect("fixture parses");
    Image::of(&file, &bytes)
        .expect("imports the task runtime")
        .chains()
}

/// `(root, [(partial, index, after_call)])` of `completeSession(_:_:)`.
fn complete_session(chains: &[AsyncChainFact], root: u64) -> Vec<(u64, u32, bool)> {
    let c = chains.iter().find(|c| c.root == root).expect("the chain");
    c.partials
        .iter()
        .map(|p| (p.addr, p.index, p.after_call))
        .collect()
}

#[test]
fn a_stripped_macho_chain_matches_its_symbols() {
    // `nm swift_asyncchain_syms_macho`: completeSession@0x100000d7c,
    // TQ0_@dcc, TQ1_@e30, TQ2_@e9c, TY3_@f0c, TY4_@f7c, TY5_@fb4.
    let want = vec![
        (0x1_0000_0dcc, 1, true),
        (0x1_0000_0e30, 2, true),
        (0x1_0000_0e9c, 3, true),
        (0x1_0000_0f0c, 4, false),
        (0x1_0000_0f7c, 5, false),
        (0x1_0000_0fb4, 6, false),
    ];
    let stripped = fixture_chains("swift_asyncchain_macho");
    assert_eq!(complete_session(&stripped, 0x1_0000_0d7c), want);
    let kept = fixture_chains("swift_asyncchain_syms_macho");
    assert_eq!(complete_session(&kept, 0x1_0000_0d7c), want);
    let c = stripped.iter().find(|c| c.root == 0x1_0000_0d7c).unwrap();
    assert_eq!(c.context_reg, "x22");
    // fetchXP twice, SessionStore.save, then the executor hops: TQ2_ to TY3_
    // (saved) or TY5_ (threw), each of those to the main actor in TY4_.
    let sites: Vec<(u64, u64, AsyncAwait)> = c
        .sites
        .iter()
        .map(|s| (s.site, s.resume, s.awaits.clone()))
        .collect();
    assert_eq!(
        sites,
        vec![
            (
                0x1_0000_0dc8,
                0x1_0000_0dcc,
                AsyncAwait::Function(0x1_0000_0ce8)
            ),
            (
                0x1_0000_0e2c,
                0x1_0000_0e30,
                AsyncAwait::Function(0x1_0000_0ce8)
            ),
            (
                0x1_0000_0e98,
                0x1_0000_0e9c,
                AsyncAwait::Function(0x1_0000_0bd0)
            ),
            (0x1_0000_0f08, 0x1_0000_0f0c, AsyncAwait::Executor),
            (0x1_0000_0f08, 0x1_0000_0fb4, AsyncAwait::Executor),
            (0x1_0000_0f78, 0x1_0000_0f7c, AsyncAwait::Executor),
            (0x1_0000_1020, 0x1_0000_0f7c, AsyncAwait::Executor),
        ]
    );
    // The frame: the arguments at 0x10, the callee contexts at 0x18, 0x28,
    // 0x30, the results the partials pass on.
    assert!(c.slots.contains(&(0x10, 8)));
    assert!(c.slots.contains(&(0x30, 8)));
    assert_eq!(
        kept.iter()
            .find(|c| c.root == 0x1_0000_0d7c)
            .unwrap()
            .context_size,
        Some(0x50)
    );
}

/// Every partial a kept `TQn_`/`TYn_` symbol states, and what the code
/// shape alone (the symbols hidden) makes of it: `(addr, stated, found)`
/// with `(root, index, after_call)` each.
#[allow(clippy::type_complexity)]
fn shape_against_symbols(name: &str) -> Vec<(u64, (u64, u32, bool), Option<(u64, u32, bool)>)> {
    let bytes = fixture(name);
    let file = object::File::parse(bytes.as_slice()).expect("fixture parses");
    let mut img = Image::of(&file, &bytes).expect("imports the task runtime");
    let stated = img.named_partials();
    img.symbols.clear();
    let found: HashMap<u64, (u64, u32, bool)> = img
        .chains()
        .iter()
        .flat_map(|c| {
            c.partials
                .iter()
                .map(move |p| (p.addr, (c.root, p.index, p.after_call)))
        })
        .collect();
    let mut out: Vec<_> = stated
        .into_iter()
        .map(|(addr, s)| (addr, s, found.get(&addr).copied()))
        .collect();
    out.sort_unstable();
    out
}

#[test]
fn the_code_shape_agrees_with_the_symbols_on_arm64() {
    let rows = shape_against_symbols("swift_asyncchain_syms_macho");
    assert!(rows.len() >= 10, "{rows:x?}");
    let wrong: Vec<_> = rows.iter().filter(|(_, s, f)| Some(*s) != *f).collect();
    assert!(wrong.is_empty(), "{wrong:x?}");
}

#[test]
fn the_code_shape_agrees_with_the_symbols_on_x86_64() {
    let rows = shape_against_symbols("swift_asyncchain_elf");
    assert!(rows.len() >= 10, "{rows:x?}");
    let wrong: Vec<_> = rows.iter().filter(|(_, s, f)| Some(*s) != *f).collect();
    assert!(wrong.is_empty(), "{wrong:x?}");
}

#[test]
fn the_code_shape_agrees_with_the_symbols_on_the_concurrency_runtime() {
    // Continuations, `async let`, a task group, an actor hop, a `Task`.
    for name in ["swift_async_syms_macho", "swift_async_syms_elf"] {
        let rows = shape_against_symbols(name);
        assert!(rows.len() >= 50, "{name}: {rows:x?}");
        let wrong: Vec<_> = rows.iter().filter(|(_, s, f)| Some(*s) != *f).collect();
        assert!(wrong.is_empty(), "{name}: {wrong:x?}");
    }
}

/// `UNLACE_SWIFTASYNC_IMAGE=<binary> cargo test -p unlace-analysis --lib
/// swiftasync::tests::measure -- --ignored --nocapture`: the chains, partials
/// and suspension points the pass finds in a local image, and its time.
#[test]
#[ignore]
fn measure() {
    let Ok(path) = std::env::var("UNLACE_SWIFTASYNC_IMAGE") else {
        return;
    };
    let bytes = std::fs::read(&path).expect("image");
    let file = object::File::parse(bytes.as_slice()).expect("parses");
    let t = std::time::Instant::now();
    let img = Image::of(&file, &bytes).expect("imports the task runtime");
    let setup = t.elapsed();
    let chains = img.chains();
    let partials: usize = chains.iter().map(|c| c.partials.len()).sum();
    let awaits = chains
        .iter()
        .flat_map(|c| &c.partials)
        .filter(|p| p.after_call)
        .count();
    let sites: usize = chains.iter().map(|c| c.sites.len()).sum();
    let sized = chains.iter().filter(|c| c.context_size.is_some()).count();
    eprintln!(
        "{path}: {} chains, {partials} partials ({awaits} await, {} suspend), {sites} suspension \
         points, {sized} sized by Tu; setup {setup:?}, total {:?}",
        chains.len(),
        partials - awaits,
        t.elapsed()
    );
    if img.arm64 {
        let pieces: HashSet<u64> = chains
            .iter()
            .flat_map(|c| std::iter::once(c.root).chain(c.partials.iter().map(|p| p.addr)))
            .collect();
        let marked: Vec<u64> = img
            .starts
            .iter()
            .copied()
            .filter(|&s| img.word(s) == Some(ASYNC_FRAME_MARK))
            .collect();
        let found = marked.iter().filter(|s| pieces.contains(s)).count();
        let unmarked = pieces
            .iter()
            .filter(|&&p| img.word(p) != Some(ASYNC_FRAME_MARK))
            .count();
        eprintln!(
            "entries opening with the async frame mark: {}, in a chain: {found}; pieces without it: {unmarked}",
            marked.len()
        );
        if let Ok(out) = std::env::var("UNLACE_SWIFTASYNC_DUMP") {
            let mut text = String::new();
            for &s in &marked {
                if !pieces.contains(&s) {
                    text.push_str(&format!("missed {s:#x}\n"));
                }
            }
            for &p in &pieces {
                if img.word(p) != Some(ASYNC_FRAME_MARK) {
                    text.push_str(&format!("unmarked {p:#x}\n"));
                }
            }
            std::fs::write(out, text).expect("dump");
        }
    }
    for root in std::env::var("UNLACE_SWIFTASYNC_ROOTS")
        .unwrap_or_default()
        .split(',')
    {
        if let Ok(root) = u64::from_str_radix(root.trim_start_matches("0x"), 16) {
            eprintln!("{root:#x}: {:x?}", chains.iter().find(|c| c.root == root));
        }
    }
}

#[test]
fn partial_suffixes_follow_the_demangler() {
    assert_eq!(
        partial_suffix("$s1m1fyyYaFTQ0_"),
        Some(("$s1m1fyyYaF", 1, true))
    );
    assert_eq!(
        partial_suffix("$s1m1fyyYaFTY12_"),
        Some(("$s1m1fyyYaF", 13, false))
    );
    assert_eq!(partial_suffix("$s1m1fyyYaFTu"), None);
    assert_eq!(partial_suffix("$s1m1fyyYaF"), None);
}

#[test]
fn frame_slots_keep_the_common_size_and_drop_overlaps() {
    let counts = BTreeMap::from([
        ((0x8, 8), 3),
        ((0x10, 8), 2),
        ((0x10, 16), 1),
        ((0x14, 4), 1),
        ((0x18, 4), 1),
        ((0x40, 8), 1),
    ]);
    assert_eq!(
        frame_slots(&counts, None),
        vec![(0x10, 8), (0x18, 4), (0x40, 8)]
    );
    assert_eq!(frame_slots(&counts, Some(0x40)), vec![(0x10, 8), (0x18, 4)]);
}
