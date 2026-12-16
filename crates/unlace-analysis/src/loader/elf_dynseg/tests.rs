//! The dynamic segment as the only source of import markup.
//!
//! `dynseg_plt_x86_64` (generator alongside it) is a section-table-free ELF64
//! PIE importing `puts` and `memcpy` through `.plt.sec`-shaped stubs — the
//! reduction of round-4 crackme `KataVM_L1`. Nothing in it is reachable by
//! section name, so any name these tests see came through `PT_DYNAMIC`.

use super::*;

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

#[test]
fn names_both_got_slots_from_pt_dynamic() {
    let bytes = fixture("dynseg_plt_x86_64");
    let imports = dynamic_imports(&bytes).expect("PT_DYNAMIC present");
    assert_eq!(imports.pltgot, Some(0x300));
    assert_eq!(
        imports.got_to_name.get(&0x318).map(Vec::as_slice),
        Some(&b"puts"[..])
    );
    assert_eq!(
        imports.got_to_name.get(&0x320).map(Vec::as_slice),
        Some(&b"memcpy"[..])
    );
    assert_eq!(imports.got_to_name.len(), 2);
}

/// The section table is what `object` reads, and it is genuinely empty here —
/// so the fixture really does isolate the segment path.
#[test]
fn fixture_has_no_sections_for_object_to_read() {
    use object::read::Object;
    let bytes = fixture("dynseg_plt_x86_64");
    let file = object::File::parse(&*bytes).expect("parses");
    assert_eq!(file.sections().count(), 0);
    assert!(file.dynamic_relocations().map(|r| r.count()).unwrap_or(0) == 0);
}

/// Only the `PF_X` `PT_LOAD` is a stub window: the read-only segment holds the
/// relocation and symbol tables, and the read-write one is the GOT.
#[test]
fn exec_segments_are_the_executable_loads_only() {
    let bytes = fixture("dynseg_plt_x86_64");
    let segs = exec_segments(&bytes);
    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].0, 0x240);
    assert_eq!(&segs[0].1[..4], &[0xf3, 0x0f, 0x1e, 0xfa]); // endbr64
}

/// End to end: both stubs are named at their own entry addresses, and `main` —
/// a third 16-byte-aligned run of code immediately after them — is not. A reader
/// that guessed a PLT extent out of the executable segment would name it too.
#[test]
fn resolves_stub_names_without_naming_the_code_after_them() {
    let bytes = fixture("dynseg_plt_x86_64");
    let file = object::File::parse(&*bytes).expect("parses");
    let mut syms = super::super::elf_plt::resolve_plt_imports(&file, &bytes);
    syms.sort_by_key(|s| s.addr);
    let got: Vec<(u64, String)> = syms
        .iter()
        .map(|s| (s.addr, String::from_utf8_lossy(&s.name).into_owned()))
        .collect();
    assert_eq!(
        got,
        vec![(0x240, "puts".to_string()), (0x250, "memcpy".to_string())]
    );
}

/// A sectionless *static* image has no `PT_DYNAMIC` at all: no tags, no names,
/// and no panic on the way to saying so.
#[test]
fn sectionless_static_image_yields_nothing() {
    let bytes = fixture("noshdr_x86_64");
    assert!(dynamic_imports(&bytes).is_none());
    let file = object::File::parse(&*bytes).expect("parses");
    assert!(super::super::elf_plt::resolve_plt_imports(&file, &bytes).is_empty());
}

/// Truncation at every length must be answered, not crashed on. The dynamic
/// tables point at offsets the prefix no longer contains, which is exactly the
/// shape a hostile file uses.
#[test]
fn truncated_images_never_panic() {
    let bytes = fixture("dynseg_plt_x86_64");
    for n in 0..bytes.len() {
        let head = &bytes[..n];
        let _ = dynamic_imports(head);
        let _ = exec_segments(head);
    }
}

/// A `DT_PLTRELSZ` far larger than the file must not turn into an unbounded
/// walk, and the entries that *are* readable still resolve.
#[test]
fn oversized_relocation_table_size_is_bounded() {
    let mut bytes = fixture("dynseg_plt_x86_64");
    // DT_PLTRELSZ is the 6th tag (0-based 5) of the dynamic segment at 0x120.
    let at = 0x120 + 5 * 16;
    assert_eq!(u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()), 2);
    bytes[at + 8..at + 16].copy_from_slice(&u64::MAX.to_le_bytes());
    let imports = dynamic_imports(&bytes).expect("PT_DYNAMIC present");
    assert_eq!(
        imports.got_to_name.get(&0x318).map(Vec::as_slice),
        Some(&b"puts"[..])
    );
}

/// A sectionless little-endian ELF64 mapped 1:1 at 0: one `PT_LOAD` over the
/// whole file, `PT_INTERP`, and `PT_DYNAMIC` with `tags`. Its relocation table
/// at 0x400 names `foo` then `bar`, each entry `relaent` bytes long; the
/// symbols are at 0x300 and the strings at 0x380.
fn synthetic(relaent: u64, tags: &[(u64, u64)]) -> Vec<u8> {
    let mut b = vec![0u8; 0x600];
    b[..4].copy_from_slice(b"\x7fELF");
    b[4] = 2;
    b[5] = 1;
    b[0x20..0x28].copy_from_slice(&64u64.to_le_bytes());
    b[0x36..0x38].copy_from_slice(&56u16.to_le_bytes());
    b[0x38..0x3a].copy_from_slice(&3u16.to_le_bytes());
    let len = b.len() as u64;
    for (i, (p_type, off, size)) in [(1u32, 0u64, len), (3, 0x200, 0x20), (2, 0x500, 0x100)]
        .into_iter()
        .enumerate()
    {
        let ph = 64 + i * 56;
        b[ph..ph + 4].copy_from_slice(&p_type.to_le_bytes());
        for (at, v) in [(8, off), (0x10, off), (0x20, size)] {
            b[ph + at..ph + at + 8].copy_from_slice(&v.to_le_bytes());
        }
    }
    b[0x200..0x21c].copy_from_slice(b"/lib64/ld-linux-x86-64.so.2\0");
    b[0x380..0x396].copy_from_slice(b"\0foo\0bar\0libc.so.6\0\0\0\0");
    for (sym, name) in [(1usize, 1u32), (2, 5)] {
        b[0x300 + 24 * sym..0x300 + 24 * sym + 4].copy_from_slice(&name.to_le_bytes());
    }
    for (i, (slot, sym)) in [(0x1000u64, 1u64), (0x1008, 2)].into_iter().enumerate() {
        let at = 0x400 + i * relaent as usize;
        b[at..at + 8].copy_from_slice(&slot.to_le_bytes());
        b[at + 8..at + 16].copy_from_slice(&(sym << 32 | 6).to_le_bytes());
    }
    for (i, &(tag, val)) in tags.iter().enumerate() {
        let at = 0x500 + 16 * i;
        b[at..at + 8].copy_from_slice(&tag.to_le_bytes());
        b[at + 8..at + 16].copy_from_slice(&val.to_le_bytes());
    }
    b
}

fn rela_tags(relaent: Option<u64>) -> Vec<(u64, u64)> {
    let mut tags = vec![
        (DT_SYMTAB, 0x300),
        (DT_STRTAB, 0x380),
        (DT_SYMENT, 24),
        (DT_RELA, 0x400),
        (DT_RELASZ, 2 * relaent.unwrap_or(24)),
        (DT_NEEDED, 9),
    ];
    tags.extend(relaent.map(|ent| (DT_RELAENT, ent)));
    tags
}

#[test]
fn relocation_entries_stride_by_the_stated_entry_size() {
    let names = |relaent: Option<u64>| {
        let bytes = synthetic(relaent.unwrap_or(24), &rela_tags(relaent));
        let imports = dynamic_imports(&bytes).unwrap();
        let mut names: Vec<(u64, Vec<u8>)> = imports.got_to_name.into_iter().collect();
        names.sort();
        names
    };
    let expected = vec![(0x1000, b"foo".to_vec()), (0x1008, b"bar".to_vec())];
    assert_eq!(names(None), expected);
    assert_eq!(names(Some(32)), expected);
    assert!(names(Some(16)).is_empty());
}

#[test]
fn needed_libraries_and_interpreter_come_from_the_program_headers() {
    let bytes = synthetic(24, &rela_tags(None));
    let Linkage { needed, interp } = needed_and_interp(&bytes).unwrap();
    assert_eq!(needed, [b"libc.so.6".to_vec()]);
    assert_eq!(interp.as_deref(), Some(&b"/lib64/ld-linux-x86-64.so.2"[..]));
    assert!(needed_and_interp(&fixture("noshdr_x86_64")).is_none());
}

/// A non-ELF input is not this module's business and is refused up front.
#[test]
fn non_elf_is_refused() {
    assert!(dynamic_imports(b"MZ\x90\x00not an elf at all........").is_none());
    assert!(exec_segments(b"MZ\x90\x00not an elf at all........").is_empty());
}

/// A `PT_DYNAMIC` whose `p_offset` sits at the top of the address range, with no
/// file size, holds no tags: the walk's first entry end does not overflow.
#[test]
fn a_dynamic_segment_at_the_top_of_the_range_has_no_tags() {
    let bytes = [0u8; 64];
    let img = Image {
        bytes: &bytes,
        is64: true,
        le: true,
        phdrs: vec![(PT_DYNAMIC, 0, u64::MAX - 4, 0, 0)],
    };
    assert_eq!(dynamic_tags(&img), Some(Vec::new()));
}
