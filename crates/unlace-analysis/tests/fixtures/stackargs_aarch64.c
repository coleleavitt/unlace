/*
 * inputparamgap fixture (AArch64 ELF relocatable): functions that read a stack
 * argument behind argument registers they ignore. AAPCS64 passes the first eight
 * integer arguments in x0..x7 and the rest from [sp] up (the return address is
 * in x30, so nothing sits below them), so a slot the body reads there before
 * writing it is a parameter.
 *
 * Build (reproducible; the committed object was produced by this exact line):
 *   clang --target=aarch64-linux-gnu -O2 -fno-asynchronous-unwind-tables \
 *       -c -o stackargs_aarch64.o stackargs_aarch64.c
 *
 * `use` reads a0 and its eleventh argument at [sp+0x10]; it printed
 * `long use(long a0)` with `long v1; // stack + 0x10` that nothing writes.
 * `fwd` reads only its eleventh argument, a table, and tail-jumps through
 * row 8 (the shape of a Swift protocol-extension forwarder, whose witness
 * table arrives past its arguments); it printed `void fwd(void)`.
 */

typedef void (*fn)(void);

long use(long a, long b, long c, long d, long e, long f, long g, long h, long i, long j, long k)
{
    return k * 3 + a;
}

void fwd(long a, long b, long c, long d, long e, long f, long g, long h, long i, long j, void **t)
{
    ((fn)t[8])();
}
