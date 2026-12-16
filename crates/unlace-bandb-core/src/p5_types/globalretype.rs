//! (unlace) The run's record of global objects retyped as a whole.
//!
//! An object-widening decision on a global is a judgement about the whole
//! object, not about the one access that prompted it, so it has to outlive the
//! function that made it. This ledger is that memory: a per-run
//! `ArchTables` entry (any `'static`
//! `Default` type is one), keyed the way the global scope keys storage, by
//! address-space index and first offset.
//!
//! Nothing is persisted. The ledger lives exactly as long as the run that
//! fills it, so a later run starts from the program's own symbols again.
//!
//! A later record for the same first offset never narrows the object: a
//! function that touched fewer bytes of a global cannot shrink the type another
//! function already widened it to. Lookups answer for every byte the object
//! covers, not only its first.

use std::collections::BTreeMap;
use std::rc::Rc;

use unlace_base::types::{int4, uintb};

use crate::dtype::Datatype;

/// A global object's key: its address-space index and first offset.
pub type GlobalKey = (int4, uintb);

/// The per-run record of retyped global objects, generic over the type stored
/// for each object so its rules can be tested without a type factory.
pub struct RetypedGlobals<T> {
    objects: BTreeMap<GlobalKey, Retyped<T>>,
    /// The largest object recorded: how far below a byte a covering one can start.
    widest: uintb,
}

struct Retyped<T> {
    size: uintb,
    ty: T,
}

impl<T> Default for RetypedGlobals<T> {
    fn default() -> Self {
        Self {
            objects: BTreeMap::new(),
            widest: 0,
        }
    }
}

impl<T> RetypedGlobals<T> {
    /// Record `ty` as the type of the `size`-byte object at `key`.
    ///
    /// Returns `false` and keeps the old record when that record covers more
    /// bytes than `size`; otherwise stores the new one and returns `true`.
    pub fn record(&mut self, key: GlobalKey, size: uintb, ty: T) -> bool {
        if let Some(old) = self.objects.get(&key) {
            if old.size > size {
                return false;
            }
        }
        self.objects.insert(key, Retyped { size, ty });
        self.widest = self.widest.max(size);
        true
    }

    /// The retyped object whose storage covers `(space, offset)`, with the
    /// byte's offset within that object.
    pub fn covering(&self, space: int4, offset: uintb) -> Option<(&T, uintb)> {
        // Records may overlap (a wider record keeps a narrower one that starts
        // inside it), so the nearest start below is not the only candidate.
        let from = offset.saturating_sub(self.widest.saturating_sub(1));
        self.objects
            .range((space, from)..=(space, offset))
            .rev()
            .find_map(|(&(_, start), entry)| {
                let within = offset - start;
                (within < entry.size).then_some((&entry.ty, within))
            })
    }

    /// How many objects the ledger holds.
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// Whether the ledger holds no objects.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

/// The ledger the pass tables hold: each retyped global as its data type.
pub type Ledger = RetypedGlobals<Rc<Datatype>>;

#[cfg(test)]
mod tests {
    use super::RetypedGlobals;

    #[test]
    fn a_wider_record_covers_past_a_narrower_one_inside_it() {
        let mut g = RetypedGlobals::default();
        assert!(g.record((1, 0x100), 4, "a"));
        assert!(g.record((1, 0x110), 4, "b"));
        assert!(g.record((1, 0x100), 32, "wide"));
        assert_eq!(g.covering(1, 0x118), Some((&"wide", 0x18)));
        assert_eq!(g.covering(1, 0x112), Some((&"b", 2)));
        assert_eq!(g.covering(1, 0x120), None);
    }

    #[test]
    fn covers_every_byte_of_a_recorded_object() {
        let mut ledger: RetypedGlobals<u32> = RetypedGlobals::default();
        assert!(ledger.record((1, 0x100), 16, 7));
        assert_eq!(ledger.covering(1, 0x100), Some((&7, 0)));
        assert_eq!(ledger.covering(1, 0x10f), Some((&7, 0xf)));
        assert_eq!(ledger.covering(1, 0x110), None);
        assert_eq!(ledger.covering(1, 0xff), None);
    }

    #[test]
    fn other_spaces_are_not_covered() {
        let mut ledger: RetypedGlobals<u32> = RetypedGlobals::default();
        assert!(ledger.record((1, 0x100), 16, 7));
        assert_eq!(ledger.covering(2, 0x104), None);
        assert_eq!(ledger.covering(0, 0x104), None);
    }

    #[test]
    fn smaller_record_does_not_narrow_the_object() {
        let mut ledger: RetypedGlobals<u32> = RetypedGlobals::default();
        assert!(ledger.record((1, 0x100), 16, 7));
        assert!(!ledger.record((1, 0x100), 4, 9));
        assert_eq!(ledger.covering(1, 0x108), Some((&7, 8)));
        assert_eq!(ledger.len(), 1);
    }

    #[test]
    fn larger_record_replaces_the_object() {
        let mut ledger: RetypedGlobals<u32> = RetypedGlobals::default();
        assert!(ledger.record((1, 0x100), 4, 7));
        assert!(ledger.record((1, 0x100), 32, 9));
        assert_eq!(ledger.covering(1, 0x11f), Some((&9, 0x1f)));
        assert_eq!(ledger.len(), 1);
    }

    #[test]
    fn empty_ledger_covers_nothing() {
        let ledger: RetypedGlobals<u32> = RetypedGlobals::default();
        assert!(ledger.is_empty());
        assert_eq!(ledger.covering(1, 0), None);
    }
}
