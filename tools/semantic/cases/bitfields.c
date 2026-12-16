#include "case.h"
struct flags { unsigned a : 3; unsigned b : 5; signed c : 4; unsigned d : 1; unsigned e : 12; };
T unsigned pack(unsigned a, unsigned b, int c, unsigned d, unsigned e) { struct flags f = { a, b, c, d, e }; return f.a | f.b << 3 | ((unsigned)f.c & 15) << 8 | f.d << 12 | f.e << 13; }
T int field_c(unsigned raw) { struct flags f = { 0, 0, (int)((raw >> 8) & 15) - (int)((raw >> 8) & 8) * 2, 0, 0 }; return f.c; }
T unsigned bump_e(struct flags *f, unsigned by) { f->e += by; return f->e; }
int main(void) {
  P("%#x", (unsigned)(pack(5, 17, -3, 1, 2049))); P("%#x", (unsigned)(pack(9, 40, 7, 0, 5000)));
  P("%d", field_c(pack(1, 1, -8, 0, 0))); P("%d", field_c(pack(0, 0, 7, 1, 1)));
  struct flags f = { 1, 2, 3, 1, 4090 }; P("%u", (unsigned)(bump_e(&f, 10))); P("%u %u", (unsigned)f.a, (unsigned)f.d);
  return 0;
}
