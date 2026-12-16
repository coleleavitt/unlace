#include "case.h"
T int first_neg(const int *v, int n) { int i = 0; if (n <= 0) return -1; do { if (v[i] < 0) break; i++; } while (i < n); return i < n ? i : -1; }
T int sum_skip(const int *v, int n) { int s = 0; for (int i = 0; i < n; i++) { if (v[i] % 3 == 0) continue; if (v[i] > 100) break; s += v[i]; } return s; }
T int find2d(int (*m)[4], int rows, int want) { for (int r = 0; r < rows; r++) for (int c = 0; c < 4; c++) if (m[r][c] == want) return r * 4 + c; return -1; }
T int countdown(unsigned n) { int steps = 0; while (n--) steps += n & 1; return steps; }
int main(void) {
  int v[6] = {4, 9, 2, -7, 5, 1}; P("%d", first_neg(v, 6)); int w[3] = {1, 2, 3}; P("%d", first_neg(w, 3));
  int x[7] = {1, 3, 4, 6, 7, 200, 8}; P("%d", sum_skip(x, 7));
  int m[3][4] = {{1, 2, 3, 4}, {5, 6, 7, 8}, {9, 10, 11, 12}}; P("%d %d", find2d(m, 3, 7), find2d(m, 3, 99));
  P("%d", countdown(10));
  return 0;
}
