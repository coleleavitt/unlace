#include "case.h"
T long fib(int n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
T long ackermann(long m, long n) { if (m == 0) return n + 1; if (n == 0) return ackermann(m - 1, 1); return ackermann(m - 1, ackermann(m, n - 1)); }
T int gcd(int a, int b) { return b == 0 ? a : gcd(b, a % b); }
T int depth(const int *tree, int i, int n) { if (i >= n || tree[i] < 0) return 0; int l = depth(tree, 2 * i + 1, n), r = depth(tree, 2 * i + 2, n); return 1 + (l > r ? l : r); }
int main(void) {
  P("%ld", fib(20)); P("%ld", ackermann(2, 3)); P("%d", gcd(1071, 462)); P("%d", gcd(17, 5));
  int tree[7] = {1, 2, 3, -1, 5, 6, -1}; P("%d", depth(tree, 0, 7));
  return 0;
}
