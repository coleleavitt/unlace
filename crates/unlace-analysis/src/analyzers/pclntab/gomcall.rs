//! Identify the Go scheduler entry whose caller can resume on AMD64 ELF.

use object::{Architecture, BinaryFormat, Object};

use crate::listing::Listing;
use crate::pass::AnalysisCtx;

use super::{exec_end, recover_go_table};

pub(crate) fn resuming_entry(ctx: &AnalysisCtx<'_>, listing: &Listing) -> Option<u64> {
    mcall_entry(ctx.arch, ctx.file)
        .filter(|&entry| exec_end(listing.exec_ranges(), entry).is_some())
}

/// `runtime.mcall` of a Go AMD64 ELF image. It switches to the scheduler stack
/// and never returns there, but its caller resumes when the goroutine is
/// scheduled again, so it is not a no-return function.
pub(crate) fn mcall_entry(
    arch: &unlace_decomp::architecture::Architecture,
    file: &object::File,
) -> Option<u64> {
    if !arch.source_lang_detected.is_go()
        || file.format() != BinaryFormat::Elf
        || file.architecture() != Architecture::X86_64
    {
        return None;
    }
    let (functions, _) = recover_go_table(file);
    let mut entries = functions
        .iter()
        .filter(|function| function.name == "runtime.mcall");
    let entry = entries.next()?.addr;
    if entries.next().is_some()
        || functions
            .iter()
            .filter(|function| function.addr == entry)
            .count()
            != 1
    {
        return None;
    }
    Some(entry)
}
