//! Explicit pointer members relocate indexed addresses inside mapped globals.
#![cfg(target_os = "linux")]
use crate::common;
use common::process;
use object::{Object, ObjectSymbol};
use std::process::Command;

#[test]
fn pe32_descriptor_pointer() {
    check("i686-w64-windows-gnu", true, "index");
}
#[test]
fn pe64_descriptor_pointer() {
    check("x86_64-w64-windows-gnu", true, "index");
}
#[test]
fn pe32_masked_index_pointer() {
    check("i686-w64-windows-gnu", true, "((index>>2)&0xf)");
}
#[test]
fn pe64_masked_index_pointer() {
    check("x86_64-w64-windows-gnu", true, "((index>>2)&0xf)");
}
#[test]
fn pe32_integer_control() {
    check("i686-w64-windows-gnu", false, "index");
}
#[test]
fn pe64_integer_control() {
    check("x86_64-w64-windows-gnu", false, "index");
}
#[test]
fn pe32_heap_offset_control() {
    check_heap("i686-w64-windows-gnu");
}
#[test]
fn pe64_heap_offset_control() {
    check_heap("x86_64-w64-windows-gnu");
}

fn decompile(binary: &std::path::Path, entry: u64, facts: &[String]) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_unlace"));
    cmd.arg("decompile-all")
        .arg(binary)
        .args(["--addr", &format!("0x{entry:x}")])
        .arg("--sleighpath")
        .arg(common::repo_root().join("specs"))
        .args([
            "--option",
            "stackviews",
            "on",
            "--option",
            "realtypes",
            "on",
            "--option",
            "ctypes",
            "on",
            "--assert-strict",
        ]);
    for fact in facts {
        cmd.args(["--assert", fact]);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "decompile-all failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn check(target: &str, pointer: bool, slot: &str) {
    if process::optional_output(Command::new("clang").arg("--version")).is_none() {
        return;
    }
    let root = common::scratch_file("indexed-descriptor-pointer", "dir");
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("sample.c");
    let binary = root.join("sample.dll");
    std::fs::write(&source,format!("#define SLOT(index) {slot}\n") + r#"
#define API __declspec(dllexport) __attribute__((noinline))
typedef struct Character {unsigned length;float *data;} Character;
typedef union Descriptor {Character character;void *scalar;} Descriptor;
unsigned char arena[2048];
API float consume(void *opaque){Descriptor *d=opaque;return *d->character.data;}
API float send_slot(int index){Descriptor d;d.character.length=4;d.character.data=(float*)((__UINTPTR_TYPE__)arena+64+(__UINTPTR_TYPE__)SLOT(index)*4);return consume(&d);}
"#).unwrap();
    process::required_output(
        Command::new("clang")
            .arg(format!("--target={target}"))
            .args(["-O0", "-shared", "-nostdlib", "-Wl,--entry,0"])
            .arg(&source)
            .arg("-o")
            .arg(&binary),
    );
    let bytes = std::fs::read(&binary).unwrap();
    let image = object::File::parse(bytes.as_slice()).unwrap();
    let exports = image.exports().unwrap();
    let addr = |name: &[u8]| exports.iter().find(|e| e.name() == name).unwrap().address();
    let entry = addr(b"send_slot");
    let consumer = addr(b"consume");
    let arena = image
        .symbols()
        .find(|s| matches!(s.name(), Ok("arena" | "_arena")))
        .expect("global arena symbol")
        .address();
    let wide = target.starts_with("x86_64");
    let name = if wide { "send_slot" } else { "_send_slot" };
    let word = if wide {
        "unsigned long long"
    } else {
        "unsigned int"
    };
    let data = if pointer { "float *" } else { word };
    let facts = [
        format!("prototype 0x{entry:x} float __cdecl send_slot(int index)"),
        format!("prototype 0x{consumer:x} float __cdecl consume(void *opaque)"),
        "typedef struct Arena {unsigned char prefix[64];float bank[496];} Arena;".into(),
        format!("data 0x{arena:x} Arena arena"),
        format!("typedef struct TypedCharacter {{unsigned length;{data} data;}} TypedCharacter;"),
        "typedef union Descriptor {TypedCharacter character;void *scalar;} Descriptor;".into(),
        format!("type {name}::v1 Descriptor"),
    ];
    let body = decompile(&binary, entry, &facts);
    println!("{target} pointer={pointer}\n{body}");
    if pointer {
        assert!(
            !body.contains(&format!("0x{:x}", arena + 64)),
            "fixed binary address escaped pointer relocation:\n{body}"
        );
        assert!(
            !body.contains("(float *)(float *)"),
            "pointer cast repeated:\n{body}"
        );
    } else {
        assert!(
            body.contains(&format!("0x{:x}", arena + 64)),
            "integer control changed:\n{body}"
        );
    }
    let _ = std::fs::remove_dir_all(root);
}

/// An integer that is itself an address plus a constant inside a mapped
/// global is a byte offset from that integer, not an index into the global.
fn check_heap(target: &str) {
    if process::optional_output(Command::new("clang").arg("--version")).is_none() {
        return;
    }
    let root = common::scratch_file("indexed-descriptor-heap", "dir");
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("sample.c");
    let binary = root.join("sample.dll");
    std::fs::write(&source,r#"
#define API __declspec(dllexport) __attribute__((noinline))
typedef struct Character {unsigned length;float *data;} Character;
typedef union Descriptor {Character character;void *scalar;} Descriptor;
unsigned char arena[2048];
API float consume(void *opaque){Descriptor *d=opaque;return *d->character.data;}
API float send_heap(__UINTPTR_TYPE__ heap){Descriptor d;d.character.length=4;d.character.data=(float*)(heap+(__UINTPTR_TYPE__)OFFSET);return consume(&d);}
"#).unwrap();
    let build = |offset: u64| {
        process::required_output(
            Command::new("clang")
                .arg(format!("--target={target}"))
                .args(["-O0", "-shared", "-nostdlib", "-Wl,--entry,0"])
                .arg(format!("-DOFFSET=0x{offset:x}ULL"))
                .arg(&source)
                .arg("-o")
                .arg(&binary),
        );
        let bytes = std::fs::read(&binary).unwrap();
        let image = object::File::parse(bytes.as_slice()).unwrap();
        let exports = image.exports().unwrap();
        let addr = |name: &[u8]| exports.iter().find(|e| e.name() == name).unwrap().address();
        let arena = image
            .symbols()
            .find(|s| matches!(s.name(), Ok("arena" | "_arena")))
            .expect("global arena symbol")
            .address();
        (addr(b"send_heap"), addr(b"consume"), arena)
    };
    let (_, _, first) = build(0);
    let (entry, consumer, arena) = build(first + 64);
    assert_eq!(
        arena, first,
        "arena moved when its address became a constant"
    );
    let wide = target.starts_with("x86_64");
    let name = if wide { "send_heap" } else { "_send_heap" };
    let word = if wide {
        "unsigned long long"
    } else {
        "unsigned int"
    };
    let facts = [
        format!("prototype 0x{entry:x} float __cdecl send_heap({word} heap)"),
        format!("prototype 0x{consumer:x} float __cdecl consume(void *opaque)"),
        "typedef struct Arena {unsigned char prefix[64];float bank[496];} Arena;".into(),
        format!("data 0x{arena:x} Arena arena"),
        "typedef struct TypedCharacter {unsigned length;float * data;} TypedCharacter;".into(),
        "typedef union Descriptor {TypedCharacter character;void *scalar;} Descriptor;".into(),
        format!("type {name}::v1 Descriptor"),
    ];
    let body = decompile(&binary, entry, &facts);
    println!("{target} heap\n{body}");
    assert!(
        body.contains(&format!("0x{:x}", arena + 64)) && !body.contains("&arena"),
        "byte offset from an integer address was relocated into arena:\n{body}"
    );
    let _ = std::fs::remove_dir_all(root);
}
