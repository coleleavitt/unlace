#include <stdint.h>
#include <stdio.h>
int big_to_decimal(const uint32_t *a, char *out) {
    uint32_t tmp[2];
    char rev[40];
    int n = 0;
    tmp[0] = a[0];
    tmp[1] = a[1];
    do {
        uint64_t rem = 0;
        for (int i = 1; i >= 0; i--) {
            uint64_t cur = rem << 32 | tmp[i];
            tmp[i] = (uint32_t)(cur / 10);
            rem = cur % 10;
        }
        rev[n++] = (char)('0' + rem);
    } while (tmp[0] | tmp[1]);
    for (int i = 0; i < n; i++)
        out[i] = rev[n - 1 - i];
    out[n] = '\0';
    return n;
}
int main(void) {
    uint32_t v[2] = {123456789u, 42u};
    char out[40];
    int n = big_to_decimal(v, out);
    printf("%s %d\n", out, n);
    return n;
}
