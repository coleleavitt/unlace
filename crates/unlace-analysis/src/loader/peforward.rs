//! PE forwarded exports: the in-image forwarder graph and the landing site of a
//! forwarder chain (ported from origin/master `build_forward_chain`, t195).
//!
//! A PE export can be a forwarder: its address field points at a `DLL.Name`
//! string instead of code, so `kernel32!HeapAlloc` can land in `KernelBase` and
//! from there in `ntdll`. This module reads the name forwarders of one image and
//! walks them inside that image only. A hop is followed when its target symbol is
//! the source name of another name forwarder in the same image, at most
//! [`MAX_HOPS`] times, and a visited set stops a cycle. The target DLL is never
//! opened, so a chain that leaves the image ends at its last in-image hop.
//!
//! Consumed by the default-off `peforwardnames` pass (`analyzers/peforwardnames.rs`),
//! which annotates the references to each affected import slot.

use object::FileKind;
use object::read::pe::{ExportTarget, ImageNtHeaders, PeFile, PeFile32, PeFile64};
use std::collections::BTreeSet;

/// Hops followed after the root forwarder's own target. Windows chains are one
/// or two hops; API-set redirects can stack three or four. The cap also bounds a
/// cycle that the visited set somehow misses.
pub(crate) const MAX_HOPS: usize = 5;

/// One name forwarder: export `name` forwards to `symbol` in `dll`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Forwarder {
    pub(crate) name: String,
    pub(crate) dll: String,
    pub(crate) symbol: String,
}

/// The forwarder chain that starts at `root`. Entry 0 is `root` itself (its
/// target is the first hop); each later entry is the in-image forwarder that the
/// previous entry's symbol names, carried as the hop's `dll` and `symbol`. The
/// chain always has the root entry, and stops at the first symbol that no
/// in-image forwarder names, at a revisited source name, or after [`MAX_HOPS`].
pub(crate) fn forward_chain(graph: &[Forwarder], root: &Forwarder) -> Vec<Forwarder> {
    let mut chain = vec![root.clone()];
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    visited.insert(root.name.as_str());
    let mut current: &str = root.symbol.as_str();
    for _ in 0..MAX_HOPS {
        if visited.contains(current) {
            break;
        }
        let Some(next) = graph.iter().find(|f| f.name == current) else {
            break;
        };
        visited.insert(next.name.as_str());
        current = next.symbol.as_str();
        chain.push(next.clone());
    }
    chain
}

/// The symbol the chain finally lands on, or `None` for an empty chain.
pub(crate) fn landing_symbol(chain: &[Forwarder]) -> Option<&str> {
    chain.last().map(|hop| hop.symbol.as_str())
}

/// The name forwarders of a PE image's export table, as `(name, dll, symbol)`.
/// Address exports and ordinal forwarders are skipped. Empty for a non-PE or an
/// unparsable image.
pub(crate) fn name_forwarders(bytes: &[u8]) -> Vec<Forwarder> {
    match FileKind::parse(bytes) {
        Ok(FileKind::Pe64) => PeFile64::parse(bytes)
            .map(|pe| forwarders_of(&pe))
            .unwrap_or_default(),
        Ok(FileKind::Pe32) => PeFile32::parse(bytes)
            .map(|pe| forwarders_of(&pe))
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn forwarders_of<Pe: ImageNtHeaders>(pe: &PeFile<Pe>) -> Vec<Forwarder> {
    let Ok(Some(table)) = pe.export_table() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name_pointer, index) in table.name_iter() {
        let Ok(name) = table.name_from_pointer(name_pointer) else {
            continue;
        };
        let Ok(ExportTarget::ForwardByName(dll, symbol)) = table.target_by_index(u32::from(index))
        else {
            continue;
        };
        // Names are matched exactly; a lossy decode would let two distinct
        // non-UTF-8 names compare equal.
        let (Ok(name), Ok(dll), Ok(symbol)) = (
            std::str::from_utf8(name),
            std::str::from_utf8(dll),
            std::str::from_utf8(symbol),
        ) else {
            continue;
        };
        out.push(Forwarder {
            name: name.to_string(),
            dll: dll.to_string(),
            symbol: symbol.to_string(),
        });
    }
    out
}

/// The import slots a forwarder of this image re-points: for each `(slot, name)`
/// whose `name` is the source of an in-image name forwarder, the landing symbol
/// of its chain when that differs from `name`. A slot with no forwarder, or one
/// whose chain lands on its own name, is not listed.
pub(crate) fn landing_renames(graph: &[Forwarder], slots: &[(u64, String)]) -> Vec<(u64, String)> {
    slots
        .iter()
        .filter_map(|(slot, name)| {
            let root = graph.iter().find(|f| f.name == name.as_str())?;
            let chain = forward_chain(graph, root);
            let landing = landing_symbol(&chain)?;
            (landing != name.as_str()).then(|| (*slot, landing.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fwd(name: &str, dll: &str, symbol: &str) -> Forwarder {
        Forwarder {
            name: name.to_string(),
            dll: dll.to_string(),
            symbol: symbol.to_string(),
        }
    }

    fn targets(chain: &[Forwarder]) -> Vec<String> {
        chain
            .iter()
            .map(|h| format!("{}!{}", h.dll, h.symbol))
            .collect()
    }

    #[test]
    fn a_root_whose_target_is_not_forwarded_again_is_one_hop() {
        let root = fwd("Func1", "LibB", "Func2");
        let graph = vec![root.clone()];
        let chain = forward_chain(&graph, &root);
        assert_eq!(targets(&chain), vec!["LibB!Func2".to_string()]);
        assert_eq!(landing_symbol(&chain), Some("Func2"));
    }

    #[test]
    fn a_two_hop_chain_follows_the_in_image_redirect() {
        let root = fwd("Func1", "LibB", "Func2");
        let graph = vec![root.clone(), fwd("Func2", "LibC", "Func3")];
        let chain = forward_chain(&graph, &root);
        assert_eq!(
            targets(&chain),
            vec!["LibB!Func2".to_string(), "LibC!Func3".to_string()]
        );
        assert_eq!(landing_symbol(&chain), Some("Func3"));
    }

    #[test]
    fn a_cycle_stops_after_both_hops_without_recursing() {
        let root = fwd("A", "LibX", "B");
        let graph = vec![root.clone(), fwd("B", "LibX", "A")];
        let chain = forward_chain(&graph, &root);
        assert_eq!(
            targets(&chain),
            vec!["LibX!B".to_string(), "LibX!A".to_string()]
        );
    }

    #[test]
    fn a_self_forward_stops_at_the_root() {
        let root = fwd("A", "LibX", "A");
        let graph = vec![root.clone()];
        let chain = forward_chain(&graph, &root);
        assert_eq!(targets(&chain), vec!["LibX!A".to_string()]);
    }

    #[test]
    fn the_walk_stops_at_max_hops_past_the_root_target() {
        // F0 -> F1 -> ... -> F7: the root target F1 plus MAX_HOPS more hops.
        let graph: Vec<Forwarder> = (0..8)
            .map(|i| fwd(&format!("F{i}"), "LibY", &format!("F{}", i + 1)))
            .collect();
        let chain = forward_chain(&graph, &graph[0]);
        assert_eq!(chain.len(), MAX_HOPS + 1);
        assert_eq!(
            landing_symbol(&chain),
            Some(format!("F{}", MAX_HOPS + 1).as_str())
        );
    }

    #[test]
    fn an_empty_chain_has_no_landing() {
        assert_eq!(landing_symbol(&[]), None);
    }

    #[test]
    fn non_pe_bytes_have_no_forwarders() {
        assert!(name_forwarders(b"\x7fELF\x02\x01\x01\x00").is_empty());
        assert!(name_forwarders(&[]).is_empty());
    }

    #[test]
    fn a_slot_is_renamed_to_the_landing_symbol_of_its_chain() {
        let graph = vec![fwd("Foo", "LibB", "Bar"), fwd("Bar", "LibC", "Baz")];
        let slots = vec![(0x10, "Foo".to_string())];
        assert_eq!(
            landing_renames(&graph, &slots),
            vec![(0x10, "Baz".to_string())]
        );
    }

    #[test]
    fn a_slot_whose_chain_lands_on_its_own_name_is_not_renamed() {
        let graph = vec![fwd("Foo", "LibX", "Foo")];
        let slots = vec![(0x10, "Foo".to_string())];
        assert!(landing_renames(&graph, &slots).is_empty());
    }

    #[test]
    fn a_slot_without_an_in_image_forwarder_is_not_renamed() {
        let graph = vec![fwd("Other", "LibB", "Bar")];
        let slots = vec![(0x10, "Foo".to_string())];
        assert!(landing_renames(&graph, &slots).is_empty());
    }
}
