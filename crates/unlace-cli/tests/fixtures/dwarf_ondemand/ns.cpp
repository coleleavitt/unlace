namespace outer {
namespace inner {
struct Counter {
  int total_;
  int bump(int x);
  static int twice(int x);
};
int Counter::bump(int x) { total_ += x; return total_; }
int Counter::twice(int x) { return x * 2; }
}  // namespace inner
int free_function(int x) { return x + 1; }
}  // namespace outer
int main(int argc, char **) {
  outer::inner::Counter c{0};
  return c.bump(argc) + outer::inner::Counter::twice(argc) + outer::free_function(argc);
}
