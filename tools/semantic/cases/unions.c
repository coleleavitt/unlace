#include "case.h"
union word { uint32_t u; float f; uint8_t b[4]; int16_t h[2]; };
T uint32_t float_bits(float f) { union word w; w.f = f; return w.u; }
T int high_half(uint32_t v) { union word w; w.u = v; return w.h[1]; }
T uint32_t byte_swap(uint32_t v) { union word w, r; w.u = v; for (int i = 0; i < 4; i++) r.b[i] = w.b[3 - i]; return r.u; }
int main(void) {
  P("%#x", (unsigned)(float_bits(1.5f))); P("%#x", (unsigned)(float_bits(-0.0f)));
  P("%d", high_half(0xfffe1234u)); P("%#x", (unsigned)(byte_swap(0x11223344u)));
  return 0;
}
