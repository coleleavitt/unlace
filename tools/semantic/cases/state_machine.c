#include "case.h"
enum state { IDLE, NUMBER, WORD, DONE };
T int tokenize(const char *s, int *numbers, int *words) {
  enum state st = IDLE; *numbers = *words = 0; int transitions = 0;
  for (;; s++) { char c = *s; enum state next;
    if (c == 0) next = DONE; else if (c >= '0' && c <= '9') next = NUMBER; else if ((c | 32) >= 'a' && (c | 32) <= 'z') next = WORD; else next = IDLE;
    if (next != st) { transitions++; if (next == NUMBER) (*numbers)++; else if (next == WORD) (*words)++; }
    st = next; if (st == DONE) break; }
  return transitions;
}
int main(void) { int n, w; int t = tokenize("abc 123 x9 42z", &n, &w); P("%d %d %d", t, n, w); t = tokenize("", &n, &w); P("%d %d %d", t, n, w); return 0; }
