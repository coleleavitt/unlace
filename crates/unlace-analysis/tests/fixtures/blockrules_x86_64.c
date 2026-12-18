/*
 * Hex-Rays block-rule shapes (option flattenjns, setnz, u2freturn), unstripped:
 *   gcc -O0 -fno-inline -o blockrules_x86_64_O0 blockrules_x86_64.c
 *   gcc -O2 -fno-inline -o blockrules_x86_64_O2 blockrules_x86_64.c
 */
__attribute__((noinline)) int jns(int x, int y) { if (x < 0) x += 10; return x * y; }
__attribute__((noinline)) int sdiv8(int x) { return x / 8; }
__attribute__((noinline)) int nz(int x) { if (x) x = 1; return x; }
__attribute__((noinline)) double u2d(unsigned long x) { return (double)x; }
__attribute__((noinline)) float u2f(unsigned long x) { return (float)x; }
int main(int argc, char **argv) {
  (void)argv;
  return jns(argc - 3, 2) + sdiv8(argc) + nz(argc) + (int)u2d((unsigned long)argc) +
         (int)u2f((unsigned long)argc);
}
