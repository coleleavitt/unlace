#include "case.h"
struct node { int v; struct node *next; };
T struct node *push(struct node *head, struct node *n, int v) { n->v = v; n->next = head; return n; }
T int length(const struct node *n) { int c = 0; for (; n; n = n->next) c++; return c; }
T struct node *reverse_list(struct node *n) { struct node *prev = 0; while (n) { struct node *next = n->next; n->next = prev; prev = n; n = next; } return prev; }
T int sum_list(const struct node *n) { return n ? n->v + sum_list(n->next) : 0; }
int main(void) {
  struct node pool[5]; struct node *h = 0; for (int i = 0; i < 5; i++) h = push(h, &pool[i], i * i - 3);
  P("%d %d %d", length(h), sum_list(h), h->v); h = reverse_list(h); P("%d %d", h->v, h->next->v);
  return 0;
}
