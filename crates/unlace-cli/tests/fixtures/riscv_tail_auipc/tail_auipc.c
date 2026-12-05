/* RISC-V tail call through auipc t1 + jr to a function that discovery does not find.
 * Build (-mno-relax keeps the linker from turning auipc+jr into a direct jal):
 *   zig cc -target riscv64-linux-musl -mno-relax -O2 -nostdlib -static -fno-pie -o tail_auipc.elf tail_auipc.c
 *   cp tail_auipc.elf tail_auipc_stripped.elf && llvm-strip -s tail_auipc_stripped.elf */
__attribute__((noinline)) long g(long x) { return (x - 1) * 3 + 1; }
__attribute__((noinline)) long f(long x) {
  if (x >= 11) return g(x - 1);
  return -1;
}
volatile long sink;
void _start(void) {
  sink = f(sink);
  __asm__ volatile("li a7, 93\n li a0, 0\n ecall" ::: "a7", "a0");
  for (;;) {}
}
