#include "case.h"
T size_t my_strlen(const char *s) { const char *p = s; while (*p) p++; return p - s; }
T int my_strcmp(const char *a, const char *b) { while (*a && *a == *b) { a++; b++; } return (unsigned char)*a - (unsigned char)*b; }
T void reverse(char *s) { size_t n = my_strlen(s); for (size_t i = 0; i < n / 2; i++) { char t = s[i]; s[i] = s[n - 1 - i]; s[n - 1 - i] = t; } }
T int count_char(const char *s, char c) { int n = 0; for (; *s; s++) n += *s == c; return n; }
T void to_upper(char *s) { for (; *s; s++) if (*s >= 'a' && *s <= 'z') *s -= 32; }
int main(void) {
  char buf[32] = "Decompiler output";
  P("%zu", my_strlen(buf)); P("%d", my_strcmp("abc", "abd")); P("%d", my_strcmp("same", "same"));
  reverse(buf); P("%s", buf); P("%d", count_char("banana", 'a')); to_upper(buf); P("%s", buf);
  return 0;
}
