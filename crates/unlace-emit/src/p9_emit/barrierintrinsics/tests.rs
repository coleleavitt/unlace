use super::*;

#[test]
fn other_families_name_their_sync_and_sfence() {
    assert_eq!(other_spelling("MIPS", b"SYNC"), Some("_sync"));
    assert_eq!(other_spelling("MIPS", b"synch"), None);
    assert_eq!(other_spelling("RISCV", b"sfence.vma"), Some("_sfence"));
    assert_eq!(other_spelling("RISCV", b"fence"), None);
    assert_eq!(other_spelling("PowerPC", b"SYNC"), None);
}

#[test]
fn sync_operand_selects_the_barrier() {
    assert_eq!(spelling(b"sync", Some(0)), Some("__sync"));
    assert_eq!(spelling(b"sync", Some(1)), Some("__lwsync"));
    assert_eq!(spelling(b"sync", Some(2)), Some("__ptesync"));
    assert_eq!(spelling(b"sync", Some(3)), None);
    assert_eq!(spelling(b"sync", None), None);
    assert_eq!(spelling(b"instructionSynchronize", None), Some("__isync"));
}

#[test]
fn riscv_full_fences_name_atomic_thread_fence() {
    assert_eq!(fence_spelling(0x3, 0x3), Some("atomic_thread_fence"));
    assert_eq!(fence_spelling(0xf, 0xf), Some("atomic_thread_fence"));
    assert_eq!(fence_spelling(0x2, 0x3), None);
    assert_eq!(fence_spelling(0x3, 0x1), None);
}

#[test]
fn mips_synci_names_its_cache_sync() {
    assert_eq!(other_spelling("MIPS", b"synciCache"), Some("_synci"));
    assert_eq!(other_spelling("MIPS", b"synci"), None);
}
