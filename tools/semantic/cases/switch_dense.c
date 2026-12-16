#include "case.h"
T int day_len(int month) {
  switch (month) { case 2: return 28; case 4: case 6: case 9: case 11: return 30;
    case 1: case 3: case 5: case 7: case 8: case 10: case 12: return 31; default: return -1; }
}
T const char *grade(int score) {
  switch (score / 10) { case 10: case 9: return "A"; case 8: return "B"; case 7: return "C"; case 6: return "D"; default: return "F"; }
}
T int fallthrough(int n) { int r = 0; switch (n) { case 0: r += 1; case 1: r += 10; case 2: r += 100; break; case 3: r = -1; break; default: r = 42; } return r; }
int main(void) {
  for (int m = 0; m <= 13; m++) { printf("%d ", day_len(m)); } printf("\n");
  P("%s %s %s %s", grade(100), grade(85), grade(61), grade(12));
  P("%d %d %d %d %d", fallthrough(0), fallthrough(1), fallthrough(2), fallthrough(3), fallthrough(9));
  return 0;
}
