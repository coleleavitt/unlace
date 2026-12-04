/* `globalref` fixture: addresses of file-scope data that a stripped PIE uses
 * in ways that reach no single pointer type on their own.
 *
 * - colons: clang -O3 hands `result` to `__strcpy_chk` as `char *` and walks it
 *   as `unsigned char *` (two pointed-to types at one address);
 * - keep: stores `&flag` into a global pointer no function here reads as one;
 * - lookup: stores `table`'s address through a `long *` out-parameter;
 * - has_nul: passes `result + i` to memchr's `void *` as an integer sum;
 * - wrap: passes `&counter` to `mix`, whose own parameter is an integer;
 * - total: walks `names`; clang -O3 indexes it with a byte counter
 *   (`*(char **)(i + (long)0x4010)`), gcc -O1 walks a pointer and stops one
 *   past its last entry (`q != (unsigned long *)0x4088`).
 *
 * Built by global_address_words.rs when it runs, -Wl,-x dropping the local
 * symbols so the static data has no names:
 *   clang -O3 -fpie -pie -Wl,-x -o <image> global_address_words.c
 *   gcc -O1 -fpie -pie -Wl,-x -o <image> global_address_words.c
 */
#include <stdio.h>
#include <string.h>

static char result[100];
static char flag = 1;
static char *cursor;
static const long table[2] = {7, 9};
static const char *names[13] = {"m", "cm", "d", "cd", "c", "xc", "l",
                                "xl", "x", "ix", "v", "iv", "i"};

__attribute__((noinline)) char *colons(const char *text)
{
    strcpy(result, text);
    for (int i = 0; result[i] != '\0'; i++)
        if (result[i] == ' ' || result[i] == ',' || result[i] == '.')
            result[i] = ':';
    return result;
}

__attribute__((noinline)) void keep(void)
{
    flag = 0;
    cursor = &flag;
}

__attribute__((noinline)) int lookup(long *out)
{
    *out = (long)table;
    return 1;
}

__attribute__((noinline)) int has_nul(long i)
{
    return memchr(result + i, 0, 4) != 0;
}

static int counter;

__attribute__((noinline)) long mix(long a, long p)
{
    return a ^ p;
}

__attribute__((noinline)) long wrap(long a)
{
    return mix(a, (long)&counter);
}

/* Writes `names`, so the compiler cannot fold `total` to a constant. */
__attribute__((noinline)) void rename_entry(int i, const char *s)
{
    names[i] = s;
}

__attribute__((noinline)) long total(void)
{
    long s = 0;
#pragma clang loop unroll(disable)
    for (const char **q = names; q != names + 13; q++)
        s += (long)strlen(*q);
    return s;
}

int main(void)
{
    long t = 0;
    rename_entry(12, "I");
    keep();
    lookup(&t);
    printf("%s %d %ld %ld %d %d\n", colons("a b,c"), cursor == &flag, *(const long *)t, total(),
           has_nul(t & 7), wrap(t) != 0);
    return 0;
}
