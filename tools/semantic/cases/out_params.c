#include "case.h"
T void divmod(int a, int b, int *q, int *r) { *q = a / b; *r = a % b; }
T int minmax(const int *v, int n, int *mn, int *mx) { if (n <= 0) return 0; *mn = *mx = v[0]; for (int i = 1; i < n; i++) { if (v[i] < *mn) *mn = v[i]; if (v[i] > *mx) *mx = v[i]; } return 1; }
T void swap_longs(long *a, long *b) { long t = *a; *a = *b; *b = t; }
int main(void) {
  int q, r; divmod(-17, 5, &q, &r); P("%d %d", q, r); int v[5] = {3, -8, 12, 0, 7}, mn, mx; int ok = minmax(v, 5, &mn, &mx); P("%d %d %d", ok, mn, mx);
  long a = 1L << 40, b = -3; swap_longs(&a, &b); P("%ld %ld", a, b);
  return 0;
}
