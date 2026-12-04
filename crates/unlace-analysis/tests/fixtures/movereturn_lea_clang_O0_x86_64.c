/* movereturn: a fixed object's address left in rax at the return.

   clang -O0 -fPIC ends `store_after_call` with `lea w4(%rip),%rax;
   mov %rcx,(%rax); ret`: the address is a base the function stored through,
   and the function is void (gcc.c-torture/execute/simd-5.c's func1). `fill`
   ends `return str2;` with a fresh `lea str2(%rip),%rax`. At -O2 `fill` ends
   `lea str2(%rip),%rax; movb $0,(%rcx,%rax); ret`: the address in rax is an
   array the function indexes, not a scalar it stores through.

   clang -O0 -fPIC -fsemantic-interposition -o movereturn_lea_clang_O0_x86_64 movereturn_lea_clang_O0_x86_64.c
   clang -O2 -fPIC -fsemantic-interposition -o movereturn_lea_clang_O2_x86_64 movereturn_lea_clang_O0_x86_64.c */
typedef short Q __attribute__((vector_size(8)));

Q q1 = {1, 2, 3, 4}, q2 = {5, 6, 7, 8}, q3 = {9, 10, 11, 12}, q4 = {13, 14, 15, 16};
Q w1, w2, w3, w4;
volatile int dummy;
static char str2[100];

__attribute__((noinline)) void touch(void) { dummy = 1; }

__attribute__((noinline)) void store_after_call(void) {
  Q a = q1 * q2, b = q3 * q4;
  w1 = a;
  w2 = b;
  touch();
  w3 = a;
  w4 = b;
}

__attribute__((noinline)) char *fill(int j) {
  str2[j] = 0;
  return str2;
}

int main(int argc, char **argv) {
  (void)argv;
  store_after_call();
  return (fill(argc) == str2 && w4[3] == 12 * 16) ? 0 : 1;
}
