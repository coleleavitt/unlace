#include "case.h"
T int in_range(int v, int lo, int hi) { return v >= lo && v <= hi; }
T int xor_logic(int a, int b) { return (a && !b) || (!a && b); }
T int ternary_chain(int v) { return v < 0 ? -1 : v == 0 ? 0 : v < 10 ? 1 : v < 100 ? 2 : 3; }
static int calls;
T int side(int v) { calls++; return v; }
T int short_circuit(int a, int b) { return side(a) && side(b); }
int main(void) {
  P("%d %d %d", in_range(5, 1, 10), in_range(0, 1, 10), in_range(10, 1, 10)); P("%d %d %d %d", xor_logic(0, 0), xor_logic(1, 0), xor_logic(0, 3), xor_logic(2, 2));
  P("%d %d %d %d %d", ternary_chain(-4), ternary_chain(0), ternary_chain(7), ternary_chain(42), ternary_chain(1000));
  calls = 0; int r0 = short_circuit(0, 1); P("%d %d", r0, calls); calls = 0; int r1 = short_circuit(2, 3); P("%d %d", r1, calls);
  return 0;
}
