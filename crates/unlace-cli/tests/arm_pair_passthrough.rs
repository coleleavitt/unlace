//! `passthrough` hands a 32-bit ARM forwarder's `long long` on as the one
//! parameter its callee takes in an aligned register pair under `armpairparam`
//! (the default), instead of the first register alone: `fwd_inc64` (`b inc64`)
//! printed `long long fwd_inc64(unsigned int a0) { return inc64(a0); }`, the
//! `r1` half of its input silently dropped, once the callee's own parameter
//! was recovered as one 8-byte value. Off, the forwarders keep the two `int`s.
use crate::common;
use object::write::{Object, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, FileFlags, SectionKind, SymbolFlags, SymbolKind,
    SymbolScope,
};
use std::process::Command;

/// Hand-encoded A32, in layout order; a `b`/`bl` word is resolved by [`image`].
///
/// ```text
/// inc64:      adds r0,r0,#1; adc r1,r1,#0; bx lr                    r1:r0 in and out
/// fwd_inc64:  b inc64
/// passer:     push {r4,lr}; bl inc64; pop {r4,pc}
/// take64:     adds r0,r0,#1; adc r1,r1,#0; str r0,[r2]; str r1,[r2,#4]; bx lr
/// fwd_take64: b take64
/// ```
const FUNCS: [(&str, &[Word]); 5] = [
    (
        "inc64",
        &[
            Word::Op(0xe2900001),
            Word::Op(0xe2a11000),
            Word::Op(0xe12fff1e),
        ],
    ),
    ("fwd_inc64", &[Word::B("inc64")]),
    (
        "passer",
        &[
            Word::Op(0xe92d4010),
            Word::Bl("inc64"),
            Word::Op(0xe8bd8010),
        ],
    ),
    (
        "take64",
        &[
            Word::Op(0xe2900001),
            Word::Op(0xe2a11000),
            Word::Op(0xe5820000),
            Word::Op(0xe5821004),
            Word::Op(0xe12fff1e),
        ],
    ),
    ("fwd_take64", &[Word::B("take64")]),
];

enum Word {
    Op(u32),
    B(&'static str),
    Bl(&'static str),
}

fn image() -> Vec<u8> {
    let mut object = Object::new(BinaryFormat::Elf, Architecture::Arm, Endianness::Little);
    object.flags = FileFlags::Elf {
        os_abi: 0,
        abi_version: 0,
        e_flags: 0x0500_0000,
    };
    let text = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    let mut at = 0u64;
    let starts: Vec<(&str, u64)> = FUNCS
        .iter()
        .map(|(name, words)| {
            let start = at;
            at += words.len() as u64 * 4;
            (*name, start)
        })
        .collect();
    let start_of = |name: &str| starts.iter().find(|(n, _)| *n == name).unwrap().1;
    let mut bytes = Vec::new();
    for (name, words) in FUNCS {
        object.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value: start_of(name),
            size: words.len() as u64 * 4,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::None,
        });
        for word in words {
            let here = bytes.len() as u64;
            let branch = |link: u32, target: &str| {
                let offset = (start_of(target) as i64 - (here as i64 + 8)) >> 2;
                0xea00_0000 | link | (offset as u32 & 0x00ff_ffff)
            };
            let encoded = match word {
                Word::Op(op) => *op,
                Word::B(target) => branch(0, target),
                Word::Bl(target) => branch(0x0100_0000, target),
            };
            bytes.extend(encoded.to_le_bytes());
        }
    }
    object.append_section_data(text, &bytes, 4);
    object.write().unwrap()
}

fn decompile(stem: &str, options: &[&str]) -> String {
    let path = common::scratch_file(stem, "o");
    std::fs::write(&path, image()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_unlace"))
        .arg("decompile-all")
        .arg(&path)
        .args(options)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&path);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

fn function<'a>(text: &'a str, name: &str) -> &'a str {
    let marker = format!("// Function: {name} @");
    text.split(&marker)
        .nth(1)
        .unwrap_or_else(|| panic!("no {name}:\n{text}"))
        .split("// Function:")
        .next()
        .unwrap()
}

#[test]
fn a_forwarded_register_pair_is_the_callee_s_one_parameter() {
    let text = decompile(
        "arm-pair-passthrough-on",
        &["--option", "armpairparam", "on"],
    );
    let inc64 = function(&text, "inc64");
    assert!(inc64.contains("long long inc64(long long a0)"), "{inc64}");
    for (name, call) in [
        ("fwd_inc64", "return inc64(a0); // tail-call"),
        ("passer", "return inc64(a0);"),
    ] {
        let body = function(&text, name);
        assert!(
            body.contains(&format!("long long {name}(long long a0)")),
            "{name}: {body}"
        );
        assert!(body.contains(call), "{name}: {body}");
    }
    let fwd_take64 = function(&text, "fwd_take64");
    assert!(
        fwd_take64.contains("void fwd_take64(long long a0,long long *a1)"),
        "{fwd_take64}"
    );
    assert!(
        fwd_take64.contains("take64(a0,a1); // tail-call"),
        "{fwd_take64}"
    );
}

#[test]
fn armpairparam_off_forwards_the_pair_as_two_words() {
    let text = decompile(
        "arm-pair-passthrough-off",
        &["--option", "armpairparam", "off"],
    );
    let fwd_inc64 = function(&text, "fwd_inc64");
    assert!(
        fwd_inc64.contains("fwd_inc64(unsigned int a0,int a1)"),
        "{fwd_inc64}"
    );
    assert!(
        fwd_inc64.contains("return inc64(a0,a1); // tail-call"),
        "{fwd_inc64}"
    );
    let fwd_take64 = function(&text, "fwd_take64");
    assert!(
        fwd_take64.contains("take64(a0,a1,a2); // tail-call"),
        "{fwd_take64}"
    );
}
