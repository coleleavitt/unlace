#include "case.h"
T int16_t sat_add16(int16_t a, int16_t b) { int s = a + b; return s > 32767 ? 32767 : s < -32768 ? -32768 : s; }
T uint8_t sat_sub8(uint8_t a, uint8_t b) { return a > b ? a - b : 0; }
T int clamp(int v, int lo, int hi) { return v < lo ? lo : v > hi ? hi : v; }
T uint8_t to_byte(int v) { return (uint8_t)clamp(v, 0, 255); }
int main(void) {
  P("%d %d %d", sat_add16(30000, 5000), sat_add16(-30000, -5000), sat_add16(100, -50));
  P("%u %u", (unsigned)(sat_sub8(10, 20)), (unsigned)(sat_sub8(200, 55))); P("%u %u %u", (unsigned)(to_byte(-4)), (unsigned)(to_byte(300)), (unsigned)(to_byte(128)));
  return 0;
}
