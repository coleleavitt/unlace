/* String-hash switch fixture: lookup() switches on the djb2 hash of its argument; the
   case constants are the folded hashes of the literals the binary also holds in .rodata. */
const char *const names[] = {"alpha", "bravo", "charlie", "delta", "echo", "foxtrot"};

__attribute__((noinline)) unsigned djb2(const char *s) {
  unsigned h = 5381;
  while (*s) h = h * 33 + (unsigned char)*s++;
  return h;
}

__attribute__((noinline)) int lookup(const char *s) {
  switch (djb2(s)) {
  case 0xf176c2bu: return 10;
  case 0xf2c90ffu: return 17;
  case 0xc23942ddu: return 24;
  case 0xf49cf8fu: return 31;
  case 0x7c9624c4u: return 38;
  case 0xbb1d7c3bu: return 45;
  default: return -1;
  }
}

const char *name_of(int i) { return names[i]; }
