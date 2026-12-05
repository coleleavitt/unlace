/* A narrow value a function zero-extends into rax and a caller passes on whole to a call: the callee
   reads all eight bytes (through the variadic part of printf("%lu"), and through the declared long
   parameter of sink), so zx8, zx16 and zxc have to hand back the zero-extended register, not a
   (sign-extended) char or short.
   clang -O0 -fno-pie -no-pie -fno-stack-protector -fcf-protection=none. */
#include <stdio.h>

__attribute__((noinline)) unsigned long zx8(unsigned char c) { return c; }
__attribute__((noinline)) unsigned long zx16(unsigned short c) { return c; }
__attribute__((noinline)) unsigned long zxc(unsigned char c) { return c; }
__attribute__((noinline)) long sink(long v) { return v - 1; }

long control(void) { return sink(zxc(253)); }

int main(void) {
  printf("%lu %lu %ld\n", zx8(253), zx16(65533), control());
  return 0;
}
