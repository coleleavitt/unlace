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
fn audit_scratch() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../specs/Ghidra/Processors/x86/data/languages");
    let mut names = std::collections::BTreeSet::new();
    for f in ["avx.sinc", "avx2.sinc", "fma.sinc", "avx_manual.sinc", "avx2_manual.sinc"] {
        let text = std::fs::read_to_string(format!("{dir}/{f}")).unwrap();
        for l in text.lines() {
            if let Some(n) = l.trim().strip_prefix("define pcodeop ") {
                let n = n.trim_end_matches(';').trim();
                if n.starts_with('v') && (n.ends_with("_avx") || n.ends_with("_avx2") || n.ends_with("_fma")) {
                    names.insert(n.to_string());
                }
            }
        }
    }
    let mut un = vec![];
    for n in &names {
        if [16, 32].iter().all(|s| intrinsic(n, *s).is_none()) {
            un.push(n.clone());
        }
    }
    eprintln!("AUDIT total={} unmapped={}: {}", names.len(), un.len(), un.join(" "));
    panic!("AUDIT {}", un.join(" "));
}

#[test]
fn avx2_cross_lane_permutes_are_named_with_the_data_first() {
    // `vpermd ymm1, idx, src` is `vpermd_avx2(idx, src)`; the intrinsic takes `(src, idx)`.
    assert_eq!(
        intrinsic("vpermd_avx2", 32),
        Some(("_mm256_permutevar8x32_epi32".into(), vec![1, 0]))
    );
    assert_eq!(
        intrinsic("vpermps_avx2", 32),
        Some(("_mm256_permutevar8x32_ps".into(), vec![1, 0]))
    );
    assert_eq!(
        intrinsic("vpermq_avx2", 32),
        Some(("_mm256_permute4x64_epi64".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vpermpd_avx2", 32),
        Some(("_mm256_permute4x64_pd".into(), vec![0, 1]))
    );
    assert_eq!(
        intrinsic("vperm2i128_avx2", 32),
        Some(("_mm256_permute2x128_si256".into(), vec![0, 1, 2]))
    );
    assert_eq!(
        intrinsic("vperm2f128_avx", 32),
        Some(("_mm256_permute2f128_ps".into(), vec![0, 1, 2]))
    );
}

#[test]
fn cross_lane_permutes_have_no_other_widths() {
    // Only the 256-bit forms exist: a 128-bit `vpermd` result names nothing.
    assert_eq!(intrinsic("vpermd_avx2", 16), None);
    assert_eq!(intrinsic("vpermps_avx2", 64), None);
    // The element kind the type vote reads: the float forms are `__m256`/`__m256d`.
    assert_eq!(element_kind("_mm256_permutevar8x32_ps"), b'f');
    assert_eq!(element_kind("_mm256_permute4x64_pd"), b'd');
    assert_eq!(element_kind("_mm256_permutevar8x32_epi32"), b'i');
}
