//! Call-site prototypes: the declaration one call instruction is decompiled
//! against, shared by the console's `override prototype` and the `--assert`
//! directive `callproto [<func>::]<callsite> <C declaration>`.
//!
//! The declaration is the grammar `prototype` takes, naming no calling
//! convention but the default one (under any name the compiler spec gives it),
//! which the call is laid out under. Each parameter may be followed by
//! `@<storage>` in the spelling `param` takes (`RDI`, `%RDI`,
//! `[stack,-0x18,8]`), a register name in any case, or IDA's location syntax
//! in angle brackets (`<edx:eax>`, `<^8>`, `idaproto::location`); a
//! `@<storage>` after the parameter list places the return value. A parameter
//! without one is placed by the default convention around those that have one.

use unlace_base::address::Address;
use unlace_decomp::fspec::{ParameterPieces, PrototypePieces, parameter_pieces_flags};
use unlace_decomp::funcdata::Funcdata;

use crate::engine::ConsoleProgram;
use crate::grammar::DataOrg;

/// The console's answer for a call-site prototype at an address no call is at.
pub(crate) const NO_CALL: &str = "No call is made at this address";

/// Where one `@<storage>` annotation was written.
#[derive(Debug, PartialEq)]
pub(crate) enum Place {
    Param(usize),
    Return,
}

/// Parse a call-site declaration into the pieces a prototype override carries.
pub(crate) fn parse(prog: &ConsoleProgram, decl: &str) -> Result<PrototypePieces, String> {
    let models = crate::assertions::model_names(prog);
    let ida = crate::idaproto::read(prog, decl)?;
    let prepared = crate::idaproto::prepare(prog, &ida)?;
    let (text, storage) = split_storage(&prepared)?;
    let (addr_size, word_size) = prog.arch().data_org();
    let org = DataOrg {
        addr_size,
        word_size,
    };
    let text = text.trim();
    let text = if text.ends_with(';') {
        text.to_string()
    } else {
        format!("{text};")
    };
    let (mut pieces, model) =
        crate::grammar::parse_protopieces_with_model(&text, prog.arch().types(), org, &models)
            .map_err(|e| e.explain().to_string())?;
    crate::idaproto::check_by_value(&pieces)?;
    let arch = prog.arch();
    let is_default = |name: &str| {
        arch.default_fp().is_some_and(|d| {
            d.get_name() == name
                || arch.get_model(name).is_some_and(|m| {
                    m.is_compatible(d) && m.has_this_pointer() == d.has_this_pointer()
                })
        })
    };
    if !model.is_empty() && !is_default(&model) {
        return Err(format!(
            "a call-site prototype is laid out under the default calling convention and \
             cannot name {model}; place its parameters with @<storage>"
        ));
    }
    place_storage(prog, &mut pieces, storage)?;
    Ok(pieces)
}

/// Lock each `@<storage>` annotation onto the parameter or return it follows.
pub(crate) fn place_storage(
    prog: &ConsoleProgram,
    pieces: &mut PrototypePieces,
    storage: Vec<(Place, String)>,
) -> Result<(), String> {
    for (place, token) in storage {
        let type_ = match place {
            Place::Param(slot) => pieces
                .intypes
                .get(slot)
                .cloned()
                .ok_or_else(|| format!("@{token} follows no parameter"))?,
            Place::Return => pieces
                .outtype
                .clone()
                .filter(|t| t.get_size() > 0)
                .ok_or_else(|| format!("@{token} places a void return"))?,
        };
        let addr = storage_address(prog, &token, type_.get_size())?;
        match place {
            Place::Param(slot) => {
                pieces.input_storage.push((
                    slot as i32,
                    ParameterPieces {
                        addr,
                        type_: Some(type_),
                        flags: parameter_pieces_flags::TYPELOCK | parameter_pieces_flags::NAMELOCK,
                    },
                ));
            }
            Place::Return => {
                pieces.output_storage = Some(ParameterPieces {
                    addr,
                    type_: Some(type_),
                    flags: parameter_pieces_flags::TYPELOCK,
                });
            }
        }
    }
    Ok(())
}

/// The address one `@` storage token names for a value of `size` bytes. A bare
/// name is a register of the target, found whatever its case; one the target
/// lacks is an error rather than a register-space offset.
fn storage_address(prog: &ConsoleProgram, token: &str, size: i32) -> Result<Address, String> {
    if let Some(loc) = token.strip_prefix('<').and_then(|t| t.strip_suffix('>')) {
        return crate::idaproto::location(prog, loc, size);
    }
    let name = token.strip_prefix('%').unwrap_or(token);
    if crate::assertsyntax::normalize_storage(name) != name {
        let reg = crate::idaproto::find_register(prog, name)
            .ok_or_else(|| format!("@{token}: no register of that name on this target"))?;
        let space = reg
            .space
            .ok_or_else(|| format!("@{token}: no register of that name on this target"))?;
        return Ok(Address::new(space, reg.offset));
    }
    let token = crate::assertsyntax::normalize_storage(token);
    let mut stream = crate::interface::CommandStream::new(&token);
    let (addr, _) = crate::ifacedecomp::parse_machaddr(prog, &mut stream, false)?;
    Ok(addr)
}

/// Is a call made by the instruction at `callpoint`?
pub(crate) fn has_call_at(fd: &Funcdata, callpoint: &Address) -> bool {
    (0..fd.num_calls()).any(|i| {
        fd.obank()
            .get(fd.get_call_specs(i).get_op())
            .is_some_and(|op| op.get_addr() == callpoint)
    })
}

/// Separate the `@<storage>` annotations from the C declaration they sit in.
pub(crate) fn split_storage(decl: &str) -> Result<(String, Vec<(Place, String)>), String> {
    let bytes = decl.as_bytes();
    let mut open = None;
    let mut depth = 0usize;
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'(' => {
                if depth == 0 {
                    open = Some(i);
                }
                depth += 1;
            }
            b')' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or("unbalanced ')' in declaration")?
            }
            _ => {}
        }
    }
    let mut text = String::with_capacity(decl.len());
    let mut storage: Vec<(Place, String)> = Vec::new();
    let mut slot = 0usize;
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b != b'@' {
            match b {
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b',' if depth == 1 && open.is_some_and(|o| i > o) => slot += 1,
                _ => {}
            }
            text.push(b as char);
            i += 1;
            continue;
        }
        let place = match open {
            Some(o) if i > o && depth == 1 => Place::Param(slot),
            Some(o) if i > o && depth == 0 => Place::Return,
            _ => return Err("@<storage> must follow a parameter or the parameter list".into()),
        };
        if storage.iter().any(|(p, _)| *p == place) {
            return Err("one @<storage> per parameter".into());
        }
        i += 1;
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        let start = i;
        if let Some(close) = match bytes.get(i) {
            Some(b'[') => Some(b']'),
            Some(b'<') => Some(b'>'),
            _ => None,
        } {
            while i < bytes.len() && bytes[i] != close {
                i += 1;
            }
            i = (i + 1).min(bytes.len());
        } else {
            while i < bytes.len() && !matches!(bytes[i], b' ' | b',' | b')' | b';') {
                i += 1;
            }
        }
        if start == i {
            return Err("@ needs a storage location".into());
        }
        storage.push((place, decl[start..i].to_string()));
    }
    Ok((text, storage))
}

#[cfg(test)]
mod tests;
