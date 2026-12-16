use super::*;
use crate::loader::btf::BTF_MAGIC;

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn words(vals: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in vals {
        push_u32(&mut out, *v);
    }
    out
}

/// One table: `rec_size`, then per `(sec_name_off, records)` a group header and
/// its records, each record given as u32 words and zero-padded to `rec_size`.
fn info(rec_size: u32, groups: &[(u32, Vec<Vec<u32>>)]) -> Vec<u8> {
    let mut out = Vec::new();
    push_u32(&mut out, rec_size);
    for (name, recs) in groups {
        push_u32(&mut out, *name);
        push_u32(&mut out, recs.len() as u32);
        for rec in recs {
            let mut bytes = words(rec);
            bytes.resize(rec_size as usize, 0);
            out.extend_from_slice(&bytes);
        }
    }
    out
}

/// A complete `.BTF.ext` blob: a v1 header (24 bytes), or a v2 header (32 bytes)
/// when a CO-RE table is given, then the tables.
fn blob(func: &[u8], line: &[u8], core: Option<&[u8]>) -> Vec<u8> {
    let hdr_len: u32 = if core.is_some() { 32 } else { 24 };
    let mut body = Vec::new();
    body.extend_from_slice(func);
    let line_off = body.len() as u32;
    body.extend_from_slice(line);
    let core_off = body.len() as u32;
    if let Some(c) = core {
        body.extend_from_slice(c);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&BTF_MAGIC.to_le_bytes());
    out.push(1);
    out.push(0);
    push_u32(&mut out, hdr_len);
    push_u32(&mut out, 0);
    push_u32(&mut out, func.len() as u32);
    push_u32(&mut out, line_off);
    push_u32(&mut out, line.len() as u32);
    if let Some(c) = core {
        push_u32(&mut out, core_off);
        push_u32(&mut out, c.len() as u32);
    }
    out.extend_from_slice(&body);
    out
}

#[test]
fn empty_tables() {
    let ext = BtfExt::parse(&blob(&[], &[], None)).unwrap();
    assert_eq!(
        ext.header,
        ExtHeader {
            version: 1,
            flags: 0,
            hdr_len: 24
        }
    );
    assert!(ext.func_info.is_empty());
    assert!(ext.line_info.is_empty());
    assert!(ext.core_relo.is_empty());
}

#[test]
fn a_big_endian_ext_parses_like_its_little_endian_twin() {
    let f = info(8, &[(5, vec![vec![0, 1], vec![3, 2]])]);
    let le = blob(&f, &[], None);
    let mut be = le.clone();
    be[..2].reverse();
    for word in be[4..].as_chunks_mut::<4>().0 {
        word.reverse();
    }
    assert_eq!(BtfExt::parse(&be).unwrap(), BtfExt::parse(&le).unwrap());
}

#[test]
fn func_info_groups_and_records() {
    let f = info(8, &[(5, vec![vec![0, 1], vec![3, 2]]), (9, vec![])]);
    let ext = BtfExt::parse(&blob(&f, &[], None)).unwrap();
    assert_eq!(ext.func_info.len(), 2);
    assert_eq!(ext.func_info[0].sec_name_off, 5);
    assert_eq!(
        ext.func_info[0].records,
        vec![
            FuncInfo {
                insn_off: 0,
                type_id: 1
            },
            FuncInfo {
                insn_off: 3,
                type_id: 2
            },
        ]
    );
    assert_eq!(ext.func_info[1].sec_name_off, 9);
    assert!(ext.func_info[1].records.is_empty());
}

#[test]
fn line_info_strides_by_declared_record_size() {
    // A 20-byte record: the last word is an unknown tail and must be skipped.
    let l = info(
        20,
        &[(7, vec![vec![8, 1, 2, 3, 0xdead], vec![16, 1, 4, 5, 0xbeef]])],
    );
    let ext = BtfExt::parse(&blob(&[], &l, None)).unwrap();
    assert_eq!(
        ext.line_info[0].records,
        vec![
            LineInfo {
                insn_off: 8,
                file_name_off: 1,
                line_off: 2,
                line_col: 3
            },
            LineInfo {
                insn_off: 16,
                file_name_off: 1,
                line_off: 4,
                line_col: 5
            },
        ]
    );
}

#[test]
fn core_relo_needs_v2_header() {
    let c = info(16, &[(11, vec![vec![24, 6, 2, 0]])]);
    let v2 = blob(&[], &[], Some(&c));
    let ext = BtfExt::parse(&v2).unwrap();
    assert_eq!(ext.header.hdr_len, 32);
    assert_eq!(
        ext.core_relo[0].records,
        vec![CoreRelo {
            insn_off: 24,
            type_id: 6,
            access_str_off: 2,
            kind: 0
        }]
    );
    // Under a v1 header the bytes that would hold the CO-RE fields are ignored.
    let mut v1 = v2.clone();
    v1[4..8].copy_from_slice(&24u32.to_le_bytes());
    assert!(BtfExt::parse(&v1).unwrap().core_relo.is_empty());
}

#[test]
fn rejects_bad_header() {
    assert_eq!(BtfExt::parse(&[0u8; 8]), Err(ExtError::Short));
    let mut b = blob(&[], &[], None);
    b[0] = 0;
    assert_eq!(BtfExt::parse(&b), Err(ExtError::BadMagic(0xeb00)));
    let mut b = blob(&[], &[], None);
    b[2] = 2;
    assert_eq!(BtfExt::parse(&b), Err(ExtError::UnsupportedVersion(2)));
    let mut b = blob(&[], &[], None);
    b[4..8].copy_from_slice(&23u32.to_le_bytes());
    assert_eq!(BtfExt::parse(&b), Err(ExtError::BadHeaderLen(23)));
}

#[test]
fn rejects_bad_record_size() {
    let l = info(4, &[(0, vec![])]);
    assert_eq!(
        BtfExt::parse(&blob(&[], &l, None)),
        Err(ExtError::BadRecordSize {
            which: "line_info",
            rec_size: 4
        })
    );
    let f = info(9, &[(0, vec![])]);
    assert_eq!(
        BtfExt::parse(&blob(&f, &[], None)),
        Err(ExtError::BadRecordSize {
            which: "func_info",
            rec_size: 9
        })
    );
}

#[test]
fn rejects_truncated_group() {
    let mut f = info(8, &[(0, vec![vec![0, 0], vec![1, 1]])]);
    // num_info sits at byte 8 (after rec_size and sec_name_off); claim three records.
    f[8..12].copy_from_slice(&3u32.to_le_bytes());
    assert_eq!(
        BtfExt::parse(&blob(&f, &[], None)),
        Err(ExtError::Truncated { which: "func_info" })
    );
}

#[test]
fn rejects_table_past_end() {
    let f = info(8, &[(0, vec![vec![0, 0]])]);
    let mut b = blob(&f, &[], None);
    // func_info_len sits at byte 12.
    b[12..16].copy_from_slice(&1000u32.to_le_bytes());
    assert_eq!(
        BtfExt::parse(&b),
        Err(ExtError::SectionOutOfRange { which: "func_info" })
    );
}
