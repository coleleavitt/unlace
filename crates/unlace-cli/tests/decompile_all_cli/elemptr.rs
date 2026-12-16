//! Element pointers and narrow reads, checked in the printed C.

use super::*;

/// `elemptr`: a pointer the program uses only as an array of one element type
/// is declared as that pointer, so a textbook base64 decoder reads
/// `dat_30004060[v2]`, `a0[v7]` and `v6[v8]` instead of three integer sums behind
/// casts. `elemptr_x86_64.c`'s gcc -O0, clang -O0 and gcc -O2 builds are
/// decompiled with the option on and off; every witness function must be
/// printed, the typed signatures appear only with the option on, and the
/// integer-form controls (a record walked by a stride, one pointer read at two
/// widths, a table read at two signs, a global `int *` that two functions step
/// by bytes, a length compared against a pointer difference, a 15-byte table
/// with a zero byte inside it that is never printed as a string literal) keep
/// their integer form in both arms. A returned 8-byte element (`w_nexttab`)
/// stays `unsigned long`, and a 2-byte field at the end of a page is read as
/// `unsigned short`, never as a 4-byte element.
#[test]
fn element_pointers_are_typed_in_the_printed_c() {
    check_elemptr_spellings();
}

fn check_elemptr_spellings() {
    let fixtures = repo_root().join("crates/unlace-analysis/tests/fixtures");
    let sp = specs();
    let witnesses = [
        "w_build",
        "w_decode",
        "w_sbytes",
        "w_ubytes",
        "w_words",
        "w_back",
        "w_sidx",
        "w_table",
        "w_rev",
        "w_record",
        "w_mixed",
        "w_wu",
        "w_wucall",
        "w_iu",
        "w_iucall",
        "w_iu2",
        "w_srch",
        "w_xu",
        "w_xs",
        "w_put",
        "w_ctr",
        "w_gpinit",
        "w_gpbump",
        "w_gpadv",
        "w_gpread",
        "w_tidx",
        "w_tfirst",
        "w_tset",
        "w_sum4",
        "w_hdr",
        "w_nexttab",
        "w_tabinit",
        "w_bcmp",
        "w_chk",
        "w_hsum",
        "w_hash",
        "w_pick",
    ];
    let on: &[&str] = &[
        "char * w_decode(char *a0,unsigned long a1,unsigned long *a2)",
        "long w_sbytes(char *a0,int a1)",
        "long w_ubytes(unsigned char *a0,int a1)",
        "long w_sidx(char *a0,int a1,int *a2)",
        "long w_mixed(char *a0,int a1)",
        "unsigned long w_wu(unsigned int a0)",
        "unsigned long w_iu(unsigned int a0)",
        "w_put(char *a0,unsigned long a1,char *a2)",
        "w_ctr(unsigned int *a0,",
        "long w_hsum(char *a0,long a1)",
        "long w_pick(char *a0,long a1,int a2)",
    ];
    let off: &[&str] = &["void * w_decode(long a0,unsigned long a1,unsigned long *a2)"];
    for build in ["gcc_O0", "clang_O0", "gcc_O2"] {
        let stem = format!("elemptr_{build}_x86_64");
        let bin = fixtures.join(&stem);
        for arm in ["on", "off"] {
            let (code, stderr, ok) = run_unlace(&[
                "decompile-all",
                bin.to_str().unwrap(),
                "--sleighpath",
                sp.as_str(),
                "--option",
                "elemptr",
                arm,
            ]);
            assert!(ok, "unlace decompile-all failed: {stderr}");
            for w in if arm == "on" { on } else { off } {
                assert!(code.contains(w), "{build} {arm}: missing `{w}`:\n{code}");
            }
            assert!(
                code.contains("long w_table(int a0)"),
                "{build} {arm}:\n{code}"
            );
            assert!(
                !code.contains("w_put(char *a0,char *a1"),
                "{build} {arm}: the length is a number:\n{code}"
            );
            assert!(
                !code.contains("(unsigned short)a0[1]"),
                "{build} {arm}: the 2-byte field is read 4 wide:\n{code}"
            );
            assert!(
                code.contains("unsigned long w_nexttab(unsigned long a0,"),
                "{build} {arm}: the returned element is a number:\n{code}"
            );
            assert!(
                !code.contains("\"0!0"),
                "{build} {arm}: the table with a zero byte inside is a string literal:\n{code}"
            );
            if arm == "on" {
                assert!(
                    !code.contains("(long)v6 + (long)v8"),
                    "{build}: the decoded buffer:\n{code}"
                );
            }
            for w in witnesses {
                let head = format!("// Function: {w} @ ");
                assert!(code.contains(&head), "{build} {arm}: no `{w}` printed");
            }
        }
    }
}

/// A read or a write narrower than the field or element its pointer is typed to
/// keeps its own width.  `narrowload_x86_64.c` reads the low bytes, one byte and
/// a masked byte of a record's 4-byte field and of its 8-byte field on a path
/// that never reads the whole field, the low half of an element one past a
/// `long` walk, and two bytes past a callee's `unsigned int` element, and writes
/// one, two and four bytes the same ways.  unlace once printed
/// `(unsigned short)a0->field_0x8`, `(a0->field_0x8 & 0x2000) != 0` and
/// `(int)a0[a1]`, which read the whole field or element. The gcc and clang -O0
/// and -O2 builds are decompiled with `elemptr` on and off, and no tested
/// function may print one of those wide spellings.
#[test]
fn a_narrow_read_stays_narrow_in_the_printed_c() {
    check_narrowload_spellings("narrowload", 17, stripped_wide);
}

/// The DWARF twin: `narrowload_dwarf_x86_64.c`, built with `-g`, masks one byte
/// of a declared record's 4-byte field through a call's result, a loop's phi
/// and a pointer read out of another record. Main kept these narrow only with
/// `elemptr` on; a widening gated on the record alone printed
/// `(src(k)->flags & 0x8100) == 0x8000` and `(r_1->flags & 0x81) != 0x80`.
#[test]
fn a_narrow_read_of_a_declared_record_stays_narrow_in_the_printed_c() {
    check_narrowload_spellings("narrowload_dwarf", 3, dwarf_wide);
}

fn check_narrowload_spellings(
    fixture: &str,
    n_tested: usize,
    wide: fn(&str, &str) -> Option<&'static str>,
) {
    let fx = repo_root().join("crates/unlace-analysis/tests/fixtures");
    let src = std::fs::read_to_string(fx.join(format!("{fixture}_x86_64.c"))).unwrap();
    let tested_src = src
        .split("/* tested */")
        .nth(1)
        .unwrap()
        .split("/* main */")
        .next()
        .unwrap();
    let tested: Vec<&str> = tested_src
        .lines()
        .filter_map(|l| l.strip_prefix("KEEP "))
        .filter_map(|l| l.split('(').next())
        .filter_map(|l| l.rsplit([' ', '*']).next())
        .collect();
    assert_eq!(tested.len(), n_tested, "{tested:?}");
    let sp = specs();
    for build in ["gcc_O0", "clang_O0", "gcc_O2", "clang_O2"] {
        let stem = format!("{fixture}_{build}_x86_64");
        let bin = fx.join(&stem);
        for elem in ["on", "off"] {
            let (code, stderr, ok) = run_unlace(&[
                "decompile-all",
                bin.to_str().unwrap(),
                "--sleighpath",
                sp.as_str(),
                "--option",
                "elemptr",
                elem,
            ]);
            assert!(ok, "unlace decompile-all failed: {stderr}");
            for w in &tested {
                let head = format!("// Function: {w} @ ");
                let at = code
                    .find(&head)
                    .unwrap_or_else(|| panic!("{build} {elem}: no `{w}` printed"));
                let end = code[at + head.len()..]
                    .find("// Function: ")
                    .map_or(code.len(), |e| at + head.len() + e);
                let body = &code[at..end];
                if let Some(w) = wide(w, body) {
                    panic!("{build} {elem}: a narrow read printed wide, as `{w}`:\n{body}");
                }
            }
        }
    }
}

fn stripped_wide(_: &str, body: &str) -> Option<&'static str> {
    [
        "(unsigned short)a0->",
        "(short)a0->",
        "(unsigned char)a0->",
        "(int)a0->",
        "(int)a0[",
        "->field_0x8 & 0x",
    ]
    .into_iter()
    .find(|w| body.contains(w))
}

fn dwarf_wide(name: &str, body: &str) -> Option<&'static str> {
    if body.contains("0x8100") {
        return Some("0x8100");
    }
    let loop_test = "->flags & 0x81) != 0x80";
    let widened = body.match_indices(loop_test).any(|(i, _)| {
        body[..i]
            .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_')
            .ends_with('(')
    });
    (name == "d_loop" && widened).then_some(loop_test)
}

/// `elemptr` under `--jobs N`: a global or a table is an array only where
/// every function of a batch agrees, and a worker sees a share of the
/// functions, so a pool of more than one function types neither -- exactly as
/// a serial run that does not take the callee-first order. With `--option
/// protoorder off` on both, `decompile-all` prints with
/// `--jobs 4` what it prints serially, and neither declares the global
/// `gp` an `int *` that `w_gpbump` steps by 4 bytes (as `int *`, `gp += 4`
/// would move 16). The default serial run still types it where the batch agrees.
#[test]
fn element_pointers_under_jobs_match_the_serial_run() {
    let bin = repo_root()
        .join("crates/unlace-analysis/tests/fixtures/elemptr_gcc_O0_x86_64")
        .to_str()
        .unwrap()
        .to_string();
    let sp = specs();
    let off = ["--sleighpath", sp.as_str(), "--option", "protoorder", "off"];
    let serial: Vec<&str> = ["decompile-all", bin.as_str()]
        .iter()
        .chain(off.iter())
        .copied()
        .collect();
    let (want, stderr, ok) = run_unlace(&serial);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let mut pooled = serial.clone();
    pooled.extend_from_slice(&["--jobs", "4", "--jobs-chunk", "1"]);
    let (got, stderr, ok) = run_unlace(&pooled);
    assert!(ok, "unlace decompile-all --jobs 4 failed: {stderr}");
    assert_eq!(got, want, "--jobs 4 moved the elemptr fixture's document");
    assert!(
        got.contains("dat_300053e8 += 4;"),
        "the byte step on gp:\n{got}"
    );
    assert!(
        !got.contains("dat_300053e8["),
        "gp is indexed as an array without a batch:\n{got}"
    );
    let (callee_first, _, ok) =
        run_unlace(&["decompile-all", bin.as_str(), "--sleighpath", sp.as_str()]);
    assert!(ok);
    assert!(
        callee_first.contains("dat_300053e0[dat_30005080[v2]] = (char)v2;"),
        "{callee_first}"
    );
    assert!(
        !got.contains("int *dat_300053e8"),
        "gp is declared an int *:\n{got}"
    );
}
