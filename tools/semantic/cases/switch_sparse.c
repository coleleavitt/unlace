#include "case.h"
T int code(int key) {
  switch (key) { case 1: return 10; case 100: return 20; case 1000: return 30; case 10000: return 40;
    case -5: return 50; case 65535: return 60; default: return 0; }
}
T int op(char c, int a, int b) { switch (c) { case '+': return a + b; case '-': return a - b; case '*': return a * b; case '/': return b ? a / b : 0; case '%': return b ? a % b : 0; } return -999; }
int main(void) {
  int keys[8] = {1, 100, 1000, 10000, -5, 65535, 7, 0}; for (int i = 0; i < 8; i++) { printf("%d ", code(keys[i])); } printf("\n");
  P("%d %d %d %d %d %d", op('+', 7, 3), op('-', 7, 3), op('*', 7, 3), op('/', 7, 3), op('%', 7, 3), op('?', 7, 3));
  return 0;
}
