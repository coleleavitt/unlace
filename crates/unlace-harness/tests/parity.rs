//! The parity gates: the datatest corpus (`tests/datatests`) against `docs/baseline.json`, and
//! the stage corpus (`tests/stages`) against its own assertions.
//!
//! A stage test (`tests/stages/*.toml`) owns its assertions. `stage_tests_pass` runs every file
//! and requires every assertion to pass and every file to load; no baseline file records the stage
//! corpus, so adding a stage test re-records nothing.
//!
//! Each datatest corpus runs in this process through the harness's datatest runner
//! ([`run_test_files_with_specs`], the engine `decomp_test_dbg` drives). A datatest fails when a
//! baseline assertion no longer passes (REGRESSED), when any assertion fails, or when a test file
//! cannot be parsed or run; assertions that pass but are not in the baseline are reported, not failed.
//!
//! `UNLACE_PARITY_FILES=<paths or globs>` (comma-separated) runs only the matching files of each
//! corpus ([`parity_selection`]); the baseline's other keys are then not checked, and a corpus
//! none of whose files match is skipped.
//!
//! A full run also writes `target/parity-ledger.toml` (see [`write_parity_ledger`]): one record
//! per assertion with its file, name, baseline key, status, class and, for an XML test, whether
//! the baseline holds the key. It is written before the gate's assert, so a failing run leaves it
//! too; a selected run does not write it.
//!
//! A third test, `exported_trees_print_back_over_the_corpora`, runs on request (`-- --ignored
//! trees`): a second pass over both corpora ([`Pass::Trees`]) that exports the C syntax tree of
//! every function a script prints and prints it back with the reference printer.
//!
//! `cargo test -p unlace-harness --test parity` runs both, each corpus across up to eight
//! `decomp_test_dbg -worker` processes (`UNLACE_PARITY_JOBS=N`; `1` runs it in this process). `UNLACE_BLESS=1` re-records the
//! baselines from the run (a deliberate default change, a new stage test) instead of comparing;
//! it refuses while any assertion fails or any file errors. Never bless to absorb a regression.
//! The corpora run from the repository root (their scripts load fixtures by relative path); each
//! `.sla` they need compiles from `specs/` into the `.sla` cache on first use.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use unlace_harness::parallel::run_files_parallel;
use unlace_harness::testfunction::{FileRun, Pass, describe_test_file, run_files_each};

/// The engine keeps a few process-wide settings; the two corpora run one after the other.
static SERIAL: Mutex<()> = Mutex::new(());

use unlace_testkit::repo_root;

/// One assertion of a corpus run: its repository-relative file, its name, whether it passed and
/// whether a TOML stage test (its own baseline) owns it.
#[derive(Debug, Clone)]
struct Assertion {
    file: String,
    name: String,
    passed: bool,
    toml: bool,
}

/// The datatest stream of one corpus run.
#[derive(Debug, Default)]
struct DataResult {
    passing: Vec<String>,
    /// Indices into `passing` of the assertions that came from TOML stage tests.
    in_toml: BTreeSet<usize>,
    failing: Vec<String>,
    errors: Vec<String>,
    applied: i64,
    succeeded: i64,
    /// Each file's repository-relative path, wall time in ms and outcome (pass, fail, error).
    times: Vec<(String, u64, &'static str)>,
    /// Every assertion of the run in order: each file's passing ones, then its failing ones.
    assertions: Vec<Assertion>,
}

fn parse_data(stdout: &str) -> DataResult {
    let mut r = DataResult::default();
    let mut errors = Vec::new();
    for raw in stdout.lines() {
        let line = raw.trim_end_matches([' ', '\t']);
        if let Some(name) = line.strip_prefix("Success -- ") {
            r.passing.push(name.to_string());
        } else if let Some(name) = line.strip_prefix("FAIL -- ") {
            r.failing.push(name.to_string());
        } else if let Some(file) = parse_data_error(line) {
            errors.push(file);
        } else if let Some(n) = line.strip_prefix("Total tests applied = ") {
            r.applied = n.trim().parse().unwrap_or(0);
        } else if let Some(n) = line.strip_prefix("Total passing tests = ") {
            r.succeeded = n.trim().parse().unwrap_or(0);
        }
    }
    let mut seen = BTreeSet::new();
    r.errors = errors
        .into_iter()
        .filter(|e| seen.insert(e.clone()))
        .collect();
    r
}

/// A file-level datatest error line (also in the indented `Failures:` summary), naming its file.
fn parse_data_error(line: &str) -> Option<String> {
    let t = line.trim_start();
    for kw in ["Error parsing ", "Error executing "] {
        if let Some(rest) = t.strip_prefix(kw)
            && let Some(idx) = rest.find(".xml: ").or_else(|| rest.find(".toml: "))
        {
            let end = rest[idx..].find(':').map_or(rest.len(), |c| idx + c);
            return Some(rest[..end].to_string());
        }
    }
    for kw in [
        "Error: Did not apply tests in ",
        "No output for ",
        "Execution failed for ",
    ] {
        if let Some(rest) = t.strip_prefix(kw)
            && (rest.ends_with(".xml") || rest.ends_with(".toml"))
        {
            return Some(rest.to_string());
        }
    }
    None
}

/// A baseline key: `data:<name>`, the Nth repeat of a name `data:<name> @dupN`.
fn data_key(name: &str, occurrence: usize) -> String {
    if occurrence == 1 {
        format!("data:{name}")
    } else {
        format!("data:{name} @dup{occurrence}")
    }
}

/// Each assertion's baseline key, numbered over the whole run in order. A repeated name's `@dupN`
/// counts every assertion of that name, failing ones included, so a repeat that fails keeps its
/// slot and the keys match a baseline blessed from an all-passing run.
fn assertion_keys(assertions: &[Assertion]) -> Vec<String> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    assertions
        .iter()
        .map(|a| {
            let count = seen.entry(a.name.as_str()).or_insert(0);
            *count += 1;
            data_key(&a.name, *count)
        })
        .collect()
}

/// The baseline's passing set; a record without a string-array `passing` is an error, never empty.
fn baseline_passing(text: &str) -> Result<BTreeSet<String>, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let passing = value
        .get("passing")
        .and_then(|p| p.as_array())
        .ok_or("no \"passing\" array")?;
    passing
        .iter()
        .map(|k| {
            k.as_str()
                .map(str::to_string)
                .ok_or("a non-string passing key".to_string())
        })
        .collect()
}

/// The `data:` keys of a baseline record, or why the text is not one.
fn data_baseline(text: &str) -> Result<BTreeSet<String>, String> {
    Ok(baseline_passing(text)?
        .into_iter()
        .filter(|k| k.starts_with("data:"))
        .collect())
}

/// A TOML string value.
fn toml_str(value: &str) -> toml::Value {
    toml::Value::String(value.to_string())
}

/// A TOML table holding `fields`, in order.
fn toml_row(fields: Vec<(&str, toml::Value)>) -> toml::Table {
    let mut table = toml::Table::new();
    for (name, value) in fields {
        table.insert(name.to_string(), value);
    }
    table
}

/// Merges `fresh` rows into the TOML file at `path`, section by section: the rows of other corpora
/// are kept and those of `corpus` are replaced. A write failure only warns.
fn merge_parity_toml(path: &Path, corpus: &str, sections: Vec<(&str, Vec<toml::Table>)>) {
    let old: toml::Table = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .unwrap_or_default();
    let mut doc = toml::Table::new();
    for (section, fresh) in sections {
        let mut rows: Vec<toml::Value> = old
            .get(section)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter(|row| {
                row.as_table()
                    .and_then(|t| t.get("corpus"))
... (+963 lines) [see remaining: rtk proxy git -C /home/cole/RustProjects/active/unlace-wt-fix581 show origin/main:crates/unlace-harness/tests/parity.rs | tail -n +201]