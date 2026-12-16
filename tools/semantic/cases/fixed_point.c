#include "case.h"
typedef int32_t q16;
T q16 q_mul(q16 a, q16 b) { return (q16)(((int64_t)a * b) >> 16); }
T q16 q_div(q16 a, q16 b) { return (q16)(((int64_t)a << 16) / b); }
T q16 q_from_int(int v) { return (q16)((uint32_t)v << 16); }
T int q_round(q16 v) { return (v + (1 << 15)) >> 16; }
int main(void) {
  q16 a = q_from_int(3) + (1 << 15), b = q_from_int(-2) - (1 << 14); P("%d %d", q_mul(a, b), q_div(a, b));
  P("%d %d %d", q_round(a), q_round(b), q_round(q_mul(a, a)));
  return 0;
}
