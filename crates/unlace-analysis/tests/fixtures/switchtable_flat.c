/* Switch-table fixture for gh-jump: eight-plus dense cases, each a distinct body.
   (the default arm calls h) */
volatile int g;
int h(int);
__attribute__((noinline)) int dispatch(unsigned op, int x) {
  switch (op) {
  case 0: g = x * 3 + 0; return x ^ 7;
  case 1: g = x * 5 + 1; return x ^ 8;
  case 2: g = x * 7 + 4; return x ^ 9;
  case 3: g = x * 9 + 9; return x ^ 10;
  case 4: g = x * 11 + 16; return x ^ 11;
  case 5: g = x * 13 + 25; return x ^ 12;
  case 6: g = x * 15 + 36; return x ^ 13;
  case 7: g = x * 17 + 49; return x ^ 14;
  case 8: g = x * 19 + 64; return x ^ 15;
  case 9: g = x * 21 + 81; return x ^ 16;
  case 10: g = x * 23 + 100; return x ^ 17;
  case 11: g = x * 25 + 121; return x ^ 18;
  default: return h(x);
  }
}
int h(int x) { return x + 0x55; }
