#include "case.h"
T int d2i(double d) { return (int)d; }
T unsigned d2u(double d) { return (unsigned)d; }
T long f2l(float f) { return (long)f; }
T double u2d(unsigned u) { return u; }
T float l2f(long l) { return (float)l; }
T double i2d_div(int a, int b) { return (double)a / b; }
int main(void) {
  P("%d %d", d2i(-7.9), d2i(123456.7)); P("%u", (unsigned)(d2u(4000000000.0))); P("%ld", f2l(-16777216.0f));
  P("%.1f", u2d(4294967295u)); P("%.1f", l2f(1L << 40)); P("%.5f", i2d_div(-22, 7));
  return 0;
}
