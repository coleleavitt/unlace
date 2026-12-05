//! Unit tests for the drive's diagnostic surface.
//!
//! [`panic_message`] is what every caught per-function pipeline abort
//! (`LOSS-131`) reports as its reason.  It used to be called with a
//! `&Box<dyn Any + Send>`, which unsize-coerces to the *box* as the `Any`, so
//! both downcasts failed and every error record read "panic with non-string
//! payload".  These round-trips are the regression gate for that.

use std::collections::{BTreeMap, BTreeSet};

use crate::prettyprint::{MarkupAssociation, MarkupProvenance};

use super::{
    CookieSpelling, align_markup_to_trimmed, panic_message,
    resolve_markup_provenance_with_addresses, rewrite_cookie_literal_returns,
    rewrite_cookie_literal_returns_with_edits, stack_storage_contains,
};

/// Build `source` with GCC and with Clang, each one that is installed, under
/// C89 and C11 with every warning an error, and run it: it must exit 0. At
/// least one of the two must be installed, so the check never passes unrun.
fn builds_and_runs_under_gcc_and_clang(name: &str, source: &str) {
    use std::process::Command;
    let stem = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    let file = stem.with_extension("c");
    let executable = stem.with_extension("exe");
    std::fs::write(&file, source).unwrap();
    let mut compilers = 0;
    for compiler in ["gcc", "clang"] {
        if Command::new(compiler).arg("--version").output().is_err() {
            continue;
        }
        compilers += 1;
        for standard in ["-std=gnu89", "-std=c11"] {
            let built = Command::new(compiler)
                .args([standard, "-Wall", "-Werror", "-O0"])
                .arg(&file)
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
            assert!(
                built.status.success(),
                "{compiler} {standard}: {}",
                String::from_utf8_lossy(&built.stderr)
            );
            let run = Command::new(&executable).output().unwrap();
            assert_eq!(run.status.code(), Some(0), "{compiler} {standard}");
        }
    }
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(executable);
    assert!(compilers > 0, "{name}: neither gcc nor clang is installed");
}

/// A body that tests a value with `NAN(x)` and names a NaN and an infinite
/// constant (`-NAN`, `-INFINITY`) compiles against the prelude's float names
/// and computes what the source did, under GCC and Clang, C89 and C11. `ABS`
/// (the printed `FLOAT_ABS`) keeps a `float` a `float`.
#[test]
fn the_float_names_serve_the_nan_test_and_the_constants_in_one_body() {
    let source = format!(
        "{}\nint classify(double a) {{\n  if (NAN(a)) return 1;\n  if (a == -INFINITY) return 2;\n  \
         double n = -NAN;\n  return NAN(n) ? 0 : 3;\n}}\n\
         int absolute(float f, double d) {{\n  return sizeof(ABS(f)) == sizeof(float) \
         && ABS(f) == 1.5f && ABS(d) == 2.5;\n}}\n\
         int main(void) {{\n  return classify(0.0 / 0.0) != 1 || classify(-1.0 / 0.0) != 2 \
         || classify(1.0) != 0 || !absolute(-1.5f, -2.5);\n}}\n",
        super::RECOMPILE_FLOAT_NAMES
    );
    builds_and_runs_under_gcc_and_clang("unlace-float-names", &source);
}

/// A body that calls the copy, fill and compare builtins `repstring` prints
/// compiles against the prelude and computes what the instructions did, under
/// GCC and Clang, C89 and C11.
#[test]
fn the_string_builtins_compile_and_fill_copy_and_compare() {
    let source = format!(
        "{}\nint run(void) {{\n  int a[8], b[8]; unsigned short h[4]; unsigned long long q[2];\n  \
         builtin_memset(a,0,sizeof a);\n  builtin_memcpy(b,a,sizeof a);\n  \
         builtin_memset32(a,7,8);\n  builtin_memset16(h,0x102,4);\n  \
         builtin_memset64(q,0x1122334455667788ULL,2);\n  \
         return builtin_memcmp(a,b,sizeof a) > 0 && b[7] == 0 && a[7] == 7 && h[3] == 0x102 \
         && q[1] == 0x1122334455667788ULL;\n}}\n\
         int main(void) {{\n  return !run();\n}}\n",
        super::RECOMPILE_STRING_BUILTINS
    );
    builds_and_runs_under_gcc_and_clang("unlace-string-builtins", &source);
}

/// The bit and string helpers the printer names (`bswap`, `ctz`, `LZCOUNT`,
/// `POPCOUNT`, `rotl`, `builtin_strncpy`) compile against the prelude and read
/// each operand at its own width, a negative `int` included, under GCC and
/// Clang, C89 and C11.
#[test]
fn the_bit_helpers_compute_at_the_operand_widths() {
    let source = format!(
        "{}\nint check(unsigned int a, unsigned short s, int neg) {{\n  \
         if (bswap(a) != 0x44332211u || bswap(s) != 0x2211) return 1;\n  \
         if (bswap(0x1122334455667788ULL) != 0x8877665544332211ULL) return 2;\n  \
         if (ctz(8u) != 3 || ctz(0u) != 32 || ctz(neg) != 4 || ctz((unsigned char)0) != 8) return 3;\n  \
         if (LZCOUNT(1u) != 31 || LZCOUNT(0u) != 32 || LZCOUNT(neg) != 0 \
         || LZCOUNT((unsigned short)1) != 15) return 4;\n  \
         if (POPCOUNT(neg) != 28 || POPCOUNT((unsigned char)0xff) != 8) return 5;\n  \
         if (rotl(0x80000001u, 1) != 3u || rotl(0x12345678u, 0x18) != 0x78123456u \
         || rotl((unsigned char)0x81, 1) != 3) return 6;\n  \
         {{ char b[8]; builtin_strncpy(b, \"12345\", 6); if (b[4] != '5' || b[5] != 0) return 7; }}\n  \
         {{ static int cell; LOCK(); cell = 3; UNLOCK(); if (cell != 3) return 8; }}\n  \
         return 0;\n}}\n\
         int main(void) {{ return check(0x11223344u, 0x1122, -16); }}\n",
        super::RECOMPILE_BIT_BUILTINS
    );
    builds_and_runs_under_gcc_and_clang("unlace-bit-helpers", &source);
}

/// The functional p-code forms the printer falls back to (`CONCAT31(h,l)`,
/// `SUB41(x,1)`, `SEXT14(x)`, `CARRY4(x,y)`, ...) compile against the prelude
/// and compute the p-code op, reading each operand's bits at its own width (a
/// `float` lane keeps its encoding), under GCC and Clang, C89 and C11.
#[test]
fn the_pcode_helpers_compute_the_op_at_the_operand_widths() {
    // A vector built a byte at a time nests the helpers 16 deep; each level
    // must cost the preprocessor a constant, not a multiple, of the one below.
    let nested = (0..16).fold("7".to_string(), |l, _| format!("CONCAT11(7, {l})"));
    let source = format!(
        "{}\nint check(int h, signed char c, unsigned int u3) {{\n  \
         if (CONCAT31(h >> 8, h >= 1) != 0x1201u) return 1;\n  \
         if (CONCAT13(c, 0x123456) != 0xff123456u) return 2;\n  \
         if (CONCAT44(1, -1) != 0x1ffffffffULL) return 3;\n  \
         if (CONCAT21(u3, 7) != 0x345607u) return 4;\n  \
         if (SUB41(0x12345678, 2) != 0x34) return 5;\n  \
         if (SUB84(0x1122334455667788ULL, 4) != 0x11223344u) return 6;\n  \
         if (ZEXT14(c) != 0xffu || SEXT14(c) != -1 || SEXT34(u3) != 0x123456) return 7;\n  \
         if (SEXT38(0x800000) != -0x800000LL || ZEXT38(0xff800000u) != 0x800000ULL) return 8;\n  \
         if (!CARRY4(0xffffffffu, 1) || CARRY4(1, 2) || !CARRY1(0x80, 0x80)) return 9;\n  \
         if (!SCARRY4(0x7fffffff, 1) || SCARRY4(-1, 1) || !SCARRY1(0x7f, 1)) return 10;\n  \
         if (!SBORROW4((int)0x80000000u, 1) || SBORROW4(5, 7) || !SBORROW8(0, (long long)(1ULL << 63))) \
         return 11;\n  \
         {{ float a = 1.0f, b = 2.0f; double d = 1.0;\n  \
         if (CONCAT44(a, b) != 0x3f80000040000000ULL || SUB84(d, 4) != 0x3ff00000u) return 13; }}\n  \
         {{ static char cell; if (SUB84((unsigned long long)&cell, 0) \
         != (unsigned int)(unsigned long long)&cell) return 14; }}\n  \
         if ({nested} != 0x707u) return 15;\n\
         #if defined(__SIZEOF_INT128__)\n  \
         if (SUB168(CONCAT1_15(1, CONCAT11_4(2, 3)), 8) != 0x0100000000000000ULL \
         || SUB164(CONCAT1_15(1, CONCAT11_4(2, 3)), 0) != 3u || SUB151(CONCAT11_4(2, 3), 4) != 2) return 16;\n\
         #endif\n  \
         #if defined(__SIZEOF_INT128__)\n  \
         if (SUB168(CONCAT88(5, 9), 8) != 5 || SEXT816(-2LL) != -2) return 12;\n\
         #endif\n  \
         return 0;\n}}\n\
         int main(void) {{ return check(0x1234, -1, 0x123456); }}\n",
        super::recompile_pcode_helpers()
    );
    builds_and_runs_under_gcc_and_clang("unlace-pcode-helpers", &source);
}

#[test]
fn aggregate_stack_storage_accepts_only_fully_contained_pieces() {
    assert!(stack_storage_contains(-88, 32, -88, 8));
    assert!(stack_storage_contains(-88, 32, -64, 8));

    // Partial overlaps on either edge belong to another slot, not this array.
    assert!(!stack_storage_contains(-88, 32, -89, 8));
    assert!(!stack_storage_contains(-88, 32, -64, 9));
    // A piece beginning at the next slot is adjacent, not contained.
    assert!(!stack_storage_contains(-88, 32, -56, 8));
    assert!(!stack_storage_contains(-88, 32, -88, 0));
    assert!(!stack_storage_contains(i64::MAX - 3, 8, i64::MAX - 3, 1));
}

fn cookie_calls(opref: u64) -> BTreeMap<u64, BTreeSet<String>> {
    BTreeMap::from([(opref, BTreeSet::from(["security_check_cookie".into()]))])
}

#[test]
fn exact_cookie_literal_return_rewrite_keeps_call_and_line_slots() {
    // Real documents begin with the sink newline inserted by `tag_line()`, but
    // emitter provenance numbers the following content as line 1.
    let before =
        "\n  v7 = 1;\n  security_check_cookie(cookie); // return-dupe\n  return v7;\n".to_string();
    let mut markup = MarkupProvenance {
        associations: vec![
            MarkupAssociation {
                line_number: 1,
                opref: Some(5),
                varref: Some(70),
            },
            MarkupAssociation {
                line_number: 2,
                opref: Some(7),
                varref: None,
            },
            MarkupAssociation {
                line_number: 3,
                opref: Some(9),
                varref: Some(70),
            },
        ],
    };
    let after = rewrite_cookie_literal_returns(before, &cookie_calls(7), &mut markup);
    assert_eq!(
        after,
        "\n  \n  security_check_cookie(cookie); // return-dupe\n  return 1;\n"
    );

    let provenance = resolve_markup_provenance_with_addresses(
        &markup,
        &BTreeMap::from([(5, 0x401000), (7, 0x401004), (9, 0x401008)]),
    );
    assert_eq!(
        provenance.line_mappings,
        vec![
            super::LineMapping {
                line_number: 2,
                addresses: vec![0x401004]
            },
            super::LineMapping {
                line_number: 3,
                addresses: vec![0x401000, 0x401008],
            },
        ]
    );
    assert_eq!(provenance.variable_uses[&70].line_numbers, vec![3]);
    assert_eq!(
        provenance.variable_uses[&70].addresses,
        vec![0x401000, 0x401008]
    );
}

#[test]
fn exact_cookie_literal_return_rewrite_binds_the_marked_call_occurrence() {
    let before = concat!(
        "  v7 = 1;\n",
        "  security_check_cookie(cookie);\n",
        "  return v7;\n",
        "  v8 = 0;\n",
        "  security_check_cookie(cookie);\n",
        "  return v8;\n",
    )
    .to_string();
    let mut markup = MarkupProvenance {
        associations: vec![
            MarkupAssociation {
                line_number: 2,
                opref: Some(8),
                varref: None,
            },
            MarkupAssociation {
                line_number: 5,
                opref: Some(7),
                varref: None,
            },
        ],
    };
    let after = rewrite_cookie_literal_returns(before, &cookie_calls(7), &mut markup);
    assert_eq!(
        after,
        concat!(
            "  v7 = 1;\n",
            "  security_check_cookie(cookie);\n",
            "  return v7;\n",
            "  \n",
            "  security_check_cookie(cookie);\n",
            "  return 0;\n",
        )
    );
}

#[test]
fn exact_cookie_literal_return_rewrite_declines_ambiguous_text() {
    for text in [
        "  v7 = x;\n  security_check_cookie(cookie);\n  return v7;\n",
        "  v7 = 1;\n  other(cookie);\n  return v7;\n",
        "  v7 = 1;\n  security_check_cookie(cookie);\n  return v8;\n",
        "  v7 = 1;\n  side_effect();\n  security_check_cookie(cookie);\n  return v7;\n",
        "  v7 = 1;\n  security_check_cookie(cookie); side_effect();\n  return v7;\n",
        "  v7 = 1;\n  security_check_cookie(cookie) + side_effect();\n  return v7;\n",
    ] {
        let mut markup = MarkupProvenance {
            associations: vec![MarkupAssociation {
                line_number: 2,
                opref: Some(7),
                varref: None,
            }],
        };
        assert_eq!(
            rewrite_cookie_literal_returns(text.into(), &cookie_calls(7), &mut markup),
            text
        );
    }
}

/// A language flavour respells `=` and `return`; the rule reads and writes the printer's
/// spellings.
#[test]
fn cookie_literal_return_rewrite_follows_the_printers_spellings() {
    let markup = || MarkupProvenance {
        associations: vec![MarkupAssociation {
            line_number: 2,
            opref: Some(7),
            varref: None,
        }],
    };
    let flavour = CookieSpelling {
        assign: ":=",
        kw_return: "ret",
    };
    let respelled = "  v7 := 1;\n  security_check_cookie(cookie);\n  ret v7;\n";
    let (after, edits) = rewrite_cookie_literal_returns_with_edits(
        respelled.into(),
        &cookie_calls(7),
        &mut markup(),
        flavour,
    );
    assert_eq!(after, "  \n  security_check_cookie(cookie);\n  ret 1;\n");
    assert_eq!(edits.len(), 1);

    let default = "  v7 = 1;\n  security_check_cookie(cookie);\n  return v7;\n";
    let (after, edits) = rewrite_cookie_literal_returns_with_edits(
        default.into(),
        &cookie_calls(7),
        &mut markup(),
        flavour,
    );
    assert_eq!(after, default);
    assert!(edits.is_empty());
}

/// A `panic!("literal")` payload is a `&'static str`.
#[test]
fn panic_message_recovers_str_payload() {
    let payload = std::panic::catch_unwind(|| panic!("un-ported stub: normalizeWriteSize"))
        .expect_err("the closure panics");
    assert_eq!(panic_message(payload), "un-ported stub: normalizeWriteSize");
}

/// A formatted `panic!("{}", ..)` payload — and the `unwrap`/`expect` family's —
/// is a `String`.
#[test]
fn panic_message_recovers_string_payload() {
    let payload = std::panic::catch_unwind(|| panic!("op {} has no output", 42))
        .expect_err("the closure panics");
    assert_eq!(panic_message(payload), "op 42 has no output");
}

/// The real shape the corpus hits: `Option::unwrap` on `None` (a `String`
/// payload built by the standard library).
#[test]
fn panic_message_recovers_unwrap_payload() {
    let payload = std::panic::catch_unwind(|| {
        let none: Option<u8> = std::hint::black_box(None);
        none.unwrap()
    })
    .expect_err("the closure panics");
    assert!(
        panic_message(payload).contains("called `Option::unwrap()` on a `None` value"),
        "unwrap panics must round-trip their standard-library message"
    );
}

/// A payload that is neither string type still degrades to the documented text.
#[test]
fn panic_message_reports_non_string_payload() {
    let payload =
        std::panic::catch_unwind(|| std::panic::panic_any(7u32)).expect_err("the closure panics");
    assert_eq!(panic_message(payload), "panic with non-string payload");
}

#[test]
fn provenance_merges_sorted_line_and_variable_evidence() {
    let markup = MarkupProvenance {
        associations: vec![
            MarkupAssociation {
                line_number: 2,
                opref: Some(3),
                varref: None,
            },
            MarkupAssociation {
                line_number: 2,
                opref: Some(1),
                varref: Some(10),
            },
            MarkupAssociation {
                line_number: 3,
                opref: Some(2),
                varref: Some(11),
            },
            MarkupAssociation {
                line_number: 2,
                opref: Some(1),
                varref: Some(20),
            },
            MarkupAssociation {
                line_number: 0,
                opref: Some(1),
                varref: Some(12),
            },
            MarkupAssociation {
                line_number: 4,
                opref: Some(99),
                varref: None,
            },
        ],
    };
    let addresses = BTreeMap::from([(1, 0x401004), (2, 0x401008), (3, 0x401004)]);
    let provenance = resolve_markup_provenance_with_addresses(&markup, &addresses);

    assert_eq!(
        provenance.line_mappings,
        vec![
            super::LineMapping {
                line_number: 2,
                addresses: vec![0x401004]
            },
            super::LineMapping {
                line_number: 3,
                addresses: vec![0x401008]
            },
        ]
    );
    assert_eq!(provenance.variable_uses[&10].line_numbers, vec![2]);
    assert_eq!(provenance.variable_uses[&10].addresses, vec![0x401004]);
    assert_eq!(provenance.variable_uses[&11].line_numbers, vec![3]);
    assert_eq!(provenance.variable_uses[&11].addresses, vec![0x401008]);
    assert_eq!(provenance.variable_uses[&20].line_numbers, vec![2]);
}

/// A render that opens with two breaks (the Rust attribute line) numbers its
/// first reported line 2; the provenance must follow the trimmed text.
#[test]
fn markup_lines_follow_the_trimmed_text() {
    let association = |line_number| MarkupAssociation {
        line_number,
        opref: Some(1),
        varref: None,
    };
    let mut markup = MarkupProvenance {
        associations: vec![association(2), association(4)],
    };
    align_markup_to_trimmed(&mut markup, "\n\n#[allow]\nfn f()\n{\n}");
    let lines: Vec<usize> = markup.associations.iter().map(|a| a.line_number).collect();
    assert_eq!(lines, vec![1, 3]);

    let mut single = MarkupProvenance {
        associations: vec![association(1), association(3)],
    };
    align_markup_to_trimmed(&mut single, "\nint f(void)\n{\n}");
    let lines: Vec<usize> = single.associations.iter().map(|a| a.line_number).collect();
    assert_eq!(lines, vec![1, 3]);
}

fn budget_site() -> Option<String> {
    crate::budget::budget_site()
}

#[test]
fn budget_site_is_the_first_probe_to_see_the_expiry() {
    let _drive = super::DeadlineScope::enter(Some(std::time::Instant::now()));
    assert_eq!(budget_site(), None);
    {
        let _table = crate::budget::JumpTableScope::enter(0x401026);
        assert!(crate::budget::deadline_passed_in("jump-table basic model"));
        crate::budget::note_budget_site(|| "action jumptable".to_string());
    }
    crate::budget::note_budget_site(|| "heritage".to_string());
    assert_eq!(
        budget_site().as_deref(),
        Some("jump-table basic model at 0x401026")
    );
}

#[test]
fn budget_site_inside_table_recovery_names_the_table() {
    let _drive = super::DeadlineScope::enter(Some(std::time::Instant::now()));
    let _table = crate::budget::JumpTableScope::enter(0x1820e009b);
    crate::budget::note_budget_site(|| "action oppool1".to_string());
    assert_eq!(
        budget_site().as_deref(),
        Some("action oppool1 during jump-table recovery at 0x1820e009b")
    );
}

#[test]
fn each_drive_starts_with_no_budget_site_and_restores_the_outer_one() {
    let _outer = super::DeadlineScope::enter(Some(std::time::Instant::now()));
    crate::budget::note_budget_site(|| "heritage".to_string());
    {
        let _inner = super::DeadlineScope::enter(None);
        assert_eq!(budget_site(), None);
        assert!(!crate::budget::deadline_passed_in("region structuring"));
        assert_eq!(budget_site(), None);
    }
    assert_eq!(budget_site().as_deref(), Some("heritage"));
}

fn fresh_merge() -> crate::merge::Merge {
    crate::merge::Merge::new(crate::variable::HighIntersectTest::new(
        crate::cover::PcodeOpSet::new(Box::new(Vec::new), Box::new(|_, _| true)),
    ))
}

#[test]
fn variable_merging_stops_once_a_probe_sees_the_budget_spent() {
    let mut merge = fresh_merge();
    let _drive = super::DeadlineScope::enter(Some(std::time::Instant::now()));
    let stride = (0..1000).take_while(|_| merge.budget().is_ok()).count() + 1;
    assert!(
        stride > 1 && stride <= 256,
        "first probe to ask the clock: {stride}"
    );
    assert!(
        (0..10).all(|_| merge.budget().is_err()),
        "every step after it fails"
    );
    assert_eq!(budget_site().as_deref(), Some("variable merging"));
    merge.clear();
    let _unbudgeted = super::DeadlineScope::enter(None);
    assert!((0..1000).all(|_| merge.budget().is_ok()));
}

#[test]
fn a_jump_table_value_walk_stops_once_a_probe_sees_the_budget_spent() {
    use crate::jumptable::{JumpValues, JumpValuesRange, JumpValuesRangeDefault};
    use crate::rangeutil::CircleRange;
    let walks: [fn() -> Box<dyn JumpValues>; 2] = [
        || Box::new(JumpValuesRange::new()),
        || Box::new(JumpValuesRangeDefault::new()),
    ];
    for walk in walks {
        let mut values = walk();
        values
            .as_setters_mut()
            .set_range(CircleRange::new(0, 1000, 4, 1));
        {
            let _unbudgeted = super::DeadlineScope::enter(None);
            assert!(values.initialize_for_reading());
            assert!((0..2000).take_while(|_| values.next().unwrap()).count() >= 999);
        }
        let _drive = super::DeadlineScope::enter(Some(std::time::Instant::now()));
        let _table = crate::budget::JumpTableScope::enter(0x401026);
        assert!(values.initialize_for_reading());
        let stride = (0..1000).take_while(|_| values.next().is_ok()).count() + 1;
        assert!(stride <= 256, "first step to ask the clock: {stride}");
        assert!(values.next().is_err(), "every step after it fails");
        assert_eq!(
            budget_site().as_deref(),
            Some("jump-table value walk at 0x401026")
        );
    }
}

#[test]
fn a_budget_probe_stays_spent_for_its_drive_and_names_no_site() {
    {
        let _unbudgeted = super::DeadlineScope::enter(None);
        assert!((0..1000).all(|_| !crate::budget::budget_probe()));
    }
    let _drive = super::DeadlineScope::enter(Some(std::time::Instant::now()));
    let stride = (0..1000)
        .take_while(|_| !crate::budget::budget_probe())
        .count()
        + 1;
    assert!(stride <= 256, "first probe to ask the clock: {stride}");
    assert!(
        (0..10).all(|_| crate::budget::budget_probe()),
        "every probe after it answers spent"
    );
    assert_eq!(budget_site(), None);
    {
        let _inner = super::DeadlineScope::enter(None);
        assert!(
            (0..1000).all(|_| !crate::budget::budget_probe()),
            "a new drive starts unspent"
        );
    }
    assert!(
        crate::budget::budget_probe(),
        "the outer drive is still spent"
    );
}

#[test]
fn region_identification_stops_at_the_budget_and_names_itself() {
    use crate::regionid::UnlaceRegionIdentifier;
    let build = || {
        let mut ri = UnlaceRegionIdentifier::new();
        let n: Vec<_> = (1..=4).map(|a| ri.add_synthetic_block(a)).collect();
        ri.add_synthetic_edge(n[0], n[1]);
        ri.add_synthetic_edge(n[1], n[2]);
        ri.add_synthetic_edge(n[2], n[1]);
        ri.add_synthetic_edge(n[2], n[3]);
        ri
    };
    {
        let _unbudgeted = super::DeadlineScope::enter(None);
        assert!(build().compute().is_ok());
    }
    let _drive = super::DeadlineScope::enter(Some(std::time::Instant::now()));
    assert!(build().compute().is_err());
    assert_eq!(budget_site().as_deref(), Some("region identification"));
}

/// (unlace `iokitclasses on`) Candidates that all override one method collapse to
/// its name; unnamed ones do not count, and two names or a non-member do
/// not collapse.
#[test]
fn shared_method_names_the_one_method_every_candidate_overrides() {
    let names = |v: &[Option<&str>]| {
        v.iter()
            .map(|n| n.map(str::to_string))
            .collect::<Vec<_>>()
            .into_iter()
    };
    assert_eq!(
        super::shared_method(names(&[
            Some("OSMetaClass::release"),
            Some("OSObject::release"),
            Some("sub_fffffff00865dfd0"),
            None
        ])),
        Some("release".to_string())
    );
    assert_eq!(
        super::shared_method(names(&[Some("A::f"), Some("B::g")])),
        None
    );
    assert_eq!(
        super::shared_method(names(&[Some("_A_f"), Some("_B_f")])),
        None
    );
    assert_eq!(super::shared_method(names(&[Some("sub_1000"), None])), None);
    assert_eq!(
        super::shared_method(names(&[Some("A::~A"), Some("B::~B")])),
        None
    );
}
