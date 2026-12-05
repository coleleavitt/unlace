use crate::common;

/// `switchtable_flat.c` compiled by clang -O2 for each target, linked with ld.lld at 0x10000:
/// `dispatch` switches on an unsigned index with twelve dense cases, so the compiler emits one
/// range check and a flat jump table in `.rodata` (12 words). Switch recovery has no
/// per-architecture shape recogniser (`p2_lift/jumptable.rs` is the one generic path); these tests
/// pin that it reads each architecture's dispatch sequence as a twelve-case switch.
fn decompile(binary: &str) -> String {
    let path = common::fixture(binary);
    let (out, stderr, rc) = common::run_unlace(&["decompile", path.as_str(), "dispatch"]);
    assert_eq!(rc, 0, "{stderr}");
    out
}

/// PowerPC32 (big endian), absolute table: `cmplwi r3,11; bgt; slwi r3,r3,2; addis/li` for the table address; `lwzx r3,r3,r5; mtctr r3; bctr`.
#[test]
fn powerpc32_absolute_table_is_a_twelve_case_switch() {
    let out = decompile("switchtable_ppc32");
    assert_eq!(
        out.trim_end(),
        r#"unsigned int dispatch(unsigned int a0,unsigned int a1)
{
  switch(a0) {
    case 0:
      g = a1 * 3;
      return a1 ^ 7;
    case 1:
      g = a1 * 5 + 1;
      return a1 ^ 8;
    case 2:
      g = a1 * 7 + 4;
      return a1 ^ 9;
    case 3:
      g = a1 * 9 + 9;
      return a1 ^ 10;
    case 4:
      g = a1 * 0xb + 0x10;
      return a1 ^ 0xb;
    case 5:
      g = a1 * 0xd + 0x19;
      return a1 ^ 0xc;
    case 6:
      g = a1 * 0xf + 0x24;
      return a1 ^ 0xd;
    case 7:
      g = a1 * 0x11 + 0x31;
      return a1 ^ 0xe;
    case 8:
      g = a1 * 0x13 + 0x40;
      return a1 ^ 0xf;
    case 9:
      g = a1 * 0x15 + 0x51;
      return a1 ^ 0x10;
    case 10:
      g = a1 * 0x17 + 100;
      return a1 ^ 0x11;
    case 0xb:
      g = a1 * 0x19 + 0x79;
      return a1 ^ 0x12;
    default:
      return a1 + 0x55;
  }
}"#
    );
}


/// RISC-V 64, absolute table: `bltu` guard, `slli a0,a0,2; lui/addi` for the table address, `add; lw; jr a0`.
#[test]
fn riscv64_absolute_table_is_a_twelve_case_switch() {
    let out = decompile("switchtable_rv64");
    assert_eq!(
        out.trim_end(),
        r#"unsigned long dispatch(unsigned long a0,unsigned long a1)
{
  int v1; // a1
  v1 = a1;
  switch(a0) {
    case 0:
      g = v1 * 3;
      return a1 ^ 7;
    case 1:
      g = v1 * 5 + 1;
      return a1 ^ 8;
    case 2:
      g = v1 * 7 + 4;
      return a1 ^ 9;
    case 3:
      g = v1 * 9 + 9;
      return a1 ^ 10;
    case 4:
      g = v1 * 0xb + 0x10;
      return a1 ^ 0xb;
    case 5:
      g = v1 * 0xd + 0x19;
      return a1 ^ 0xc;
    case 6:
      g = v1 * 0xf + 0x24;
      return a1 ^ 0xd;
    case 7:
      g = v1 * 0x11 + 0x31;
      return a1 ^ 0xe;
    case 8:
      g = v1 * 0x13 + 0x40;
      return a1 ^ 0xf;
    case 9:
      g = v1 * 0x15 + 0x51;
      return a1 ^ 0x10;
    case 10:
      g = v1 * 0x17 + 100;
      return a1 ^ 0x11;
    case 0xb:
      g = v1 * 0x19 + 0x79;
      return a1 ^ 0x12;
    default:
      return (long)(v1 + 0x55);
  }
}"#
    );
}


/// RISC-V 32, the same dispatch sequence with 32-bit registers.
#[test]
fn riscv32_absolute_table_is_a_twelve_case_switch() {
    let out = decompile("switchtable_rv32");
    assert_eq!(
        out.trim_end(),
        r#"unsigned int dispatch(unsigned int a0,unsigned int a1)
{
  switch(a0) {
    case 0:
      g = a1 * 3;
      return a1 ^ 7;
    case 1:
      g = a1 * 5 + 1;
      return a1 ^ 8;
    case 2:
      g = a1 * 7 + 4;
      return a1 ^ 9;
    case 3:
      g = a1 * 9 + 9;
      return a1 ^ 10;
    case 4:
      g = a1 * 0xb + 0x10;
      return a1 ^ 0xb;
    case 5:
      g = a1 * 0xd + 0x19;
      return a1 ^ 0xc;
    case 6:
      g = a1 * 0xf + 0x24;
      return a1 ^ 0xd;
    case 7:
      g = a1 * 0x11 + 0x31;
      return a1 ^ 0xe;
    case 8:
      g = a1 * 0x13 + 0x40;
      return a1 ^ 0xf;
    case 9:
      g = a1 * 0x15 + 0x51;
      return a1 ^ 0x10;
    case 10:
      g = a1 * 0x17 + 100;
      return a1 ^ 0x11;
    case 0xb:
      g = a1 * 0x19 + 0x79;
      return a1 ^ 0x12;
    default:
      return a1 + 0x55;
  }
}"#
    );
}


/// RISC-V 64 built -fPIC: the scaled index is added to an `auipc`-formed table base and the loaded word is a table-relative offset (`lw; add a0,a0,a2; jr a0`).
#[test]
fn riscv64_relative_table_is_a_twelve_case_switch() {
    let out = decompile("switchtable_pic_rv64");
    assert_eq!(
        out.trim_end(),
        r#"unsigned long dispatch(unsigned long a0,unsigned long a1)
{
  int v1; // a1
  v1 = a1;
  switch(a0) {
    case 0:
      g = v1 * 3;
      return a1 ^ 7;
    case 1:
      g = v1 * 5 + 1;
      return a1 ^ 8;
    case 2:
      g = v1 * 7 + 4;
      return a1 ^ 9;
    case 3:
      g = v1 * 9 + 9;
      return a1 ^ 10;
    case 4:
      g = v1 * 0xb + 0x10;
      return a1 ^ 0xb;
    case 5:
      g = v1 * 0xd + 0x19;
      return a1 ^ 0xc;
    case 6:
      g = v1 * 0xf + 0x24;
      return a1 ^ 0xd;
    case 7:
      g = v1 * 0x11 + 0x31;
      return a1 ^ 0xe;
    case 8:
      g = v1 * 0x13 + 0x40;
      return a1 ^ 0xf;
    case 9:
      g = v1 * 0x15 + 0x51;
      return a1 ^ 0x10;
    case 10:
      g = v1 * 0x17 + 100;
      return a1 ^ 0x11;
    case 0xb:
      g = v1 * 0x19 + 0x79;
      return a1 ^ 0x12;
    default:
      return (long)(v1 + 0x55);
  }
}"#
    );
}

