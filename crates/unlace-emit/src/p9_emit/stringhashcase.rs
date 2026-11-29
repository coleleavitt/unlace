//! (unlace `stringhashcase`) Name the string a switch case constant hashes to, in a comment
//! after the label.
//!
//! A switch on a string compiles to `switch (hash(s))`, so each case prints a bare hash. With the
//! option on, a case constant that is the hash of a string in the binary's string table
//! ([`Architecture::string_hash_pool`]) prints as `case 0x...: /* "text" */`. The case value and
//! the code are unchanged; the match is a guess until the discriminator loop is recognised.

use crate::architecture::Architecture;

/// How `option stringhashcase` annotates a case label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StringHashCase {
    /// Print the case constant alone.
    #[default]
    Off,
    /// Append a comment naming the string the constant hashes to.
    On,
}

impl crate::optionset::UnlaceOption for StringHashCase {
    const NAME: &'static str = "stringhashcase";
    crate::unlace_option_id!();

    fn unset() -> Self {
        StringHashCase::Off
    }

    fn shipped() -> Self {
        StringHashCase::Off
    }

    fn parse(value: &str) -> unlace_base::error::UnlaceResult<(Self, String)> {
        let mode = match value {
            "off" => StringHashCase::Off,
            "on" => StringHashCase::On,
            other => {
                return Err(unlace_base::error::UnlaceError::parse(format!(
                    "Unknown stringhashcase value: {other} (expected on|off)"
                )));
            }
        };
        Ok((mode, format!("String-hash case labels set to {value}")))
    }
}

/// The comment that follows the case label `value`, when `option stringhashcase` is on and the
/// binary's string table names a string that hashes to `value`. `None` otherwise, so the label
/// prints exactly as it did before the option existed.
pub fn label_comment(arch: &Architecture, value: u64) -> Option<String> {
    if arch.unlace_options.get::<StringHashCase>() != StringHashCase::On {
        return None;
    }
    let text = arch.string_hash_pool.get(&value)?;
    // `*/` would end the comment early; escape it so the text stays one comment.
    let quoted = format!("{text:?}").replace("*/", "*\\/");
    Some(format!("/* {quoted} */"))
}
