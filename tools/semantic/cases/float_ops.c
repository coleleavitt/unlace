#include "case.h"
T float lerp(float a, float b, float t) { return a + (b - a) * t; }
T double hypot2(double x, double y) { return x * x + y * y; }
T int fsign(double v) { return (v > 0) - (v < 0); }
T double mixfloat(float a, double b, int c) { return a * b + c; }
T float fmax2(float a, float b) { return a > b ? a : b; }
T double rounding(double v) { return (double)(long)(v * 100.0 + (v < 0 ? -0.5 : 0.5)) / 100.0; }
int main(void) {
  P("%.4f", lerp(1, 5, 0.25f)); P("%.4f", hypot2(3, -4)); P("%d %d %d", fsign(-2.5), fsign(0.0), fsign(1e-9));
  P("%.4f", mixfloat(1.5f, -2.25, 7)); P("%.2f", fmax2(-1, -0.5f)); P("%.2f %.2f", rounding(3.14159), rounding(-2.675));
  return 0;
}
