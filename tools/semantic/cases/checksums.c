#include "case.h"
T uint32_t crc32_bytes(const uint8_t *p, size_t n) { uint32_t c = 0xffffffffu; while (n--) { c ^= *p++; for (int k = 0; k < 8; k++) c = (c >> 1) ^ (0xedb88320u & -(c & 1)); } return ~c; }
T uint16_t fletcher16(const uint8_t *p, size_t n) { uint16_t a = 0, b = 0; while (n--) { a = (a + *p++) % 255; b = (b + a) % 255; } return (uint16_t)(b << 8 | a); }
T uint32_t adler32(const uint8_t *p, size_t n) { uint32_t a = 1, b = 0; while (n--) { a = (a + *p++) % 65521; b = (b + a) % 65521; } return b << 16 | a; }
int main(void) {
  const uint8_t *s = (const uint8_t *)"The quick brown fox"; P("%#x", (unsigned)(crc32_bytes(s, 19))); P("%#x", (unsigned)(fletcher16(s, 19))); P("%#x", (unsigned)(adler32(s, 19)));
  return 0;
}
