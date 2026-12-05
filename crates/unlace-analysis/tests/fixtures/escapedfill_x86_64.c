/* Frame storage a callee reaches through one address (unlace escapedfill), and the
 * stack-protector canary that a narrow return leaves in the return register.
 * gcc -O2 -fstack-protector-strong -o escapedfill_gcc_O2_x86_64 escapedfill_x86_64.c
 * clang -O0 -fstack-protector-all -o escapedfill_clang_O0_x86_64 escapedfill_x86_64.c
 * strip -s each binary, so the functions are the unnamed sub_ ones a stripped program has.
 * gcc 15.2.0 (Ubuntu), clang 18.1.3, glibc 2.43. read by unlace-cli/tests/decompile_all_cli/escapedfill.rs
 */
extern int puts(const char *);

/* The callee reads past the first byte of what it is handed. */
__attribute__((noipa)) void sink(const char *p) { puts(p); }
extern void *strcpy(char *, const char *);
extern void exit(int);


void fill_ten(void)
{
    char b[100];
    __builtin_memcpy(b, "abcdefghi", 10);
    sink(b);
}

struct inner { char a, b, c, d; };
struct outer { char head[8]; struct inner t; };

void fill_inner(void)
{
    struct outer v;
    v.t.a = 1;
    v.t.b = 2;
    v.t.c = 3;
    v.t.d = 4;
    sink((const char *)&v);
}

char pick(int a)
{
    char buf[16];
    char *out = buf;
    strcpy(&buf[0], "0123456789");
    out += a;
    out -= 1;
    return out[0];
}

void die_after(int a)
{
    char buf[8];
    buf[0] = a;
    sink(buf);
    exit(0);
}

/* A narrow return in the register the canary reload used, as clang 22 -O0 leaves it: the
 * check compares the canary in rax, and the return value is written over its low byte. */
__asm__(
    ".text\n"
    ".globl leak_ret\n"
    ".type leak_ret,@function\n"
    "leak_ret:\n"
    "  push %rbp\n"
    "  mov %rsp,%rbp\n"
    "  sub $0x10,%rsp\n"
    "  mov %fs:0x28,%rax\n"
    "  mov %rax,-0x8(%rbp)\n"
    "  mov %dil,-0x9(%rbp)\n"
    "  mov %fs:0x28,%rax\n"
    "  mov -0x8(%rbp),%rcx\n"
    "  cmp %rcx,%rax\n"
    "  jne 1f\n"
    "  mov -0x9(%rbp),%al\n"
    "  add $0x10,%rsp\n"
    "  pop %rbp\n"
    "  ret\n"
    "1:\n"
    "  call __stack_chk_fail@PLT\n"
    ".size leak_ret,.-leak_ret\n");
extern char leak_ret(int);

int main(int argc, char **argv)
{
    fill_ten();
    fill_inner();
    if (pick(argc) == leak_ret(argc))
        die_after(argc);
    return 0;
}
