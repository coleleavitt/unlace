#include "case.h"
T void mat_mul(const int a[3][3], const int b[3][3], int c[3][3]) { for (int i = 0; i < 3; i++) for (int j = 0; j < 3; j++) { int s = 0; for (int k = 0; k < 3; k++) s += a[i][k] * b[k][j]; c[i][j] = s; } }
T int trace(const int m[3][3]) { return m[0][0] + m[1][1] + m[2][2]; }
T void transpose(int m[3][3]) { for (int i = 0; i < 3; i++) for (int j = i + 1; j < 3; j++) { int t = m[i][j]; m[i][j] = m[j][i]; m[j][i] = t; } }
int main(void) {
  int a[3][3] = {{1, 2, 3}, {4, 5, 6}, {7, 8, 9}}, b[3][3] = {{9, 8, 7}, {6, 5, 4}, {3, 2, 1}}, c[3][3];
  mat_mul(a, b, c); P("%d %d %d", c[0][0], c[1][2], c[2][1]); P("%d", trace(c)); transpose(a); P("%d %d", a[0][2], a[2][0]);
  return 0;
}
