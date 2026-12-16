//! Files the CLI writes for itself in the shared temporary directory (an unwrapped image, an
//! `--assert @FILE`). Each gets a fresh random name, is created exclusively (an existing file or
//! symlink at that name is never opened) and is readable by its owner only.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Write `bytes` to a new private file named `<prefix>-<input file name>-<random>.<ext>` in the
/// temporary directory and return its path; the caller removes it.
pub(crate) fn write(prefix: &str, input: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    write_in(&std::env::temp_dir(), prefix, input, ext, bytes)
}

pub(crate) fn write_in(
    dir: &Path,
    prefix: &str,
    input: &str,
    ext: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    let stem = Path::new(input)
        .file_name()
        .map_or("input".into(), |n| n.to_string_lossy().to_string());
    let mut file = tempfile::Builder::new()
        .prefix(&format!("{prefix}-{stem}-"))
        .suffix(&format!(".{ext}"))
        .tempfile_in(dir)
        .map_err(|e| {
            format!(
                "could not create a temporary file in {}: {e}",
                dir.display()
            )
        })?;
    file.write_all(bytes)
        .and_then(|()| file.flush())
        .map_err(|e| format!("could not write {}: {e}", file.path().display()))?;
    let (_, path) = file
        .keep()
        .map_err(|e| format!("could not keep {}: {e}", e.file.path().display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests;
