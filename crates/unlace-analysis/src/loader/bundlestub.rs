//! (unlace `followframeworks`) The function an import stub of a Mach-O
//! enters, found in the image beside it that exports the symbol.
//!
//! An app's code calls into its own frameworks through `__stubs` entries,
//! and each import names its library by install name
//! (`@rpath/Net.framework/Net`). An `.app` bundle ships those frameworks in
//! its `Frameworks/` directory, which the executable's `LC_RPATH`
//! (`@executable_path/Frameworks`) points at, so the stub's target is a file
//! on disk next to the binary. [`follow`] resolves a stub address to that
//! file and to the address the file exports the symbol at, expanding
//! `@rpath`, `@executable_path` and `@loader_path` against the binary's
//! directory and, for a framework inside a bundle, the bundle's.

use std::path::{Path, PathBuf};

use object::read::{Object, ObjectSymbol};

use crate::loader::format::{ImportSymKind, resolve_imports};

/// Where an import stub leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StubTarget {
    /// The symbol the stub binds (`_$s3Net6ClientC4sendyyF`).
    pub symbol: String,
    /// The install name the binary imports it from.
    pub install_name: String,
    /// The image on disk that exports it.
    pub path: PathBuf,
    /// The address it exports the symbol at.
    pub addr: u64,
}

/// Why an import stub was not followed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missed {
    /// `addr` is no import stub of a Mach-O.
    NotAStub,
    /// No image beside the binary exports the stub's symbol.
    NotBeside {
        symbol: String,
        install_name: String,
    },
}

/// The import stub at `addr` of the Mach-O at `binary`, followed into the
/// image beside it that exports the symbol. The library is the one the
/// symbol table names for the import; when it names none (a chained-fixup
/// bind keeps no library), every `@rpath` dependency is tried, the framework
/// named after a Swift symbol's module first.
pub fn follow(binary: &Path, addr: u64) -> Result<StubTarget, Missed> {
    let bytes = std::fs::read(binary).map_err(|_| Missed::NotAStub)?;
    let file = object::File::parse(&*bytes).map_err(|_| Missed::NotAStub)?;
    if file.format() != object::BinaryFormat::MachO {
        return Err(Missed::NotAStub);
    }
    let bare = resolve_imports(&file, &bytes)
        .into_iter()
        .find(|s| s.kind == ImportSymKind::Import && s.addr == addr)
        .and_then(|s| String::from_utf8(s.name).ok())
        .or_else(|| {
            crate::loader::stubbinds::stub_bind_symbols(&file, &bytes)
                .into_iter()
                .find(|(a, _)| *a == addr)
                .map(|(_, n)| n)
        })
        .ok_or(Missed::NotAStub)?;
    let named = file.imports().ok().and_then(|imports| {
        imports.into_iter().find_map(|i| {
            let name = std::str::from_utf8(i.name()).ok()?;
            (name == bare || name.strip_prefix('_') == Some(bare.as_str())).then(|| {
                Some((
                    name.to_string(),
                    std::str::from_utf8(i.library()).ok()?.to_string(),
                ))
            })?
        })
    });
    let (symbol, library) = match named {
        Some((symbol, library)) => (symbol, Some(library).filter(|l| !l.is_empty())),
        None => (format!("_{bare}"), None),
    };
    let deps = crate::loader::macho_dylibs::dependencies(&bytes);
    let is_executable = file.kind() == object::ObjectKind::Executable;
    let mut libraries: Vec<String> = match &library {
        Some(l) => vec![l.clone()],
        None => deps.dylibs.iter().map(|d| d.name.clone()).collect(),
    };
    if let Some(module) = swift_module(&bare) {
        let framework = format!("/{module}.framework/");
        libraries.sort_by_key(|l| !l.contains(&framework));
    }
    for install_name in &libraries {
        for path in candidates(binary, is_executable, install_name, &deps.rpaths) {
            if let Some(addr) = exported(&path, &symbol) {
                return Ok(StubTarget {
                    symbol,
                    install_name: install_name.clone(),
                    path,
                    addr,
                });
            }
        }
    }
    Err(Missed::NotBeside {
        symbol,
        install_name: library.unwrap_or_default(),
    })
}

/// The module a Swift symbol is mangled in (`$s3Net6ClientC…` → `Net`).
fn swift_module(symbol: &str) -> Option<&str> {
    let rest = symbol
        .trim_start_matches('_')
        .strip_prefix("$s")
        .or_else(|| symbol.trim_start_matches('_').strip_prefix("$S"))?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let len: usize = rest[..digits].parse().ok()?;
    rest.get(digits..digits + len)
}

/// The files `install_name` may name for the image at `binary`.
pub fn candidates(
    binary: &Path,
    is_executable: bool,
    install_name: &str,
    rpaths: &[String],
) -> Vec<PathBuf> {
    let loader_dir = binary.parent().unwrap_or(Path::new("."));
    // The main executable of the bundle `binary` lies in: itself, else the
    // `.app` directory a framework sits under.
    let executable_dir = if is_executable {
        Some(loader_dir.to_path_buf())
    } else {
        loader_dir
            .ancestors()
            .find(|d| d.extension().is_some_and(|e| e == "app"))
            .map(Path::to_path_buf)
    };
    let expand = |p: &str| -> Option<PathBuf> {
        if let Some(rest) = p.strip_prefix("@loader_path") {
            Some(join(loader_dir, rest))
        } else if let Some(rest) = p.strip_prefix("@executable_path") {
            executable_dir.as_deref().map(|d| join(d, rest))
        } else {
            None
        }
    };
    let mut out = Vec::new();
    if let Some(rest) = install_name.strip_prefix("@rpath") {
        for r in rpaths {
            if let Some(dir) = expand(r) {
                out.push(join(&dir, rest));
            }
        }
        // A bundle's frameworks, whatever the rpaths say.
        if let Some(dir) = &executable_dir {
            out.push(join(&dir.join("Frameworks"), rest));
        }
    } else if let Some(p) = expand(install_name) {
        out.push(p);
    }
    out.dedup();
    out.retain(|p| p.is_file());
    out
}

fn join(dir: &Path, rest: &str) -> PathBuf {
    dir.join(rest.trim_start_matches('/'))
}

/// The address the Mach-O at `path` exports `symbol` at.
fn exported(path: &Path, symbol: &str) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let file = object::File::parse(&*bytes).ok()?;
    if let Some(e) = file
        .exports()
        .unwrap_or_default()
        .into_iter()
        .find(|e| e.name() == symbol.as_bytes())
    {
        return Some(e.address());
    }
    if let Some(s) = file
        .symbols()
        .find(|s| s.is_definition() && s.name_bytes().ok() == Some(symbol.as_bytes()))
    {
        return Some(s.address());
    }
    crate::loader::macho_trie::exports(&file, &[])
        .into_iter()
        .find(|e| {
            e.kind == crate::loader::macho_trie::ExportKind::Regular && e.name == symbol.as_bytes()
        })
        .map(|e| e.addr)
}

#[cfg(test)]
mod tests;
