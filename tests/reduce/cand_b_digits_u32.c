#include <stdint.h>
#include <stdio.h>
int digits_of(uint32_t v, char *out) {
    char rev[12];
    int n = 0;
    do {
        rev[n++] = (char)('0' + v % 10);
        v /= 10;
    } while (v);
    for (int i = 0; i < n; i++)
        out[i] = rev[n - 1 - i];
    out[n] = '\0';
    return n;
}
int main(void) {
    char out[16];
    int n = digits_of(4000000u, out);
    printf("%s %d\n", out, n);
    return n;
}
