use super::*;

#[test]
fn import_names_select_their_models() {
    assert_eq!(model_for("memcpy"), Some(Model::Memcpy));
    assert_eq!(model_for("_memmove"), Some(Model::Memcpy));
    assert_eq!(model_for("__memcpy_chk"), Some(Model::Memcpy));
    assert_eq!(model_for("malloc@GLIBC_2.2.5"), Some(Model::Malloc));
    assert_eq!(
        model_for("swift_bridgeObjectRetain"),
        Some(Model::ReturnArg0)
    );
    assert_eq!(
        model_for("Swift.String.uppercased()"),
        Some(Model::SwiftUpper)
    );
    assert_eq!(model_for("_$sSS9lowercasedSSyF"), Some(Model::SwiftLower));
    assert_eq!(model_for("___stack_chk_fail"), Some(Model::Fatal));
    assert_eq!(model_for("puts"), None);
}

#[test]
fn bitwise_operations_keep_the_bytes_they_can() {
    let mut a = Val::unknown(4, false, 0);
    a.set_byte(0, Some(0x41));
    let v = Val::known(0xff, 4);
    // AND with a known zero byte is zero whatever the other side holds.
    assert_eq!(a.byte(0).map(|x| x & v.byte(0).unwrap()), Some(0x41));
    assert!(!a.is_known());
    assert_eq!(Val::known(0x1234, 2).get(), Some(0x1234));
    assert_eq!(Val::known(0x1234, 2).resized(4).get(), None);
}

#[test]
fn synthetic_regions_are_named() {
    assert_eq!(region(STACK_TOP - 0x200), Some("stack"));
    assert_eq!(region(HEAP_BASE + 0x40), Some("heap"));
    assert_eq!(region(0x1000), None);
}

/// A value written at the very top of memory does not overflow the bookkeeping
/// of which bytes hold a symbol.
#[test]
fn a_symbol_noted_at_the_top_of_memory_does_not_overflow() {
    let mut st = State::default();
    let mut v = Val::unknown(8, false, 0);
    v.sym = 1;
    Machine::note_sym(&mut st, 1, u64::MAX - 3, 8, &v);
    Machine::note_sym(&mut st, 1, u64::MAX - 1, 8, &v);
    assert_eq!(st.syms.len(), 1);
}

/// Maps every address, each byte holding its address's low byte.
#[derive(Debug)]
struct Everywhere;
impl ImageBytes for Everywhere {
    fn fill_span(&self, dst: &mut [u8], start: u64) -> usize {
        for (i, b) in dst.iter_mut().enumerate() {
            *b = start.wrapping_add(i as u64) as u8;
        }
        0
    }
    fn mapped_covers(&self, _: u64, _: u64) -> bool {
        true
    }
}

/// A junk pointer into the last page of the address space reads that page byte by
/// byte; its end, 2^64, does not fit a `u64`, and the read must not overflow.
#[test]
fn the_last_page_of_the_address_space_reads_without_overflow() {
    let image = Image {
        src: ImageSrc::Shared(Arc::new(Everywhere)),
        pages: RefCell::new(FxHashMap::default()),
    };
    assert_eq!(image.byte(0x1234), Some(0x34));
    assert_eq!(image.byte(u64::MAX - 1), Some(0xfe));
    assert_eq!(image.byte(u64::MAX - 0xfff), Some(0x00));
    assert_eq!(image.byte(u64::MAX), None);
}
