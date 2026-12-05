//! (unlace `avxintrinsics`) Intel intrinsic names for the SLEIGH AVX user-ops.
//!
//! The x86 SLEIGH spec lifts most AVX2, FMA and AVX-512 instructions to opaque
//! user-ops named after the mnemonic and its extension (`vpaddd_avx2`,
//! `vfmadd132ps_fma`, `vaddps_avx512f`). This maps each one to the Intel
//! intrinsic a programmer writes (`_mm256_add_epi32`, `_mm256_fmadd_ps`,
//! `_mm512_add_ps`) and the order its arguments go in. The vector width comes
//! from the user-op's result size (16, 32 or 64 bytes). The FMA forms are the
//! one reordering: `vfmadd132ps(a, b, c)` computes `a*c + b`, so it prints as
//! `_mm256_fmadd_ps(a, c, b)`. IDA 9.5's avxlifter forms names from the same
//! printf pattern (`_mm%s_%s_%s`, avxlifter.so 0x1c1a0) and reorders FMA
//! operands the same way (0x1f660).

/// The intrinsic name and the order of the user-op's arguments (0-based,
/// after the user-op id) for the user-op `name` whose result is `size` bytes.
pub fn intrinsic(name: &str, size: i32) -> Option<(String, Vec<usize>)> {
    intrinsic_sized(name, size, size)
}

/// `intrinsic` with the widest vector input's size as well: `size` is the result's bytes
/// and `src` the source operand's, which the VL narrowings name their width by.
pub fn intrinsic_sized(name: &str, size: i32, src: i32) -> Option<(String, Vec<usize>)> {
    // The merge-masked vpermi2 writes its index operand, not its first table, so the
    // generic `_mask` rewrite would order its arguments wrongly: its masked forms keep the SLEIGH name.
    if name.starts_with("vpermi2") && (name.ends_with("_mask") || name.ends_with("_maskz")) {
        return None;
    }
    // The `lanefuse` masked forms: `(src, k, operands...)` / `(k, operands...)`.
    if let Some(base) = name.strip_suffix("_maskz") {
        let (intr, order) = intrinsic_sized(base, size, src)?;
        let (head, tail) = intr.split_once('_').and_then(|(_, r)| r.split_once('_'))?;
        let named = format!("_{head}_maskz_{tail}");
        return Some((
            named,
            std::iter::once(0)
                .chain(order.into_iter().map(|a| a + 1))
                .collect(),
        ));
    }
    if let Some(base) = name.strip_suffix("_mask") {
        let (intr, order) = intrinsic_sized(base, size, src)?;
        let (head, tail) = intr.split_once('_').and_then(|(_, r)| r.split_once('_'))?;
        let named = format!("_{head}_mask_{tail}");
        return Some((
            named,
            [0, 1]
                .into_iter()
                .chain(order.into_iter().map(|a| a + 2))
                .collect(),
        ));
    }
    if let Some(named) = legacy_sse(name, size, src) {
        return Some(named);
    }
    let (mnem, ext) = split_userop(name)?;
    if let Some(named) = vnni_ifma_popcnt(mnem, ext, size) {
        return Some(named);
    }
    if let Some(named) = crypto_gfni(mnem, ext, size) {
        return Some(named);
    }
    if let Some(named) = permute_expand_fp16(mnem, ext, size) {
        return Some(named);
    }
    if !matches!(
        ext,
        "avx" | "avx2" | "fma" | "avx512f" | "avx512bw" | "avx512dq" | "avx512vl" | "avx512cd"
    ) {
        return None;
    }
    let w = match size {
        16 => "",
        32 => "256",
        64 => "512",
        _ => return None,
    };
    let si = match size {
        16 => "si128",
        32 => "si256",
        _ => "si512",
    };
    let mm = |op: &str, ty: &str| format!("_mm{w}_{op}_{ty}");
    let ident = |n: usize| (0..n).collect::<Vec<_>>();
    if let Some(named) = compress(mnem, ext, size) {
        return Some(named);
    }
    if let Some(rest) = fma(mnem) {
        return Some(rest_fma(rest, w));
    }
    let m = mnem.strip_prefix('v')?;
    if let Some(named) = conversion(m, ext, size, src) {
        return Some((named, vec![0]));
    }
    // Packed float: add/sub/mul/div/min/max/sqrt/and/or/xor/andn + ps|pd.
    for (op, intr) in [
        ("add", "add"),
        ("sub", "sub"),
        ("mul", "mul"),
        ("div", "div"),
        ("min", "min"),
        ("max", "max"),
        ("sqrt", "sqrt"),
        ("andn", "andnot"),
        ("and", "and"),
        ("or", "or"),
        ("xor", "xor"),
        ("addsub", "addsub"),
        ("hadd", "hadd"),
        ("hsub", "hsub"),
        ("rcp", "rcp"),
        ("rsqrt", "rsqrt"),
        ("unpckl", "unpacklo"),
        ("unpckh", "unpackhi"),
        ("shuf", "shuffle"),
        ("blendv", "blendv"),
        ("blend", "blend"),
        ("permil", "permute"),
        ("cmp", "cmp"),
        ("dp", "dp"),
        ("round", "round"),
        ("movmsk", "movemask"),
    ] {
        for ty in ["ps", "pd"] {
            if m.strip_prefix(op) == Some(ty) {
                let n = if matches!(op, "sqrt" | "rcp" | "rsqrt" | "movmsk") {
                    1
                } else if matches!(op, "blendv" | "blend" | "shuf" | "cmp" | "dp") {
                    3
                } else {
                    2
                };
                let n = if op == "permil" { 2 } else { n };
                return Some((mm(intr, ty), ident(n)));
            }
        }
    }
    // The AVX and AVX2 cross-lane permutes. Their mnemonics (`vpermd`, `vpermpd`, `vperm2f128`)
    // carry no packed-integer `p` prefix to strip, so they are named here, before it is.
    // `vpermd` and `vpermps` take the index first (`vexVVVV`), the intrinsic the data first.
    if let Some(named) = cross_lane_permute(m, ext, &mm, si) {
        return Some(named);
    }
    // The scalar min/max, the duplicating moves and the 128-bit high/low moves: each one
    // user-op, named by the whole mnemonic.
    match (m, size) {
        ("maxss", 16) => return Some((mm("max", "ss"), ident(2))),
        ("maxsd", 16) => return Some((mm("max", "sd"), ident(2))),
        ("minss", 16) => return Some((mm("min", "ss"), ident(2))),
        ("minsd", 16) => return Some((mm("min", "sd"), ident(2))),
        ("movshdup", 16 | 32) => return Some((mm("movehdup", "ps"), ident(1))),
        ("movsldup", 16 | 32) => return Some((mm("moveldup", "ps"), ident(1))),
        ("movhlps", 16) => return Some((mm("movehl", "ps"), ident(2))),
        ("movlhps", 16) => return Some((mm("movelh", "ps"), ident(2))),
        ("mpsadbw", 16 | 32) => return Some((mm("mpsadbw", "epu8"), ident(3))),
        _ => {}
    }
    // Packed integer.
    let p = m.strip_prefix('p')?;
    let elem = |c: char| match c {
        'b' => Some("8"),
        'w' => Some("16"),
        'd' => Some("32"),
        'q' => Some("64"),
        _ => None,
    };
    let split = |pre: &str| -> Option<&str> {
        p.strip_prefix(pre)
            .and_then(|r| (r.len() == 1).then_some(r))
    };
    let bits = |r: &str| elem(r.chars().next()?);
    for (pre, op, ty) in [
        ("addus", "adds", "epu"),
        ("subus", "subs", "epu"),
        ("adds", "adds", "epi"),
        ("subs", "subs", "epi"),
        ("add", "add", "epi"),
        ("sub", "sub", "epi"),
        ("maxu", "max", "epu"),
        ("maxs", "max", "epi"),
        ("minu", "min", "epu"),
        ("mins", "min", "epi"),
        ("cmpeq", "cmpeq", "epi"),
        ("cmpgt", "cmpgt", "epi"),
        ("avg", "avg", "epu"),
        ("abs", "abs", "epi"),
        ("sign", "sign", "epi"),
        ("sllv", "sllv", "epi"),
        ("srlv", "srlv", "epi"),
        ("srav", "srav", "epi"),
        ("sll", "sll", "epi"),
        ("srl", "srl", "epi"),
        ("sra", "sra", "epi"),
        ("unpckl", "unpacklo", "epi"),
        ("unpckh", "unpackhi", "epi"),
    ] {
        if let Some(r) = split(pre) {
            let b = bits(r)?;
            let n = if op == "abs" { 1 } else { 2 };
            return Some((mm(op, &format!("{ty}{b}")), ident(n)));
        }
    }
    // `vpunpck{l,h}{bw,wd,dq,qdq}`: the element is a two- or three-letter suffix.
    for (pre, op) in [("unpckl", "unpacklo"), ("unpckh", "unpackhi")] {
        if let Some(sfx) = p.strip_prefix(pre) {
            let elem = match sfx {
                "bw" => "epi8",
                "wd" => "epi16",
                "dq" => "epi32",
                "qdq" => "epi64",
                _ => return None,
            };
            return Some((mm(op, elem), ident(2)));
        }
    }
    let named = match p {
        "and" | "andd" | "andq" => mm("and", si),
        "andn" | "andnd" | "andnq" => mm("andnot", si),
        "or" | "ord" | "orq" => mm("or", si),
        "xor" | "xord" | "xorq" => mm("xor", si),
        "mullw" => mm("mullo", "epi16"),
        "mulld" => mm("mullo", "epi32"),
        "mullq" => mm("mullo", "epi64"),
        "mulhw" => mm("mulhi", "epi16"),
        "mulhuw" => mm("mulhi", "epu16"),
        "mulhrsw" => mm("mulhrs", "epi16"),
        "muludq" => mm("mul", "epu32"),
        "muldq" => mm("mul", "epi32"),
        "maddwd" => mm("madd", "epi16"),
        "maddubsw" => mm("maddubs", "epi16"),
        "sadbw" => mm("sad", "epu8"),
        "shufb" => mm("shuffle", "epi8"),
        "shufd" => mm("shuffle", "epi32"),
        "shufhw" => mm("shufflehi", "epi16"),
        "shuflw" => mm("shufflelo", "epi16"),
        "alignr" => mm("alignr", "epi8"),
        "blendvb" => mm("blendv", "epi8"),
        "blendw" => mm("blend", "epi16"),
        "blendd" => mm("blend", "epi32"),
        // `vpacksswb` is `v` + `packsswb`: `p` is the one `pack` begins with, left after the
        // packed-integer `p` is stripped from `vpacksswb`'s `packsswb`.
        "acksswb" => mm("packs", "epi16"),
        "ackssdw" => mm("packs", "epi32"),
        "ackuswb" => mm("packus", "epi16"),
        "ackusdw" => mm("packus", "epi32"),
        "haddsw" => mm("hadds", "epi16"),
        "hsubsw" => mm("hsubs", "epi16"),
        "slldq" => mm("slli", si),
        "srldq" => mm("srli", si),
        "hminposuw" if size == 16 => mm("minpos", "epu16"),
        "haddw" => mm("hadd", "epi16"),
        "haddd" => mm("hadd", "epi32"),
        "hsubw" => mm("hsub", "epi16"),
        "hsubd" => mm("hsub", "epi32"),
        "conflictd" => mm("conflict", "epi32"),
        "conflictq" => mm("conflict", "epi64"),
        "lzcntd" => mm("lzcnt", "epi32"),
        "lzcntq" => mm("lzcnt", "epi64"),
        "ternlogd" => mm("ternarylogic", "epi32"),
        "ternlogq" => mm("ternarylogic", "epi64"),
        _ => return None,
    };
    let n = match p {
        "shufd" | "shufhw" | "shuflw" | "slldq" | "srldq" => 2,
        "alignr" | "blendvb" | "blendw" | "blendd" => 3,
        "ternlogd" | "ternlogq" => 4,
        "conflictd" | "conflictq" | "lzcntd" | "lzcntq" => 1,
        _ => 2,
    };
    Some((named, ident(n)))
}

/// The cross-lane permutes of AVX and AVX2, named by the mnemonic after its `v` (`permd`).
/// `mm` forms `_mm256_<op>_<type>` and `si` is the whole-register integer suffix of the width.
///
/// - `vpermd` / `vpermps` (AVX2): `vpermd ymm1, idx, src` lifts to `vpermd_avx2(idx, src)`,
///   the intrinsic is `_mm256_permutevar8x32_epi32(src, idx)`, so the arguments swap.
/// - `vpermq` / `vpermpd` (AVX2): `_mm256_permute4x64_epi64(src, imm)` / `..._pd`.
/// - `vperm2i128` (AVX2) and `vperm2f128` (AVX): `_mm256_permute2x128_si256(a, b, imm)` and
///   `_mm256_permute2f128_ps(a, b, imm)`; the float form is the one compilers emit in the
///   single-precision domain, and the user-op carries no domain of its own.
///
/// Only the 256-bit forms exist (`mm` is built from the result width); the EVEX forms of the
/// same mnemonics take their index first and are not named here.
fn cross_lane_permute(
    m: &str,
    ext: &str,
    mm: &dyn Fn(&str, &str) -> String,
    si: &str,
) -> Option<(String, Vec<usize>)> {
    let named = match (m, ext) {
        ("permd", "avx2") => (mm("permutevar8x32", "epi32"), vec![1, 0]),
        ("permps", "avx2") => (mm("permutevar8x32", "ps"), vec![1, 0]),
        ("permq", "avx2") => (mm("permute4x64", "epi64"), vec![0, 1]),
        ("permpd", "avx2") => (mm("permute4x64", "pd"), vec![0, 1]),
        ("perm2i128", "avx2") => (mm("permute2x128", si), vec![0, 1, 2]),
        ("perm2f128", "avx") => (mm("permute2f128", "ps"), vec![0, 1, 2]),
        _ => return None,
    };
    // The user-op is 256 bits wide; a 128- or 512-bit result is a different instruction.
    named.0.starts_with("_mm256_").then_some(named)
}

/// Whether `name` is one of the legacy SSE user-ops [`intrinsic`] maps, whose
/// intrinsic can take fewer arguments than the user-op.
pub fn is_legacy_sse(name: &str) -> bool {
    legacy_sse(name, 16, 16).is_some()
}

/// The legacy (non-VEX) SSE user-ops of the x86 spec, which carry the bare
/// mnemonic (`divps`, `movmskps`, `pmaddwd`): the 128-bit intrinsic and the
/// order of its arguments. The spec passes the destination register as the
/// first argument of the unary and immediate forms (`XmmReg1 = sqrtps(XmmReg1,
/// XmmReg2)`, `Reg32 = movmskps(Reg32, XmmReg2)`, `pshufhw(XmmReg1, src,
/// imm8)`), where the instruction does not read it, so the intrinsic skips it.
/// Several of these mnemonics also have MMX forms (`pmaddwd mm0, mm1`), whose
/// 8-byte results name other intrinsics (`_mm_madd_pi16`), and the scalar
/// rounds read a 4- or 8-byte memory operand: neither is mapped. `pavgb` and
/// `pavgw` are written lane by lane, so they are mapped only once `lanefuse`
/// has rebuilt the instruction into one op on the whole register; a 1- or
/// 2-byte lane is not mapped. `psllw` and `psraw` shift by the low quadword of
/// a register or memory operand (`_mm_sll_epi16`) or by an immediate, which the
/// spec passes as an 8-byte constant `src` (`_mm_slli_epi16`).
fn legacy_sse(name: &str, size: i32, src: i32) -> Option<(String, Vec<usize>)> {
    if matches!(size, 1 | 2 | 8) {
        return None;
    }
    let immediate = src == 8;
    let (intr, order): (&str, &[usize]) = match name {
        "pavgb" => ("_mm_avg_epu8", &[0, 1]),
        "pavgw" => ("_mm_avg_epu16", &[0, 1]),
        "psllw" if immediate => ("_mm_slli_epi16", &[0, 1]),
        "psllw" => ("_mm_sll_epi16", &[0, 1]),
        "psraw" if immediate => ("_mm_srai_epi16", &[0, 1]),
        "psraw" => ("_mm_sra_epi16", &[0, 1]),
        "divps" => ("_mm_div_ps", &[0, 1]),
        "divpd" => ("_mm_div_pd", &[0, 1]),
        "maxps" => ("_mm_max_ps", &[0, 1]),
        "maxpd" => ("_mm_max_pd", &[0, 1]),
        "minps" => ("_mm_min_ps", &[0, 1]),
        "minpd" => ("_mm_min_pd", &[0, 1]),
        "sqrtps" => ("_mm_sqrt_ps", &[1]),
        "sqrtpd" => ("_mm_sqrt_pd", &[1]),
        "rcpps" => ("_mm_rcp_ps", &[1]),
        "rsqrtps" => ("_mm_rsqrt_ps", &[1]),
        "movmskps" => ("_mm_movemask_ps", &[1]),
        "movmskpd" => ("_mm_movemask_pd", &[1]),
        "packsswb" => ("_mm_packs_epi16", &[0, 1]),
        "packssdw" => ("_mm_packs_epi32", &[0, 1]),
        "packusdw" => ("_mm_packus_epi32", &[0, 1]),
        "paddsb" => ("_mm_adds_epi8", &[0, 1]),
        "paddsw" => ("_mm_adds_epi16", &[0, 1]),
        "paddusb" => ("_mm_adds_epu8", &[0, 1]),
        "paddusw" => ("_mm_adds_epu16", &[0, 1]),
        "psubsb" => ("_mm_subs_epi8", &[0, 1]),
        "psubsw" => ("_mm_subs_epi16", &[0, 1]),
        "psubusb" => ("_mm_subs_epu8", &[0, 1]),
        "psubusw" => ("_mm_subs_epu16", &[0, 1]),
        "pmaddwd" => ("_mm_madd_epi16", &[0, 1]),
        "pmulhw" => ("_mm_mulhi_epi16", &[0, 1]),
        "pmulhuw" => ("_mm_mulhi_epu16", &[0, 1]),
        "psadbw" => ("_mm_sad_epu8", &[0, 1]),
        "pmuldq" => ("_mm_mul_epi32", &[0, 1]),
        "pmulld" => ("_mm_mullo_epi32", &[0, 1]),
        "pshufhw" => ("_mm_shufflehi_epi16", &[1, 2]),
        "pshuflw" => ("_mm_shufflelo_epi16", &[1, 2]),
        "roundps" => ("_mm_round_ps", &[1, 2]),
        "roundpd" => ("_mm_round_pd", &[1, 2]),
        "blendps" => ("_mm_blend_ps", &[0, 1, 2]),
        "blendpd" => ("_mm_blend_pd", &[0, 1, 2]),
        "pblendw" => ("_mm_blend_epi16", &[0, 1, 2]),
        "blendvps" => ("_mm_blendv_ps", &[0, 1, 2]),
        "blendvpd" => ("_mm_blendv_pd", &[0, 1, 2]),
        "pblendvb" => ("_mm_blendv_epi8", &[0, 1, 2]),
        "dpps" => ("_mm_dp_ps", &[0, 1, 2]),
        "dppd" => ("_mm_dp_pd", &[0, 1, 2]),
        "mpsadbw" => ("_mm_mpsadbw_epu8", &[0, 1, 2]),
        "phminposuw" => ("_mm_minpos_epu16", &[0]),
        _ => return None,
    };
    Some((intr.to_string(), order.to_vec()))
}

/// The element-pair conversions: `vpmovsx*` and `vpmovzx*` widen, named by the
/// result width (`_mm256_cvtepi8_epi16`, `_mm256_cvtepu32_epi64`). The truncating and
/// saturating narrowings (`vpmovdb`, `vpmovusdw`, `vpmovwb`) take their name from the
/// source width: the AVX-512F and AVX-512BW forms fix it at 512 bits
/// (`_mm512_cvtepi32_epi8`), and the VL forms take 128 or 256 bits from the source operand
/// (`_mm_cvtepi32_epi8`, `_mm256_cvtepi32_epi8`), so `src` is the source vector's size.
/// Both keep the vector kind `i` on input and output, so the printed types agree.
fn conversion(m: &str, ext: &str, size: i32, src: i32) -> Option<String> {
    if let Some(named) = float_convert(m, ext, size, src) {
        return Some(named);
    }
    let bits = |c: char| match c {
        'b' => Some(8u32),
        'w' => Some(16),
        'd' => Some(32),
        'q' => Some(64),
        _ => None,
    };
    let pair = |p: &str| -> Option<(u32, u32)> {
        let cs: Vec<char> = p.chars().collect();
        let &[a, b] = cs.as_slice() else {
            return None;
        };
        Some((bits(a)?, bits(b)?))
    };
    if let Some((sign, p)) = m
        .strip_prefix("pmovsx")
        .map(|p| ('i', p))
        .or_else(|| m.strip_prefix("pmovzx").map(|p| ('u', p)))
    {
        let w = match size {
            16 => "",
            32 => "256",
            64 => "512",
            _ => return None,
        };
        let (sb, db) = pair(p)?;
        if sb >= db {
            return None;
        }
        return Some(format!("_mm{w}_cvtep{sign}{sb}_epi{db}"));
    }
    let (sat, p) = match m.strip_prefix("pmovus") {
        Some(p) => ("cvtusep", p),
        None => match m.strip_prefix("pmovs") {
            Some(p) => ("cvtsep", p),
            None => ("cvtep", m.strip_prefix("pmov")?),
        },
    };
    let (sb, db) = pair(p)?;
    if db >= sb {
        return None;
    }
    let w = match (sb, ext) {
        (16 | 32 | 64, "avx512vl") => match src {
            16 => "",
            32 => "256",
            _ => return None,
        },
        (16, "avx512bw") | (32 | 64, "avx512f") => "512",
        _ => return None,
    };
    Some(format!("_mm{w}_{sat}i{sb}_epi{db}"))
}

/// The float conversions between the 32-bit integer, single and double lanes: `vcvtdq2ps`,
/// `vcvtps2dq`, `vcvttps2dq`, `vcvtdq2pd`, `vcvtps2pd`, `vcvtpd2ps` and `vcvtpd2dq`, AVX
/// forms only. The prefix is the wider of the result and the source (so `vcvtpd2ps`
/// from a ymm source is `_mm256_cvtpd_ps` and the same op into an xmm is `_mm_cvtpd_ps`).
/// The sizes come from the call, not the name, so `size` is the result's bytes and `src`
/// the source's (a memory source is 8 bytes and still names the xmm form).
fn float_convert(m: &str, ext: &str, size: i32, src: i32) -> Option<String> {
    if !matches!(ext, "avx") || size <= 0 {
        return None;
    }
    let w = match size.max(src) {
        16 => "",
        32 => "256",
        _ => return None,
    };
    let (from, to) = match m {
        "cvtdq2ps" => ("cvtepi32", "ps"),
        "cvtps2dq" => ("cvtps", "epi32"),
        "cvttps2dq" => ("cvttps", "epi32"),
        "cvtdq2pd" => ("cvtepi32", "pd"),
        "cvtps2pd" => ("cvtps", "pd"),
        "cvtpd2ps" => ("cvtpd", "ps"),
        "cvtpd2dq" => ("cvtpd", "epi32"),
        _ => return None,
    };
    Some(format!("_mm{w}_{from}_{to}"))
}

/// The element kind of a conversion's input when it differs from its result's
/// (`_mm256_cvtepi32_ps` takes integers, `_mm256_cvtpd_ps` doubles). `None` for every
/// other intrinsic, whose operands share the result's kind (see `element_kind`).
pub fn input_element_kind(intrinsic: &str) -> Option<u8> {
    const INT: [&str; 2] = ["_cvtepi32_ps", "_cvtepi32_pd"];
    const SINGLE: [&str; 3] = ["_cvtps_epi32", "_cvttps_epi32", "_cvtps_pd"];
    const DOUBLE: [&str; 2] = ["_cvtpd_ps", "_cvtpd_epi32"];
    if INT.iter().any(|s| intrinsic.contains(s)) {
        Some(b'i')
    } else if SINGLE.iter().any(|s| intrinsic.contains(s)) {
        Some(b'f')
    } else if DOUBLE.iter().any(|s| intrinsic.contains(s)) {
        Some(b'd')
    } else {
        None
    }
}

/// The element kind of an intrinsic's vectors: `b'f'` for `_ps`/`_ss`,
/// `b'd'` for `_pd`/`_sd`, `b'i'` for the integer forms.
pub fn element_kind(intrinsic: &str) -> u8 {
    if intrinsic.ends_with("_ps") || intrinsic.ends_with("_ss") {
        b'f'
    } else if intrinsic.ends_with("_pd") || intrinsic.ends_with("_sd") {
        b'd'
    } else if intrinsic.ends_with("_ph") {
        b'h'
    } else {
        b'i'
    }
}

/// The Intel vector type name of `size` bytes holding `kind` elements
/// (`__m256`, `__m512d`, `__m128i`).
pub fn vector_type_name(size: i32, kind: u8) -> Option<String> {
    let bits = match size {
        16 => 128,
        32 => 256,
        64 => 512,
        _ => return None,
    };
    let suffix = match kind {
        b'f' => "",
        b'd' => "d",
        b'h' => "h",
        _ => "i",
    };
    Some(format!("__m{bits}{suffix}"))
}

/// Whether `name` is a vector type name [`vector_type`] gives: an Intel one
/// (`__m128`, `__m256d`, `__m512i`) or an ACLE one (`int32x4_t`).
pub fn is_vector_type_name(name: &str) -> bool {
    let intel = name.strip_prefix("__m").is_some_and(|rest| {
        let digits = rest.trim_end_matches(['d', 'i', 'h']);
        matches!(digits, "128" | "256" | "512") && rest.len() <= digits.len() + 1
    });
    intel || crate::neonintrin::parse_type_name(name).is_some()
}

/// The vector type itself: an opaque named type of `size` bytes, as the
/// intrinsic headers declare it (the lanes are not addressable by name).
pub fn vector_type(
    tf: &dyn crate::dtype::TypeFactory,
    size: i32,
    kind: u8,
) -> Option<std::rc::Rc<crate::dtype::Datatype>> {
    let name = match crate::neonintrin::decode_kind(kind) {
        Some((elem, lane)) => crate::neonintrin::vector_type_name(size, elem, lane)?,
        None if kind & 0x80 != 0 => return None,
        None => vector_type_name(size, kind)?,
    };
    tf.get_base_named(size, crate::dtype::type_metatype::TYPE_UNKNOWN, &name)
        .ok()
}

/// `(kind, form, type)` of an FMA mnemonic such as `vfnmsub231ps`.
fn fma(mnem: &str) -> Option<(&str, &str, &str)> {
    let rest = mnem.strip_prefix("vf")?;
    for kind in ["maddsub", "msubadd", "nmadd", "nmsub", "madd", "msub"] {
        if let Some(r) = rest.strip_prefix(kind)
            && r.len() == 5
            && matches!(&r[..3], "132" | "213" | "231")
            && matches!(&r[3..], "ps" | "pd" | "ss" | "sd")
        {
            return Some((kind, &r[..3], &r[3..]));
        }
    }
    None
}

/// The masked register forms of `vcompresspd` and `vcompressps` (AVX-512F and VL). The
/// SLEIGH call passes the merge base (the old destination, zeroed under `{z}`), the mask and
/// the source, so the order is `(src, k, a)` and the name is `_mm<W>_mask_compress_<ty>`.
/// The store forms share the SLEIGH name with two operands, so the printer's arity check
/// leaves them unnamed.
fn compress(mnem: &str, ext: &str, size: i32) -> Option<(String, Vec<usize>)> {
    let ty = match (mnem, ext) {
        ("vcompresspd", "avx512f" | "avx512vl") => "pd",
        ("vcompressps", "avx512f" | "avx512vl") => "ps",
        _ => return None,
    };
    let w = match size {
        16 => "",
        32 => "256",
        64 => "512",
        _ => return None,
    };
    Some((format!("_mm{w}_mask_compress_{ty}"), vec![0, 1, 2]))
}

/// `vf<kind><form><ty>(a, b, c)`: 132 is `a*c + b`, 213 is `b*a + c` and 231 is
/// `b*c + a`, while `_mm_f<kind>_<ty>(x, y, z)` is `x*y + z`.
fn rest_fma((kind, form, ty): (&str, &str, &str), w: &str) -> (String, Vec<usize>) {
    let order = match form {
        "132" => vec![0, 2, 1],
        "213" => vec![1, 0, 2],
        _ => vec![1, 2, 0],
    };
    let w = if matches!(ty, "ss" | "sd") { "" } else { w };
    (format!("_mm{w}_f{kind}_{ty}"), order)
}

/// The AVX-512 VNNI, IFMA, BITALG and VPOPCNTDQ user-ops. The spec tags them
/// `_avx512_vnni`, `_avx512_ifma`, `_avx512_bitalg` and `_avx512_vpopcntdq` (the
/// older `_avx512` and `_avxifma` tags are still accepted), which the extension list in
/// `intrinsic_sized` does not admit, so they are matched here by their exact pair.
fn vnni_ifma_popcnt(mnem: &str, ext: &str, size: i32) -> Option<(String, Vec<usize>)> {
    let (op, ty, args) = match (mnem, ext) {
        ("vpopcntb", "avx512" | "avx512_bitalg") => ("popcnt", "epi8", 1),
        ("vpopcntw", "avx512" | "avx512_bitalg") => ("popcnt", "epi16", 1),
        ("vpopcntd", "avx512" | "avx512_vpopcntdq") => ("popcnt", "epi32", 1),
        ("vpopcntq", "avx512" | "avx512_vpopcntdq") => ("popcnt", "epi64", 1),
        ("vpdpbusd", "avx512" | "avx512_vnni") => ("dpbusd", "epi32", 3),
        ("vpdpbusds", "avx512" | "avx512_vnni") => ("dpbusds", "epi32", 3),
        ("vpdpwssd", "avx512" | "avx512_vnni") => ("dpwssd", "epi32", 3),
        ("vpdpwssds", "avx512" | "avx512_vnni") => ("dpwssds", "epi32", 3),
        ("vpmadd52luq", "avx512" | "avx512_ifma" | "avxifma") => ("madd52lo", "epu64", 3),
        ("vpmadd52huq", "avx512" | "avx512_ifma" | "avxifma") => ("madd52hi", "epu64", 3),
        _ => return None,
    };
    let w = match size {
        16 => "",
        32 => "256",
        64 => "512",
        _ => return None,
    };
    Some((format!("_mm{w}_{op}_{ty}"), (0..args).collect()))
}

/// Splits a user-op name into its mnemonic and extension tag. Most tags are one
/// word after the last `_` (`vaddps_avx512f`), but the AVX-512 subset tags carry their
/// own underscore (`vpdpbusd_avx512_vnni`, `vpmultishiftqb_avx512_vbmi`), so a name with
/// `_avx512_` in it splits there.
fn split_userop(name: &str) -> Option<(&str, &str)> {
    match name.find("_avx512_") {
        Some(i) => Some((&name[..i], &name[i + 1..])),
        None => name.rsplit_once('_'),
    }
}

/// The AES, carry-less multiply, GFNI, VBMI multishift and SHA user-ops. The vector
/// AES and carry-less forms are named by the result width, like the other AVX ops,
/// except that the 128-bit AES form keeps the AES-NI name (`_mm_aesenc_si128`).
/// The GFNI and multishift forms are element-typed (`_epi8`, `_epi64_epi8`) and so
/// are the SHA forms (`_epu32`), so every operand of each keeps the integer kind. The SHA
/// extensions are legacy SSE and exist only at 128 bits.
fn crypto_gfni(mnem: &str, ext: &str, size: i32) -> Option<(String, Vec<usize>)> {
    let ident = |n: usize| (0..n).collect::<Vec<_>>();
    if ext == "sha" {
        if size != 16 {
            return None;
        }
        let (name, n) = match mnem {
            "sha256rnds2" => ("_mm_sha256rnds2_epu32", 3),
            "sha256msg1" => ("_mm_sha256msg1_epu32", 2),
            "sha256msg2" => ("_mm_sha256msg2_epu32", 2),
            "sha1nexte" => ("_mm_sha1nexte_epu32", 2),
            "sha1msg1" => ("_mm_sha1msg1_epu32", 2),
            "sha1msg2" => ("_mm_sha1msg2_epu32", 2),
            "sha1rnds4" => ("_mm_sha1rnds4_epu32", 3),
            _ => return None,
        };
        return Some((name.to_string(), ident(n)));
    }
    let w = match size {
        16 => "",
        32 => "256",
        64 => "512",
        _ => return None,
    };
    let (name, n) = match (ext, mnem) {
        ("vaes", "vaesenc" | "vaesenclast" | "vaesdec" | "vaesdeclast") => {
            let op = mnem.strip_prefix('v')?;
            let name = if size == 16 {
                format!("_mm_{op}_si128")
            } else {
                format!("_mm{w}_{op}_epi128")
            };
            (name, 2)
        }
        ("vpclmulqdq", "vpclmulqdq") => {
            let name = if size == 16 {
                "_mm_clmulepi64_si128".to_string()
            } else {
                format!("_mm{w}_clmulepi64_epi128")
            };
            (name, 3)
        }
        ("avx512f" | "avx512vl", "vgf2p8mulb") => (format!("_mm{w}_gf2p8mul_epi8"), 2),
        ("avx512f" | "avx512vl", "vgf2p8affineqb") => (format!("_mm{w}_gf2p8affine_epi64_epi8"), 3),
        ("avx512f" | "avx512vl", "vgf2p8affineinvqb") => {
            (format!("_mm{w}_gf2p8affineinv_epi64_epi8"), 3)
        }
        ("avx512_vbmi", "vpmultishiftqb") => (format!("_mm{w}_multishift_epi64_epi8"), 2),
        _ => return None,
    };
    Some((name, ident(n)))
}

/// The packed FP16 arithmetic, the integer two-table permutes and the expand forms.
/// FP16 is element kind `h` (`__m512h`). Two-table permutes name the same intrinsic
/// for the `t` and `i` forms, with the index operand first for `vpermi2` and second
/// for `vpermt2`. Expand takes one source operand in the unmasked form, and its
/// two-operand (masked) form does not match the arity, so the printer keeps the SLEIGH name.
fn permute_expand_fp16(mnem: &str, ext: &str, size: i32) -> Option<(String, Vec<usize>)> {
    let w = match size {
        16 => "",
        32 => "256",
        64 => "512",
        _ => return None,
    };
    if ext == "avx512fp16" {
        let op = mnem.strip_prefix('v')?.strip_suffix("ph")?;
        let n = match op {
            "add" | "sub" | "mul" | "div" | "max" | "min" => 2,
            "sqrt" => 1,
            _ => return None,
        };
        return Some((format!("_mm{w}_{op}_ph"), (0..n).collect()));
    }
    let (order, elem): ([usize; 3], &str) = match (mnem, ext) {
        ("vpermt2d", "avx512f" | "avx512vl") => ([0, 1, 2], "epi32"),
        ("vpermt2q", "avx512f" | "avx512vl") => ([0, 1, 2], "epi64"),
        ("vpermt2w", "avx512bw" | "avx512vl") => ([0, 1, 2], "epi16"),
        ("vpermt2b", "avx512_vbmi" | "avx512vl") => ([0, 1, 2], "epi8"),
        ("vpermi2d", "avx512f" | "avx512vl") => ([1, 0, 2], "epi32"),
        ("vpermi2q", "avx512f" | "avx512vl") => ([1, 0, 2], "epi64"),
        ("vpermi2w", "avx512bw" | "avx512vl") => ([1, 0, 2], "epi16"),
        ("vpermi2b", "avx512_vbmi" | "avx512vl") => ([1, 0, 2], "epi8"),
        _ => {
            let suffix = match mnem {
                "vexpandps" => "ps",
                "vexpandpd" => "pd",
                "vpexpandd" => "epi32",
                "vpexpandq" => "epi64",
                _ => return None,
            };
            if !matches!(ext, "avx512f" | "avx512vl") {
                return None;
            }
            return Some((format!("_mm{w}_expand_{suffix}"), vec![0]));
        }
    };
    Some((format!("_mm{w}_permutex2var_{elem}"), order.to_vec()))
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.avxintrin_element_kind = Some(element_kind);
    hooks.avxintrin_intrinsic = Some(intrinsic);
}

#[cfg(test)]
mod tests;
