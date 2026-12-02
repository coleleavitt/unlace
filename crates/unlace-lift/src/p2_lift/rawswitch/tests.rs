use super::*;

#[test]
fn matches_the_gcc_pic_dispatch() {
    // zlib inflateBack at 0x7ae9: cmp $0x12,%eax ; ja ; lea 0xbb0b(%rip),%rdi ;
    // movslq (%rdi,%rax,4),%rax ; add %rdi,%rax ; notrack jmp *%rax
    let bytes = [
        0x83, 0xf8, 0x12, 0x77, 0x12, 0x48, 0x8d, 0x3d, 0x0b, 0xbb, 0x00, 0x00, 0x48, 0x63, 0x04,
        0x87, 0x48, 0x01, 0xf8, 0x3e, 0xff, 0xe0,
    ];
    let jmp = 0x7afc;
    let t = match_dispatch(&bytes, jmp, 3).unwrap();
    assert_eq!(
        t,
        RawTable {
            table: 0x13600,
            rows: 0x13
        }
    );
    assert!(match_dispatch(&bytes[3..], jmp, 3).is_none());
}

#[test]
fn matches_the_clang_o0_dispatch() {
    // clang -O0 at 0x118d: mov -0x8(%rbp),%eax ; mov %rax,-0x18(%rbp) ;
    // sub $0x4,%rax ; ja ; mov -0x18(%rbp),%rcx ; lea 0xe63(%rip),%rax ;
    // movslq (%rax,%rcx,4),%rcx ; add %rcx,%rax ; notrack jmp *%rax
    let bytes = [
        0x8b, 0x45, 0xf8, 0x48, 0x89, 0x45, 0xe8, 0x48, 0x83, 0xe8, 0x04, 0x77, 0x48, 0x48, 0x8b,
        0x4d, 0xe8, 0x48, 0x8d, 0x05, 0x63, 0x0e, 0x00, 0x00, 0x48, 0x63, 0x0c, 0x88, 0x48, 0x01,
        0xc8, 0x3e, 0xff, 0xe0,
    ];
    let t = match_dispatch(&bytes, 0x11a8, 3).unwrap();
    assert_eq!(
        t,
        RawTable {
            table: 0x2004,
            rows: 5
        }
    );
}

#[test]
fn matches_the_spilled_dispatch_orders() {
    // mov %rax,-0x20(%rbp) ; sub $0x4,%rax ; ja ; mov -0x20(%rbp),%rax ;
    // lea 0xe9e(%rip),%rcx ; movslq (%rcx,%rax,4),%rax ; add %rcx,%rax ; jmp *%rax
    let bytes = [
        0x48, 0x89, 0x45, 0xe0, 0x48, 0x83, 0xe8, 0x04, 0x0f, 0x87, 0x40, 0x00, 0x00, 0x00, 0x48,
        0x8b, 0x45, 0xe0, 0x48, 0x8d, 0x0d, 0x9e, 0x0e, 0x00, 0x00, 0x48, 0x63, 0x04, 0x81, 0x48,
        0x01, 0xc8, 0xff, 0xe0,
    ];
    let jmp = 0x1160;
    let t = match_dispatch(&bytes, jmp, 2).unwrap();
    assert_eq!(
        t,
        RawTable {
            table: 0x1160 - 7 + 0xe9e,
            rows: 5
        }
    );
    // A reload from another slot than the spill is not the bounded index.
    let mut other = bytes;
    other[17] = 0xe8;
    assert!(match_dispatch(&other, jmp, 2).is_none());
    // The spill after the `sub` stores the bounded value less N.
    let mut late = vec![0x48, 0x83, 0xe8, 0x04, 0x48, 0x89, 0x45, 0xe0];
    late.extend_from_slice(&bytes[8..]);
    assert!(match_dispatch(&late, jmp, 2).is_none());
    // mov %eax,%ecx ; mov %rcx,-0x20(%rbp) ; sub $0x4,%eax ; ...
    let mut copied = vec![0x89, 0xc1, 0x48, 0x89, 0x4d, 0xe0, 0x83, 0xe8, 0x04];
    copied.extend_from_slice(&bytes[8..]);
    assert_eq!(match_dispatch(&copied, jmp, 2).unwrap().rows, 5);
    // mov %eax,%ecx ; sub $0x4,%eax ; mov %rcx,-0x20(%rbp) ; ...
    let mut spilled_late = vec![0x89, 0xc1, 0x83, 0xe8, 0x04, 0x48, 0x89, 0x4d, 0xe0];
    spilled_late.extend_from_slice(&bytes[8..]);
    assert_eq!(match_dispatch(&spilled_late, jmp, 2).unwrap().rows, 5);
}
