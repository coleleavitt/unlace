//! `__usercall` locations other than one register, and `__shifted` pointers, in IDA's declaration
//! dialect (`crates/unlace-console/src/idaproto.rs`): a register pair, a stack offset, a scattered
//! value split between a register and the stack, a byte inside a register, a register of an
//! AArch64 target in its own case, and a pointer `delta` bytes into a record, each on a function
//! whose code reads the value from exactly there.
use crate::common;
use object::write::{Object, Symbol, SymbolSection};
use object::{
    Architecture, BinaryFormat, Endianness, SectionKind, SymbolFlags, SymbolKind, SymbolScope,
};

/// A relocatable ELF object whose `.text` is `funcs` back to back.
fn image(arch: Architecture, stem: &str, funcs: &[(&str, &[u8])]) -> std::path::PathBuf {
    let mut object = Object::new(BinaryFormat::Elf, arch, Endianness::Little);
    let section = object.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
    let mut text = Vec::new();
    for (name, code) in funcs {
        object.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value: text.len() as u64,
            size: code.len() as u64,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(section),
            flags: SymbolFlags::None,
        });
        text.extend_from_slice(code);
    }
    object.append_section_data(section, &text, 16);
    let path = common::scratch_file(stem, "o");
    std::fs::write(&path, object.write().unwrap()).unwrap();
    path
}

/// The x86-32 functions, each reading its arguments from where IDA's declaration says.
fn x86() -> std::path::PathBuf {
    image(
        Architecture::I386,
        "ida-usercall",
        &[
            // twice: add eax,eax; adc edx,edx; ret
            ("twice", &[0x01, 0xc0, 0x11, 0xd2, 0xc3]),
            // caller: mov eax,[esp+4]; mov edx,[esp+8]; call twice; ret
            (
                "caller",
                &[
                    0x8b, 0x44, 0x24, 0x04, 0x8b, 0x54, 0x24, 0x08, 0xe8, 0xee, 0xff, 0xff, 0xff,
                    0xc3,
                ],
            ),
            // pick: mov eax,[esp+8]; sub eax,ecx; ret
            ("pick", &[0x8b, 0x44, 0x24, 0x08, 0x29, 0xc8, 0xc3]),
            // mix: mov eax,ecx; mov edx,[esp+4]; add eax,1; adc edx,0; ret
            (
                "mix",
                &[
                    0x89, 0xc8, 0x8b, 0x54, 0x24, 0x04, 0x83, 0xc0, 0x01, 0x83, 0xd2, 0x00, 0xc3,
                ],
            ),
            // high: movsx eax,ch; ret
            ("high", &[0x0f, 0xbe, 0xc5, 0xc3]),
        ],
    )
}

fn decompile(binary: &std::path::Path, func: &str, asserts: &[&str]) -> (String, String, i32) {
    let mut args = vec![
        "decompile",
        binary.to_str().unwrap(),
        func,
        "--assert-strict",
    ];
    for a in asserts {
        args.extend(["--assert", a]);
    }
    common::run_unlace(&args)
}

fn decompiles(binary: &std::path::Path, func: &str, asserts: &[&str]) -> String {
    let (out, err, code) = decompile(binary, func, asserts);
    assert_eq!(code, 0, "{err}\n{out}");
    assert!(!err.contains("rejected"), "{err}");
    out
}

const TWICE: &str =
    "prototype twice unsigned __int64 __usercall twice@<edx:eax>(unsigned __int64 x@<edx:eax>)";

#[test]
fn a_register_pair_is_one_value_in_both_registers() {
    let binary = x86();
    let out = decompiles(&binary, "twice", &[TWICE]);
    assert!(
        out.contains("unsigned long long twice(unsigned long long x)"),
        "{out}"
    );
    assert!(out.contains("x >> 0x20"), "{out}");
    let caller = decompiles(
        &binary,
        "caller",
        &[
            TWICE,
            "prototype caller unsigned __int64 caller(unsigned __int64 v)",
        ],
    );
    assert!(caller.contains("return twice(v);"), "{caller}");
    let scattered = decompiles(
        &binary,
        "twice",
        &[
            "prototype twice unsigned __int64 __usercall twice@<0:eax, 4:edx>(unsigned __int64 x@<0:eax, 4:edx>)",
        ],
    );
    assert!(
        scattered.contains("unsigned long long twice(unsigned long long x)"),
        "{scattered}"
    );
    std::fs::remove_file(binary).unwrap();
}

#[test]
fn stack_scattered_and_sub_register_locations_place_the_parameters() {
    let binary = x86();
    let out = decompiles(
        &binary,
        "pick",
        &["prototype pick int __usercall pick@<eax>(int a@<ecx>, int b@<^4>)"],
    );
    assert!(out.contains("return b - a;"), "{out}");
    let out = decompiles(
        &binary,
        "mix",
        &[
            "prototype mix unsigned __int64 __usercall mix@<edx:eax>(unsigned __int64 x@<0:ecx, 4:^0.4>)",
        ],
    );
    assert!(out.contains("return x + 1;"), "{out}");
    let out = decompiles(
        &binary,
        "high",
        &["prototype high int __usercall high@<eax>(char c@<ecx^1.1>)"],
    );
    assert!(out.contains("int high(char c)"), "{out}");
    assert!(out.contains("return c;"), "{out}");
    std::fs::remove_file(binary).unwrap();
}

#[test]
fn a_location_the_engine_cannot_hold_is_rejected_with_its_reason() {
    let binary = x86();
    for (loc, why) in [
        ("[esi+8]", "memory a register points at"),
        ("@0x1000", "a fixed memory address"),
        ("0:ecx,8:edx", "a gap or an overlap"),
        ("edx:eax", "holds 8 bytes, but the type is 4"),
        ("zz:eax", "names zz, which is not a register here"),
    ] {
        let directive =
            format!("prototype pick int __usercall pick@<eax>(int a@<ecx>, int b@<{loc}>)");
        let (_, err, code) = decompile(&binary, "pick", &[&directive]);
        assert_ne!(code, 0, "{loc}: {err}");
        assert!(err.contains(why), "{loc}: {err}");
    }
    std::fs::remove_file(binary).unwrap();
}

#[test]
fn an_aarch64_register_is_found_in_its_own_case() {
    // add x0, x1, #1; ret
    let binary = image(
        Architecture::Aarch64,
        "ida-usercall-a64",
        &[("inc", &[0x20, 0x04, 0x00, 0x91, 0xc0, 0x03, 0x5f, 0xd6])],
    );
    let out = decompiles(
        &binary,
        "inc",
        &["prototype inc __int64 __usercall inc@<x0>(__int64 a@<x1>)"],
    );
    assert!(out.contains("return a + 1;"), "{out}");
    std::fs::remove_file(binary).unwrap();
}

#[test]
fn a_shifted_pointer_reads_through_its_parent() {
    // get: mov eax,[rdi-4]; add eax,[rdi]; ret
    let binary = image(
        Architecture::X86_64,
        "ida-shifted",
        &[("get", &[0x8b, 0x47, 0xfc, 0x03, 0x07, 0xc3])],
    );
    let out = decompiles(
        &binary,
        "get",
        &[
            "typedef struct S {int a; int b; int c;} S;",
            "prototype get int __fastcall get(int *__shifted(S,8) p)",
        ],
    );
    assert!(out.contains("ADJ(p)->b + ADJ(p)->c"), "{out}");
    std::fs::remove_file(binary).unwrap();
}
