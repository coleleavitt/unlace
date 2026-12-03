// The prelude every RetDec unit is compiled with: the C library headers (RetDec's
// output includes some of them itself; its #include lines are dropped for these).
#ifndef REFEXEC_RETDEC_H
#define REFEXEC_RETDEC_H
#define _GNU_SOURCE
#include <assert.h>
#include <complex.h>
#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <locale.h>
#include <math.h>
#include <pthread.h>
#include <regex.h>
#include <setjmp.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>
#include <wchar.h>
#include <wctype.h>
#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/types.h>
#include <stdbool.h>

// complex.h's lower-case and one-letter macros would capture names in decompiled code.
#undef I
#undef complex

// RetDec's names for floating-point types (it defines its int128_t itself, as int64_t).
typedef float float32_t;
typedef double float64_t;
typedef long double float80_t;

// RetDec's reads of the FS segment (the stack protector's canary at FS:0x28).
static inline uint64_t __readfsqword(uint64_t off) { uint64_t v; __asm__ volatile("movq %%fs:(%1), %0" : "=r"(v) : "r"(off)); return v; }
static inline uint32_t __readfsdword(uint64_t off) { uint32_t v; __asm__ volatile("movl %%fs:(%1), %0" : "=r"(v) : "r"(off)); return v; }

void __stack_chk_fail(void) __attribute__((noreturn));
// glibc's C23 and C99 entry points, which its headers reach only through asm labels.
long __isoc23_strtol(const char *, char **, int);
unsigned long __isoc23_strtoul(const char *, char **, int);
long long __isoc23_strtoll(const char *, char **, int);
unsigned long long __isoc23_strtoull(const char *, char **, int);
int __isoc23_sscanf(const char *, const char *, ...);

#endif
