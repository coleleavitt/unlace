//! (unlace `peforwardnames`) Annotate a reference to a PE import slot whose
//! imported name an in-image forwarder re-points: each such reference gets the
//! comment `forwarded to <landing symbol>`.
//!
//! Default off (`--option peforwardnames on`). Reads the Listing reference model,
//! so it does nothing without `--option listing on`. It never renames the slot or
//! moves a symbol between scopes; the landing name is a comment only, because the
//! database has no re-home for a symbol the loader already committed. It fires
//! only when the analysed image itself exports the imported name as a name
//! forwarder, so it is rare on ordinary PE files.

use crate::loader::format::ImportSymKind;
use crate::pass::{AnalysisCtx, AnalysisOutput, AnalysisPass, CommentFact, Phase};

pub struct PeForwardNamesPass;

impl AnalysisPass for PeForwardNamesPass {
    fn phase(&self) -> Phase {
        Phase::P1
    }

    fn id(&self) -> &'static str {
        "peforwardnames"
    }

    fn run(&self, ctx: &AnalysisCtx) -> AnalysisOutput {
        let mut out = AnalysisOutput::default();
        let Some(listing) = ctx.listing else {
            return out;
        };
        if ctx.file.format() != object::BinaryFormat::Pe || !listing.has_refs() {
            return out;
        }
        let graph = crate::loader::peforward::name_forwarders(ctx.bytes);
        if graph.is_empty() {
            return out;
        }
        let slots: Vec<(u64, String)> =
            crate::loader::pe_iat::resolve_pe_imports(ctx.file, ctx.bytes)
                .into_iter()
                .filter(|s| matches!(s.kind, ImportSymKind::Import))
                .map(|s| (s.addr, String::from_utf8_lossy(&s.name).into_owned()))
                .collect();
        for (slot, landing) in crate::loader::peforward::landing_renames(&graph, &slots) {
            for reference in listing.refs_to(slot) {
                let Some(func) = listing.function_containing(reference.from) else {
                    continue;
                };
                out.comments.push(CommentFact {
                    func_addr: func.entry,
                    addr: reference.from,
                    text: format!("forwarded to {landing}"),
                });
            }
        }
        out
    }
}
