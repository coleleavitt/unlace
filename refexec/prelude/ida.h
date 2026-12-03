// The prelude every IDA unit is compiled with: the C library and intrinsics
// headers, Hex-Rays' own defs.h, and C versions of the helpers defs.h only
// defines for C++ (rotates, flag helpers, COERCE_*) or names that only
// Hex-Rays prints (calling conventions, MSVC intrinsics, _OWORD).
#ifndef REFEXEC_IDA_H
#define REFEXEC_IDA_H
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

// defs.h's `typedef int bool` is for pre-C23 C; C23's 1-byte bool is Hex-Rays' bool.
#define bool refexec_defs_bool
#include "defs.h"
#undef bool

// Hex-Rays gives a variable the const of a library prototype it was passed to, then
// prints stores through it; const has no meaning at run time, so it is dropped.
#define const

typedef __int128 int128;
typedef unsigned __int128 uint128;
#define _OWORD uint128
#define _TBYTE long double

// Hex-Rays' vector types are MSVC's unions with no alignment demand; GCC's
// unaligned vector types are the same values and work with the intrinsics.
#define __m128 __m128_u
#define __m128d __m128d_u
#define __m128i __m128i_u
#define __m256 __m256_u
#define __m256d __m256d_u
#define __m256i __m256i_u

// Calling conventions and argument annotations carry no meaning for gcc.
#define __fastcall
#define __cdecl
#define __stdcall
#define __thiscall
#define __usercall
#define __userpurge
#define __ptr32
#define __ptr64
#define __unaligned
#define __hidden
#define __return_ptr
#define __struct_ptr
#define __array_ptr

// Rotates (defs.h has them only for C++).
static inline uint8 __ROL1__(uint8 v, int n) { n &= 7; return (uint8)(v << n | v >> ((8 - n) & 7)); }
static inline uint16 __ROL2__(uint16 v, int n) { n &= 15; return (uint16)(v << n | v >> ((16 - n) & 15)); }
static inline uint32 __ROL4__(uint32 v, int n) { n &= 31; return v << n | v >> ((32 - n) & 31); }
static inline uint64 __ROL8__(uint64 v, int n) { n &= 63; return v << n | v >> ((64 - n) & 63); }
static inline uint8 __ROR1__(uint8 v, int n) { return __ROL1__(v, -n); }
static inline uint16 __ROR2__(uint16 v, int n) { return __ROL2__(v, -n); }
static inline uint32 __ROR4__(uint32 v, int n) { return __ROL4__(v, -n); }
static inline uint64 __ROR8__(uint64 v, int n) { return __ROL8__(v, -n); }
#undef __ROL__
#undef __ROR__

// Flag helpers, with the semantics of defs.h's C++ templates: the operation is
// done in the larger operand size.
#define REFEXEC_SIZE2(x, y) (sizeof(x) > sizeof(y) ? sizeof(x) : sizeof(y))
#define REFEXEC_SIGN(v, s) ((s) == 1 ? (int8)(v) < 0 : (s) == 2 ? (int16)(v) < 0 : (s) == 4 ? (int32)(v) < 0 : (int64)(v) < 0)
#define REFEXEC_TRUNC(v, s) ((s) == 1 ? (uint64)(uint8)(v) : (s) == 2 ? (uint64)(uint16)(v) : (s) == 4 ? (uint64)(uint32)(v) : (uint64)(v))
#undef __CFADD__
#undef __CFSUB__
#undef __OFADD__
#undef __OFSUB__
#undef __CFSHL__
#undef __CFSHR__
#undef __SETP__
#define __SETS__(x) ({ __auto_type _x = (x); (int8)REFEXEC_SIGN(_x, sizeof(_x)); })
#define __CFADD__(x, y) ({ __auto_type _x = (x); __auto_type _y = (y); int _s = REFEXEC_SIZE2(_x, _y); \
  (int8)(REFEXEC_TRUNC(_x, _s) > REFEXEC_TRUNC((uint64)_x + (uint64)_y, _s)); })
#define __CFSUB__(x, y) ({ __auto_type _x = (x); __auto_type _y = (y); int _s = REFEXEC_SIZE2(_x, _y); \
  (int8)(REFEXEC_TRUNC(_x, _s) < REFEXEC_TRUNC(_y, _s)); })
#define __OFSUB__(x, y) ({ __auto_type _x = (x); __auto_type _y = (y); int _s = REFEXEC_SIZE2(_x, _y); \
  uint64 _a = (uint64)_x, _b = (uint64)_y, _r = _a - _b; \
  (int8)((REFEXEC_SIGN(_a, _s) ^ REFEXEC_SIGN(_b, _s)) & (REFEXEC_SIGN(_a, _s) ^ REFEXEC_SIGN(_r, _s))); })
#define __OFADD__(x, y) ({ __auto_type _x = (x); __auto_type _y = (y); int _s = REFEXEC_SIZE2(_x, _y); \
  uint64 _a = (uint64)_x, _b = (uint64)_y, _r = _a + _b; \
  (int8)(((1 ^ REFEXEC_SIGN(_a, _s)) ^ REFEXEC_SIGN(_b, _s)) & (REFEXEC_SIGN(_a, _s) ^ REFEXEC_SIGN(_r, _s))); })
#define __CFSHL__(x, y) ({ __auto_type _x = (x); int _n = (y); int _b = 8 * sizeof(_x); \
  (int8)(_n > 0 && _n <= _b ? (REFEXEC_TRUNC(_x, sizeof(_x)) >> (_b - _n)) & 1 : 0); })
#define __CFSHR__(x, y) ({ __auto_type _x = (x); int _n = (y); \
  (int8)(_n > 0 ? (REFEXEC_TRUNC(_x, sizeof(_x)) >> (_n - 1)) & 1 : 0); })
#define __SETP__(x, y) ((int8)!__builtin_parity((uint8)((x) - (y))))

#define REFEXEC_COERCE(T, v) ({ __auto_type _v = (v); T _t; memcpy(&_t, &_v, sizeof(_t)); _t; })
#define COERCE_FLOAT(v) REFEXEC_COERCE(float, v)
#define COERCE_DOUBLE(v) REFEXEC_COERCE(double, v)
#define COERCE_LONG_DOUBLE(v) REFEXEC_COERCE(long double, v)
#define COERCE_UNSIGNED_INT(v) REFEXEC_COERCE(unsigned int, v)
#define COERCE_UNSIGNED_INT64(v) REFEXEC_COERCE(uint64, v)

// qmemcpy copies forward byte by byte (defs.h's C++ definition).
static inline void *qmemcpy(void *dst, const void *src, size_t n) {
  char *o = (char *)dst;
  const char *i = (const char *)src;
  while (n--) *o++ = *i++;
  return dst;
}
#define is_mul_ok(count, elsize) ({ __auto_type _c = (count); __auto_type _e = (elsize); \
  _e == 0 || _c == 0 || _c <= (__typeof__(_c))-1 / _e; })

// MSVC intrinsics Hex-Rays prints for x86 instructions.
static inline uint64 __readfsqword(unsigned long off) { uint64 v; __asm__ volatile("movq %%fs:(%1), %0" : "=r"(v) : "r"(off)); return v; }
static inline uint32 __readfsdword(unsigned long off) { uint32 v; __asm__ volatile("movl %%fs:(%1), %0" : "=r"(v) : "r"(off)); return v; }
// MSVC's bit-test intrinsics address a bit string: bit b of the string at a, where b
// may pass the first word or be negative (bt/bts/btr/btc with a memory operand).
static inline unsigned char _bittest(const int *a, int b) { return (((const uint32 *)a)[b >> 5] >> (b & 31)) & 1; }
static inline unsigned char _bittest64(const long long *a, long long b) { return (((const uint64 *)a)[b >> 6] >> (b & 63)) & 1; }
static inline unsigned char _bittestandset(int *a, int b) { unsigned char o = _bittest(a, b); ((uint32 *)a)[b >> 5] |= 1u << (b & 31); return o; }
static inline unsigned char _bittestandreset(int *a, int b) { unsigned char o = _bittest(a, b); ((uint32 *)a)[b >> 5] &= ~(1u << (b & 31)); return o; }
static inline unsigned char _bittestandcomplement(int *a, int b) { unsigned char o = _bittest(a, b); ((uint32 *)a)[b >> 5] ^= 1u << (b & 31); return o; }
static inline unsigned char _bittestandset64(long long *a, long long b) { unsigned char o = _bittest64(a, b); ((uint64 *)a)[b >> 6] |= 1ull << (b & 63); return o; }
static inline unsigned char _bittestandreset64(long long *a, long long b) { unsigned char o = _bittest64(a, b); ((uint64 *)a)[b >> 6] &= ~(1ull << (b & 63)); return o; }
static inline unsigned char _bittestandcomplement64(long long *a, long long b) { unsigned char o = _bittest64(a, b); ((uint64 *)a)[b >> 6] ^= 1ull << (b & 63); return o; }
static inline unsigned char _interlockedbittestandset(volatile int *a, int b) { return (__atomic_fetch_or((volatile uint32 *)a + (b >> 5), 1u << (b & 31), __ATOMIC_SEQ_CST) >> (b & 31)) & 1; }
static inline unsigned char _interlockedbittestandreset(volatile int *a, int b) { return (__atomic_fetch_and((volatile uint32 *)a + (b >> 5), ~(1u << (b & 31)), __ATOMIC_SEQ_CST) >> (b & 31)) & 1; }
static inline unsigned char _BitScanForward(unsigned int *i, unsigned int m) { if (!m) return 0; *i = __builtin_ctz(m); return 1; }
static inline unsigned char _BitScanReverse(unsigned int *i, unsigned int m) { if (!m) return 0; *i = 31 - __builtin_clz(m); return 1; }
#define __faststorefence() __atomic_thread_fence(__ATOMIC_SEQ_CST)
#define fsqrt(x) sqrtl(x)
// Hex-Rays' casts to vector types from operands of any size (see vectorCasts in ida.ts):
// the operand's bytes in the low lanes, the rest its sign for a signed integer, else zero.
#define REFEXEC_VCAST(T, e) ({ __auto_type _e = (e); T _v; unsigned char _b[sizeof(T)]; \
  memset(_b, __builtin_choose_expr(__builtin_classify_type(_e) <= 4, (_e) < 0, 0) ? 0xff : 0, sizeof _b); \
  memcpy(_b, &_e, sizeof(_e) < sizeof(T) ? sizeof(_e) : sizeof(T)); memcpy(&_v, _b, sizeof(T)); _v; })
// Hex-Rays' name for movlps to memory. (Its one-argument _mm_loadh_ps(p) has no C
// equivalent: the low half of the result is not in the expression.)
#define _mm_storel_ps(p, v) _mm_storel_pi((__m64 *)(p), (v))
#define _mm_storeh_ps(p, v) _mm_storeh_pi((__m64 *)(p), (v))
#endif
