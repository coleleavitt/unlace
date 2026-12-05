// Lambdas in a -g build: GCC names the closure type nothing and its call operator "operator()".
__attribute__((noinline)) int run(int n) {
    auto f = [n](int x) { return x * n + 1; };
    return f(3);
}
__attribute__((noinline)) int two(int n) {
    auto a = [n](int x) { return x * n + 1; };
    auto b = [n](int x) { return x - n; };
    return a(3) + b(5);
}
int main(int argc, char **) {
    auto g = [argc](int x) { return x + argc; };
    return run(argc) + two(argc) + g(2);
}
