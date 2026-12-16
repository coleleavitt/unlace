//! Caller-proved sealed MIPS returns must agree across CLI surfaces,
//! including carry and high-piece callers.
use crate::common;
use common::process;
use object::{Object, ObjectSection, ObjectSymbol};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy)]
struct Case {
    stem: &'static str,
    dwarf: bool,
    narrowext: &'static str,
}

const CASES: [Case; 2] = [
    Case {
        stem: "mips32_be",
        dwarf: false,
        narrowext: "abi",
    },
    Case {
        stem: "mips32_be",
        dwarf: true,
        narrowext: "compiler",
    },
];

const CALLERS: [&str; 6] = [
    "caller64",
    "caller_high32",
    "caller_high16",
    "caller_high8",
    "caller_bool",
    "caller_ignored",
];

const ASSERTIONS: [&str; 9] = [
    "prototype consume64 unsigned long long consume64(unsigned long long value)",
    "prototype consume_two32 unsigned int consume_two32(unsigned int high,unsigned int low)",
    "prototype consume_slot unsigned long long consume_slot(unsigned int tag,unsigned long long value)",
    "prototype caller64 unsigned long long caller64(unsigned long long left,unsigned long long right)",
    "prototype caller_high32 unsigned int caller_high32(unsigned long long left,unsigned long long right)",
    "prototype caller_high16 unsigned short caller_high16(unsigned long long left,unsigned long long right)",
    "prototype caller_high8 unsigned char caller_high8(unsigned long long left,unsigned long long right)",
    "prototype caller_bool bool caller_bool(unsigned long long left,unsigned long long right)",
    "prototype caller_ignored unsigned int caller_ignored(unsigned long long left,unsigned long long right)",
];

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/callwide")
}

impl Case {
    fn name(self) -> String {
        format!(
            "{}_{}",
            self.stem,
            if self.dwarf { "dwarf" } else { "declared" }
        )
    }

    fn image(self) -> PathBuf {
        let path = fixtures().join(format!("{}.elf", self.name()));
        assert!(
            path.is_file(),
            "missing verified callwide fixture {}",
            path.display()
        );
        path
    }

    fn command(self, verb: &str, callwide: Option<&str>, bejoin: &str) -> Command {
        self.command_for(verb, &self.image(), callwide, bejoin)
    }

    fn command_for(
        self,
        verb: &str,
        image: &Path,
        callwide: Option<&str>,
        bejoin: &str,
    ) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_unlace"));
        command
            .arg(verb)
            .arg(image)
            .args(["--sleighpath"])
            .arg(
                unlace_base::env::var_os("UNLACE_CALLWIDE_SPECS")
                    .map_or_else(|| common::repo_root().join("specs"), PathBuf::from),
            )
            .args([
                "--option",
                "bejoin",
                bejoin,
                "--option",
                "dwarf",
                if self.dwarf { "on" } else { "off" },
                "--option",
                "narrowext",
                self.narrowext,
            ]);
        if let Some(value) = callwide {
            command.args(["--option", "callwide", value]);
        }
        if !self.dwarf {
            for assertion in ASSERTIONS {
                command.args(["--assert", assertion]);
            }
            command.arg("--assert-strict");
        }
        command
    }
}

fn output(command: &mut Command) -> String {
    let result = process::required_output(command);
    String::from_utf8(result.stdout).expect("UTF-8 CLI output")
}

fn records(command: &mut Command) -> BTreeMap<String, Value> {
    let text = output(command.arg("--json"));
    let document: Value = serde_json::from_str(&text).expect("valid decompile JSON");
    assert!(document["error"].is_null(), "run failed: {text}");
    let functions = document["functions"].as_array().expect("function records");
    let mut result = BTreeMap::new();
    for function in functions {
        assert!(function["error"].is_null(), "function failed: {function}");
        assert!(
            function["code"].is_string(),
            "missing function body: {function}"
        );
        let name = function["name"].as_str().expect("function name").to_owned();
        assert!(
            result.insert(name, function.clone()).is_none(),
            "duplicate function record"
        );
    }
    assert!(!result.is_empty(), "empty decompilation: {text}");
    result
}

fn code<'a>(records: &'a BTreeMap<String, Value>, name: &str) -> &'a str {
    records
        .get(name)
        .unwrap_or_else(|| panic!("missing {name}: {records:?}"))["code"]
        .as_str()
        .expect("function C body")
}

fn signature<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines()
        .find(|line| {
            !line.starts_with([' ', '\t', '/', '#']) && line.contains(&format!(" {name}("))
        })
        .unwrap_or_else(|| panic!("missing {name} signature:\n{text}"))
}

fn require_bodies(records: &BTreeMap<String, Value>, case: Case) {
    for name in ["produce_sum", "caller64"] {
        let body = code(records, name);
        signature(body, name);
    }
    for name in CALLERS {
        let body = code(records, name);
        assert!(
            body.contains("return "),
            "{}: {name} lost its result:\n{body}",
            case.name()
        );
    }
}

fn require_abi(records: &BTreeMap<String, Value>) {
    for (name, count, width) in
        std::iter::once(("produce_sum", 4, 4)).chain(CALLERS.into_iter().map(|name| (name, 2, 8)))
    {
        let Some(record) = records.get(name) else {
            continue;
        };
        let mut arguments: Vec<_> = record["variables"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|variable| variable["kind"] == "arg")
            .map(|variable| {
                (
                    variable["arg_index"].as_u64().unwrap(),
                    variable["size"].as_u64().unwrap(),
                )
            })
            .collect();
        arguments.sort_unstable();
        assert_eq!(
            arguments,
            (0..count).map(|index| (index, width)).collect::<Vec<_>>(),
            "{name}: ABI argument grouping changed"
        );
    }
    if records.contains_key("produce_sum") {
        assert!(
            code(records, "produce_sum").contains("CONCAT44("),
            "producer lost the ordered pair join"
        );
    }
}

#[test]
fn typed_forwarding_promotes_the_producer_and_text_matches_json() {
    for case in CASES {
        let off = records(&mut case.command("decompile-all", Some("off"), "evidence"));
        let on = records(&mut case.command("decompile-all", Some("on"), "evidence"));
        require_bodies(&on, case);
        if case.stem == "mips32_be" {
            assert_ne!(
                code(&off, "produce_sum"),
                code(&on, "produce_sum"),
                "{}: callwide did not change the original MIPS producer",
                case.name()
            );
        }
        let whole = output(&mut case.command("decompile-all", Some("on"), "evidence"));
        for name in ["produce_sum"].into_iter().chain(CALLERS) {
            assert!(
                whole.contains(code(&on, name).trim()),
                "{}: whole text and JSON disagree about {name}:\n{whole}",
                case.name()
            );
        }
    }
}

#[test]
fn selected_text_json_and_address_order_share_the_full_image_verdict() {
    for case in CASES {
        let whole = records(&mut case.command("decompile-all", Some("on"), "evidence"));
        require_bodies(&whole, case);
        require_abi(&whole);
        let address_order = records(case.command("decompile-all", Some("on"), "evidence").args([
            "--option",
            "protoorder",
            "off",
        ]));
        require_abi(&address_order);
        assert_eq!(
            code(&whole, "produce_sum"),
            code(&address_order, "produce_sum")
        );
        for name in [
            "produce_sum",
            "caller64",
            "caller_high8",
            "caller_bool",
            "caller_ignored",
        ] {
            let selected = records(
                case.command("decompile-all", Some("on"), "evidence")
                    .args(["--functions", name]),
            );
            assert_eq!(selected.len(), 1, "selection expanded beyond {name}");
            require_abi(&selected);
        }
    }
}

#[test]
fn dwarf_without_assertions_supplies_identical_parallel_contracts() {
    for case in CASES.into_iter().filter(|case| case.dwarf) {
        let serial = records(&mut case.command("decompile-all", Some("on"), "evidence"));
        require_bodies(&serial, case);
        require_abi(&serial);
        let parallel = records(case.command("decompile-all", Some("on"), "evidence").args([
            "--jobs",
            "2",
            "--jobs-chunk",
            "1",
        ]));
        require_abi(&parallel);
        assert_eq!(code(&serial, "produce_sum"), code(&parallel, "produce_sum"));
    }
}

#[test]
fn default_off_and_legacy_bejoin_modes_keep_complete_records() {
    for case in CASES.into_iter().filter(|case| !case.dwarf) {
        let default = records(&mut case.command("decompile-all", None, "evidence"));
        let off = records(&mut case.command("decompile-all", Some("off"), "evidence"));
        assert_eq!(
            default,
            off,
            "{}: callwide changed the default",
            case.name()
        );
        for mode in ["off", "on"] {
            let baseline = records(&mut case.command("decompile-all", Some("off"), mode));
            let enabled = records(&mut case.command("decompile-all", Some("on"), mode));
            assert_eq!(
                baseline,
                enabled,
                "{}: callwide changed legacy bejoin {mode}",
                case.name()
            );
        }
    }
}

#[test]
fn returnable_mips_entries_and_arm_images_keep_complete_records_and_text() {
    for stem in ["mips32_be_missing_root", "arm32_be"] {
        for dwarf in [false, true] {
            let case = Case {
                stem,
                dwarf,
                narrowext: "abi",
            };
            let off = records(&mut case.command("decompile-all", Some("off"), "evidence"));
            let on = records(&mut case.command("decompile-all", Some("on"), "evidence"));
            assert_eq!(off, on, "{}: unsupported image changed", case.name());
            let off_text = output(&mut case.command("decompile-all", Some("off"), "evidence"));
            let on_text = output(&mut case.command("decompile-all", Some("on"), "evidence"));
            assert_eq!(
                off_text,
                on_text,
                "{}: unsupported text changed",
                case.name()
            );
        }
    }
    for narrowext in ["abi", "off"] {
        let case = Case {
            stem: "mips32_be",
            dwarf: true,
            narrowext,
        };
        let off = records(&mut case.command("decompile-all", Some("off"), "evidence"));
        let on = records(&mut case.command("decompile-all", Some("on"), "evidence"));
        assert_eq!(
            off, on,
            "narrowext {narrowext}: incompatible DWARF output changed records"
        );
    }
}

fn patched_mips(case: Case, name: &str, edits: &[(&str, u64, u32, u32)]) -> PathBuf {
    let mut bytes = std::fs::read(case.image()).expect("verified MIPS fixture");
    let offsets = {
        let file = object::File::parse(bytes.as_slice()).expect("MIPS fixture ELF");
        assert_eq!(file.architecture(), object::Architecture::Mips);
        assert!(!file.is_little_endian());
        edits
            .iter()
            .map(|(function, delta, expected, replacement)| {
                let symbol = file
                    .symbols()
                    .find(|symbol| symbol.name() == Ok(*function))
                    .unwrap_or_else(|| panic!("missing mutation target {function}"));
                assert_eq!(delta % 4, 0);
                assert!(
                    delta + 4 <= symbol.size(),
                    "{function}: mutation outside body"
                );
                let section = file
                    .section_by_index(symbol.section_index().unwrap())
                    .unwrap();
                let (start, size) = section.file_range().expect("file-backed target code");
                let within = symbol.address() - section.address() + delta;
                assert!(within + 4 <= size);
                let offset = usize::try_from(start + within).unwrap();
                let word = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap());
                assert_eq!(word, *expected, "{name}: {function}+{delta:#x} changed");
                (offset, *replacement)
            })
            .collect::<Vec<_>>()
    };
    for (offset, replacement) in offsets {
        bytes[offset..offset + 4].copy_from_slice(&replacement.to_be_bytes());
    }
    let path = common::scratch_file(&format!("callwide-{}-{name}", case.name()), "elf");
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn altered_forwarding_and_return_paths_refuse_for_the_same_producer() {
    type Mutation = (&'static str, &'static [(&'static str, u64, u32, u32)]);
    let mutations: &[Mutation] = &[
        (
            "swapped",
            &[
                ("caller64", 16, 0x0040_2021, 0x0060_2021),
                ("caller64", 24, 0x0060_2821, 0x0040_2821),
            ],
        ),
        ("partial", &[("caller64", 16, 0x0040_2021, 0x3044_ffff)]),
        (
            "stale-low",
            &[
                ("produce_sum", 4, 0x00e5_1821, 0x00e5_4821),
                ("produce_sum", 8, 0x0067_102b, 0x0127_102b),
            ],
        ),
        (
            "unrelated",
            &[
                ("caller64", 16, 0x0040_2021, 0x2404_0001),
                ("caller64", 24, 0x0060_2821, 0x2405_0002),
            ],
        ),
        ("two-formals", &[("caller64", 20, 0x0c04_0039, 0x0c04_003c)]),
        ("wrong-slot", &[("caller64", 20, 0x0c04_0039, 0x0c04_003e)]),
        (
            "low-only-caller",
            &[("caller_high8", 16, 0x3042_00ff, 0x3062_00ff)],
        ),
        (
            "wrong-ra-cell",
            &[("caller64", 28, 0x8fbf_0014, 0x8fbf_0010)],
        ),
        (
            "bad-sp-delay",
            &[("caller64", 36, 0x27bd_0018, 0x27bd_0014)],
        ),
    ];
    for case in CASES {
        let positive_off = records(&mut case.command("decompile-all", Some("off"), "evidence"));
        let positive_on = records(&mut case.command("decompile-all", Some("on"), "evidence"));
        assert_ne!(
            code(&positive_off, "produce_sum"),
            code(&positive_on, "produce_sum")
        );
        for (name, edits) in mutations {
            let image = patched_mips(case, name, edits);
            eprintln!(
                "{}: refusal control {name}; OFF must remain decodable",
                case.name()
            );
            let off =
                records(&mut case.command_for("decompile-all", &image, Some("off"), "evidence"));
            let on =
                records(&mut case.command_for("decompile-all", &image, Some("on"), "evidence"));
            assert_eq!(off, on, "{}: {name} admitted caller evidence", case.name());
        }
    }
}

#[test]
fn mixed_verdict_keeps_refused_producer_records_unchanged() {
    let case = Case {
        stem: "mips32_be_mixed",
        dwarf: true,
        narrowext: "compiler",
    };
    let off = records(&mut case.command("decompile-all", Some("off"), "evidence"));
    let on = records(&mut case.command("decompile-all", Some("on"), "evidence"));
    assert_ne!(code(&off, "produce_sum"), code(&on, "produce_sum"));
    for name in ["produce_rejected", "caller_rejected", "contract_rejected"] {
        assert_eq!(off.get(name), on.get(name), "{name}: refused model changed");
        assert_eq!(
            signature(code(&off, name), name),
            signature(code(&on, name), name),
            "{name}: refused signature changed"
        );
    }
}
