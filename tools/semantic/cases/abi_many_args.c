#include "case.h"
T long many_ints(int a, int b, int c, int d, int e, int f, int g, int h) { return a - b + c * d - e + f * g - h; }
T long mixed_widths(char a, short b, int c, long d, unsigned char e, unsigned short f) { return a + b * 3 + c - d + e * f; }
T double many_doubles(double a, double b, double c, double d, double e, double f, double g, double h, double i, double j) { return a + b * c - d / e + f - g * h + i - j; }
T double ints_and_doubles(int a, double b, int c, double d, int e, double f) { return a * b + c * d - e * f; }
int main(void) {
  P("%ld", many_ints(1, 2, 3, 4, 5, 6, 7, 8)); P("%ld", many_ints(-9, 4, 100, -3, 0, 2, 2, 11));
  P("%ld", mixed_widths(-5, 300, 70000, -123456789L, 200, 60000));
  P("%.6f", many_doubles(1.5, 2, 3, 4, 8, 6, 7, 0.5, 9, 10));
  P("%.6f", ints_and_doubles(3, 0.25, -7, 1.5, 9, -2.0));
  return 0;
}
