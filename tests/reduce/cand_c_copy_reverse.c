#include <stdio.h>
int copy_rev(const char *rev, int n, char *out) {
    for (int i = 0; i < n; i++)
        out[i] = rev[n - 1 - i];
    out[n] = '\0';
    return n;
}
int main(void) {
    char out[8];
    int n = copy_rev("321", 3, out);
    printf("%s %d\n", out, n);
    return n;
}
