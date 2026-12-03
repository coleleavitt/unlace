use std::rc::Rc;

use unlace_base::xml::{Element, xml_tree};
use unlace_num::pcoderaw::VarnodeData;

use super::output;

/// The System V `<output>` list of `x86-64-gcc.cspec`.
const SYSV: &str = r#"<output>
  <pentry minsize="1" maxsize="8" metatype="float"><register name="XMM0_Qa"/></pentry>
  <pentry minsize="1" maxsize="8" metatype="float"><register name="XMM1_Qa"/></pentry>
  <pentry minsize="1" maxsize="8"><register name="RAX"/></pentry>
  <pentry minsize="1" maxsize="8"><register name="RDX"/></pentry>
  <rule><datatype name="any"/><hidden_return/></rule>
</output>"#;

/// The Microsoft x64 `<output>` list of `x86-64-win.cspec`.
const MS_X64: &str = r#"<output>
  <pentry minsize="4" maxsize="8" metatype="float"><register name="XMM0_Qa"/></pentry>
  <pentry minsize="1" maxsize="8"><register name="RAX"/></pentry>
</output>"#;

fn list(xml: &str) -> Rc<Element> {
    Rc::clone(xml_tree(xml.as_bytes()).expect("well-formed").get_root())
}

/// A language whose `ST0` is `size` bytes.
fn st0(size: u32) -> impl Fn(&[u8]) -> Option<VarnodeData> {
    move |name: &[u8]| {
        (name == b"ST0").then_some(VarnodeData {
            space: None,
            offset: 0x1106,
            size,
        })
    }
}

fn names(list: &Element) -> Vec<String> {
    list.get_children()
        .iter()
        .map(|c| match c.get_name() {
            "pentry" => {
                String::from_utf8_lossy(super::register_name(c).expect("a register")).into_owned()
            }
            other => other.to_string(),
        })
        .collect()
}

#[test]
fn a_system_v_list_gains_a_ten_byte_st0_after_its_last_entry() {
    let out = output(&list(SYSV), &st0(10)).expect("extended");
    assert_eq!(out.get_name(), "output");
    assert_eq!(
        names(&out),
        ["XMM0_Qa", "XMM1_Qa", "RAX", "RDX", "ST0", "rule"]
    );
    let entry = &out.get_children()[4];
    for (attr, want) in [
        ("minsize", &b"10"[..]),
        ("maxsize", b"10"),
        ("metatype", b"float"),
    ] {
        assert_eq!(entry.get_attribute_value(attr).ok(), Some(want), "{attr}");
    }
}

#[test]
fn a_list_that_already_names_st0_is_unchanged() {
    let named = SYSV.replace(
        "<rule>",
        r#"<pentry minsize="10" maxsize="10" metatype="float"><register name="ST0"/></pentry><rule>"#,
    );
    assert!(output(&list(&named), &st0(10)).is_none());
}

#[test]
fn an_st0_that_is_not_ten_bytes_is_not_offered() {
    assert!(output(&list(SYSV), &st0(8)).is_none());
    assert!(output(&list(SYSV), &|_: &[u8]| None).is_none());
}

#[test]
fn a_microsoft_x64_list_is_unchanged() {
    assert!(output(&list(MS_X64), &st0(10)).is_none());
}
