//! Shared argument consumption for the CLI's command-specific parsers.

pub(crate) fn take_value(argv: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    let value = argv
        .get(*i + 1)
        .ok_or_else(|| format!("{flag} requires a value"))?;
    *i += 1;
    Ok(value.clone())
}

/// Remove every `FLAG VALUE` and `FLAG=VALUE` from `argv`, wherever they stand,
/// and return the last value.
fn take_global(argv: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    let mut last = None;
    let mut i = 0;
    while i < argv.len() {
        if argv[i] == flag {
            let value = argv
                .get(i + 1)
                .cloned()
                .ok_or_else(|| format!("{flag} requires a value"))?;
            argv.drain(i..i + 2);
            last = Some(value);
        } else if let Some(value) = argv[i].strip_prefix(flag).and_then(|v| v.strip_prefix('=')) {
            last = Some(value.to_string());
            argv.remove(i);
        } else {
            i += 1;
        }
    }
    Ok(last)
}

/// Remove a global `--image NAME` from `argv` and record it as an invocation
/// variable ([`crate::loadtime::invocation`]), which the loader reads to
/// rebuild that image when the input is a dyld shared cache. Every subcommand
/// and every subprocess it spawns reads the same value.
pub(crate) fn take_global_image(argv: &mut Vec<String>) -> Result<(), String> {
    if let Some(name) = take_global(argv, "--image")? {
        crate::loadtime::set_invocation_var(unlace_decomp::dyldcache::DYLDIMAGE_ENV, &name);
    }
    Ok(())
}

/// Remove a global `--noret-rules FILE` from `argv` and record it as an
/// invocation variable ([`crate::loadtime::invocation`]): the user rename-rule
/// file of the no-return pass, tried before the shipped rules.
pub(crate) fn take_global_noret_rules(argv: &mut Vec<String>) -> Result<(), String> {
    if let Some(file) = take_global(argv, "--noret-rules")? {
        crate::loadtime::set_invocation_var(unlace_decomp::loadoptions::NORET_RULES_ENV, &file);
    }
    Ok(())
}

pub(crate) fn report(result: Result<i32, String>) -> i32 {
    match result {
        Ok(status) => status,
        Err(error) => {
            eprintln!("error: {error}");
            2
        }
    }
}

pub(crate) fn take_option(argv: &[String], i: &mut usize) -> Result<(String, String), String> {
    if *i + 2 >= argv.len() {
        return Err("--option requires NAME VALUE".into());
    }
    let name = &argv[*i + 1];
    crate::optname::check(name)?;
    let value = &argv[*i + 2];
    if name == "kernelcache" {
        unlace_decomp::kernelcache::parse_kernelcache(value)
            .map_err(|e| format!("option kernelcache: {}", e.explain()))?;
    }
    *i += 2;
    Ok((name.clone(), value.clone()))
}

#[cfg(test)]
mod tests;
