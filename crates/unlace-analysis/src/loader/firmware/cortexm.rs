//! Raw Cortex-M images: the vector table at offset 0 gives the stack, the
//! handlers and, by voting, the load address.
//!
//! The probe follows IDA 9.5's `cortex_m.py`. Word 0 is the initial main stack
//! pointer and must lie in SRAM (or a CCM/TCM alias below it); words 1..15 are
//! the system exceptions, each zero or an odd (Thumb) pointer into the Code
//! region, with Reset non-zero; IRQ words follow until the first word that is
//! neither zero nor such a pointer. The base is the 0x1000-aligned
//! `handler - offset` that the most (handler, dummy-handler instruction) pairs
//! vote for, with at least [`MIN_VOTES`] votes; otherwise the first common
//! flash base that holds every handler; otherwise the handler page below the
//! lowest handler.

/// One handler slot: its name and target (Thumb bit cleared).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handler {
    pub name: String,
    pub addr: u64,
}

/// What the vector table says about a raw image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorTable {
    pub base: u64,
    pub initial_sp: u32,
    /// Unique handler targets, first name wins; a target several IRQs share is
    /// `Default_Handler`.
    pub handlers: Vec<Handler>,
    /// Number of words the table spans, the stack pointer included.
    pub words: usize,
}

impl VectorTable {
    pub fn reset(&self) -> u64 {
        self.handlers[0].addr
    }
}

const SYSTEM: [&str; 15] = [
    "Reset",
    "NMI",
    "HardFault",
    "MemManage",
    "BusFault",
    "UsageFault",
    "SecureFault",
    "",
    "",
    "",
    "SVC",
    "DebugMon",
    "",
    "PendSV",
    "SysTick",
];

const MAX_IRQS: usize = 496;
const MIN_VOTES: usize = 15;
const COMMON_BASES: [u64; 6] = [
    0x0800_0000,
    0x0000_0000,
    0x0040_0000,
    0x0001_0000,
    0x0000_8000,
    0x1000_0000,
];

/// Dummy-handler encodings: `bx lr`, `b .`, `b.w .`, `nop; b .`.
const DUMMY: [&[u8]; 4] = [
    &[0x70, 0x47],
    &[0xfe, 0xe7],
    &[0xff, 0xf7, 0xfe, 0xbf],
    &[0x00, 0xbf, 0xfe, 0xe7],
];

fn word(bytes: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(4 * i..4 * i + 4)?.try_into().ok()?,
    ))
}

fn code_pointer(w: u32) -> bool {
    w & 1 == 1 && w < 0x2000_0000
}

/// Probe `bytes` as a Cortex-M image; `base` overrides the vote.
pub fn probe(bytes: &[u8], base: Option<u64>) -> Option<VectorTable> {
    let sp = word(bytes, 0)?;
    if sp % 4 != 0 || !(0x1000_0000..=0x4000_0000).contains(&sp) {
        return None;
    }
    let mut slots: Vec<(String, u32)> = Vec::new();
    for (i, name) in SYSTEM.iter().enumerate() {
        let w = word(bytes, i + 1)?;
        if name.is_empty() {
            continue;
        }
        if i == 0 && !code_pointer(w) {
            return None;
        }
        if w != 0 && !code_pointer(w) {
            return None;
        }
        if w != 0 {
            slots.push((format!("{name}_Handler"), w));
        }
    }
    let mut words = 16;
    for irq in 0..MAX_IRQS {
        let Some(w) = word(bytes, 16 + irq) else {
            break;
        };
        if w != 0 && !code_pointer(w) {
            break;
        }
        words = 17 + irq;
        if w != 0 {
            slots.push((format!("IRQ{irq}_Handler"), w));
        }
    }
    while words > 16 && word(bytes, words - 1) == Some(0) {
        words -= 1;
    }
    let targets: Vec<u64> = slots.iter().map(|(_, w)| u64::from(w & !1)).collect();
    let len = bytes.len() as u64;
    let holds = |b: u64| targets.iter().all(|&t| t >= b && t < b + len);
    let base = match base {
        Some(b) => b,
        None => vote(bytes, &targets, words)
            .or_else(|| COMMON_BASES.iter().copied().find(|&b| holds(b)))
            .unwrap_or_else(|| targets.iter().min().copied().unwrap_or(0) & !0xfff),
    };
    if !holds(base) {
        return None;
    }
    let mut handlers: Vec<Handler> = Vec::new();
    for ((name, _), &addr) in slots.iter().zip(&targets) {
        if !handlers.iter().any(|h| h.addr == addr) {
            handlers.push(Handler {
                name: name.clone(),
                addr,
            });
        }
    }
    for h in &mut handlers {
        let irqs = slots
            .iter()
            .zip(&targets)
            .filter(|&((name, _), &t)| t == h.addr && name.starts_with("IRQ"))
            .count();
        if irqs >= 2 {
            h.name = "Default_Handler".into();
        }
    }
    Some(VectorTable {
        base,
        initial_sp: sp,
        handlers,
        words,
    })
}

/// The voted base. Only bases that hold every handler are candidates (one
/// per 4 KiB page between the highest handler less the image length and the
/// lowest handler), so the work is bounded by pages times distinct targets
/// rather than dummy-pattern hits times targets.
fn vote(bytes: &[u8], targets: &[u64], words: usize) -> Option<u64> {
    let mut slots: std::collections::BTreeMap<u64, usize> = std::collections::BTreeMap::new();
    for &t in targets {
        *slots.entry(t).or_default() += 1;
    }
    let (&lowest, &highest) = (slots.keys().next()?, slots.keys().next_back()?);
    let len = bytes.len() as u64;
    let first = (highest + 1)
        .saturating_sub(len)
        .checked_next_multiple_of(0x1000)?;
    let dummy_at = |off: u64| {
        off >= 4 * words as u64
            && usize::try_from(off)
                .ok()
                .and_then(|off| bytes.get(off..))
                .is_some_and(|rest| DUMMY.iter().any(|p| rest.starts_with(p)))
    };
    (first..=lowest & !0xfff)
        .step_by(0x1000)
        .map(|b| {
            let n: usize = slots
                .iter()
                .filter(|&(&t, _)| dummy_at(t - b))
                .map(|(_, &n)| n)
                .sum();
            (b, n)
        })
        .filter(|&(_, n)| n >= MIN_VOTES)
        .max_by_key(|&(b, n)| (n, std::cmp::Reverse(b)))
        .map(|(b, _)| b)
}

#[cfg(test)]
mod tests;
