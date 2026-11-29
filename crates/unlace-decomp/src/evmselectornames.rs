//! (unlace `evmselectors`) Name each Solidity dispatcher entry from a signature list.
//!
//! Option value `on` names the entries with the built-in ERC-20 and ERC-721 signatures;
//! a path names a TOML file whose `signatures = ["name(args)", ...]` array is read first, the
//! built-in list after. The dispatcher's `PUSH4 <selector>; EQ; PUSH <target>; JUMPI` rows are
//! found by `unlace_lift::evmselectors::dispatch_entries`, and each entry whose selector matches
//! a listed signature gets a warning at its `JUMPI`. Default off; inert unless the image has an
//! `evmstack` space.

use std::path::Path;
use std::rc::Rc;

use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_lift::evmselectors::{COMMON_SIGNATURES, dispatch_entries, name_dispatch_entries};

use crate::architecture::Architecture;
use crate::funcdata::Funcdata;

/// The option value: whether the dispatcher is named, and the signatures a file added.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EvmSelectorNames {
    /// `false` for `off` (the shipped default).
    pub enabled: bool,
    /// Signatures read from the option's TOML file, matched before the built-in list.
    pub signatures: Vec<String>,
}

impl unlace_middle::optionset::UnlaceOption for EvmSelectorNames {
    const NAME: &'static str = "evmselectors";
    unlace_middle::unlace_option_id!();

    fn unset() -> Self {
        Self::default()
    }

    fn shipped() -> Self {
        Self::default()
    }

    fn parse(value: &str) -> UnlaceResult<(Self, String)> {
        parse_value(value)
    }
}

/// Parse `off`, `on` or a TOML file path; a file is read and checked here, so a bad file is
/// an option error rather than a silent miss at every function.
fn parse_value(value: &str) -> UnlaceResult<(EvmSelectorNames, String)> {
    let value = value.trim();
    match value {
        "" => Err(UnlaceError::parse(
            "Must specify off, on or a TOML file path",
        )),
        "off" => Ok((
            EvmSelectorNames::default(),
            "EVM dispatcher names off".to_string(),
        )),
        "on" => Ok((
            EvmSelectorNames {
                enabled: true,
                signatures: Vec::new(),
            },
            "EVM dispatcher names set to the built-in ERC-20/721 signatures".to_string(),
        )),
        path => {
            let signatures = read_signature_file(Path::new(path))?;
            let count = signatures.len();
            Ok((
                EvmSelectorNames {
                    enabled: true,
                    signatures,
                },
                format!("EVM dispatcher names set from {path} ({count} signatures)"),
            ))
        }
    }
}

/// The `signatures` array of a TOML file, each a canonical `name(types)` string.
fn read_signature_file(path: &Path) -> UnlaceResult<Vec<String>> {
    let shown = path.display();
    let text = std::fs::read_to_string(path)
        .map_err(|e| UnlaceError::parse(format!("cannot read {shown}: {e}")))?;
    let table: toml::Table = text
        .parse()
        .map_err(|e| UnlaceError::parse(format!("{shown}: {e}")))?;
    let list = table
        .get("signatures")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            UnlaceError::parse(format!(
                "{shown}: expected signatures = [\"name(args)\", ...]"
            ))
        })?;
    list.iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| UnlaceError::parse(format!("{shown}: signatures must be strings")))
        })
        .collect()
}

/// Warn at each dispatcher `JUMPI` whose selector a listed signature names. Reads the code
/// image once per function (the decode is linear), and skips a warning already buffered.
pub fn seed(arch: &Architecture, fd: &mut Funcdata) {
    let names = arch.unlace_options.get::<EvmSelectorNames>();
    if !names.enabled {
        return;
    }
    let manage = arch.manage();
    if manage.get_space_by_name("evmstack").is_none() {
        return;
    }
    let Some(space) = manage.get_default_code_space() else {
        return;
    };
    let space = Rc::clone(space);
    let loader = arch.translate().loader_rc();
    let Some(code) = unlace_lift::evmcalls::read_code(manage, &loader) else {
        return;
    };
    let mut signatures: Vec<&str> = names.signatures.iter().map(String::as_str).collect();
    signatures.extend_from_slice(COMMON_SIGNATURES);
    let entries = dispatch_entries(&code);
    for named in name_dispatch_entries(&entries, &signatures) {
        let Some(signature) = named.signature else {
            continue;
        };
        let selector: String = named
            .entry
            .selector
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let text = format!("evmselectors: 0x{selector} dispatches to {signature}");
        let addr = unlace_base::address::Address::new(Rc::clone(&space), named.entry.jumpi);
        let already = unlace_lift::honestgaps::is_pending(
            fd.pending_comments_ref(),
            crate::architecture::comment_type::warning,
            &addr,
            &text,
        );
        if !already {
            fd.warning(&text, &addr);
        }
    }
}
