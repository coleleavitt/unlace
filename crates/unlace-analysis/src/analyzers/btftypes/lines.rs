//! (unlace `btflines`) Source-line comments from an eBPF object's `.BTF.ext`
//! line-info table: each instruction's `file:line` as an instruction comment,
//! the BPF counterpart of `dwarf_lines`.
//!
//! Each line record names an instruction by its byte offset in a section, and
//! its line number sits in the high bits of `line_col` (the low 10 bits are the
//! column). The owning function is the last function-info record at or before
//! the instruction in the same section; a record with no owner is skipped.
//!
//! Default-OFF (`--option btf_lines on`): it adds comment lines to the output.

use object::{Object, ObjectSection};

use crate::pass::{AnalysisCtx, AnalysisOutput, AnalysisPass, CommentFact, Phase};

/// The option id, gated through `analysis_pass_enabled`.
pub const ID: &str = "btf_lines";

pub struct BtfLinesPass;

impl AnalysisPass for BtfLinesPass {
    fn phase(&self) -> Phase {
        Phase::P1
    }

    fn id(&self) -> &'static str {
        ID
    }

    fn run(&self, ctx: &AnalysisCtx) -> AnalysisOutput {
        let mut out = AnalysisOutput::default();
        let Ok(Some(btf)) = crate::loader::btf::from_file(ctx.file) else {
            return out;
        };
        let Ok(Some(ext)) = crate::loader::btf::ext::from_file(ctx.file) else {
            return out;
        };
        for lines in &ext.line_info {
            let Some(sec_name) = btf.name(lines.sec_name_off) else {
                continue;
            };
            let Some(section) = ctx.file.section_by_name(sec_name) else {
                continue;
            };
            let base = section.address();
            let mut starts: Vec<u32> = ext
                .func_info
                .iter()
                .filter(|f| f.sec_name_off == lines.sec_name_off)
                .flat_map(|f| f.records.iter().map(|r| r.insn_off))
                .collect();
            starts.sort_unstable();
            for rec in &lines.records {
                let line = rec.line_col >> 10;
                if line == 0 {
                    continue;
                }
                // The last function starting at or before this instruction.
                let idx = starts.partition_point(|&s| s <= rec.insn_off);
                let Some(&func_off) = idx.checked_sub(1).and_then(|i| starts.get(i)) else {
                    continue;
                };
                let Some(file) = btf.name(rec.file_name_off) else {
                    continue;
                };
                out.comments.push(CommentFact {
                    func_addr: base + u64::from(func_off),
                    addr: base + u64::from(rec.insn_off),
                    text: format!("{file}:{line}"),
                });
            }
        }
        out
    }
}
