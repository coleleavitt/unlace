#include "case.h"
T int64_t mul_wide(int32_t a, int32_t b) { return (int64_t)a * b; }
T uint64_t div_mod(uint64_t a, uint64_t b) { return (a / b) * 1000 + a % b; }
T int64_t sdiv_mod(int64_t a, int64_t b) { return (a / b) * 1000 + a % b; }
T uint64_t shifts(uint64_t v, unsigned s) { return (v << (s & 63)) ^ (v >> ((64 - s) & 63)); }
T int64_t ashr(int64_t v, unsigned s) { return v >> (s & 63); }
int main(void) {
  P("%lld", (long long)mul_wide(-2000000000, 3)); P("%llu", (unsigned long long)div_mod(123456789012345ULL, 9876));
  P("%lld", (long long)sdiv_mod(-123456789012345LL, 9876)); P("%llu", (unsigned long long)shifts(0x8000000000000001ULL, 4));
  P("%lld", (long long)ashr(-1024, 3)); P("%lld", (long long)ashr(INT64_MIN, 63));
  return 0;
}
