#include "case.h"
typedef int (*binop)(int, int);
T int add(int a, int b) { return a + b; }
T int mul(int a, int b) { return a * b; }
T int sub(int a, int b) { return a - b; }
T int fold(binop f, const int *v, int n, int init) { for (int i = 0; i < n; i++) init = f(init, v[i]); return init; }
T int dispatch(int op, int a, int b) { static const binop table[3] = { add, mul, sub }; return (op >= 0 && op < 3) ? table[op](a, b) : -1; }
int main(void) {
  int v[5] = {1, 2, 3, 4, 5};
  P("%d", fold(add, v, 5, 0)); P("%d", fold(mul, v, 5, 1)); P("%d", fold(sub, v, 5, 100));
  P("%d %d %d %d", dispatch(0, 6, 7), dispatch(1, 6, 7), dispatch(2, 6, 7), dispatch(5, 6, 7));
  return 0;
}
