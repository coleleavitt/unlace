/* AVX-512 intrinsics whose SLEIGH user-ops carry every operand of the Intel call.
 * Build: clang -target x86_64-linux-gnu -O1 -mavx512f -mavx512vl -mavx512bf16 -mavx512fp16 \
 *   -fno-pic -nostdlib -static -fuse-ld=lld -Wl,-e,_start -o avx512_operands avx512_operands.c */
#include <immintrin.h>
__attribute__((noinline)) __m512 dot_bf16(__m512 acc, __m512bh a, __m512bh b) { return _mm512_dpbf16_ps(acc, a, b); }
__attribute__((noinline)) __m512 half_to_float(__m256i h) { return _mm512_cvtph_ps(h); }
__attribute__((noinline)) __m256i float_to_half(__m512 f) { return _mm512_cvtps_ph(f, 8); }
__attribute__((noinline)) __m256bh float_to_bf16(__m512 f) { return _mm512_cvtneps_pbh(f); }
__attribute__((noinline)) __m512 permute_ps(__m512 a, __m512i idx, __m512 b) { return _mm512_permutex2var_ps(a, idx, b); }
__attribute__((noinline)) __m512d permute_pd(__m512d a, __m512i idx, __m512d b) { return _mm512_permutex2var_pd(a, idx, b); }
__attribute__((noinline)) __m128h add_sh(__m128h a, __m128h b) { return _mm_add_sh(a, b); }
void _start(void) { for (;;) {} }
