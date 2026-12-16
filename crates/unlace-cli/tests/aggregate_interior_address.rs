//! Explicit aggregate mappings must relocate interior field addresses too.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use crate::common;
use common::process;
use object::{Object, ObjectSymbol};
use std::process::Command;

#[test]
fn mapped_struct_array_fields_use_independent_storage() {
    if process::optional_output(Command::new("clang").arg("--version")).is_none() {
        return;
    }
    let root = common::scratch_file("aggregate-interior-address", "dir");
    std::fs::create_dir_all(&root).unwrap();
    let original = root.join("original.c");
    std::fs::write(&original, r#"
struct pair {float real,imag;};
__attribute__((used)) static const struct pair samples[4]={{1,2},{3,5},{7,11},{13,17}};
__attribute__((noinline)) float imaginary(unsigned index) {return samples[index&3].imag;}
__attribute__((noinline)) float real(unsigned index) {return samples[index&3].real;}
__attribute__((noinline)) unsigned long numeric(unsigned index) {return (unsigned long)index+(unsigned long)&samples[0].imag;}
#ifdef FIXTURE_MAIN
int main(void){return 0;}
#endif
"#).unwrap();
    let sample = root.join("sample");
    process::required_output(
        Command::new("clang")
            .args(["-O1", "-fno-pie", "-no-pie", "-DFIXTURE_MAIN"])
            .arg(&original)
            .arg("-o")
            .arg(&sample),
    );
    let bytes = std::fs::read(&sample).unwrap();
    let image = object::File::parse(bytes.as_slice()).unwrap();
    let address = image
        .symbols()
        .find(|s| s.name().ok() == Some("samples"))
        .unwrap()
        .address();
    let mapping = format!("data 0x{address:x} sample_pair validation_samples[4]");
    let (printed, stderr, rc) = common::run_unlace(&[
        "decompile-all",
        sample.to_str().unwrap(),
        "--functions",
        "imaginary,real,numeric",
        "--assert",
        "typedef struct sample_pair {float real;float imag;} sample_pair;",
        "--assert",
        &mapping,
        "--assert",
        "prototype imaginary float imaginary(unsigned int index)",
        "--assert",
        "prototype real float real(unsigned int index)",
        "--assert",
        "prototype numeric unsigned long numeric(unsigned int index)",
        "--assert-strict",
    ]);
    assert_eq!(rc, 0, "{stderr}");
    let memory_functions = printed.split("// Function: numeric").next().unwrap();
    assert!(
        !memory_functions.contains(&format!("0x{:x}", address + 4)),
        "{printed}"
    );
    std::fs::remove_dir_all(root).unwrap();
}
