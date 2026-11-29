//! API-hash resolver (ported from the archived research decompiler's `api_hash_resolve`).
//!
//! Malware resolves WinAPI imports at runtime by hashing each export name
//! (ROR13, DJB2, CRC32) and comparing against a hard-coded constant, hiding the
//! imports from static analysis. [`hash_name`] computes those hashes and
//! [`resolve_hash`] brute-forces a recovered constant back to a name from a
//! candidate list. Both are pure functions with no effect on decompiled output;
//! [`loops::recognize_api_hash_loops`] finds the hash loops, and [`seed`] reports
//! them behind the default-off `apihash` option.

use std::collections::BTreeMap;

use unlace_num::opcodes::OpCode;

use crate::architecture::Architecture;
use crate::context::BlockId;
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

/// Report each API-hash loop in the fresh p-code of `fd` as a warning on the
/// function, when the `apihash` option is on. Off by default: the seed returns
/// before reading any block, so default output does not change.
pub fn seed(arch: &Architecture, fd: &mut Funcdata) {
    if !arch.unlace_options.get::<crate::analysisgates::ApiHash>().0 {
        return;
    }
    let Some(cfg) = hash_cfg(fd) else {
        return;
    };
    let entry = fd.get_address().clone();
    for finding in loops::recognize_api_hash_loops(&cfg) {
        let algo = match finding.algo_hint {
            HashAlgo::Ror13 => "ROR13",
            HashAlgo::Djb2 => "DJB2",
            HashAlgo::Crc32 => "CRC32",
        };
        fd.warning(
            &format!("api-hash loop ({algo}) at block {}", finding.loop_header.0),
            &entry,
        );
    }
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
    for op_id in fd.obank().iter_alive() {
        let Some(op) = fd.obank().get(op_id) else {
            continue;
        };
        let Some(parent) = op.get_parent() else {
            continue;
        };
        let constant = (0..op.num_input()).find_map(|slot| {
            op.get_in(slot)
                .and_then(|vid| fd.vbank().get(vid))
                .filter(|vn| vn.is_constant())
                .map(|vn| vn.get_offset())
        });
        let kind = match op.code() {
            OpCode::CPUI_INT_RIGHT => HashOp::ShiftRight,
            OpCode::CPUI_INT_LEFT => HashOp::ShiftLeft,
            OpCode::CPUI_INT_OR => HashOp::Or,
            OpCode::CPUI_INT_MULT => HashOp::Mul { constant },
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
