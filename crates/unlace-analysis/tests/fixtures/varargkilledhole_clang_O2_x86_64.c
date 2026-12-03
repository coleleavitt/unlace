/* T10's sprintf shape: clang -O2 folds the constant format into the static
   variadic copy, so the caller leaves rsi and rdx unset before the variadic
   value in rcx, which myspr's va_start stores.
   Build: clang -O2 -o varargkilledhole_clang_O2_x86_64 varargkilledhole_clang_O2_x86_64.c */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdarg.h>

static int myspr(char *s, unsigned long objsz, const char *fmt, ...);

__attribute__((noinline, noipa)) char *func0(const char *text) {
    if (*text == 0) return strdup("None");
    unsigned int crc = 0xFFFFFFFF;
    for (unsigned i = 0; text[i] != '\0'; i++) {
        crc ^= (unsigned char)text[i];
        for (int j = 0; j < 8; j++) crc = (crc & 1) ? (crc >> 1) ^ 0xEDB88320 : crc >> 1;
    }
    char *result = malloc(9);
    if (result != NULL) myspr(result, 9, "%08X", ~crc);
    return result;
}

__attribute__((noinline)) static int myspr(char *s, unsigned long objsz, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int r = __builtin___vsprintf_chk(s, 1, objsz, fmt, ap);
    va_end(ap);
    return r;
}

int main(void) { char *r = func0("abc"); puts(r); return 0; }
