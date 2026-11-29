#include <stdint.h>
#include <stdio.h>
int zero_scan(uint32_t *tmp) {
    int n = 0;
    do {
        n++;
        tmp[0] = tmp[0] / 10;
    } while (tmp[0]);
    return n;
}
int main(void) {
    uint32_t v[2] = {12345u, 0u};
    int n = zero_scan(v);
    printf("%d %u %u\n", n, v[0], v[1]);
    return n;
}
