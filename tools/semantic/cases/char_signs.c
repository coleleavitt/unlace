#include "case.h"
T int widen_schar(signed char c) { return c * 2; }
T unsigned widen_uchar(unsigned char c) { return c * 2u; }
T int sum_bytes(const signed char *p, int n) { int s = 0; for (int i = 0; i < n; i++) s += p[i]; return s; }
T int compare_mixed(signed char a, unsigned char b) { return a < b ? -1 : a > b ? 1 : 0; }
T short narrow(int v) { return (short)v; }
int main(void) {
  P("%d %u", widen_schar(-100), (unsigned)(widen_uchar(200))); signed char v[4] = {-128, 127, -1, 5}; P("%d", sum_bytes(v, 4));
  P("%d %d", compare_mixed(-1, 255), compare_mixed(5, 5)); P("%d %d", narrow(70000), narrow(-40000));
  return 0;
}
