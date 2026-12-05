// Fixture for the printer options partmacro and renumberlocals (gcc -O1, debug info stripped).
#include <stdint.h>
volatile uint8_t sink8;
volatile uint16_t sink16;
volatile uint32_t sink32;

// Reads of parts of a value: HIDWORD, BYTE3 and LOWORD under partmacro.
__attribute__((noinline)) void parts(uint32_t x, uint64_t y) {
    sink32 = (uint32_t)(y >> 32);
    sink8 = (uint8_t)(x >> 24);
    sink16 = (uint16_t)y;
}

__attribute__((noinline)) int convert(int x) { return x * 7; }

// The one local that is returned: `result` under renumberlocals.
__attribute__((noinline)) int settle(int a) {
    int s = convert(a);
    if (s > 3)
        s = convert(s);
    return s;
}

int main(int argc, char **argv) {
    parts(argc, argc * 3L);
    return settle(argc) + 1;
}
