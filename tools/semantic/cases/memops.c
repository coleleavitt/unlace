#include "case.h"
T void fill(unsigned char *p, int n, unsigned char v) { for (int i = 0; i < n; i++) p[i] = v; }
T void copy_words(uint32_t *dst, const uint32_t *src, int n) { while (n-- > 0) *dst++ = *src++; }
T int mem_eq(const void *a, const void *b, size_t n) { const unsigned char *x = a, *y = b; for (size_t i = 0; i < n; i++) if (x[i] != y[i]) return 0; return 1; }
T void zero_struct(void *p, size_t n) { memset(p, 0, n); }
int main(void) {
  unsigned char buf[16]; fill(buf, 16, 0xab); P("%u %u", (unsigned)(buf[0]), (unsigned)(buf[15]));
  uint32_t s[4] = {1, 2, 0xdeadbeef, 4}, d[4] = {0}; copy_words(d, s, 4); P("%#x %u", (unsigned)(d[2]), (unsigned)(d[3]));
  P("%d %d", mem_eq(s, d, 16), mem_eq("abc", "abd", 3)); struct { int a; long b; } z = {5, 6}; zero_struct(&z, sizeof z); P("%d %ld", z.a, z.b);
  return 0;
}
