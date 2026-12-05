extern void sink(int);
struct S { int a; int b; };
__attribute__((noinline)) int h(int x) {
  int a = x * 3;
  int *p = &a;
  sink(*p + 1);
  return *p;
}
__attribute__((noinline)) int k(int x) {
  struct S s;
  s.a = x; s.b = x + 7;
  struct S *p = &s;
  sink(p->a);
  sink(p->b);
  return p->a + p->b;
}
__attribute__((noinline)) int m(int x) {
  struct S s = {1, 2};
  struct S *p = &s;
  sink(x);
  return p->a + p->b + x;
}
int main(int argc, char **argv) { return h(argc) + k(argc) + m(argc); }
