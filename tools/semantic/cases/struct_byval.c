#include "case.h"
struct small { int a; int b; };
struct mid { long x; long y; };
struct big { long v[5]; };
struct mixed { double d; int i; };
T struct small small_add(struct small p, struct small q) { struct small r = { p.a + q.a, p.b * q.b }; return r; }
T struct mid mid_cross(struct mid m) { struct mid r = { m.y, -m.x }; return r; }
T long big_sum(struct big b) { long s = 0; for (int i = 0; i < 5; i++) s += b.v[i] * (i + 1); return s; }
T struct big big_make(long seed) { struct big b; for (int i = 0; i < 5; i++) b.v[i] = seed * i - 3; return b; }
T double mixed_eval(struct mixed m) { return m.d * m.i + 0.5; }
int main(void) {
  struct small s = small_add((struct small){3, 4}, (struct small){-10, 5}); P("%d %d", s.a, s.b);
  struct mid m = mid_cross((struct mid){123456789012L, -77}); P("%ld %ld", m.x, m.y);
  struct big b = big_make(7); P("%ld %ld", b.v[4], big_sum(b));
  P("%.3f", mixed_eval((struct mixed){2.25, -3}));
  return 0;
}
