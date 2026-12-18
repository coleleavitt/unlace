/* Fixture for `listidioms` and `[[pattern]]` rule files: inline list
   operations, a checked removal and two user patterns.
   gcc -O2 -fno-pic -nostdlib -static -Wl,-e,init_head
     -Wl,--unresolved-symbols=ignore-all listidioms.c -o listidioms_x86_64
   gcc -m32 -O2 -fno-pic -nostdlib -static -Wl,-e,init_head
     -Wl,--unresolved-symbols=ignore-all listidioms.c -o listidioms_i386   (gcc 16.2) */
struct list { struct list *next, *prev; };
struct item { long key; struct list link; int val; };
void note(struct list *e);

void init_head(struct list *h) { h->next = h; h->prev = h; }
void del_entry(struct list *e) {
    struct list *n = e->next, *p = e->prev;
    n->prev = p; p->next = n;
}
void add_tail(struct list *e, struct list *h) {
    struct list *p = h->prev;
    h->prev = e; e->next = h; e->prev = p; p->next = e;
}
void add_head(struct list *e, struct list *h) {
    struct list *n = h->next;
    n->prev = e; e->next = n; e->prev = h; h->next = e;
}
void move_item(struct item *it, struct list *to) {
    struct list *n = it->link.next, *p = it->link.prev;
    n->prev = p; p->next = n;
    struct list *t = to->prev;
    to->prev = &it->link; it->link.next = to; it->link.prev = t; t->next = &it->link;
    it->val++;
}
void del_checked(struct list *e) {
    struct list *n = e->next, *p = e->prev;
    if (n->prev != e || p->next != e) __builtin_trap();
    n->prev = p; p->next = n;
}
void add_logged(struct list *e, struct list *h) {
    struct list *p = h->prev;
    h->prev = e; note(e); e->next = h; e->prev = p; p->next = e;
}
__attribute__((optimize("no-tree-slp-vectorize")))
void swap_pair(long *p) { long a = p[0], b = p[1]; p[0] = b; p[1] = a; }
int mix(int a, int b) {
    int l = a | b, r = a & b;
    __asm__("" : "+r"(l), "+r"(r));
    return l + r;
}
