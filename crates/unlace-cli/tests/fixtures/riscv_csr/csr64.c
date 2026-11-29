/* RISC-V CSR access probe: one function per csr form, no libc.
 * Build: zig cc -target riscv64-linux-musl -march=rv64gc -O2 -g -static -nostdlib -o csr64 csr64.c
 * (-nostdlib with a _start that exits: see the _start below.) */
#define FCSR "0x003"
__attribute__((noinline)) unsigned long csr_read(void) { unsigned long v; __asm__ volatile("csrr %0, fcsr" : "=r"(v)); return v; }
__attribute__((noinline)) void csr_write(unsigned long v) { __asm__ volatile("csrw fcsr, %0" :: "r"(v)); }
__attribute__((noinline)) unsigned long csr_swap(unsigned long v) { unsigned long o; __asm__ volatile("csrrw %0, fcsr, %1" : "=r"(o) : "r"(v)); return o; }
__attribute__((noinline)) unsigned long csr_read_set(unsigned long v) { unsigned long o; __asm__ volatile("csrrs %0, fcsr, %1" : "=r"(o) : "r"(v)); return o; }
__attribute__((noinline)) void csr_set(unsigned long v) { __asm__ volatile("csrs fcsr, %0" :: "r"(v)); }
__attribute__((noinline)) unsigned long csr_read_clear(unsigned long v) { unsigned long o; __asm__ volatile("csrrc %0, fcsr, %1" : "=r"(o) : "r"(v)); return o; }
__attribute__((noinline)) void csr_clear(unsigned long v) { __asm__ volatile("csrc fcsr, %0" :: "r"(v)); }
void _start(void) {
  unsigned long a = csr_read();
  csr_write(a);
  a = csr_swap(a);
  a = csr_read_set(a);
  csr_set(a);
  a = csr_read_clear(a);
  csr_clear(a);
  __asm__ volatile("li a7, 93\n li a0, 0\n ecall" ::: "a7", "a0");
  for (;;) {}
}
