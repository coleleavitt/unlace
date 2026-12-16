#include "case.h"
static int counter;
static const short table[8] = { 3, -1, 4, -1, 5, -9, 2, 6 };
T int next_id(void) { static int id = 100; return id++; }
T int tick(int by) { counter += by; return counter; }
T int table_sum(int from, int to) { int s = 0; for (int i = from; i < to && i < 8; i++) s += table[i]; return s; }
int main(void) { int i0 = next_id(); int i1 = next_id(); int i2 = next_id(); P("%d %d %d", i0, i1, i2); int t0 = tick(5); int t1 = tick(-2); P("%d %d", t0, t1); P("%d %d", table_sum(0, 8), table_sum(3, 6)); return 0; }
