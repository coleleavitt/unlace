use super::*;

fn per_address(bytes: &Bytes, start: u64, len: usize) -> (Vec<u8>, bool) {
    let mut out = vec![0u8; len];
    let mut any = false;
    for (i, slot) in out.iter_mut().enumerate() {
        if let Some(v) = bytes.flags(start + i as u64).and_then(Flags::value) {
            *slot = v;
            any = true;
        }
    }
    (out, any)
}

#[test]
fn a_sweep_reads_what_a_lookup_per_address_reads() {
    let bytes = Bytes {
        ranges: vec![Range1 {
            start: 0x100,
            flags: (0..16u32)
                .map(|i| if i % 3 == 0 { FF_IVL | (0x40 + i) } else { 0 })
                .collect(),
        }],
        sparse: Sparse {
            ranges: vec![(0x108, 0x120), (0x130, 0x140)],
            valued: vec![(0x110, 0x118), (0x132, 0x13a)],
            records: vec![
                (0x109, FF_IVL | 0x11, 0x10a),
                (0x112, FF_IVL | 0x22, 0x116),
                (0x134, 0x33, 0x135),
            ],
        },
        id2: vec![
            (0x0f8, FF_IVL | 0x99, 1),
            (0x104, FF_IVL | 0x55, 1),
            (0x125, FF_IVL | 0x66, 1),
            (0x128, 0x77, 1),
            (0x150, FF_IVL | 0x88, 1),
        ],
    };
    for (start, len) in [(0xf0, 0x70), (0x100, 0x10), (0x111, 0x30), (0x200, 8)] {
        let mut out = vec![0u8; len];
        let any = bytes.fill_values(start, &mut out);
        assert_eq!(
            (out, any),
            per_address(&bytes, start, len),
            "{start:#x}+{len:#x}"
        );
    }
}
