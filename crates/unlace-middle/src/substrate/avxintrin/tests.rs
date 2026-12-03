use super::*;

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
