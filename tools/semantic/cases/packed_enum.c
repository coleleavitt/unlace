#include "case.h"
#pragma pack(push, 1)
struct hdr { uint8_t tag; uint32_t len; uint16_t flags; };
#pragma pack(pop)
enum color { RED = 1, GREEN = 2, BLUE = 4, WHITE = 7 };
T uint32_t hdr_len(const struct hdr *h) { return h->len + h->tag + h->flags; }
T int has_color(int mask, enum color c) { return (mask & c) == (int)c; }
T const char *color_name(enum color c) { switch (c) { case RED: return "red"; case GREEN: return "green"; case BLUE: return "blue"; case WHITE: return "white"; } return "?"; }
int main(void) {
  struct hdr h = { 9, 100000, 7 }; P("%u %zu", (unsigned)(hdr_len(&h)), sizeof h);
  P("%d %d", has_color(WHITE, GREEN), has_color(RED | BLUE, GREEN)); P("%s %s %s", color_name(RED), color_name(WHITE), color_name((enum color)3));
  return 0;
}
