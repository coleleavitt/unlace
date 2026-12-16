#include "case.h"
T long dot(const int *a, const int *b, int n) { long s = 0; for (int i = 0; i < n; i++) s += (long)a[i] * b[i]; return s; }
T void saxpy(float a, const float *x, float *y, int n) { for (int i = 0; i < n; i++) y[i] += a * x[i]; }
T int max_index(const int *v, int n) { int best = 0; for (int i = 1; i < n; i++) if (v[i] > v[best]) best = i; return best; }
T unsigned hash_bytes(const unsigned char *p, int n) { unsigned h = 2166136261u; while (n-- > 0) h = (h ^ *p++) * 16777619u; return h; }
T void prefix_sum(int *v, int n) { for (int i = 1; i < n; i++) v[i] += v[i - 1]; }
int main(void) {
  int a[9] = {1, -2, 3, -4, 5, -6, 7, -8, 9}, b[9] = {9, 8, 7, 6, 5, 4, 3, 2, 1}; P("%ld", dot(a, b, 9));
  float x[5] = {1, 2, 3, 4, 5}, y[5] = {0.5f, 0.5f, 0.5f, 0.5f, 0.5f}; saxpy(2, x, y, 5); P("%.2f %.2f", y[0], y[4]);
  P("%d", max_index(a, 9)); P("%#x", (unsigned)(hash_bytes((const unsigned char *)"unlace", 6))); prefix_sum(b, 9); P("%d %d", b[4], b[8]);
  return 0;
}
