/* emustr fixture: strings an obfuscator hides behind small decoders. */
typedef __SIZE_TYPE__ size_t;
void *memcpy(void *, const void *, size_t);
void *malloc(size_t);
int puts(const char *);

static unsigned char enc_url[] = {0x32,0x2e,0x2e,0x2a,0x60,0x75,0x75,0x39,0x68,0x74,0x3f,0x22,0x3b,0x37,0x2a,0x36,0x3f,0x74,0x34,0x3f,0x2e,0x75,0x3d,0x3b,0x2e,0x3f,0x74,0x2a,0x32,0x2a,0x5a};
static const unsigned char enc_key[] = {0x56,0x72,0x69,0x77,0x7a,0x64,0x75,0x68,0x5f,0x50,0x6c,0x66,0x75,0x72,0x76,0x72,0x69,0x77,0x5f,0x5a,0x6c,0x71,0x67,0x72,0x7a,0x76,0x5f,0x55,0x78,0x71,0x03};
static unsigned char enc_cmd[] = {0x72,0x75,0x7b,0x08,0x48,0x4c,0x5e,0x62,0x66,0x33,0x77,0x29,0x0d,0x03,0x12,0x17,0xe8,0x88};

__attribute__((noinline)) void xor_decode(unsigned char *buf, size_t n, unsigned char key)
{
    for (size_t i = 0; i < n; i++)
        buf[i] ^= key;
}

__attribute__((noinline)) void sub_decode(char *dst, const unsigned char *src, size_t n)
{
    for (size_t i = 0; i < n; i++)
        dst[i] = (char)(src[i] - 3);
}

__attribute__((noinline)) void unscramble(void)
{
    for (size_t i = 0; i < sizeof enc_cmd; i++)
        enc_cmd[i] ^= (unsigned char)(i * 7 + 0x11);
}

__attribute__((noinline)) const char *get_url(void)
{
    static char buf[sizeof enc_url];
    memcpy(buf, enc_url, sizeof enc_url);
    xor_decode((unsigned char *)buf, sizeof enc_url, 0x5a);
    return buf;
}

__attribute__((noinline)) char *get_key(void)
{
    char *p = malloc(sizeof enc_key);
    sub_decode(p, enc_key, sizeof enc_key);
    return p;
}

int main(void)
{
    puts(get_url());
    puts(get_key());
    unscramble();
    puts((char *)enc_cmd);
    return 0;
}
