#include "case.h"
struct flags { unsigned a : 3; unsigned b : 5; signed c : 4; unsigned d : 1; unsigned e : 12; };
T unsigned pack(unsigned a, unsigned b, int c, unsigned d, unsigned e) { struct flags f = { a, b, c, d, e }; unsigned out; memcpy(&out, &f, 4); return out; }
T int field_c(unsigned raw) { struct flags f; memcpy(&f, &raw, 4); return f.c; }
T unsigned bump_e(struct flags *f, unsigned by) { f->e += by; return f->e; }
int main(void) {
  P("%#x", pack(5, 17, -3, 1, 2049)); P("%#x", pack(9, 40, 7, 0, 5000));
  P("%d", field_c(pack(1, 1, -8, 0, 0))); P("%d", field_c(pack(0, 0, 7, 1, 1)));
  struct flags f = { 1, 2, 3, 1, 4090 }; P("%u", bump_e(&f, 10)); P("%u %u", f.a, f.d);
  return 0;
}
