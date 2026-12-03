// The prelude every angr unit is compiled with: the C library and intrinsics
// headers, and C definitions of the names angr's C prints without defining.
#ifndef REFEXEC_ANGR_H
#define REFEXEC_ANGR_H
#define _GNU_SOURCE
#pragma GCC target("avx2,bmi,bmi2,lzcnt,popcnt,sse4.2")
#include <assert.h>
#include <complex.h>
#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <locale.h>
#include <math.h>
#include <pthread.h>
#include <regex.h>
#include <setjmp.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>
#include <wchar.h>
#include <wctype.h>
#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/types.h>
#include <x86intrin.h>

// complex.h's lower-case and one-letter macros would capture names in decompiled code.
#undef I
#undef complex

// angr names an n-bit integer intN_t / uintN_t, for every n a multiple of 8.
typedef __int128 int128_t;
typedef unsigned __int128 uint128_t;
typedef unsigned _BitInt(24) uint24_t;
typedef _BitInt(24) int24_t;
typedef unsigned _BitInt(40) uint40_t;
typedef _BitInt(40) int40_t;
typedef unsigned _BitInt(48) uint48_t;
typedef _BitInt(48) int48_t;
typedef unsigned _BitInt(56) uint56_t;
typedef _BitInt(56) int56_t;
typedef unsigned _BitInt(72) uint72_t;
typedef _BitInt(72) int72_t;
typedef unsigned _BitInt(80) uint80_t;
typedef _BitInt(80) int80_t;
typedef unsigned _BitInt(88) uint88_t;
typedef _BitInt(88) int88_t;
typedef unsigned _BitInt(96) uint96_t;
typedef _BitInt(96) int96_t;
typedef unsigned _BitInt(104) uint104_t;
typedef _BitInt(104) int104_t;
typedef unsigned _BitInt(112) uint112_t;
typedef _BitInt(112) int112_t;
typedef unsigned _BitInt(120) uint120_t;
typedef _BitInt(120) int120_t;
typedef unsigned _BitInt(136) uint136_t;
typedef _BitInt(136) int136_t;
typedef unsigned _BitInt(144) uint144_t;
typedef _BitInt(144) int144_t;
typedef unsigned _BitInt(152) uint152_t;
typedef _BitInt(152) int152_t;
typedef unsigned _BitInt(160) uint160_t;
typedef _BitInt(160) int160_t;
typedef unsigned _BitInt(168) uint168_t;
typedef _BitInt(168) int168_t;
typedef unsigned _BitInt(176) uint176_t;
typedef _BitInt(176) int176_t;
typedef unsigned _BitInt(184) uint184_t;
typedef _BitInt(184) int184_t;
typedef unsigned _BitInt(192) uint192_t;
typedef _BitInt(192) int192_t;
typedef unsigned _BitInt(200) uint200_t;
typedef _BitInt(200) int200_t;
typedef unsigned _BitInt(208) uint208_t;
typedef _BitInt(208) int208_t;
typedef unsigned _BitInt(216) uint216_t;
typedef _BitInt(216) int216_t;
typedef unsigned _BitInt(224) uint224_t;
typedef _BitInt(224) int224_t;
typedef unsigned _BitInt(232) uint232_t;
typedef _BitInt(232) int232_t;
typedef unsigned _BitInt(240) uint240_t;
typedef _BitInt(240) int240_t;
typedef unsigned _BitInt(248) uint248_t;
typedef _BitInt(248) int248_t;
typedef unsigned _BitInt(256) uint256_t;
typedef _BitInt(256) int256_t;

// The bytes of x as a T: the low bytes of a wider T, the rest zero (see angr.ts vectorBits).
#define REFEXEC_BITS(T, x) ({ __auto_type _x = (x); T _t; memset(&_t, 0, sizeof _t); \
    memcpy(&_t, &_x, sizeof _x < sizeof _t ? sizeof _x : sizeof _t); _t; })

// x as the unsigned integer type of its size.
#define REFEXEC_UNSIGNED(x) _Generic((x), \
    char: (unsigned char)(x), signed char: (unsigned char)(x), short: (unsigned short)(x), int: (unsigned int)(x), \
    long: (unsigned long)(x), long long: (unsigned long long)(x), __int128: (unsigned __int128)(x), default: (x))
// v as an unsigned integer of n bytes.
#define REFEXEC_UINT(n, v) _Generic((char (*)[n])0, \
    char (*)[1]: (uint8_t)(v), char (*)[2]: (uint16_t)(v), char (*)[4]: (uint32_t)(v), char (*)[8]: (uint64_t)(v), \
    default: (unsigned __int128)(v))

// CONCAT(hi, lo): hi's bits above lo's, an integer as wide as both.
#define CONCAT(hi, lo) ({ __auto_type _hi = (hi); __auto_type _lo = (lo); \
    REFEXEC_UINT(sizeof(_hi) + sizeof(_lo), ((unsigned __int128)REFEXEC_UINT(sizeof(_hi), _hi) << (8 * sizeof(_lo))) | REFEXEC_UINT(sizeof(_lo), _lo)); })

// _INSERT(base, off, v): base with v's bytes stored at byte offset off.
#define _INSERT(base, off, v) ({ __auto_type _b = (base); __auto_type _v = (v); size_t _o = (off); \
    memcpy((char *)&_b + _o, &_v, _o + sizeof(_v) > sizeof(_b) ? sizeof(_b) - _o : sizeof(_v)); _b; })

// Rotates in the width of x.
#define __ROL__(x, n) ({ __auto_type _x = REFEXEC_UNSIGNED(x); unsigned _w = 8 * sizeof(_x); unsigned _n = (unsigned)(n) % _w; \
    (__typeof__(_x))(_n ? (_x << _n) | (_x >> (_w - _n)) : _x); })
#define __ROR__(x, n) ({ __auto_type _x = REFEXEC_UNSIGNED(x); unsigned _w = 8 * sizeof(_x); unsigned _n = (unsigned)(n) % _w; \
    (__typeof__(_x))(_n ? (_x >> _n) | (_x << (_w - _n)) : _x); })

// A value's bits as another type of the same width (angr's CReinterpret, under CUDA's names):
// the operand's bytes, whatever C type angr printed it with.
#define __float_as_int(x) REFEXEC_BITS(int, x)
#define __int_as_float(x) REFEXEC_BITS(float, x)
#define __double_as_longlong(x) REFEXEC_BITS(long long, x)
#define __longlong_as_double(x) REFEXEC_BITS(double, x)

#define REFEXEC_IS_VECTOR(x) _Generic((x), __m64: 1, __m128: 1, __m128i: 1, __m128d: 1, __m256: 1, __m256i: 1, __m256d: 1, default: 0)
// The value R takes when stored to L: its bytes when either is a vector, else R as C converts it.
#define REFEXEC_SET(L, R) __builtin_choose_expr(REFEXEC_IS_VECTOR(L) || REFEXEC_IS_VECTOR(R), REFEXEC_BITS(__typeof__(L), R), (R))

// angr's names for x86's locked instructions (peephole_optimizations/cas_intrinsics.py): the
// value at p before the operation is returned. atomic_compare_exchange(p, new, expected)
// takes its operands in the order of Windows' InterlockedCompareExchange.
#define atomic_exchange(p, v) ({ __auto_type _v = (v); __atomic_exchange_n((__typeof__(_v) *)(p), _v, __ATOMIC_SEQ_CST); })
#define atomic_compare_exchange(p, new, expected) ({ __auto_type _n = (new); __typeof__(_n) _e = (expected); \
    __atomic_compare_exchange_n((__typeof__(_n) *)(p), &_e, _n, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); _e; })
#define atomic_exchange_add(p, v) ({ __auto_type _v = (v); __atomic_fetch_add((__typeof__(_v) *)(p), _v, __ATOMIC_SEQ_CST); })
#define atomic_fetch_add(p) __atomic_fetch_add((p), 1, __ATOMIC_SEQ_CST)
#define atomic_fetch_dec(p) __atomic_fetch_sub((p), 1, __ATOMIC_SEQ_CST)

void __stack_chk_fail(void) __attribute__((noreturn));
// glibc's C23 and C99 entry points, which its headers reach only through asm labels.
long __isoc23_strtol(const char *, char **, int);
unsigned long __isoc23_strtoul(const char *, char **, int);
long long __isoc23_strtoll(const char *, char **, int);
unsigned long long __isoc23_strtoull(const char *, char **, int);
int __isoc23_sscanf(const char *, const char *, ...);

#endif
