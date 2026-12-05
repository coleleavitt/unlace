//! API-hash resolver (ported from the archived research decompiler's `api_hash_resolve`).
//!
//! Malware resolves WinAPI imports at runtime by hashing each export name
//! (ROR13, DJB2, CRC32) and comparing against a hard-coded constant, hiding the
//! imports from static analysis. [`hash_name`] computes those hashes and
//! [`resolve_hash`] brute-forces a recovered constant back to a name from a
//! candidate list. Both are pure functions with no effect on decompiled output;
//! [`loops::recognize_api_hash_loops`] finds the hash loops, and [`seed`] reports
//! them behind the default-off `apihash` option.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use unlace_num::opcodes::OpCode;

use crate::architecture::Architecture;
use crate::context::{BlockId, OpId, VarnodeId};
use crate::funcdata::Funcdata;

use loops::{HashBlock, HashBlockId, HashCfg, HashOp};

/// A name-hashing algorithm used by runtime import resolvers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HashAlgo {
    /// Sum with rotate-right-13 accumulation (classic shellcode hash).
    Ror13,
    /// `hash = hash * 33 + c`, seed 5381.
    Djb2,
    /// CRC-32 (reflected, polynomial 0xEDB88320).
    Crc32,
}

/// A small roster of WinAPI names commonly resolved by hash. Sufficient to
/// recover the typical shellcode import set; extend as needed.
pub const API_NAMES: &[&str] = &[
    "LoadLibraryA",
    "LoadLibraryW",
    "LoadLibraryExA",
    "GetProcAddress",
    "GetModuleHandleA",
    "GetModuleHandleW",
    "VirtualAlloc",
    "VirtualAllocEx",
    "VirtualProtect",
    "VirtualFree",
    "CreateProcessA",
    "CreateProcessW",
    "CreateThread",
    "CreateRemoteThread",
    "WriteProcessMemory",
    "ReadProcessMemory",
    "OpenProcess",
    "WinExec",
    "ExitProcess",
    "ExitThread",
    "GetCurrentProcess",
    "TerminateProcess",
    "CloseHandle",
    "WaitForSingleObject",
    "CreateFileA",
    "WriteFile",
    "ReadFile",
    "RtlMoveMemory",
    "GetTempPathA",
    "ShellExecuteA",
    "URLDownloadToFileA",
    "InternetOpenA",
    "InternetConnectA",
    "HttpOpenRequestA",
    "send",
    "recv",
    "connect",
    "socket",
    "WSAStartup",
];

/// Compute the `algo` hash of `name`.
pub fn hash_name(algo: HashAlgo, name: &str) -> u32 {
    match algo {
        HashAlgo::Ror13 => {
            let mut hash: u32 = 0;
            for &b in name.as_bytes() {
                hash = hash.rotate_right(13).wrapping_add(b as u32);
            }
            hash
        }
        HashAlgo::Djb2 => {
            let mut hash: u32 = 5381;
            for &b in name.as_bytes() {
                hash = hash.wrapping_mul(33).wrapping_add(b as u32);
            }
            hash
        }
        HashAlgo::Crc32 => {
            let mut crc: u32 = 0xFFFF_FFFF;
            for &b in name.as_bytes() {
                crc ^= b as u32;
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }
    }
}

/// Resolve a hash constant back to an API name by brute-forcing `names`.
/// Returns the first matching name in roster order, or `None`.
pub fn resolve_hash(algo: HashAlgo, target: u32, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find(|n| hash_name(algo, n) == target)
        .map(|n| n.to_string())
}

pub mod loops;

/// Report API-hash evidence in the fresh p-code of `fd` as warnings on the
/// function, when the `apihash` option is on. Two kinds: each loop header that
/// hashes (DJB2 or ROR13), and each 32-bit constant a comparison names that
/// resolves, under one of the three hash algorithms, to a known name (the
/// API roster plus the global symbol names). Off by default: the seed returns
/// before reading any block, so default output does not change.
pub fn seed(arch: &Architecture, fd: &mut Funcdata) {
    if !arch.unlace_options.get::<crate::analysisgates::ApiHash>().0 {
        return;
    }
    let entry = fd.get_address().clone();
    let mut loop_algos: BTreeSet<HashAlgo> = BTreeSet::new();
    if let Some(cfg) = hash_cfg(fd) {
        for finding in loops::recognize_api_hash_loops(&cfg) {
            loop_algos.insert(finding.algo_hint);
            fd.warning(
                &format!(
                    "api-hash loop ({}) at block {}",
                    algo_label(finding.algo_hint),
                    finding.loop_header.0
                ),
                &entry,
            );
        }
    }
    for (value, name, algo) in resolved_constants(fd) {
        let confirmed = if loop_algos.contains(&algo) {
            "; this function has a hash loop of the same algorithm"
        } else {
            ""
        };
        fd.warning(
            &format!(
                "api-hash constant {value:#010x} resolves to {name} ({}){confirmed}",
                algo_label(algo)
            ),
            &entry,
        );
    }
}

/// The name a finding prints for `algo`.
fn algo_label(algo: HashAlgo) -> &'static str {
    match algo {
        HashAlgo::Ror13 => "ROR13",
        HashAlgo::Djb2 => "DJB2",
        HashAlgo::Crc32 => "CRC32",
    }
}

/// The 32-bit constants that `fd` compares for equality, each resolved to a
/// name under every algorithm: (constant, name, algorithm).
fn resolved_constants(fd: &Funcdata) -> Vec<(u32, String, HashAlgo)> {
    let values = compare_constants(fd);
    if values.is_empty() {
        return Vec::new();
    }
    let mut names: BTreeSet<String> = API_NAMES.iter().map(|name| name.to_string()).collect();
    if let Some(globals) = fd.get_arch().global_name_scope() {
        names.extend(globals.symbol_names().map(str::to_string));
    }
    let roster: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for &value in &values {
        for algo in [HashAlgo::Ror13, HashAlgo::Djb2, HashAlgo::Crc32] {
            if let Some(name) = resolve_hash(algo, value, &roster) {
                out.push((value, name, algo));
            }
        }
    }
    out
}

/// The copies and extensions that write a temporary, by the instruction they belong to. Before
/// heritage a temporary an op reads is a free varnode with no defining op, so the writer is
/// found by the instruction address and the temporary's own address; a `unique` temporary is
/// written once per instruction.
struct Temporaries {
    writers: HashMap<(u64, u64, i32), OpId>,
}

impl Temporaries {
    fn new(fd: &Funcdata) -> Self {
        let mut writers = HashMap::new();
        for op_id in fd.obank().iter_alive() {
            let Some(op) = fd.obank().get(op_id) else {
                continue;
            };
            if !matches!(
                op.code(),
                OpCode::CPUI_COPY | OpCode::CPUI_INT_ZEXT | OpCode::CPUI_INT_SEXT
            ) {
                continue;
            }
            let Some(out) = op.get_out().and_then(|vid| fd.vbank().get(vid)) else {
                continue;
            };
            if out.get_space().get_name() == "unique" {
                writers.insert(
                    (op.get_addr().get_offset(), out.get_offset(), out.get_size()),
                    op_id,
                );
            }
        }
        Temporaries { writers }
    }
}

/// The constant a varnode read by an op of the instruction at `at` holds, with the size of the
/// constant varnode it comes from: the varnode itself when it is a constant, else the constant a
/// chain of copies and extensions (`INT_SEXT` of the immediate in an x86 `imul`) carries. The
/// value keeps the low bits of the constant; the chain is followed `depth` steps.
fn constant_of(
    fd: &Funcdata,
    temporaries: &Temporaries,
    at: u64,
    id: VarnodeId,
    depth: u8,
) -> Option<(u64, i32)> {
    let vn = fd.vbank().get(id)?;
    if vn.is_constant() {
        return Some((vn.get_offset(), vn.get_size()));
    }
    if depth == 0 {
        return None;
    }
    let writer = vn.get_def().or_else(|| {
        (vn.get_space().get_name() == "unique")
            .then(|| {
                temporaries
                    .writers
                    .get(&(at, vn.get_offset(), vn.get_size()))
                    .copied()
            })
            .flatten()
    })?;
    let writer = fd.obank().get(writer)?;
    if !matches!(
        writer.code(),
        OpCode::CPUI_COPY | OpCode::CPUI_INT_ZEXT | OpCode::CPUI_INT_SEXT
    ) {
        return None;
    }
    constant_of(fd, temporaries, at, writer.get_in(0)?, depth - 1)
}

/// The distinct 4-byte constants that a comparison names: the operand of an equality or
/// inequality, and of the subtraction or borrow test a flag-setting `cmp` lowers to (an
/// x86 `cmp eax, imm` has no `INT_EQUAL` against the immediate in its fresh p-code).
fn compare_constants(fd: &Funcdata) -> BTreeSet<u32> {
    let mut values = BTreeSet::new();
    let temporaries = Temporaries::new(fd);
    for op_id in fd.obank().iter_alive() {
        let Some(op) = fd.obank().get(op_id) else {
            continue;
        };
        if !matches!(
            op.code(),
            OpCode::CPUI_INT_EQUAL
                | OpCode::CPUI_INT_NOTEQUAL
                | OpCode::CPUI_INT_SUB
                | OpCode::CPUI_INT_LESS
                | OpCode::CPUI_INT_SBORROW
        ) {
            continue;
        }
        for slot in 0..op.num_input() {
            let Some((value, 4)) = op
                .get_in(slot)
                .and_then(|vid| constant_of(fd, &temporaries, op.get_addr().get_offset(), vid, 3))
            else {
                continue;
            };
            values.insert(value as u32);
        }
    }
    values
}

/// The block index of `block`, the key [`HashBlockId`] uses.
fn block_index(fd: &Funcdata, block: BlockId) -> u32 {
    fd.bblocks_ref().block(block).get_index() as u32
}

/// The block graph of `fd` with each block's hash-relevant operations, or
/// `None` when the function has no basic blocks.
fn hash_cfg(fd: &Funcdata) -> Option<HashCfg> {
    let count = fd.bblocks_ref().block(fd.bblocks_root_pub()).get_size();
    if count <= 0 {
        return None;
    }
    let mut ops_by_block: BTreeMap<u32, Vec<HashOp>> = BTreeMap::new();
    let temporaries = Temporaries::new(fd);
    for op_id in fd.obank().iter_alive() {
        let Some(op) = fd.obank().get(op_id) else {
            continue;
        };
        let Some(parent) = op.get_parent() else {
            continue;
        };
        let constant = (0..op.num_input()).find_map(|slot| {
            op.get_in(slot)
                .and_then(|vid| constant_of(fd, &temporaries, op.get_addr().get_offset(), vid, 3))
                .map(|(value, _)| value)
        });
        let kind = match op.code() {
            OpCode::CPUI_INT_RIGHT => HashOp::ShiftRight,
            OpCode::CPUI_INT_LEFT => HashOp::ShiftLeft,
            OpCode::CPUI_INT_OR => HashOp::Or,
            OpCode::CPUI_INT_MULT => HashOp::Mul { constant },
            OpCode::CPUI_INT_XOR => HashOp::Xor { constant },
            OpCode::CPUI_INT_AND => HashOp::And { constant },
            _ => HashOp::Other,
        };
        ops_by_block
            .entry(block_index(fd, parent))
            .or_default()
            .push(kind);
    }
    let mut blocks = Vec::new();
    for i in 0..count {
        let flow = fd.bblocks_ref().block(fd.bblocks_get_block(i));
        let id = flow.get_index() as u32;
        let successors: Vec<HashBlockId> = (0..flow.size_out())
            .map(|k| HashBlockId(block_index(fd, flow.get_out(k))))
            .collect();
        blocks.push(HashBlock {
            id: HashBlockId(id),
            successors,
            ops: ops_by_block.remove(&id).unwrap_or_default(),
        });
    }
    let entry = HashBlockId(block_index(fd, fd.bblocks_get_block(0)));
    Some(HashCfg { entry, blocks })
}

#[cfg(test)]
mod tests;
