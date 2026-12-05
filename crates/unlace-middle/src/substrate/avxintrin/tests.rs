use super::*;
#[test]
fn vnni_ifma_popcnt_names() {
    assert_eq!(
        intrinsic("vpopcntb_avx512", 64),
        Some(("_mm512_popcnt_epi8".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpopcntq_avx512", 16),
        Some(("_mm_popcnt_epi64".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpdpbusd_avx512", 32),
        Some(("_mm256_dpbusd_epi32".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpdpwssds_avx512", 64),
        Some(("_mm512_dpwssds_epi32".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpmadd52huq_avxifma", 32),
        Some(("_mm256_madd52hi_epu64".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpmadd52luq_avx512_mask", 64),
        Some(("_mm512_mask_madd52lo_epu64".into(), vec![0, 1, 2, 3, 4]))
    );
}

#[test]
fn float_int_conversions() {
    assert_eq!(
        intrinsic("vcvtdq2ps_avx", 32),
        Some(("_mm256_cvtepi32_ps".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vcvtps2dq_avx", 16),
        Some(("_mm_cvtps_epi32".into(), vec![0]))
    );
    // VEX vcvttps2dq has no user-op in the current x86 spec (its body is p-code), so
    // there is no SLEIGH name to map; the truncating form is checked by input_element_kind below.
    assert_eq!(
        intrinsic("vcvtpd2ps_avx", 16),
        Some(("_mm_cvtpd_ps".into(), vec![0]))
    );
    assert_eq!(
        intrinsic_sized("vcvtpd2ps_avx", 16, 32),
        Some(("_mm256_cvtpd_ps".into(), vec![0]))
    );
    assert_eq!(
        intrinsic_sized("vcvtps2pd_avx", 32, 16),
        Some(("_mm256_cvtps_pd".into(), vec![0]))
    );
    assert_eq!(
        intrinsic_sized("vcvtdq2pd_avx", 16, 8),
        Some(("_mm_cvtepi32_pd".into(), vec![0]))
    );
    assert_eq!(
        intrinsic_sized("vcvtpd2dq_avx", 16, 32),
        Some(("_mm256_cvtpd_epi32".into(), vec![0]))
    );
    assert_eq!(input_element_kind("_mm256_cvtpd_ps"), Some(b'd'));
    assert_eq!(input_element_kind("_mm256_cvtps_pd"), Some(b'f'));
    assert_eq!(input_element_kind("_mm_cvtepi32_pd"), Some(b'i'));
    assert_eq!(element_kind("_mm256_cvtps_pd"), b'd');
    assert_eq!(input_element_kind("_mm256_cvtepi32_ps"), Some(b'i'));
    assert_eq!(input_element_kind("_mm256_cvttps_epi32"), Some(b'f'));
    assert_eq!(input_element_kind("_mm256_add_ps"), None);
    assert_eq!(element_kind("_mm256_cvtepi32_ps"), b'f');
}

#[test]
fn compress_names() {
    assert_eq!(
        intrinsic("vcompresspd_avx512f", 64),
        Some(("_mm512_mask_compress_pd".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vcompressps_avx512vl", 16),
        Some(("_mm_mask_compress_ps".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vcompresspd_avx512vl", 32),
        Some(("_mm256_mask_compress_pd".into(), vec![0, 1, 2]))
    );
}

#[test]
fn legacy_sse_user_ops_name_their_intrinsics() {
    assert_eq!(
        intrinsic("divps", 16),
        Some(("_mm_div_ps".into(), vec![0, 1]))
    );
    // The destination register the spec passes first is not read.
    assert_eq!(
        intrinsic("movmskps", 4),
        Some(("_mm_movemask_ps".into(), vec![1]))
    );
    assert_eq!(
        intrinsic("sqrtpd", 16),
        Some(("_mm_sqrt_pd".into(), vec![1]))
    );
    assert_eq!(
        intrinsic("pshufhw", 16),
        Some(("_mm_shufflehi_epi16".into(), vec![1, 2]))
    );
    assert_eq!(
        intrinsic("psubusb", 16),
        Some(("_mm_subs_epu8".into(), vec![0, 1]))
    );
    assert!(is_legacy_sse("movmskpd"));
    // The MMX forms name other intrinsics.
    assert_eq!(intrinsic("pmaddwd", 8), None);
    assert!(!is_legacy_sse("cpuid"));
}

#[test]
fn legacy_sse_shift_counts_and_fused_averages() {
    // A register or memory count is a vector; an immediate is an 8-byte constant.
    assert_eq!(
        intrinsic_sized("psraw", 16, 16),
        Some(("_mm_sra_epi16".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic_sized("psraw", 16, 8),
        Some(("_mm_srai_epi16".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic_sized("psllw", 16, 8),
        Some(("_mm_slli_epi16".into(), vec![0, 1]))
    );
    // `pavgb` names the intrinsic once its lanes are fused, not on one lane.
    assert_eq!(
        intrinsic("pavgb", 16),
        Some(("_mm_avg_epu8".into(), vec![0, 1]))
    );
    assert_eq!(intrinsic("pavgb", 1), None);
    assert_eq!(intrinsic("pavgw", 2), None);
}

#[test]
fn element_pair_conversions() {
    assert_eq!(
        intrinsic("vpmovsxbw_avx2", 32),
        Some(("_mm256_cvtepi8_epi16".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpmovzxdq_avx2", 32),
        Some(("_mm256_cvtepu32_epi64".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpmovsxbd_avx", 16),
        Some(("_mm_cvtepi8_epi32".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpmovzxwd_avx512f", 64),
        Some(("_mm512_cvtepu16_epi32".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpmovdb_avx512f", 16),
        Some(("_mm512_cvtepi32_epi8".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpmovusdw_avx512f", 32),
        Some(("_mm512_cvtusepi32_epi16".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpmovswb_avx512bw", 32),
        Some(("_mm512_cvtsepi16_epi8".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpmovwb_avx512bw_mask", 32),
        Some(("_mm512_mask_cvtepi16_epi8".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic_sized("vpmovdb_avx512vl", 16, 16),
        Some(("_mm_cvtepi32_epi8".into(), vec![0]))
    );
    assert_eq!(
        intrinsic_sized("vpmovdb_avx512vl", 16, 32),
        Some(("_mm256_cvtepi32_epi8".into(), vec![0]))
    );
    assert_eq!(
        intrinsic_sized("vpmovwb_avx512vl_mask", 16, 32),
        Some(("_mm256_mask_cvtepi16_epi8".into(), vec![0, 1, 2]))
    );
    assert_eq!(intrinsic_sized("vpmovdb_avx512vl", 16, 64), None);
    assert_eq!(intrinsic("vpmovwb_avx512f", 16), None);
    assert_eq!(intrinsic("vpmovsxbw_avx2", 8), None);
}

#[test]
fn names_and_orders() {
    assert_eq!(
        intrinsic("vpaddd_avx2", 32),
        Some(("_mm256_add_epi32".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vpmaxub_avx2", 32),
        Some(("_mm256_max_epu8".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vpshufb_avx2", 32),
        Some(("_mm256_shuffle_epi8".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vaddps_avx512f", 64),
        Some(("_mm512_add_ps".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vpand_avx2", 32),
        Some(("_mm256_and_si256".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vfmadd132ps_fma", 32),
        Some(("_mm256_fmadd_ps".into(), vec![0, 2, 1]))
    );
    assert_eq!(
        intrinsic("vfmadd213ps_fma", 16),
        Some(("_mm_fmadd_ps".into(), vec![1, 0, 2]))
    );
    assert_eq!(
        intrinsic("vfnmsub231sd_fma", 16),
        Some(("_mm_fnmsub_sd".into(), vec![1, 2, 0]))
    );
    assert_eq!(intrinsic("vpaddd_avx2", 8), None);
    assert_eq!(intrinsic("cpuid", 16), None);
    assert_eq!(intrinsic("vzeroupper_avx", 16), None);
    assert_eq!(
        intrinsic("vaddps_avx512f_mask", 64),
        Some(("_mm512_mask_add_ps".into(), vec![0, 1, 2, 3]))
    );
    assert_eq!(
        intrinsic("vaddps_avx512f_maskz", 64),
        Some(("_mm512_maskz_add_ps".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        vector_type_name(32, element_kind("_mm256_add_epi32")).as_deref(),
        Some("__m256i")
    );
    assert_eq!(
        vector_type_name(64, element_kind("_mm512_add_ps")).as_deref(),
        Some("__m512")
    );
    assert_eq!(
        vector_type_name(16, element_kind("_mm_fmadd_sd")).as_deref(),
        Some("__m128d")
    );
    assert_eq!(
        intrinsic("vpternlogd_avx512f", 64),
        Some(("_mm512_ternarylogic_epi32".into(), vec![0, 1, 2, 3]))
    );
    assert_eq!(
        intrinsic("vpternlogq_avx512vl_mask", 32),
        Some((
            "_mm256_mask_ternarylogic_epi64".into(),
            vec![0, 1, 2, 3, 4, 5]
        ))
    );
    assert_eq!(
        intrinsic("vplzcntq_avx512cd", 64),
        Some(("_mm512_lzcnt_epi64".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpconflictd_avx512vl", 16),
        Some(("_mm_conflict_epi32".into(), vec![0]))
    );
}

#[test]
fn crypto_gfni_and_renamed_avx512_tags() {
    assert_eq!(
        intrinsic("vaesenclast_vaes", 16),
        Some(("_mm_aesenclast_si128".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vaesdec_vaes", 32),
        Some(("_mm256_aesdec_epi128".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vaesenc_vaes", 64),
        Some(("_mm512_aesenc_epi128".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vpclmulqdq_vpclmulqdq", 16),
        Some(("_mm_clmulepi64_si128".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpclmulqdq_vpclmulqdq", 64),
        Some(("_mm512_clmulepi64_epi128".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vgf2p8mulb_avx512vl", 16),
        Some(("_mm_gf2p8mul_epi8".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vgf2p8affineqb_avx512f", 64),
        Some(("_mm512_gf2p8affine_epi64_epi8".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vgf2p8affineinvqb_avx512vl", 32),
        Some(("_mm256_gf2p8affineinv_epi64_epi8".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpmultishiftqb_avx512_vbmi", 32),
        Some(("_mm256_multishift_epi64_epi8".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("sha256rnds2_sha", 16),
        Some(("_mm_sha256rnds2_epu32".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("sha1rnds4_sha", 16),
        Some(("_mm_sha1rnds4_epu32".into(), vec![0, 1, 2]))
    );
    assert_eq!(intrinsic("sha1rnds4_sha", 32), None);
    assert_eq!(
        intrinsic("vpdpbusd_avx512_vnni", 32),
        Some(("_mm256_dpbusd_epi32".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpopcntd_avx512_vpopcntdq", 64),
        Some(("_mm512_popcnt_epi32".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vpmadd52luq_avx512_ifma", 64),
        Some(("_mm512_madd52lo_epu64".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpermt2d_avx512f", 64),
        Some(("_mm512_permutex2var_epi32".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpermi2d_avx512f", 64),
        Some(("_mm512_permutex2var_epi32".into(), vec![1, 0, 2]))
    );
    assert_eq!(intrinsic("vpermi2d_avx512f_mask", 64), None);
    assert_eq!(
        intrinsic("vpermt2d_avx512f_mask", 64),
        Some(("_mm512_mask_permutex2var_epi32".into(), vec![0, 1, 2, 3, 4]))
    );
    assert_eq!(
        intrinsic("vpermi2b_avx512_vbmi", 64),
        Some(("_mm512_permutex2var_epi8".into(), vec![1, 0, 2]))
    );
    assert_eq!(
        intrinsic("vpexpandd_avx512f", 64),
        Some(("_mm512_expand_epi32".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vexpandps_avx512vl", 32),
        Some(("_mm256_expand_ps".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vaddph_avx512fp16", 64),
        Some(("_mm512_add_ph".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vsqrtph_avx512fp16", 16),
        Some(("_mm_sqrt_ph".into(), vec![0]))
    );
    assert_eq!(element_kind("_mm512_add_ph"), b'h');
    assert_eq!(vector_type_name(64, b'h').as_deref(), Some("__m512h"));
    // Deferred families keep their SLEIGH names (no valid Intel call from the spec's operands).
    assert_eq!(intrinsic("vgatherdps_avx512f", 64), None);
}

#[test]
fn bf16_dot_product_takes_the_accumulator_first() {
    assert_eq!(
        intrinsic("vdpbf16ps_avx512f", 64),
        Some(("_mm512_dpbf16_ps".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vdpbf16ps_avx512vl", 32),
        Some(("_mm256_dpbf16_ps".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vdpbf16ps_avx512vl", 16),
        Some(("_mm_dpbf16_ps".into(), vec![0, 1, 2]))
    );
    assert_eq!(element_kind("_mm512_dpbf16_ps"), b'f');
    // The two multiplicands are bfloat16 vectors; the accumulator takes the result's kind.
    assert_eq!(input_kinds("_mm512_dpbf16_ps", &[0, 1, 2]), Some((b'b', 0b110)));
    assert_eq!(vector_type_name(64, b'b').as_deref(), Some("__m512bh"));
    assert!(is_vector_type_name("__m256bh"));
    assert!(!is_vector_type_name("__m256bx"));
}

#[test]
fn half_float_conversions_name_by_width() {
    assert_eq!(
        intrinsic("vcvtph2ps_avx512f", 64),
        Some(("_mm512_cvtph_ps".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vcvtph2ps_avx512vl", 32),
        Some(("_mm256_cvtph_ps".into(), vec![0]))
    );
    assert_eq!(
        intrinsic("vcvtph2ps_avx512vl", 16),
        Some(("_mm_cvtph_ps".into(), vec![0]))
    );
    // A zmm source narrows into a ymm result: the intrinsic is named by the source.
    assert_eq!(
        intrinsic_sized("vcvtps2ph_avx512f", 32, 64),
        Some(("_mm512_cvtps_ph".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic_sized("vcvtps2ph_avx512vl", 16, 32),
        Some(("_mm256_cvtps_ph".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic_sized("vcvtneps2bf16_avx512f", 32, 64),
        Some(("_mm512_cvtneps_pbh".into(), vec![0]))
    );
    // Half floats go in as integer vectors and come out as floats, and the reverse.
    assert_eq!(input_kinds("_mm512_cvtph_ps", &[0]), Some((b'i', 0)));
    assert_eq!(element_kind("_mm512_cvtph_ps"), b'f');
    assert_eq!(input_kinds("_mm512_cvtps_ph", &[0, 1]), Some((b'f', 0)));
    assert_eq!(element_kind("_mm512_cvtps_ph"), b'i');
    assert_eq!(input_kinds("_mm512_cvtneps_pbh", &[0]), Some((b'f', 0)));
    assert_eq!(element_kind("_mm512_cvtneps_pbh"), b'b');
}

#[test]
fn float_two_table_permutes_type_the_index_as_integer() {
    assert_eq!(
        intrinsic("vpermt2ps_avx512f", 64),
        Some(("_mm512_permutex2var_ps".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpermt2pd_avx512vl", 32),
        Some(("_mm256_permutex2var_pd".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vpermi2ps_avx512f", 64),
        Some(("_mm512_permutex2var_ps".into(), vec![1, 0, 2]))
    );
    assert_eq!(intrinsic("vpermi2pd_avx512f_mask", 64), None);
    // vpermt2 passes (a, idx, b): the index is its second operand. vpermi2 writes the index
    // as the destination and passes it first.
    assert_eq!(
        input_kinds("_mm512_permutex2var_ps", &[0, 1, 2]),
        Some((b'i', 0b010))
    );
    assert_eq!(
        input_kinds("_mm512_permutex2var_pd", &[1, 0, 2]),
        Some((b'i', 0b001))
    );
    assert_eq!(input_kinds("_mm512_permutex2var_epi32", &[0, 1, 2]), None);
    assert_eq!(element_kind("_mm512_permutex2var_ps"), b'f');
}

#[test]
fn scalar_fp16_names() {
    assert_eq!(
        intrinsic("vaddsh_avx512fp16", 16),
        Some(("_mm_add_sh".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vsqrtsh_avx512fp16", 16),
        Some(("_mm_sqrt_sh".into(), vec![0, 1]))
    );
    assert_eq!(intrinsic("vcmpsh_avx512fp16", 16), None);
    assert_eq!(element_kind("_mm_add_sh"), b'h');
}
