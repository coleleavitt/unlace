// Throw and multi-clause catch fixture for the itaniumeh / itaniumthrowfold work.
// The constructors are out of line (noinline) so -O2 keeps the constructor calls
// that itaniumthrowfold folds into the throw.
#include <stdexcept>

struct MyErr {
    int code;
    __attribute__((noinline)) explicit MyErr(int c);
};
struct Other {
    int value;
    __attribute__((noinline)) explicit Other(int v);
};

MyErr::MyErr(int c) : code(c) {}
Other::Other(int v) : value(v) {}

extern "C" __attribute__((noinline)) void sink(int v) { asm volatile("" :: "r"(v)); }

extern "C" __attribute__((noinline)) int thrower(int x) {
    if (x == 0) throw MyErr(7);
    if (x == 1) throw Other(3);
    if (x == 2) throw std::runtime_error("two");
    return x * 2;
}

extern "C" __attribute__((noinline)) int catcher(int x) {
    try {
        return thrower(x);
    } catch (MyErr &e) {
        sink(e.code);
        return -1;
    } catch (Other &o) {
        sink(o.value);
        return -2;
    } catch (...) {
        return -3;
    }
}

extern "C" __attribute__((noinline)) void rethrower(int x) {
    try {
        thrower(x);
    } catch (MyErr &) {
        sink(-9);
        throw;
    }
}

int main(int argc, char **) {
    return catcher(argc) + catcher(argc + 1) + catcher(argc + 2) + catcher(argc + 3);
}
