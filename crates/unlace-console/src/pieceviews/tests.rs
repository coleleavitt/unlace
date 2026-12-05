use super::*;

fn scalar(name: &str, address: u64, ty: &str, size: i64) -> GlobalInfo {
    GlobalInfo {
        address,
        name: name.into(),
        declaration: format!("{ty} {name}"),
        size,
        unknown: false,
        direct: true,
        aggregate: false,
        elem: false,
        integer: true,
    }
}

fn views(globals: &[GlobalInfo]) -> BTreeMap<u64, String> {
    declarations(globals.iter(), &BTreeSet::new(), &[], &BTreeMap::new())
}

#[test]
fn a_piece_inside_the_owner_is_a_macro_over_its_address() {
    let declared = views(&[
        scalar("dat_4040", 0x4040, "unsigned long", 8),
        scalar("dat_4044", 0x4044, "unsigned int", 4),
        scalar("dat_4046", 0x4046, "unsigned short", 2),
    ]);
    assert_eq!(declared[&0x4040], "extern unsigned long dat_4040;");
    assert_eq!(
        declared[&0x4044],
        "#define dat_4044 (*(unsigned int *)((unsigned char *)&dat_4040 + 0x4))"
    );
    assert_eq!(
        declared[&0x4046],
        "#define dat_4046 (*(unsigned short *)((unsigned char *)&dat_4040 + 0x6))"
    );
}

#[test]
fn a_pointer_piece_keeps_its_pointer_type() {
    let declared = views(&[
        scalar("dat_4040", 0x4040, "unsigned long", 8),
        scalar("dat_4044", 0x4044, "char *", 4),
    ]);
    assert_eq!(
        declared[&0x4044],
        "#define dat_4044 (*(char * *)((unsigned char *)&dat_4040 + 0x4))"
    );
}

#[test]
fn a_group_the_owner_does_not_cover_stays_diagnostic() {
    let tail = scalar("dat_4044", 0x4044, "unsigned long", 8);
    let owner = scalar("dat_4040", 0x4040, "unsigned int", 4);
    let odd = scalar("dat_4041", 0x4041, "undefined3", 3);
    let at_two_addresses = scalar("dat_4044", 0x5000, "unsigned int", 4);
    for group in [
        vec![owner.clone(), tail],
        vec![scalar("dat_4040", 0x4040, "unsigned long", 8), odd],
        vec![
            scalar("dat_4040", 0x4040, "unsigned long", 8),
            scalar("dat_4044", 0x4044, "unsigned int", 4),
            at_two_addresses,
        ],
        vec![
            scalar("dat_4040", 0x4040, "unsigned long", 8),
            scalar("dat_4044", 0x4044, "int dat_4044[1]", 4),
        ],
    ] {
        assert!(views(&group).is_empty(), "{group:?}");
    }
    let taken = BTreeMap::from([(0x4044, "x".to_string())]);
    let both = [
        scalar("dat_4040", 0x4040, "unsigned long", 8),
        scalar("dat_4044", 0x4044, "unsigned int", 4),
    ];
    assert!(declarations(both.iter(), &BTreeSet::new(), &[], &taken).is_empty());
    let occupied = BTreeSet::from(["dat_4044".to_string()]);
    assert!(declarations(both.iter(), &occupied, &[], &BTreeMap::new()).is_empty());
    assert!(
        declarations(
            both.iter(),
            &BTreeSet::new(),
            &["int dat_4044;"],
            &BTreeMap::new()
        )
        .is_empty()
    );
}

fn string(name: &str, address: u64, size: i64) -> GlobalInfo {
    let mut g = scalar(name, address, "char", size);
    g.declaration = format!("char {name}[{size}]");
    g.integer = false;
    g
}

#[test]
fn a_string_owner_grows_to_cover_the_words_read_past_it() {
    let declared = views(&[
        string("s_2060", 0x2060, 11),
        scalar("dat_2068", 0x2068, "unsigned long", 8),
    ]);
    assert_eq!(declared[&0x2060], "extern char s_2060[16];");
    assert_eq!(
        declared[&0x2068],
        "#define dat_2068 (*(unsigned long *)((unsigned char *)&s_2060 + 0x8))"
    );
}

#[test]
fn a_string_piece_is_an_array_view_and_a_scalar_owner_does_not_grow() {
    let declared = views(&[
        scalar("dat_4038", 0x4038, "unsigned long", 8),
        string("s_403c", 0x403c, 4),
    ]);
    assert_eq!(
        declared[&0x403c],
        "#define s_403c (*(char (*)[4])((unsigned char *)&dat_4038 + 0x4))"
    );
    let past = views(&[
        scalar("dat_4038", 0x4038, "double", 8),
        string("s_403f", 0x403f, 6),
    ]);
    assert!(past.is_empty(), "{past:?}");
}

#[test]
fn two_declarations_of_one_start_stay_diagnostic() {
    let group = [
        scalar("dat_4040", 0x4040, "unsigned long", 8),
        scalar("dat_4040", 0x4040, "double", 8),
        scalar("dat_4044", 0x4044, "unsigned int", 4),
    ];
    assert!(views(&group).is_empty());
}
