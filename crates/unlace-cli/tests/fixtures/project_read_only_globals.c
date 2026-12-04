/* Globals a stripped clang -O1 PIE function names that the decompile-project
 * header must declare once, at one type:
 *   running_max - a float literal clang loads from .rodata into a loop's
 *                 running value (the constant-pool slot is only read);
 *   report      - libc's stderr, read through its GOT slot;
 *   fold        - a 64-bit global read through a 32-bit truncation and
 *                 stored whole;
 *   push        - a list head read only through a cast to an integer
 *                 (`*p = (unsigned long)dat_4018;`) and stored as a pointer.
 * Built by crates/unlace-cli/tests/project_read_only_globals.rs:
 *   clang -O1 -fPIE -pie project_read_only_globals.c -o <bin> && strip <bin>
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

struct node { struct node *link; int id; long value; };

uint64_t acc = 0x1234567890abcdefULL;
uint32_t lo = 0xff00ff00u;
struct node *list;

__attribute__((noinline, noipa)) float running_max(const float *values, int count)
{
    float best = -2500.0f;
    for (int i = 0; i < count; i++)
        if (best < values[i])
            best = values[i];
    return best;
}

__attribute__((noinline, noipa)) void report(const char *message)
{
    fputs(message, stderr);
}

__attribute__((noinline, noipa)) void fold(void)
{
    acc = (uint32_t)acc & lo;
}

__attribute__((noinline, noipa)) void push(int id, long value)
{
    struct node *n = (struct node *)malloc(sizeof(struct node));
    n->link = list;
    n->id = id;
    n->value = value;
    list = n;
}

int main(void)
{
    float values[3] = {1.0f, 7.5f, -3.0f};
    push(1, 2);
    push(3, (long)list->id);
    fold();
    report(running_max(values, 3) > 7.0f ? "ok\n" : "bad\n");
    return (int)(acc >> 40);
}
