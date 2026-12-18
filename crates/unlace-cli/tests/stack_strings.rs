//! `stackstring`: a string literal a compiler builds with constant stores prints
//! as one string copy on every architecture a local toolchain builds, the
//! printable integers beside it do not, the copies recompile to the same bytes,
//! and `unlace strings --stack` reports them with their functions.
use crate::common;
use std::path::{Path, PathBuf};
use std::process::Command;

const SOURCE: &str = r#"
typedef unsigned short char16;
typedef unsigned long size_t;
void sink(const char *s);
void sink16(const char16 *s);
void sinkn(const void *p, size_t n);
void *alloc(size_t n);
void tight(void) {
  char s[24];
  s[0]='C'; s[1]='r'; s[2]='e'; s[3]='a'; s[4]='t'; s[5]='e'; s[6]='P'; s[7]='r';
  s[8]='o'; s[9]='c'; s[10]='e'; s[11]='s'; s[12]='s'; s[13]='A'; s[14]=0;
  sink(s);
}
void bytewise(void) {
  volatile char s[12];
  s[0]='k'; s[1]='e'; s[2]='r'; s[3]='n'; s[4]='e'; s[5]='l';
  s[6]='3'; s[7]='2'; s[8]='.'; s[9]='d'; s[10]='l'; s[11]='l';
  sinkn((const void *)s, 12);
}
void wide(void) { char16 w[10] = u"kernel32"; sink16(w); }
void heap(void) { char *p = alloc(16); __builtin_memcpy(p, "secret key", 11); sink(p); }
void table(void) {
  volatile int t[4];
  t[0] = 0x41424344; t[1] = 0x45464748; t[2] = 0x494a4b4c; t[3] = 0x4d4e4f50;
  sinkn((const void *)t, 16);
}
"#;

/// A shared object of `SOURCE` for `target`, or `None` when this host cannot
/// build one.
fn build(dir: &Path, cc: &str, target: Option<&str>) -> Option<PathBuf> {
    let tag = target.unwrap_or(cc).replace('-', "_");
    let src = dir.join("stackstr.c");
    std::fs::write(&src, SOURCE).ok()?;
    let obj = dir.join(format!("{tag}.o"));
    let mut c = Command::new(cc);
    if let Some(t) = target {
        c.arg(format!("--target={t}"));
    }
    let built = c
        .args(["-O2", "-fPIC", "-fno-stack-protector", "-w", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output()
        .ok()?;
    if !built.status.success() {
        return None;
    }
    let so = dir.join(format!("{tag}.so"));
    let linked = Command::new("ld.lld")
        .arg("-shared")
        .arg(&obj)
        .arg("-o")
        .arg(&so)
        .output()
        .ok()?;
    linked.status.success().then_some(so)
}

fn decompiled(so: &Path, option: &str, functions: &str) -> String {
    let (out, err, code) = common::run_unlace(&[
        "decomp_all",
        so.to_str().unwrap(),
        "--functions",
        functions,
        "--option",
        "stackstring",
        option,
    ]);
    assert_eq!(code, 0, "{err}");
    out
}

/// The builds this host can make: `(label, shared object)`.
fn builds(dir: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    for (label, cc, target) in [
        ("gcc x86-64", "gcc", None),
        ("clang x86-64", "clang", Some("x86_64-linux-gnu")),
        ("clang aarch64", "clang", Some("aarch64-linux-gnu")),
        ("clang armv7", "clang", Some("armv7a-linux-gnueabihf")),
    ] {
        if let Some(so) = build(dir, cc, target) {
            out.push((label, so));
        }
    }
    out
}

#[test]
fn strings_built_in_place_print_as_one_copy() {
    let dir = tempfile::tempdir().unwrap();
    let builds = builds(dir.path());
    assert!(!builds.is_empty(), "a C compiler and ld.lld are required");
    for (label, so) in &builds {
        let on = decompiled(so, "on", "tight,bytewise,heap,table");
        let off = decompiled(so, "off", "tight,bytewise,heap,table");
        for want in [
            "builtin_strncpy(v1,\"CreateProcessA\",0xf);",
            "builtin_strncpy(v1,\"kernel32.dll\",0xc);",
            "builtin_strncpy(v1,\"secret key\",0xb);",
        ] {
            assert!(on.contains(want), "{label}: {want}\n{on}");
            assert!(!off.contains(want), "{label} with the option off\n{off}");
        }
        assert!(
            !on.contains("DCBA") && !on.contains("ABCD"),
            "{label}: an integer array is not text\n{on}"
        );
    }
}

#[test]
fn a_utf16_build_prints_a_utf16_literal() {
    let dir = tempfile::tempdir().unwrap();
    let Some(so) = build(dir.path(), "gcc", None) else {
        return;
    };
    let on = decompiled(&so, "on", "wide");
    assert!(
        on.contains("builtin_memcpy(v1,u\"kernel32\",0x12);"),
        "the 2-byte literal is u\"\", not the 4-byte wchar_t's L\"\"\n{on}"
    );
}

#[test]
fn the_copies_recompile_to_the_same_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let Some(so) = build(dir.path(), "gcc", None) else {
        return;
    };
    let body = decompiled(&so, "on", "tight,bytewise,heap");
    let program = format!(
        r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define builtin_strncpy strncpy
static char got[64];
static size_t got_n;
void sink(const char *s) {{ got_n = strlen(s) + 1; memcpy(got, s, got_n); }}
void sinkn(const void *p, size_t n) {{ got_n = n; memcpy(got, p, n); }}
void *alloc(size_t n) {{ return calloc(1, n); }}
{body}
static int same(const char *want, size_t n) {{ return got_n == n && !memcmp(got, want, n); }}
int main(void) {{
  tight(); if (!same("CreateProcessA", 15)) return 1;
  bytewise(); if (!same("kernel32.dll", 12)) return 2;
  heap(); if (!same("secret key", 11)) return 3;
  return 0;
}}
"#
    );
    let src = dir.path().join("round_trip.c");
    std::fs::write(&src, &program).unwrap();
    let exe = dir.path().join("round_trip");
    let built = Command::new("gcc")
        .args(["-O0", "-w"])
        .args(common::CC_GCC15_DEMOTE)
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}\n{program}",
        String::from_utf8_lossy(&built.stderr)
    );
    let status = Command::new(&exe).status().unwrap();
    assert!(status.success(), "{status}\n{program}");
}

#[test]
fn strings_stack_reports_each_build_with_its_function() {
    let dir = tempfile::tempdir().unwrap();
    let Some(so) = build(dir.path(), "gcc", None) else {
        return;
    };
    let (out, err, code) = common::run_unlace(&[
        "strings",
        so.to_str().unwrap(),
        "--stack",
        "--no-xrefs",
        "--encoding",
        "all",
        "--min-length",
        "4",
    ]);
    assert_eq!(code, 0, "{err}");
    let built: Vec<Vec<&str>> = out
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').collect())
        .filter(|r: &Vec<&str>| r.get(1).is_some_and(|k| *k != "static"))
        .collect();
    let row = |text: &str| built.iter().find(|r| r.last() == Some(&text));
    let tight = row("CreateProcessA").unwrap_or_else(|| panic!("{out}"));
    assert_eq!((tight[1], tight[2], tight[6]), ("stack", "ascii", "tight"));
    let wide = row("kernel32").unwrap_or_else(|| panic!("{out}"));
    assert_eq!((wide[1], wide[2], wide[6]), ("stack", "utf16", "wide"));
    let heap = row("secret key").unwrap_or_else(|| panic!("{out}"));
    assert_eq!((heap[1], heap[6]), ("stored", "heap"));
    assert!(row("kernel32.dll").is_some(), "{out}");
    assert_eq!(built.len(), 4, "nothing from table:\n{out}");
    let (plain, _, _) = common::run_unlace(&["strings", so.to_str().unwrap(), "--no-xrefs"]);
    assert!(
        plain.lines().skip(1).all(|l| l.split('\t').count() == 7),
        "without --stack the rows keep their seven columns:\n{plain}"
    );
}
