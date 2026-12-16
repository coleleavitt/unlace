#include "case.h"
T unsigned udiv7(unsigned v) { return v / 7; }
T int sdiv7(int v) { return v / 7; }
T int smod10(int v) { return v % 10; }
T unsigned umod1000(unsigned v) { return v % 1000; }
T long sdiv_pow2(long v) { return v / 16; }
int main(void) {
  P("%u %u", (unsigned)(udiv7(4000000000u)), (unsigned)(udiv7(6))); P("%d %d", sdiv7(-50), sdiv7(50)); P("%d %d", smod10(-123), smod10(123));
  P("%u", (unsigned)(umod1000(4294967295u))); P("%ld %ld", sdiv_pow2(-33), sdiv_pow2(33));
  return 0;
}
