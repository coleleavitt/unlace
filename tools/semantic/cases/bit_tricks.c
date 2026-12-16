#include "case.h"
T int popcount(uint32_t v) { int n = 0; while (v) { v &= v - 1; n++; } return n; }
T int clz(uint32_t v) { if (!v) return 32; int n = 0; while (!(v & 0x80000000u)) { v <<= 1; n++; } return n; }
T uint32_t rotl(uint32_t v, unsigned s) { s &= 31; return (v << s) | (v >> ((32 - s) & 31)); }
T uint32_t next_pow2(uint32_t v) { v--; v |= v >> 1; v |= v >> 2; v |= v >> 4; v |= v >> 8; v |= v >> 16; return v + 1; }
T int is_pow2(uint64_t v) { return v && !(v & (v - 1)); }
int main(void) {
  P("%d %d", popcount(0xf0f0f0f0u), popcount(0)); P("%d %d %d", clz(1), clz(0), clz(0x00ffffffu));
  P("%#x", (unsigned)(rotl(0x80000001u, 1))); P("%#x", (unsigned)(rotl(0x12345678u, 0))); P("%u %u", (unsigned)(next_pow2(17)), (unsigned)(next_pow2(64)));
  P("%d %d %d", is_pow2(1), is_pow2(96), is_pow2(1ULL << 40));
  return 0;
}
