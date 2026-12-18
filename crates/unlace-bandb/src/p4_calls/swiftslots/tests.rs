use super::{SlotRow, note};

fn row(witness: bool, targets: Vec<u64>) -> SlotRow {
    SlotRow {
        layout: "fx.Shape.witness_table".into(),
        offset: 8,
        member: "fx.Shape.area()".into(),
        witness,
        targets,
    }
}

#[test]
fn a_note_lists_the_implementations() {
    let name = |t: u64| format!("f_{t:x}");
    assert_eq!(
        note(&row(true, vec![0x10, 0x20]), name),
        "witness call to fx.Shape.area(), one of 2 witnesses in this image: f_10, f_20"
    );
    assert_eq!(
        note(&row(false, (1..=8).collect()), name),
        "virtual call to fx.Shape.area(), one of 8 implementations in this image: \
         f_1, f_2, f_3, f_4, f_5, f_6 and 2 more"
    );
    assert_eq!(
        note(&row(false, vec![0x30]), name),
        "virtual call to fx.Shape.area(), implemented in this image only by f_30"
    );
    assert_eq!(
        note(&row(true, vec![]), name),
        "witness call to fx.Shape.area(): none in this image"
    );
}
