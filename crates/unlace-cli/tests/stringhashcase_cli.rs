use crate::common;

/// `stringhash_djb2_x86_64.c`: `lookup` switches on the djb2 hash of its argument, six cases whose
/// constants are the folded hashes of "alpha" .. "foxtrot", the six words also held in `.rodata`.
/// clang -O0 (`stringhash_djb2_O0_x86_64`) leaves a linear `==` chain and -O1
/// (`stringhash_djb2_x86_64`) a compare tree, so neither prints as a `switch`; the annotation
/// follows the constants of the comparisons. "echo" is four characters, under the five the
/// string inventory keeps, so its constant stays bare.
fn lookup(binary: &str, extra: &[&str]) -> String {
    let path = common::fixture(binary);
    let mut args = vec!["decompile", path.as_str(), "lookup"];
    args.extend_from_slice(extra);
    let (out, stderr, rc) = common::run_unlace(&args);
    assert_eq!(rc, 0, "{stderr}");
    out
}

#[test]
fn the_option_is_off_by_default() {
    assert_eq!(
        lookup("stringhash_djb2_O0_x86_64", &[]).trim_end(),
        r#"unsigned int lookup(unsigned long a0) // return-dupe x6
{
  int v1; // eax | ecx | stack - 0x1c
  v1 = djb2(a0);
  if (v1 == -0x44e283c5)
    return 0x2d;
  if (v1 == -0x3dc6bd23)
    return 0x18;
  if (v1 == 0xf176c2b)
    return 10;
  if (v1 != 0xf2c90ff) {
    if (v1 == 0xf49cf8f)
      return 0x1f;
    if (v1 != 0x7c9624c4)
      return 0xffffffff;
    return 0x26;
  }
  return 0x11;
}"#
    );
    assert_eq!(
        lookup("stringhash_djb2_O0_x86_64", &["--option", "stringhashcase", "off"]).trim_end(),
        r#"unsigned int lookup(unsigned long a0) // return-dupe x6
{
  int v1; // eax | ecx | stack - 0x1c
  v1 = djb2(a0);
  if (v1 == -0x44e283c5)
    return 0x2d;
  if (v1 == -0x3dc6bd23)
    return 0x18;
  if (v1 == 0xf176c2b)
    return 10;
  if (v1 != 0xf2c90ff) {
    if (v1 == 0xf49cf8f)
      return 0x1f;
    if (v1 != 0x7c9624c4)
      return 0xffffffff;
    return 0x26;
  }
  return 0x11;
}"#
    );
}

#[test]
fn a_linear_chain_names_the_strings_its_constants_hash() {
    assert_eq!(
        lookup("stringhash_djb2_O0_x86_64", &["--option", "stringhashcase", "on"]).trim_end(),
        r#"unsigned int lookup(unsigned long a0) // return-dupe x6
{
  int v1; // eax | ecx | stack - 0x1c
  v1 = djb2(a0);
  if (v1 == -0x44e283c5 /* "foxtrot" */)
    return 0x2d;
  if (v1 == -0x3dc6bd23 /* "charlie" */)
    return 0x18;
  if (v1 == 0xf176c2b /* "alpha" */)
    return 10;
  if (v1 != 0xf2c90ff /* "bravo" */) {
    if (v1 == 0xf49cf8f /* "delta" */)
      return 0x1f;
    if (v1 != 0x7c9624c4)
      return 0xffffffff;
    return 0x26;
  }
  return 0x11;
}"#
    );
}

#[test]
fn a_compare_tree_names_the_strings_its_constants_hash() {
    assert_eq!(
        lookup("stringhash_djb2_x86_64", &[]).trim_end(),
        r#"unsigned long lookup(void) // return-dupe
{
  int v1; // eax | ecx
  v1 = djb2();
  if (0xf2c90fe < v1) {
    if (v1 == 0x7c9624c4)
      return 0x26;
    if (v1 != 0xf49cf8f) {
      if (v1 != 0xf2c90ff)
        return 0xffffffff;
      return 0x11;
    }
    return 0x1f;
  }
  if (v1 == -0x44e283c5)
    return 0x2d;
  if (v1 != -0x3dc6bd23) {
    if (v1 != 0xf176c2b)
      return 0xffffffff;
    return 10;
  }
  return 0x18;
}"#
    );
    assert_eq!(
        lookup("stringhash_djb2_x86_64", &["--option", "stringhashcase", "on"]).trim_end(),
        r#"unsigned long lookup(void) // return-dupe
{
  int v1; // eax | ecx
  v1 = djb2();
  if (0xf2c90fe < v1) {
    if (v1 == 0x7c9624c4)
      return 0x26;
    if (v1 != 0xf49cf8f /* "delta" */) {
      if (v1 != 0xf2c90ff /* "bravo" */)
        return 0xffffffff;
      return 0x11;
    }
    return 0x1f;
  }
  if (v1 == -0x44e283c5 /* "foxtrot" */)
    return 0x2d;
  if (v1 != -0x3dc6bd23 /* "charlie" */) {
    if (v1 != 0xf176c2b /* "alpha" */)
      return 0xffffffff;
    return 10;
  }
  return 0x18;
}"#
    );
}
