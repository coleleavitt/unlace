//! `--follow-images N` on an app bundle: `decompile`, `disassemble` and `map`
//! of an import stub of a Mach-O go to the function the stub enters, in the
//! framework beside the binary that exports it
//! ([`unlace_analysis::loader::bundlestub`]). A note on stderr says where;
//! `--follow-images 0` keeps the stub.

use std::path::Path;

use unlace_analysis::loader::bundlestub::{Missed, follow};
use unlace_analysis::loader::dyldcache::is_dyld_cache_file;

fn address(token: &str) -> Option<u64> {
    let digits = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))?;
    u64::from_str_radix(digits, 16).ok()
}

/// Rewrite `<binary> <stub address>` to the framework and the address it
/// exports the stub's symbol at.
pub(crate) fn apply(sub: &str, argv: &mut [String], limit: usize) {
    if limit == 0 || !matches!(sub, "decompile" | "disassemble" | "map") {
        return;
    }
    let Some(bi) = argv
        .iter()
        .position(|a| !a.starts_with('-') && Path::new(a).is_file())
    else {
        return;
    };
    let binary = Path::new(&argv[bi]);
    if is_dyld_cache_file(binary) {
        return;
    }
    let Some(addr) = argv.get(bi + 1).and_then(|a| address(a)) else {
        return;
    };
    let target = match follow(binary, addr) {
        Ok(t) => t,
        Err(Missed::NotAStub) => return,
        Err(Missed::NotBeside {
            symbol,
            install_name,
        }) => {
            let from = if install_name.is_empty() {
                String::new()
            } else {
                format!(" from {install_name}")
            };
            eprintln!(
                "[unlace] {addr:#x} is a stub for {symbol}{from}, which no image beside \
                 {} exports; decompiling the stub",
                binary.display()
            );
            return;
        }
    };
    eprintln!(
        "[unlace] {addr:#x} is a stub for {} from {}; following it into {} at {:#x} \
         (--follow-images 0 keeps the stub)",
        target.symbol,
        target.install_name,
        target.path.display(),
        target.addr
    );
    argv[bi] = target.path.display().to_string();
    argv[bi + 1] = format!("{:#x}", target.addr);
}
