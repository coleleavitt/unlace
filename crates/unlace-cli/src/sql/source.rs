//! What `unlace sql` reads: the database behind its input, synced first.
//!
//! - a binary: its project file (`--project FILE`, else `<binary>.unlace` beside it, else
//!   `<cache>/unlace/projects/<sha256>.unlace` when the directory is not writable), created
//!   when missing; the sync writes the analysis tables when they do not come from this build,
//!   options and overrides (`decompile_all::sync_analysis_tables`);
//! - a project file: the same, for the binary it is bound to when that file is still there;
//! - an IDA database: `idb export-sqlite` into `<cache>/unlace/idb-sqlite/<sha256>.sqlite`,
//!   redone when this build did not write it;
//! - any other SQLite file (an export): read as it is.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use super::functions::Env;

/// What to do before the statement runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sync {
    /// `--no-sync`: read what is stored.
    None,
    /// The default: the analysis tables when missing or stale.
    Analysis,
    /// `--refresh`: the analysis tables, rewritten.
    Refresh,
    /// `--decompile-all`: `project analyze`, which also stores every function's text.
    DecompileAll,
}

/// The database a statement runs on, and what its functions can reach.
pub(crate) struct Opened {
    pub(crate) db: PathBuf,
    /// A project file: the analysis `functions`/`comments` are stored under other names.
    pub(crate) renamed: bool,
    /// The binary `decompile()` and `disasm()` load, when there is one.
    pub(crate) binary: Option<String>,
    /// The project whose decompile cache and overrides `decompile()` uses.
    pub(crate) project: Option<PathBuf>,
}

impl Opened {
    pub(crate) fn connect(&self) -> Result<Connection, String> {
        open_read_only(&self.db)
    }

    pub(crate) fn env(&self) -> Arc<Env> {
        Arc::new(Env {
            db: self.db.clone(),
            functions_table: if self.renamed {
                "analysis_functions"
            } else {
                "functions"
            },
            binary: self.binary.clone(),
            project: self.project.clone(),
        })
    }
}

pub(crate) fn open_read_only(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(conn)
}

enum Kind {
    Sqlite,
    Ida,
    Binary,
}

fn kind_of(path: &Path) -> Result<Kind, String> {
    use std::io::Read;
    let mut head = [0u8; 16];
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let n = file
        .read(&mut head)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(if head[..n].starts_with(b"SQLite format 3\0") {
        Kind::Sqlite
    } else if unlace_idb::Database::is_database(&head[..n]) {
        Kind::Ida
    } else {
        Kind::Binary
    })
}

/// Resolve `input`, sync it as `sync` says, and name the database to read.
pub(crate) fn open(input: &str, project: Option<&str>, sync: Sync) -> Result<Opened, String> {
    let path = Path::new(input);
    if !path.is_file() {
        return Err(format!("{input}: no such file"));
    }
    match kind_of(path)? {
        Kind::Ida => {
            if project.is_some() {
                return Err("--project applies to a binary, not an IDA database".into());
            }
            let db = idb_export(input, sync)?;
            Ok(Opened {
                db,
                renamed: false,
                binary: None,
                project: None,
            })
        }
        Kind::Sqlite => {
            if project.is_some() {
                return Err(format!(
                    "--project applies to a binary; {input} is a database"
                ));
            }
            if !is_project(path)? {
                return Ok(Opened {
                    db: path.to_path_buf(),
                    renamed: false,
                    binary: None,
                    project: None,
                });
            }
            let bound = bound_binary(path)?;
            match &bound {
                Some(binary) => sync_project(binary, path, sync)?,
                None if sync == Sync::None => {}
                None => eprintln!(
                    "note: {input}: the binary it is bound to is not at its recorded path; \
                     reading the stored analysis as it is"
                ),
            }
            Ok(Opened {
                db: path.to_path_buf(),
                renamed: true,
                binary: bound,
                project: Some(path.to_path_buf()),
            })
        }
        Kind::Binary => {
            let identity = crate::project::binary_identity(input)?;
            let file = match project {
                Some(p) => PathBuf::from(p),
                None => binary_project(input, &identity, sync)?,
            };
            if !file.is_file() {
                if sync == Sync::None {
                    return Err(no_sync_missing(input, &file));
                }
                create_project(&file, &identity)?;
                eprintln!("note: created {} for {input}", file.display());
            }
            sync_project(input, &file, sync)?;
            Ok(Opened {
                db: file.clone(),
                renamed: true,
                binary: Some(input.to_string()),
                project: Some(file),
            })
        }
    }
}

fn no_sync_missing(input: &str, file: &Path) -> String {
    format!(
        "--no-sync: {input} has no project file ({} does not exist), so there is no stored \
         analysis to read; run `unlace sql {input} ...` without --no-sync once (it builds the \
         tables) or `unlace project analyze {input}`",
        file.display()
    )
}

fn create_project(file: &Path, identity: &unlace_project::BinaryIdentity) -> Result<(), String> {
    if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    match unlace_project::Project::create(file, identity, false) {
        Ok(_) => Ok(()),
        // Another process created it first: the next open reads that one.
        Err(_) if file.is_file() => Ok(()),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// The project of a binary named without `--project`: the one beside it when it exists or
/// can be created there, else the one in the user cache.
fn binary_project(
    input: &str,
    identity: &unlace_project::BinaryIdentity,
    sync: Sync,
) -> Result<PathBuf, String> {
    let beside = crate::project::default_project_path(input);
    if beside.is_file() {
        return Ok(beside);
    }
    let cached = cache_file("projects", &format!("{}.unlace", identity.sha256));
    if let Some(cached) = cached.as_ref().filter(|c| c.is_file()) {
        return Ok(cached.clone());
    }
    if sync == Sync::None {
        return Err(no_sync_missing(input, &beside));
    }
    let dir = beside
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if writable(dir) {
        return Ok(beside);
    }
    cached.ok_or_else(|| {
        format!(
            "{} is not writable and there is no user cache directory; pass --project FILE",
            dir.display()
        )
    })
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".unlace-sql-probe.{}", std::process::id()));
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if ok {
        let _ = std::fs::remove_file(&probe);
    }
    ok
}

/// `<cache>/unlace/<dir>/<name>` in the first cache base that can hold it.
fn cache_file(dir: &str, name: &str) -> Option<PathBuf> {
    let bases = crate::embedded_specs::cache_bases();
    bases
        .iter()
        .map(|base| base.join(dir).join(name))
        .find(|p| p.is_file())
        .or_else(|| {
            bases.iter().find_map(|base| {
                let d = base.join(dir);
                std::fs::create_dir_all(&d).ok()?;
                Some(d.join(name))
            })
        })
}

fn is_project(path: &Path) -> Result<bool, String> {
    let conn = open_read_only(path)?;
    let id: i64 = conn
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(id == unlace_project::schema::APPLICATION_ID)
}

/// The binary a project is bound to, when it is still at its recorded path with its hash.
fn bound_binary(project: &Path) -> Result<Option<String>, String> {
    let p = unlace_project::Project::open(project)
        .map_err(|e| format!("{}: {e}", project.display()))?;
    let bound = p
        .binary()
        .map_err(|e| format!("{}: {e}", project.display()))?;
    let Some(recorded) = bound.path.clone() else {
        return Ok(None);
    };
    let candidates = [
        PathBuf::from(&recorded),
        project
            .parent()
            .unwrap_or(Path::new("."))
            .join(Path::new(&recorded).file_name().unwrap_or_default()),
    ];
    for c in candidates {
        let Some(s) = c.to_str() else { continue };
        if c.is_file()
            && crate::project::binary_identity(s).is_ok_and(|live| live.sha256 == bound.sha256)
        {
            return Ok(Some(s.to_string()));
        }
    }
    Ok(None)
}

fn sync_project(binary: &str, project: &Path, sync: Sync) -> Result<(), String> {
    let path = project.to_string_lossy().into_owned();
    let mut argv = vec![binary.to_string(), "--project".into(), path.clone()];
    match sync {
        Sync::None => {
            let p = unlace_project::Project::open(project).map_err(|e| format!("{path}: {e}"))?;
            let stored = p
                .analysis_counts()
                .map_err(|e| format!("{path}: {e}"))?
                .iter()
                .any(|(_, n)| *n > 0);
            if !stored {
                return Err(format!(
                    "--no-sync: {path} holds no analysis yet; run without --no-sync once (it \
                     builds the tables) or `unlace project analyze {binary}`"
                ));
            }
            Ok(())
        }
        Sync::DecompileAll => {
            let started = std::time::Instant::now();
            let status = crate::decompile_all::run(&argv);
            if status != 0 {
                return Err(format!("--decompile-all: project analyze {binary} failed"));
            }
            eprintln!(
                "note: synced {path} with every function decompiled ({:.2} s)",
                started.elapsed().as_secs_f64()
            );
            Ok(())
        }
        Sync::Analysis | Sync::Refresh => {
            if sync == Sync::Refresh {
                argv.push("--refresh".into());
            }
            let args = crate::decompile_all::parse_args(&argv, "decompile-all")?;
            crate::decompile_all::sync_analysis_tables(&args)?;
            Ok(())
        }
    }
}

const BUILD_KEY: &str = "unlace_build";

/// The export of an IDA database, in the user cache under its SHA-256; written again when
/// this build did not write it (or `--refresh`).
fn idb_export(input: &str, sync: Sync) -> Result<PathBuf, String> {
    let sha256 = crate::project::binary_identity(input)?.sha256;
    let file = cache_file("idb-sqlite", &format!("{sha256}.sqlite"))
        .ok_or("no user cache directory to hold the IDA export")?;
    let built_by = |file: &Path| -> Option<String> {
        let conn = open_read_only(file).ok()?;
        conn.query_row("SELECT value FROM meta WHERE key = ?1", [BUILD_KEY], |r| {
            r.get(0)
        })
        .optional()
        .ok()?
    };
    match sync {
        Sync::None if file.is_file() => return Ok(file),
        Sync::None => {
            return Err(format!(
                "--no-sync: {input} has not been exported yet; run `unlace sql {input} ...` \
                 without --no-sync once"
            ));
        }
        Sync::Analysis | Sync::DecompileAll
            if file.is_file() && built_by(&file).as_deref() == Some(crate::project::build_id()) =>
        {
            return Ok(file);
        }
        _ => {}
    }
    let started = std::time::Instant::now();
    let outcome = crate::idb::export_sqlite::export(input, &file, true, None)?;
    let conn = Connection::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
        [BUILD_KEY, crate::project::build_id()],
    )
    .map_err(|e| format!("{}: {e}", file.display()))?;
    let functions = outcome
        .counts
        .iter()
        .find(|(t, _)| *t == "functions")
        .map_or(0, |(_, n)| *n);
    eprintln!(
        "note: exported {input} to {} ({functions} functions, {:.2} s)",
        file.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(file)
}
