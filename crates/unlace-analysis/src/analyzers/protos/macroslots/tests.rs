//! Tests for the constant groups of library slots ([`super`]).

use super::{Slot, USES, slots_of, wanted};

fn group(name: &str) -> &'static super::Group {
    USES.iter()
        .map(|u| u.group)
        .find(|g| g.name == name)
        .unwrap()
}

#[test]
fn create_file_slots_take_their_groups() {
    let slots: Vec<(Slot, &str)> = slots_of("CreateFileW").map(|(s, g)| (s, g.name)).collect();
    assert!(slots.contains(&(Slot::Arg(1), "FILE_ACCESS_RIGHTS")));
    assert!(slots.contains(&(Slot::Arg(2), "FILE_SHARE_MODE")));
    assert!(slots.contains(&(Slot::Arg(4), "FILE_CREATION_DISPOSITION")));
    assert!(slots.contains(&(Slot::Arg(5), "FILE_FLAGS_AND_ATTRIBUTES")));
    assert_eq!(slots_of("CreateFile2").count(), 3);
    assert_eq!(slots_of("strlen").count(), 0);
}

/// A value two prefix matches share is named by neither, unless the group
/// lists one of them; explicit names keep their order.
#[test]
fn ambiguous_prefix_matches_name_nothing() {
    let macros = [
        ("ERROR_ACCESS_DENIED", 5),
        ("ERROR_BIDI_STATUS_OK", 0),
        ("ERROR_HISTORY_RETRIEVED_RESERVED", 3),
        ("ERROR_INVALID_FUNCTION", 1),
        ("ERROR_LABEL_UNREADABLE", 1),
        ("ERROR_PATH_NOT_FOUND", 3),
        ("ERROR_SUCCESS", 0),
        ("ERROR_TWIN_A", 9000),
        ("ERROR_TWIN_B", 9000),
        ("ERROR_UNIQUE", 9001),
    ];
    let got = group("WIN32_ERROR").constants(macros, u64::from(u32::MAX));
    assert!(got.contains(&(0, "ERROR_SUCCESS")), "{got:?}");
    assert!(got.contains(&(1, "ERROR_INVALID_FUNCTION")), "{got:?}");
    assert!(got.contains(&(3, "ERROR_PATH_NOT_FOUND")), "{got:?}");
    assert!(got.contains(&(5, "ERROR_ACCESS_DENIED")), "{got:?}");
    assert!(got.contains(&(9001, "ERROR_UNIQUE")), "{got:?}");
    assert!(!got.iter().any(|(v, _)| *v == 9000), "{got:?}");
    assert_eq!(got.iter().filter(|(v, _)| *v == 0).count(), 1);
}

#[test]
fn a_value_is_cut_to_the_slot() {
    let got = group("STD_HANDLE").constants([("STD_OUTPUT_HANDLE", -11)], u64::from(u32::MAX));
    assert_eq!(got, vec![(0xffff_fff5, "STD_OUTPUT_HANDLE")]);
}

#[test]
fn wanted_names_come_from_the_groups() {
    assert!(wanted("OPEN_EXISTING"));
    assert!(wanted("ERROR_ANYTHING_AT_ALL"));
    assert!(!wanted("OPEN_FLAG_X"));
    assert!(!wanted("DNS_ERROR_RCODE_NO_ERROR"));
}
