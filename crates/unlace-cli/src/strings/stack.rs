//! `unlace strings --stack`: the strings a function builds with constant stores.
//!
//! Such a string is in no section, so the inventory scan cannot see it; the
//! `stackstring` passes recover it while they decompile. This decompiles every
//! defined function with the option on and reports what each function's passes
//! recorded: the text, the address of its first store, whether it was built in
//! the frame (`stack`), through a pointer (`stored`) or into a global array
//! (`global`), and the function.

use unlace_console::decompile_step::{DecompileSeed, decompile_one};
use unlace_console::engine::EntryProvenance;
use unlace_decomp::storestring::{FuncdataStackstringExt, StringSite};

use crate::decompile_all::{Args, DriverDefaults, load_program};

/// One string a function built in place.
pub(super) struct Built {
    pub addr: u64,
    pub text: String,
    pub char_len: usize,
    pub byte_len: u32,
    pub nul_terminated: bool,
    pub encoding: &'static str,
    pub width: i32,
    pub kind: &'static str,
    pub function: (u64, String),
}

/// The wire name of an element width, as `--encoding` spells it.
fn encoding(width: i32, text: &str) -> &'static str {
    match width {
        2 => "utf16",
        4 => "utf32",
        _ if text.is_ascii() => "ascii",
        _ => "utf8",
    }
}

/// Decompile every defined function of `load`'s binary with `stackstring` on
/// and collect the strings each built.
pub(super) fn built_strings(mut load: Args) -> Result<Vec<Built>, String> {
    if !load.options.iter().any(|(n, _)| n == "stackstring") {
        load.options.push(("stackstring".into(), "on".into()));
    }
    let mut prog = load_program(&load, DriverDefaults::Decompile)?;
    let entries = prog.function_entries_canonical();
    let mut out = Vec::new();
    for e in entries {
        if e.provenance == EntryProvenance::UndefinedExternal {
            continue;
        }
        let step = decompile_one(
            prog.arch_mut(),
            &e.name,
            e.addr.clone(),
            i32::try_from(e.size).unwrap_or(0),
            &DecompileSeed::plain(&[], &[]),
            &[],
        );
        let Ok(fd) = step.result else { continue };
        let entry = e.addr.get_offset();
        let mut found = fd.stack_strings();
        found.sort_by_key(|s| (s.first_store, s.start));
        for s in found {
            let char_len = s.text.chars().count();
            let body = if s.width == 1 {
                s.text.len()
            } else {
                char_len * s.width as usize
            };
            out.push(Built {
                addr: s.first_store,
                encoding: encoding(s.width, &s.text),
                char_len,
                byte_len: s.size.max(0) as u32,
                nul_terminated: (s.size as usize) > body,
                text: s.text,
                width: s.width,
                kind: match s.site {
                    StringSite::Frame => "stack",
                    StringSite::Pointer => "stored",
                    StringSite::Global => "global",
                },
                function: (entry, e.name.clone()),
            });
        }
    }
    Ok(out)
}
