//! (unlace `swiftasync`) The Swift `async` functions the load split into chains
//! of partial functions, kept on the architecture so a front end can select a
//! whole chain (`option asyncchain`).

use std::collections::BTreeMap;

/// Each chain's pieces, entry first, then its resume partials in resume
/// order; and the entry of each piece's chain. An
/// [`ArchTable`](crate::archstate::ArchTable) on the architecture.
#[derive(Default)]
pub struct AsyncChains {
    pub chains: BTreeMap<u64, Vec<u64>>,
    pub root_of: BTreeMap<u64, u64>,
}
crate::unlace_arch_table!(AsyncChains);

impl AsyncChains {
    pub fn insert(&mut self, pieces: Vec<u64>) {
        let Some(&root) = pieces.first() else {
            return;
        };
        for &p in &pieces {
            self.root_of.insert(p, root);
        }
        self.chains.insert(root, pieces);
    }

    /// The pieces of the chain `addr` belongs to, in order.
    pub fn chain_of(&self, addr: u64) -> Option<&[u64]> {
        self.chains.get(self.root_of.get(&addr)?).map(Vec::as_slice)
    }
}
