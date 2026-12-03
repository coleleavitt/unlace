use super::KnownBits;

type BitOp = (
    &'static str,
    fn(KnownBits, KnownBits) -> KnownBits,
    fn(u64, u64) -> u64,
);

/// Decode a base-3 code over `width` bits: digit 0 = known 0, 1 = known 1, 2 = unknown.
fn decode(mut code: u64, width: u32) -> KnownBits {
    let mut k = KnownBits::unknown();
    for i in 0..width {
        match code % 3 {
            0 => k.zero |= 1 << i,
            1 => k.one |= 1 << i,
            _ => {}
        }
        code /= 3;
    }
    k
}

fn members(k: KnownBits, width: u32) -> Vec<u64> {
    (0..1u64 << width).filter(|&v| k.contains(v)).collect()
}

/// Every abstract pair over 4 bits (81 each): the result of each op must be exactly the set of
/// bits that every concrete pair agrees on. That is soundness (no reachable bit is missed) and
/// optimality (no forced bit is dropped) at once, because each bit is independent.
#[test]
fn bitwise_transfers_are_sound_and_optimal() {
    const W: u32 = 4;
    let ops: [BitOp; 3] = [
        ("and", KnownBits::and, |x, y| x & y),
        ("or", KnownBits::or, |x, y| x | y),
        ("xor", KnownBits::xor, |x, y| x ^ y),
    ];
    for (name, abs, conc) in ops {
        for ca in 0..81u64 {
            for cb in 0..81u64 {
                let (a, b) = (decode(ca, W), decode(cb, W));
                let (ma, mb) = (members(a, W), members(b, W));
                let got = abs(a, b);
                let mut any_one = 0u64;
                let mut any_zero = 0u64;
                for &x in &ma {
                    for &y in &mb {
                        let r = conc(x, y);
                        any_one |= r;
                        any_zero |= !r;
                    }
                }
                let mask = (1u64 << W) - 1;
                let all_one = mask & !any_zero; // bits 1 in every pair
                let all_zero = mask & !any_one; // bits 0 in every pair
                assert_eq!(got.one, all_one, "{name} one-mask a={a:?} b={b:?}");
                assert_eq!(got.zero, all_zero, "{name} zero-mask a={a:?} b={b:?}");
            }
        }
    }
}

/// `shl`, `add` and `sub` are sound: every concrete result lies in the abstract result. They are
/// not optimal (carries out of unknown bits are dropped), so only membership is checked.
#[test]
fn shift_and_arithmetic_transfers_are_sound() {
    const W: u32 = 4;
    let mask = (1u64 << W) - 1;
    for ca in 0..81u64 {
        for k in 0..W {
            let a = decode(ca, W);
            let got = a.shl(k);
            let got_w = KnownBits {
                zero: got.zero & mask,
                one: got.one & mask,
            };
            for &x in &members(a, W) {
                assert!(got_w.contains((x << k) & mask), "shl a={a:?} k={k} x={x}");
            }
        }
        for cb in 0..81u64 {
            let (a, b) = (decode(ca, W), decode(cb, W));
            let (ma, mb) = (members(a, W), members(b, W));
            let (sum, dif) = (a.add(b, 1), a.sub(b, 1));
            for &x in &ma {
                for &y in &mb {
                    let s = x.wrapping_add(y) & mask;
                    let d = x.wrapping_sub(y) & mask;
                    assert!(sum.contains(s), "add a={a:?} b={b:?} x={x} y={y}");
                    assert!(dif.contains(d), "sub a={a:?} b={b:?} x={x} y={y}");
                }
            }
        }
    }
}

/// Constants stay exact through add and sub, and a known low bit survives an unknown high part.
#[test]
fn add_sub_exact_on_constants_and_keep_known_low_bit() {
    let c = KnownBits::constant;
    assert_eq!(c(0x05, 1).add(c(0x03, 1), 1), c(0x08, 1));
    assert_eq!(c(0xFF, 1).add(c(0x01, 1), 1), c(0x00, 1));
    assert_eq!(c(0x05, 1).sub(c(0x03, 1), 1), c(0x02, 1));
    assert_eq!(c(0x00, 1).sub(c(0x01, 1), 1), c(0xFF, 1));
    // Bit 0 is known one on the left, unknown above it; adding 1 makes bit 0 a known zero.
    let a = KnownBits {
        zero: 0,
        one: 0b0001,
    };
    let s = a.add(c(0x01, 1), 1);
    assert_eq!(s.zero & 1, 1);
    assert_eq!(s.one & 1, 0);
}

/// A non-zero mask alone refines a constant add, an and, and a shift: bits the mask rules out stay
/// known zero through the transfer.
#[test]
fn from_nz_mask_refines_add_and_shift() {
    let x = KnownBits::from_nz_mask(0xF0, 1);
    assert_eq!(x.add(KnownBits::constant(4, 1), 1).nz_mask(1), 0xF4);
    assert_eq!(x.and(KnownBits::constant(0x3C, 1)).nz_mask(1), 0x30);
    assert_eq!(KnownBits::from_nz_mask(0x0F, 1).shl(4).nz_mask(1), 0xF0);
}

#[test]
fn constants_and_nz_mask() {
    let k = KnownBits::constant(0x1_00FF, 2);
    assert_eq!(k.one, 0x00FF);
    assert_eq!(k.zero, 0xFF00);
    assert!(k.is_constant(2));
    assert_eq!(k.nz_mask(2), 0x00FF);
    assert_eq!(KnownBits::unknown().nz_mask(1), 0xFF);
    assert!(!KnownBits::unknown().is_constant(1));
}

/// Randomised check at full 64-bit width: each abstract value is built around a concrete
/// member, so the result must still contain the concrete op result.
#[test]
fn random_64bit_soundness() {
    let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    for _ in 0..10_000 {
        let (x, y) = (next(), next());
        let (km, kn) = (next(), next());
        let a = KnownBits {
            zero: !x & km,
            one: x & km,
        };
        let b = KnownBits {
            zero: !y & kn,
            one: y & kn,
        };
        assert!(a.contains(x) && b.contains(y));
        assert!(a.and(b).contains(x & y));
        assert!(a.or(b).contains(x | y));
        assert!(a.xor(b).contains(x ^ y));
    }
}
