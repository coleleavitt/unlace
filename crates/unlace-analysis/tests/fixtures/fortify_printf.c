/* clang -O2 -march=x86-64 -fno-pie -fcf-protection=none -fno-stack-protector -no-pie -o fortify_printf_clang_O2 fortify_printf.c
 *
 * glibc's clang fortify path replaces printf with the static wrapper
 * _ZL6printfPKcU17pass_object_size1z: printf(const char *fmt pass_object_size(1), ...),
 * whose hidden object-size parameter sits in rsi between the format and the
 * variadic arguments. The two calls pass score's result in rcx, past the
 * hidden slot: "fmt, size, line, result". */
#include <stdio.h>
struct rec { int id; short kind; unsigned char flags; long weight; struct rec *next; };
__attribute__((noinline)) long score(const struct rec *r) {
  long s = 0;
  for (; r; r = r->next) s += r->id * r->kind + (r->flags & 3) * r->weight;
  return s;
}
int main(int argc, char **argv) {
  struct rec r = { argc, (short)-argc, (unsigned char)argc, (long)argc << 33, 0 };
  printf("score:%d %ld\n", 12, score(&r));
  printf("none:%d %ld\n", 13, score(argc > 5 ? &r : 0));
  return 0;
}
