//! (unlace `evmstorage`) An EVM storage access prints as a storage access.
//!
//! The EVM spec lowers `SLOAD` and `SSTORE` to the user ops `sload(slot)` and
//! `sstore(slot, value)`, which print as raw calls. A constant slot is a fixed
//! state variable, `storage[0x0]`. A slot that a `keccak256` user op computes
//! (within a bounded def-chain walk of the slot varnode) is a mapping or dynamic
//! element: `mapping(...)` for a two-word preimage, `array(...)` for a one-word
//! preimage (a dynamic array base); a two-word preimage whose two words are
//! stored in the hash's own block prints as `mapping(key, slot)`; any other
//! computed slot prints as `storage(...)`. The hash test follows the dataflow rather than a window of
//! instructions, so it is a heuristic: a slot that adds a hash to an unrelated
//! value is still read as hashed, and the printer keeps the slot operand so the
//! reader can check it.

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;

/// Deepest def-chain walk from a slot varnode.
const MAX_DEPTH: u32 = 6;

/// One `sload` or `sstore` user op, read for printing.
pub struct StorageAccess {
    /// Whether the op is an `sstore` (no output, prints as an assignment).
    pub store: bool,
    /// The slot operand.
    pub slot: VarnodeId,
    /// The slot value when the slot is a constant.
    pub constant: Option<u64>,
    /// Whether a `keccak256` user op computes the slot.
    pub hashed: bool,
    /// The keccak preimage length in bytes, when the hash call gives it as a constant.
    pub preimage_bytes: Option<u64>,
    /// The key and base slot words a two-word `keccak256` hashes, when both are stored
    /// in the hash's own block (a Solidity `mapping` access).
    pub mapping_args: Option<(VarnodeId, VarnodeId)>,
    /// The stored value of an `sstore`.
    pub value: Option<VarnodeId>,
}

/// The storage access `op` performs, when `name` is `sload` or `sstore`.
/// `keccak` tells whether a user-op index names `keccak256`.
pub fn access(
    fd: &Funcdata,
    op: OpId,
    name: &[u8],
    keccak: impl Fn(u64) -> bool,
) -> Option<StorageAccess> {
    let store = if name == &b"sstore"[..] {
        true
    } else if name == &b"sload"[..] {
        false
    } else {
        return None;
    };
    let o = fd.obank().get(op)?;
    let slot = o.get_in(1)?;
    let value = if store { Some(o.get_in(2)?) } else { None };
    let v = fd.vbank().get(slot)?;
    let constant = v.is_constant().then(|| v.get_offset());
    let hash = if constant.is_none() {
        hashed(fd, slot, &keccak, 0)
    } else {
        None
    };
    let mapping_args = hash
        .filter(|k| k.size == Some(0x40))
        .and_then(|k| mapping_words(fd, k.op));
    Some(StorageAccess {
        store,
        slot,
        constant,
        hashed: hash.is_some(),
        preimage_bytes: hash.and_then(|k| k.size),
        mapping_args,
        value,
    })
}

/// A `keccak256` call found by the def-chain walk: its op and the preimage length in bytes,
/// when the call's size operand is a constant.
#[derive(Clone, Copy)]
struct Keccak {
    op: OpId,
    size: Option<u64>,
}

/// The `keccak256` call that computes `vn`, when its def chain within `MAX_DEPTH` ops reaches
/// one. `None` means not hashed.
fn hashed(
    fd: &Funcdata,
    vn: VarnodeId,
    keccak: &dyn Fn(u64) -> bool,
    depth: u32,
) -> Option<Keccak> {
    if depth > MAX_DEPTH {
        return None;
    }
    let def = fd.vbank().get(vn).and_then(|v| v.get_def())?;
    let o = fd.obank().get(def)?;
    if o.code() == OpCode::CPUI_CALLOTHER {
        let named = o
            .get_in(0)
            .and_then(|x| fd.vbank().get(x))
            .is_some_and(|x| keccak(x.get_offset()));
        if !named {
            return None;
        }
        // keccak256(offset, size): input 2 is the preimage length.
        let size = o
            .get_in(2)
            .and_then(|s| fd.vbank().get(s))
            .filter(|s| s.is_constant())
            .map(|s| s.get_offset());
        return Some(Keccak { op: def, size });
    }
    (0..o.num_input()).find_map(|s| o.get_in(s).and_then(|x| hashed(fd, x, keccak, depth + 1)))
}

/// The memory offset and value of a write of one memory word by `op`: a `STORE` through a
/// constant pointer, or, once `RuleStoreVarnode` has folded such a store, an op whose output is a
/// 32-byte varnode in the `mem` space (a `COPY` stores its input; any other op stores its output,
/// as `dat_0 = sub_57f(4, calldatasize())` does).
fn memory_word_write(fd: &Funcdata, op: OpId) -> Option<(u64, VarnodeId)> {
    let o = fd.obank().get(op)?;
    if o.code() == OpCode::CPUI_STORE {
        let target = fd
            .vbank()
            .get(o.get_in(1)?)
            .filter(|p| p.is_constant())?;
        return Some((target.get_offset(), o.get_in(2)?));
    }
    let out = o.get_out()?;
    let v = fd.vbank().get(out)?;
    if v.get_size() != 0x20 || v.get_space().get_name() != "mem" {
        return None;
    }
    let value = if o.code() == OpCode::CPUI_COPY {
        o.get_in(0)?
    } else {
        out
    };
    Some((v.get_offset(), value))
}

/// The key and base slot words a 64-byte `keccak256(key . slot)` at `keccak` hashes: the
/// values stored at the call's offset and at offset + 0x20 by constant-address stores earlier in
/// the same basic block. `None` when the offset is not constant or either word is not stored
/// there.
fn mapping_words(fd: &Funcdata, keccak: OpId) -> Option<(VarnodeId, VarnodeId)> {
    let call = fd.obank().get(keccak)?;
    let offset = fd.vbank().get(call.get_in(1)?)?;
    if !offset.is_constant() {
        return None;
    }
    let at = offset.get_offset();
    let block = call.get_parent()?;
    let mut key = None;
    let mut base = None;
    let mut cur = fd.bb_op_head(block);
    while let Some(op) = cur {
        if op == keccak {
            break;
        }
        if let Some((offset, value)) = memory_word_write(fd, op) {
            if offset == at {
                key = Some(value);
            } else if offset == at.wrapping_add(0x20) {
                base = Some(value);
            }
        }
        cur = fd.bb_op_next(op);
    }
    Some((key?, base?))
}

/// How a computed slot prints: `storage` when no `keccak256` computes it, `array` when the
/// hashed preimage is one 32-byte word (a dynamic array's base, `keccak(slot)`), otherwise
/// `mapping` (a `keccak(key . slot)` of two words, or a preimage whose size is not constant).
pub fn computed_name(hashed: bool, preimage_bytes: Option<u64>) -> &'static str {
    match (hashed, preimage_bytes) {
        (false, _) => "storage",
        (true, Some(32)) => "array",
        (true, _) => "mapping",
    }
}

#[cfg(test)]
mod tests {
    use super::computed_name;

    #[test]
    fn computed_slot_spelling_follows_the_preimage() {
        assert_eq!(computed_name(false, None), "storage");
        assert_eq!(computed_name(false, Some(0x40)), "storage");
        assert_eq!(computed_name(true, Some(0x40)), "mapping");
        assert_eq!(computed_name(true, Some(0x20)), "array");
        assert_eq!(computed_name(true, None), "mapping");
    }
}

crate::unlace_flag!(
    /// (unlace `evmstorage`) Print an EVM `sload`/`sstore` as `storage[0x..]`, `mapping(..)`
    /// or `storage(..)`, and a store as an assignment.
    EvmStorage,
    "evmstorage",
    "EVM storage access names",
    unset: false,
    shipped: false
);
