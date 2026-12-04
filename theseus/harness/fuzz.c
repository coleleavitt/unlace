/*
 * The differential fuzzer's driver: a function's original build against a
 * decompiler's recompiled one (unlace's), called on many inputs, each call in its
 * own child process.
 * fuzz.ts writes the case's part (its parameters and the calls to each build) and
 * includes this file. One of three modes:
 *   FZ_REC   the recorder: stands in for the function under the dataset's own test
 *            harness and writes the arguments the tests pass (the seeds), then calls
 *            the original.
 *   FZ_SAN   generates inputs (the seeds, boundary values, mutations of the seeds,
 *            random values) and runs each through the original built with ASan and
 *            UBSan; writes the inputs it runs without a report or a timeout.
 *   FZ_DIFF  runs every kept input through the original, a second build of it
 *            (another compiler and -O level) and the decompiled function, and compares the
 *            return value, every buffer (with the guard bytes around it), the returned
 *            pointer's target and the printed output. An input on which the two builds
 *            of the original differ depends on something the source leaves undefined
 *            and is dropped.
 * The function is called through fz_call with canonical C types (pointers as void *),
 * so no header of the case's own code is included here. A pointer the comparison
 * meets (a returned one, one an array of pointers holds after the call) is compared by
 * where it points (an argument's buffer, a block the call allocated, elsewhere) and
 * what it points to, written as text.
 */
#define _GNU_SOURCE
#include <fcntl.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/time.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum { FZ_VOID, FZ_BOOL, FZ_CHAR, FZ_SCHAR, FZ_UCHAR, FZ_SHORT, FZ_USHORT, FZ_INT, FZ_UINT, FZ_LONG, FZ_ULONG, FZ_LLONG, FZ_ULLONG, FZ_FLOAT, FZ_DOUBLE, FZ_LDOUBLE };
static const int fz_size[] = { 1, 1, 1, 1, 1, 2, 2, 4, 4, 8, 8, 8, 8, 4, 8, 16 };
static const int fz_signed[] = { 0, 0, 1, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 1, 1 };
#define FZ_ISFLOAT(k) ((k) >= FZ_FLOAT)
#define FZ_ISCHAR(k) ((k) >= FZ_CHAR && (k) <= FZ_UCHAR)

union fz_val {
  _Bool b; char c; signed char sc; unsigned char uc; short s; unsigned short us; int i; unsigned u;
  long l; unsigned long ul; long long ll; unsigned long long ull; float f; double d; long double ld;
  void *p; unsigned char bytes[16];
};

struct fz_param {
  const char *name;
  int kind;     /* the scalar's kind, or a buffer's element kind (FZ_VOID: bytes) */
  int buffer;   /* a pointer to a buffer, which the function may read and write */
  int constant; /* the buffer's elements are const: a char buffer is an exact string */
  int elems;    /* a buffer's element count, when not FZ_ELEMS (a pointer to arrays, or the bytes of FZ_ELEMS structs) */
  int ptrs;     /* the buffer holds FZ_PTRS pointers, each to its own buffer of `kind`, then NULL */
};

/* The case's part, after this file: its parameters, its calls, and the source's literals
   (integers, floating-point numbers, short strings and characters) as boundary values. */
static const struct fz_param fz_params[FZ_NPARAMS + 1];
static void fz_call(int which, union fz_val *a, union fz_val *r);
static const long long fz_ints[FZ_NINTS + 1];
static const double fz_floats[FZ_NFLOATS + 1];
static const char *const fz_words[FZ_NWORDS + 1];

/* A buffer's bytes: non-const and void buffers hold FZ_STRCAP bytes, other buffers FZ_ELEMS elements. */
#define FZ_STRCAP 256
#define FZ_ELEMS 64
#define FZ_PTRS 64
/* Guard bytes on each side of a buffer in FZ_DIFF; FZ_SAN allocates the buffer exactly, for ASan. */
#define FZ_GUARD 64
#define FZ_SANEXIT 213

/* A buffer, or one of the buffers an array of pointers points to. */
struct fz_buf { unsigned len; unsigned char *buf; };
struct fz_arg { union fz_val v; unsigned len; unsigned char *buf; unsigned nsub; struct fz_buf *sub; };
struct fz_input { int origin; struct fz_arg a[FZ_NPARAMS + 1]; };
static const char *const fz_origins[] = { "an argument the dataset's tests pass", "boundary values", "a mutation of a test input", "random values" };

static unsigned long long fz_state = 0x9E3779B97F4A7C15ull;
static unsigned long long fz_next(void) {
  unsigned long long z = (fz_state += 0x9E3779B97F4A7C15ull);
  z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
  z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
  return z ^ (z >> 31);
}
static unsigned long long fz_below(unsigned long long n) { return n ? fz_next() % n : 0; }

static double fz_now(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec + t.tv_nsec / 1e9;
}

static int fz_has_buffers(void) {
  for (int k = 0; k < FZ_NPARAMS; k++) if (fz_params[k].buffer) return 1;
  return 0;
}

/* The length a buffer of a fresh input holds. */
static unsigned fz_cap(const struct fz_param *p) {
  if (p->kind == FZ_VOID && p->elems) return p->elems;
  return p->kind == FZ_VOID || FZ_ISCHAR(p->kind) ? FZ_STRCAP : (p->elems ? p->elems : FZ_ELEMS) * fz_size[p->kind];
}

static void fz_set_int(int kind, union fz_val *v, long long x) {
  memset(v, 0, sizeof *v);
  switch (kind) {
  case FZ_BOOL: v->b = x & 1; break;
  case FZ_CHAR: v->c = (char)x; break;
  case FZ_SCHAR: v->sc = (signed char)x; break;
  case FZ_UCHAR: v->uc = (unsigned char)x; break;
  case FZ_SHORT: v->s = (short)x; break;
  case FZ_USHORT: v->us = (unsigned short)x; break;
  case FZ_INT: v->i = (int)x; break;
  case FZ_UINT: v->u = (unsigned)x; break;
  case FZ_LONG: v->l = (long)x; break;
  case FZ_ULONG: v->ul = (unsigned long)x; break;
  case FZ_LLONG: v->ll = x; break;
  case FZ_ULLONG: v->ull = (unsigned long long)x; break;
  case FZ_FLOAT: v->f = (float)x; break;
  case FZ_DOUBLE: v->d = (double)x; break;
  case FZ_LDOUBLE: v->ld = (long double)x; break;
  }
}

static void fz_set_float(int kind, union fz_val *v, double x) {
  memset(v, 0, sizeof *v);
  if (kind == FZ_FLOAT) v->f = (float)x;
  else if (kind == FZ_DOUBLE) v->d = x;
  else v->ld = x;
}

static long long fz_get_int(int kind, const union fz_val *v) {
  switch (kind) {
  case FZ_BOOL: return v->uc;
  case FZ_CHAR: return v->c;
  case FZ_SCHAR: return v->sc;
  case FZ_UCHAR: return v->uc;
  case FZ_SHORT: return v->s;
  case FZ_USHORT: return v->us;
  case FZ_INT: return v->i;
  case FZ_UINT: return v->u;
  default: return v->ll;
  }
}

static double fz_get_float(int kind, const union fz_val *v) {
  return kind == FZ_FLOAT ? v->f : kind == FZ_DOUBLE ? v->d : (double)v->ld;
}

/* ---- inputs -------------------------------------------------------------- */

static const long long fz_int_edges[] = {
  0, 1, -1, 2, -2, 3, 5, 7, 8, 9, 10, 11, 12, 15, 16, 17, 31, 32, 33, 63, 64, 100, 127, 128, 255, 256, 1000, 1024, 4096, 32767, 32768, 65535, 65536,
  -10, -100, -127, -128, -129, -32768, 2147483647LL, -2147483647LL - 1, 2147483646LL, -2147483647LL, 4294967295LL, 4294967296LL,
  9223372036854775807LL, -9223372036854775807LL - 1,
};

/* The smallest and largest value of an integer kind, as a long long (an unsigned 64-bit maximum wraps to -1). */
static void fz_range(int kind, long long *lo, long long *hi) {
  int bits = 8 * fz_size[kind];
  if (kind == FZ_BOOL) { *lo = 0; *hi = 1; }
  else if (bits == 64) { *lo = fz_signed[kind] ? -9223372036854775807LL - 1 : 0; *hi = fz_signed[kind] ? 9223372036854775807LL : -1; }
  else if (fz_signed[kind]) { *lo = -(1LL << (bits - 1)); *hi = (1LL << (bits - 1)) - 1; }
  else { *lo = 0; *hi = (1LL << bits) - 1; }
}

static unsigned char fz_gen_char(int style);

/*
 * After timeouts, inputs stay small, so that loops and recursion bounded by an argument
 * end in time: integers within fz_small (0: no bound), strings of at most 16 characters.
 */
static long long fz_small;

static long long fz_edge_int(int kind) {
  long long lo, hi;
  fz_range(kind, &lo, &hi);
  for (;;) {
    unsigned n = sizeof fz_int_edges / sizeof *fz_int_edges;
    unsigned long long r = fz_below(n + 4);
    long long x = r == n ? lo : r == n + 1 ? hi : r == n + 2 ? lo + 1 : r == n + 3 ? hi - 1 : fz_int_edges[r];
    /* A third of the time, one of the source's own constants or a neighbour of it. */
    if (FZ_NINTS && fz_below(3) == 0) x = fz_ints[fz_below(FZ_NINTS)] + (long long)fz_below(3) - 1;
    if (!fz_small || (x >= -fz_small && x <= fz_small)) return x;
  }
}

static void fz_gen_int(int kind, union fz_val *v, int count_like) {
  long long x;
  unsigned r = fz_below(100);
  if (kind == FZ_BOOL) x = fz_below(2);
  else if (FZ_ISCHAR(kind)) x = r < 60 ? 32 + (long long)fz_below(95) : r < 70 && FZ_NWORDS ? fz_gen_char(8) : r < 80 ? fz_edge_int(kind) : (long long)fz_below(256);
  else if (fz_small && fz_small < 64) x = (long long)fz_below(fz_small + 3) - 2;
  else if (r < (count_like ? 45u : 10u)) x = fz_below(FZ_ELEMS + 1);
  else if (r < (count_like ? 65u : 45u)) x = (long long)fz_below(117) - 16;
  else if (r < 80 || fz_small) x = fz_edge_int(kind);
  else if (r < 90) {
    int bits = 1 + fz_below(63);
    x = (long long)(fz_next() >> (64 - bits));
    if (fz_below(2)) x = -x;
  } else x = (long long)fz_next();
  fz_set_int(kind, v, x);
}

static double fz_edge_float(int kind) {
  if (FZ_NFLOATS && fz_below(3) == 0) {
    double x = fz_floats[fz_below(FZ_NFLOATS)];
    unsigned r = fz_below(4);
    return r == 0 ? x : r == 1 ? -x : r == 2 ? x * (1 + 1e-6) : x * (1 - 1e-6);
  }
  static const double edges[] = { 0.0, -0.0, 1.0, -1.0, 0.5, -0.5, 1.5, -1.5, 2.0, 2.5, -2.5, 3.0, 10.0, 100.0, 0.1, 1e-7, 1e7, 3.14159265358979, 1e30, -1e30 };
  unsigned n = sizeof edges / sizeof *edges;
  unsigned r = fz_below(n + 8);
  if (r < n) return edges[r];
  switch (r - n) {
  case 0: return __builtin_nan("");
  case 1: return __builtin_inf();
  case 2: return -__builtin_inf();
  case 3: return kind == FZ_FLOAT ? __FLT_MAX__ : __DBL_MAX__;
  case 4: return kind == FZ_FLOAT ? __FLT_MIN__ : __DBL_MIN__;
  case 5: return kind == FZ_FLOAT ? __FLT_DENORM_MIN__ : __DBL_DENORM_MIN__;
  case 6: return kind == FZ_FLOAT ? -__FLT_MAX__ : -__DBL_MAX__;
  default: return 2147483648.0;
  }
}

static void fz_gen_float(int kind, union fz_val *v) {
  unsigned r = fz_below(100);
  double x;
  if (r < 20) x = fz_edge_float(kind);
  else if (r < 50) x = ((double)fz_below(2000001) - 1000000) / 10000.0;
  else if (r < 70) x = (double)((long long)fz_below(201) - 100) / (fz_below(2) ? 1 : 2);
  else if (r < 85) {
    x = 1.0;
    for (int e = (int)fz_below(41) - 20; e != 0; e += e > 0 ? -1 : 1) x = e > 0 ? x * 10 : x / 10;
    x *= (double)(1 + fz_below(9)) * (fz_below(2) ? 1 : -1);
  } else {
    memset(v, 0, sizeof *v);
    unsigned long long bits = fz_next();
    if (kind == FZ_FLOAT) { unsigned b = (unsigned)bits; memcpy(&v->f, &b, 4); }
    else if (kind == FZ_DOUBLE) memcpy(&v->d, &bits, 8);
    else v->ld = (long double)((double)(long long)bits / 3.0);
    return;
  }
  fz_set_float(kind, v, x);
}

static void fz_gen_scalar(int kind, union fz_val *v, int count_like) {
  if (FZ_ISFLOAT(kind)) fz_gen_float(kind, v);
  else fz_gen_int(kind, v, count_like);
}

static unsigned char fz_gen_char(int style) {
  static const char *const sets[] = {
    "abcdefghijklmnopqrstuvwxyz",
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 ",
    "0123456789",
    "()[]{}<>",
    "aeiouAEIOU bcdBCD.,!?-_",
    "01",
  };
  if (style == 6) return 32 + fz_below(95);
  if (style == 7) return 1 + fz_below(255);
  if (style == 8 && FZ_NWORDS) {
    const char *w = fz_words[fz_below(FZ_NWORDS)];
    return w[fz_below(strlen(w))];
  }
  const char *s = sets[style];
  return s[fz_below(strlen(s))];
}

/* A NUL-terminated string in buf[0..cap), its length below cap; the rest of the buffer zeros. */
static void fz_gen_string(unsigned char *buf, unsigned cap, int edge) {
  unsigned r = fz_below(100), n;
  if (edge) n = (unsigned[]){ 0, 1, 2, 3, 8, 64 }[fz_below(6)];
  else n = r < 8 ? 0 : r < 18 ? 1 : r < 60 ? 2 + fz_below(7) : 9 + fz_below(56);
  if (fz_small && n > 16) n = 16;
  if (n >= cap) n = cap - 1;
  int style = fz_below(FZ_NWORDS ? 10 : 8);
  memset(buf, 0, cap);
  if (style == 9) {
    /* The source's own strings and characters, run together with a little noise. */
    unsigned i = 0;
    while (i < n) {
      const char *w = fz_words[fz_below(FZ_NWORDS)];
      for (unsigned j = 0; w[j] && i < n; j++) buf[i++] = w[j];
      if (i < n && fz_below(3) == 0) buf[i++] = fz_gen_char(fz_below(2) ? 1 : 6);
    }
  } else if (edge && fz_below(2)) {
    unsigned char ch = fz_gen_char(style);
    for (unsigned i = 0; i < n; i++) buf[i] = ch;
  } else if (style == 2 && fz_below(3) == 0 && n > 1) {
    buf[0] = '-';
    for (unsigned i = 1; i < n; i++) buf[i] = fz_gen_char(2);
  } else
    for (unsigned i = 0; i < n; i++) buf[i] = fz_gen_char(style);
}

static void fz_gen_buffer(const struct fz_param *p, struct fz_buf *b, int edge) {
  free(b->buf);
  if (FZ_ISCHAR(p->kind)) {
    unsigned char tmp[FZ_STRCAP];
    fz_gen_string(tmp, FZ_STRCAP, edge);
    b->len = p->constant ? strlen((char *)tmp) + 1 : FZ_STRCAP;
    b->buf = malloc(b->len);
    memcpy(b->buf, tmp, b->len);
    return;
  }
  b->len = fz_cap(p);
  b->buf = malloc(b->len);
  if (p->kind == FZ_VOID) {
    int small = fz_below(2);
    for (unsigned i = 0; i < b->len; i++) b->buf[i] = small ? fz_below(16) : fz_next();
    return;
  }
  /* One shape for the whole buffer: small values, sorted, one value repeated, edges, anything. */
  int size = fz_size[p->kind], shape = fz_below(5);
  union fz_val v, same;
  fz_gen_scalar(p->kind, &same, 1);
  long long base = (long long)fz_below(21) - 10;
  for (unsigned i = 0; i < b->len / size; i++) {
    if (shape == 0) {
      if (FZ_ISFLOAT(p->kind)) fz_set_float(p->kind, &v, ((double)fz_below(2001) - 1000) / 100.0);
      else fz_set_int(p->kind, &v, (long long)fz_below(21) - (fz_signed[p->kind] ? 5 : 0));
    } else if (shape == 1) {
      base += fz_below(4);
      if (FZ_ISFLOAT(p->kind)) fz_set_float(p->kind, &v, (double)base / 2);
      else fz_set_int(p->kind, &v, base);
    } else if (shape == 2) v = same;
    else if (shape == 3 && !FZ_ISFLOAT(p->kind)) fz_set_int(p->kind, &v, fz_edge_int(p->kind));
    else if (shape == 3) fz_set_float(p->kind, &v, fz_edge_float(p->kind));
    else fz_gen_scalar(p->kind, &v, 0);
    memcpy(b->buf + i * size, &v, size);
  }
}

static void fz_gen_arg(const struct fz_param *p, struct fz_arg *a, int edge) {
  if (!p->ptrs) {
    struct fz_buf b = { a->len, a->buf };
    fz_gen_buffer(p, &b, edge);
    a->len = b.len, a->buf = b.buf;
    return;
  }
  if (!a->sub) a->sub = calloc(FZ_PTRS, sizeof *a->sub), a->nsub = FZ_PTRS;
  for (unsigned j = 0; j < a->nsub; j++) fz_gen_buffer(p, &a->sub[j], edge);
}

static void fz_gen_input(struct fz_input *in, int edge) {
  int counts = fz_has_buffers();
  for (int k = 0; k < FZ_NPARAMS; k++) {
    const struct fz_param *p = &fz_params[k];
    if (p->buffer) fz_gen_arg(p, &in->a[k], edge);
    else if (edge && FZ_ISFLOAT(p->kind)) fz_set_float(p->kind, &in->a[k].v, fz_edge_float(p->kind));
    else if (edge) fz_set_int(p->kind, &in->a[k].v, p->kind == FZ_BOOL ? fz_below(2) : fz_edge_int(p->kind));
    else fz_gen_scalar(p->kind, &in->a[k].v, counts);
  }
}

static void fz_copy_buf(struct fz_buf *to, const struct fz_buf *from) {
  to->len = from->len;
  to->buf = malloc(from->len + 1);
  memcpy(to->buf, from->buf, from->len);
}

static void fz_copy_input(struct fz_input *to, const struct fz_input *from) {
  *to = *from;
  for (int k = 0; k < FZ_NPARAMS; k++) {
    const struct fz_arg *a = &from->a[k];
    if (a->buf) {
      struct fz_buf b;
      fz_copy_buf(&b, &(struct fz_buf){ a->len, a->buf });
      to->a[k].buf = b.buf;
    }
    if (a->sub) {
      to->a[k].sub = calloc(a->nsub, sizeof *a->sub);
      for (unsigned j = 0; j < a->nsub; j++) fz_copy_buf(&to->a[k].sub[j], &a->sub[j]);
    }
  }
}

static void fz_free_input(struct fz_input *in) {
  for (int k = 0; k < FZ_NPARAMS; k++) {
    struct fz_arg *a = &in->a[k];
    free(a->buf), a->buf = 0;
    for (unsigned j = 0; a->sub && j < a->nsub; j++) free(a->sub[j].buf);
    free(a->sub), a->sub = 0;
  }
}

/* A small change to a buffer: a string's character changed, removed or added, an element nudged. */
static void fz_mutate_buffer(const struct fz_param *p, struct fz_buf *b) {
  if (FZ_ISCHAR(p->kind)) {
    unsigned char tmp[FZ_STRCAP + 1];
    unsigned cap = p->constant ? FZ_STRCAP : b->len;
    if (cap > FZ_STRCAP) cap = FZ_STRCAP;
    memset(tmp, 0, sizeof tmp);
    memcpy(tmp, b->buf, b->len < cap ? b->len : cap);
    tmp[cap - 1] = 0;
    unsigned n = strlen((char *)tmp), r = fz_below(5), at = fz_below(n + 1);
    unsigned char ch = fz_gen_char(fz_below(8));
    if (r == 0 && n > 0) tmp[at < n ? at : n - 1] = ch;
    else if (r == 1 && n > 0) memmove(tmp + at, tmp + at + 1, n - at);
    else if (r == 2 && n + 2 < cap) { memmove(tmp + at + 1, tmp + at, n - at + 1); tmp[at] = ch; }
    else if (r == 3) tmp[at] = 0;
    else if (n > 0) tmp[n - 1] = tmp[0];
    if (p->constant) {
      free(b->buf);
      b->len = strlen((char *)tmp) + 1;
      b->buf = malloc(b->len);
    }
    memcpy(b->buf, tmp, b->len < cap ? b->len : cap);
  } else if (p->kind != FZ_VOID && b->len >= (unsigned)fz_size[p->kind]) {
    int size = fz_size[p->kind];
    unsigned i = fz_below(b->len / size);
    union fz_val v;
    memset(&v, 0, sizeof v);
    memcpy(&v, b->buf + i * size, size);
    if (FZ_ISFLOAT(p->kind)) fz_set_float(p->kind, &v, fz_get_float(p->kind, &v) + (double)fz_below(5) - 2);
    else fz_set_int(p->kind, &v, fz_below(2) ? fz_get_int(p->kind, &v) + (long long)fz_below(5) - 2 : fz_edge_int(p->kind));
    memcpy(b->buf + i * size, &v, size);
  } else if (b->len) b->buf[fz_below(b->len)] = fz_next();
}

/* One or two small changes to a copy of a seed: a scalar nudged or replaced, a buffer edited. */
static void fz_mutate(struct fz_input *in) {
  int changes = 1 + fz_below(2);
  for (int c = 0; c < changes && FZ_NPARAMS > 0; c++) {
    int k = fz_below(FZ_NPARAMS);
    const struct fz_param *p = &fz_params[k];
    struct fz_arg *a = &in->a[k];
    if (!p->buffer && FZ_ISFLOAT(p->kind)) {
      double x = fz_get_float(p->kind, &a->v);
      unsigned r = fz_below(6);
      x = r == 0 ? x + 1 : r == 1 ? x - 1 : r == 2 ? -x : r == 3 ? x * 2 : r == 4 ? x / 2 : fz_edge_float(p->kind);
      fz_set_float(p->kind, &a->v, x);
    } else if (!p->buffer) {
      long long x = fz_get_int(p->kind, &a->v);
      unsigned r = fz_below(7);
      x = r == 0 ? x + 1 : r == 1 ? x - 1 : r == 2 ? -x : r == 3 ? x * 2 : r == 4 ? x / 2 : r == 5 ? fz_edge_int(p->kind) : x + (long long)fz_below(21) - 10;
      fz_set_int(p->kind, &a->v, p->kind == FZ_BOOL ? !fz_get_int(p->kind, &a->v) : x);
    } else if (p->ptrs) {
      if (a->nsub) fz_mutate_buffer(p, &a->sub[fz_below(a->nsub)]);
    } else {
      struct fz_buf b = { a->len, a->buf };
      fz_mutate_buffer(p, &b);
      a->len = b.len, a->buf = b.buf;
    }
  }
}

/* ---- inputs on disk: an origin byte, then per parameter its 16 value bytes, or a buffer's length
   and bytes, or an array of pointers' count and each of its buffers ---- */

static void fz_write_buf(FILE *f, unsigned len, const unsigned char *buf) {
  fwrite(&len, 4, 1, f);
  fwrite(buf, 1, len, f);
}

static void fz_write_input(FILE *f, const struct fz_input *in) {
  unsigned char origin = in->origin;
  fwrite(&origin, 1, 1, f);
  for (int k = 0; k < FZ_NPARAMS; k++) {
    const struct fz_arg *a = &in->a[k];
    if (fz_params[k].ptrs) {
      fwrite(&a->nsub, 4, 1, f);
      for (unsigned j = 0; j < a->nsub; j++) fz_write_buf(f, a->sub[j].len, a->sub[j].buf);
    } else if (fz_params[k].buffer) fz_write_buf(f, a->len, a->buf);
    else fwrite(&a->v, 16, 1, f);
  }
}

static int fz_read_buf(FILE *f, unsigned *len, unsigned char **buf) {
  if (fread(len, 4, 1, f) != 1 || *len > (1u << 20)) return 0;
  *buf = malloc(*len + 1);
  return fread(*buf, 1, *len, f) == *len;
}

static int fz_read_input(FILE *f, struct fz_input *in) {
  unsigned char origin;
  memset(in, 0, sizeof *in);
  if (fread(&origin, 1, 1, f) != 1) return 0;
  in->origin = origin;
  for (int k = 0; k < FZ_NPARAMS; k++) {
    struct fz_arg *a = &in->a[k];
    if (fz_params[k].ptrs) {
      if (fread(&a->nsub, 4, 1, f) != 1 || a->nsub > 4096) return 0;
      a->sub = calloc(a->nsub + 1, sizeof *a->sub);
      for (unsigned j = 0; j < a->nsub; j++)
        if (!fz_read_buf(f, &a->sub[j].len, &a->sub[j].buf)) return 0;
    } else if (fz_params[k].buffer) {
      if (!fz_read_buf(f, &a->len, &a->buf)) return 0;
    } else if (fread(&a->v, 16, 1, f) != 1) return 0;
  }
  return 1;
}

/* ---- one call, in a child process ------------------------------------------ */

#ifdef FZ_DIFF
/*
 * malloc and its family, replaced (glibc supports it) to know the blocks the function
 * allocates: a pointer into one is compared by the block's contents from it to the
 * block's end. A block malloc returns during the call is filled with a fixed byte, so
 * its unwritten bytes are the same in every build.
 */
extern void *__libc_malloc(size_t), *__libc_calloc(size_t, size_t), *__libc_realloc(void *, size_t);
extern void __libc_free(void *);
static int fz_tracking;
static struct { unsigned char *p; size_t n; } fz_blocks[1024];
static int fz_nblocks;
static void fz_track(void *p, size_t n) {
  if (!p || !fz_tracking) return;
  if (fz_nblocks < 1024) fz_blocks[fz_nblocks].p = p, fz_blocks[fz_nblocks++].n = n;
}
static void fz_untrack(void *p) {
  for (int i = 0; i < fz_nblocks; i++)
    if (fz_blocks[i].p == p) { fz_blocks[i] = fz_blocks[--fz_nblocks]; return; }
}
void *malloc(size_t n) {
  void *p = __libc_malloc(n);
  if (p && fz_tracking) memset(p, 0xBE, n), fz_track(p, n);
  return p;
}
void *calloc(size_t n, size_t m) {
  void *p = __libc_calloc(n, m);
  fz_track(p, n * m);
  return p;
}
void *realloc(void *q, size_t n) {
  size_t old = q ? (size_t)-1 : 0;
  for (int i = 0; i < fz_nblocks && q; i++)
    if (fz_blocks[i].p == q) old = fz_blocks[i].n;
  void *p = __libc_realloc(q, n);
  if (p && fz_tracking) {
    /* The grown part of a block the call allocated, filled as malloc fills a new one. */
    if (old < n) memset((unsigned char *)p + old, 0xBE, n - old);
    fz_untrack(q), fz_track(p, n);
  }
  return p;
}
void free(void *p) {
  if (fz_tracking) fz_untrack(p);
  __libc_free(p);
}
#else
static int fz_nblocks;
static struct { unsigned char *p; size_t n; } fz_blocks[1];
#endif

/* Where a call's result goes: a region shared with the parent. */
struct fz_out {
  volatile int phase; /* 1: in the call; 2: reading its results; 3: done */
  int writes_globals; /* besides a returned buffer */
  unsigned ret_extent; /* the original's fz_ret_extent */
  union fz_val ret;                       /* a scalar return */
  unsigned ret_at, ret_len;               /* a returned pointer, described: data[ret_at..ret_at+ret_len) */
  unsigned buf_at[FZ_NPARAMS + 1], buf_len[FZ_NPARAMS + 1]; /* a buffer's bytes with its guards, or an array of pointers described */
  unsigned data_len;
  unsigned char data[1 << 21];
};
#define FZ_HEAD offsetof(struct fz_out, data)

static void fz_canon(int kind, unsigned char *p, unsigned n) {
  if (!FZ_ISFLOAT(kind)) return;
  int size = fz_size[kind];
  for (unsigned i = 0; i + size <= n; i += size) {
    union fz_val v;
    memset(&v, 0, sizeof v);
    memcpy(&v, p + i, size);
    double x = fz_get_float(kind, &v);
    if (x != x) {
      memset(p + i, 0, size);
      if (kind == FZ_FLOAT) v.f = __builtin_nanf(""); else if (kind == FZ_DOUBLE) v.d = __builtin_nan(""); else v.ld = __builtin_nanl("");
      memcpy(p + i, &v, size);
    }
    if (kind == FZ_LDOUBLE) memset(p + i + 10, 0, 6);
  }
}

static unsigned fz_put(struct fz_out *o, const void *p, unsigned n) {
  unsigned at = o->data_len;
  if (at + n > sizeof o->data) n = sizeof o->data - at;
  memcpy(o->data + at, p, n);
  o->data_len += n;
  return at;
}

static void fz_tprintf(struct fz_out *o, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
static void fz_tprintf(struct fz_out *o, const char *fmt, ...) {
  va_list ap;
  va_start(ap, fmt);
  unsigned room = sizeof o->data - o->data_len;
  int n = vsnprintf((char *)o->data + o->data_len, room, fmt, ap);
  va_end(ap);
  if (n > 0 && room) o->data_len += (unsigned)n < room ? (unsigned)n : room - 1;
}

/* Bytes from an address that may not be readable: as many as can be read. */
static unsigned fz_peek(void *to, const void *from, unsigned n) {
  unsigned done = 0;
  while (done < n) {
    unsigned chunk = 4096 - ((unsigned long)((const char *)from + done) & 4095);
    if (chunk > n - done) chunk = n - done;
    struct iovec l = { (char *)to + done, chunk }, r = { (char *)from + done, chunk };
    if (process_vm_readv(getpid(), &l, 1, &r, 1, 0) != (long)chunk) break;
    done += chunk;
  }
  return done;
}

/* The original's writable data (fuzz.ts renames its sections): a write to it is an output the fuzzer cannot compare. */
extern unsigned char __start_fz_orig_data[] __attribute__((weak)), __stop_fz_orig_data[] __attribute__((weak));
extern unsigned char __start_fz_orig_bss[] __attribute__((weak)), __stop_fz_orig_bss[] __attribute__((weak));
extern unsigned char __start_fz_orig_rel[] __attribute__((weak)), __stop_fz_orig_rel[] __attribute__((weak));
static unsigned char *fz_globals_copy(void) {
  size_t a = __stop_fz_orig_data - __start_fz_orig_data, b = __stop_fz_orig_bss - __start_fz_orig_bss, c = __stop_fz_orig_rel - __start_fz_orig_rel;
  unsigned char *s = malloc(a + b + c + 1);
  if (a) memcpy(s, __start_fz_orig_data, a);
  if (b) memcpy(s + a, __start_fz_orig_bss, b);
  if (c) memcpy(s + a + b, __start_fz_orig_rel, c);
  return s;
}
/* Whether the call changed the globals copied in s, and the first and last byte it changed. */
static int fz_globals_changed(const unsigned char *s, const unsigned char **lo, const unsigned char **hi) {
  const unsigned char *start[3] = { __start_fz_orig_data, __start_fz_orig_bss, __start_fz_orig_rel };
  const unsigned char *stop[3] = { __stop_fz_orig_data, __stop_fz_orig_bss, __stop_fz_orig_rel };
  *lo = *hi = 0;
  for (int k = 0; k < 3; k++) {
    size_t n = stop[k] - start[k];
    for (size_t i = 0; i < n; i++, s++) {
      if (*s == start[k][i]) continue;
      if (!*lo || start[k] + i < *lo) *lo = start[k] + i;
      if (start[k] + i > *hi) *hi = start[k] + i;
    }
  }
  return *lo != 0;
}

/*
 * How many bytes of a returned non-char pointer to show: the elements the original wrote
 * of a buffer in its globals (`static int res[100]; ... return res;`), which the decompiled
 * function's own copy must match. The original's child sets it; the parent passes it on.
 */
static unsigned fz_ret_extent;

static unsigned char fz_guard_byte(unsigned i) { return (unsigned char)(0xA5 ^ (i * 29)); }

/* A buffer in the child: its region, guards included unless exact, and the length between them. */
struct fz_region { unsigned char *base; unsigned len; };
static struct fz_region fz_region[FZ_NPARAMS + 1], *fz_subregion[FZ_NPARAMS + 1];
static int fz_guarded;

static unsigned char *fz_place(struct fz_region *r, const unsigned char *bytes, unsigned len, int exact) {
  r->len = len;
  if (exact) {
    r->base = malloc(len ? len : 1);
    memcpy(r->base, bytes, len);
    return r->base;
  }
  r->base = malloc(len + 2 * FZ_GUARD);
  for (unsigned i = 0; i < FZ_GUARD; i++) r->base[i] = fz_guard_byte(i), r->base[FZ_GUARD + len + i] = fz_guard_byte(i + 7);
  memcpy(r->base + FZ_GUARD, bytes, len);
  return r->base + FZ_GUARD;
}

static int fz_in(const struct fz_region *r, const unsigned char *q) {
  return r->base && q >= r->base && q < r->base + r->len + 2 * FZ_GUARD;
}

static unsigned fz_fnv(const unsigned char *p, unsigned n) {
  unsigned h = 2166136261u;
  for (unsigned i = 0; i < n; i++) h = (h ^ p[i]) * 16777619u;
  return h;
}

static void fz_text_string(struct fz_out *o, const unsigned char *p, unsigned n) {
  fz_tprintf(o, "\"");
  for (unsigned i = 0; i < n && p[i]; i++) {
    if (p[i] == '"' || p[i] == '\\') fz_tprintf(o, "\\%c", p[i]);
    else if (p[i] >= 32 && p[i] < 127) fz_tprintf(o, "%c", p[i]);
    else fz_tprintf(o, "\\x%02x", p[i]);
  }
  fz_tprintf(o, "\"");
}

/* Elements of `kind` as text, exactly (NaNs as one). */
static void fz_text_elems(struct fz_out *o, int kind, const unsigned char *p, unsigned n) {
  int size = fz_size[kind];
  fz_tprintf(o, "{");
  for (unsigned i = 0; i + size <= n; i += size) {
    union fz_val v;
    memset(&v, 0, sizeof v);
    memcpy(&v, p + i, size);
    if (i) fz_tprintf(o, ", ");
    if (kind == FZ_VOID) fz_tprintf(o, "%02x", v.uc);
    else if (FZ_ISFLOAT(kind)) {
      double x = fz_get_float(kind, &v);
      if (x != x) fz_tprintf(o, "nan");
      else if (kind == FZ_LDOUBLE) fz_tprintf(o, "%La", v.ld);
      else fz_tprintf(o, "%a", x);
    } else if (fz_signed[kind]) fz_tprintf(o, "%lld", fz_get_int(kind, &v));
    else fz_tprintf(o, "%llu", fz_size[kind] == 8 ? v.ull : (unsigned long long)fz_get_int(kind, &v));
  }
  fz_tprintf(o, "}");
}

/*
 * Where pointer q points and what is there, as text: NULL, an offset into an argument's
 * buffer, or a block the call allocated (its contents from q to its end: a string, the
 * elements, or for depth 2 the pointers it holds, each described), or elsewhere (a string
 * there is still read).
 */
static void fz_where(struct fz_out *o, const unsigned char *q, int kind, int depth) {
  if (!q) { fz_tprintf(o, "NULL"); return; }
  for (int k = 0; k < FZ_NPARAMS; k++) {
    if (!fz_params[k].buffer) continue;
    if (fz_in(&fz_region[k], q)) { fz_tprintf(o, "%s+%ld", fz_params[k].name, (long)(q - fz_region[k].base) - (fz_guarded ? FZ_GUARD : 0)); return; }
    for (unsigned j = 0; fz_params[k].ptrs && j < FZ_PTRS; j++)
      if (fz_in(&fz_subregion[k][j], q)) { fz_tprintf(o, "%s[%u]+%ld", fz_params[k].name, j, (long)(q - fz_subregion[k][j].base) - (fz_guarded ? FZ_GUARD : 0)); return; }
  }
  for (int i = 0; i < fz_nblocks; i++) {
    const unsigned char *p = fz_blocks[i].p;
    size_t n = fz_blocks[i].n;
    if (q < p || q >= p + n + (n == 0)) continue;
    unsigned rest = n - (q - p);
    fz_tprintf(o, "block+%ld ", (long)(q - p));
    if (depth > 1) {
      fz_tprintf(o, "[");
      for (unsigned j = 0; j + 8 <= rest && j < 8 * 256; j += 8) {
        unsigned char *inner;
        memcpy(&inner, q + j, 8);
        if (j) fz_tprintf(o, ", ");
        fz_where(o, inner, kind, depth - 1);
      }
      fz_tprintf(o, "]");
    } else if (FZ_ISCHAR(kind)) fz_text_string(o, q, rest);
    else {
      unsigned char *copy = malloc(rest + 1);
      memcpy(copy, q, rest);
      fz_text_elems(o, kind, copy, rest > 4096 ? 4096 : rest);
      free(copy);
    }
    return;
  }
  fz_tprintf(o, "elsewhere");
  if (FZ_ISCHAR(kind) && depth == 1) {
    unsigned char tmp[4097];
    unsigned got = fz_peek(tmp, q, 4096);
    tmp[got] = 0;
    fz_tprintf(o, " ");
    fz_text_string(o, tmp, got);
  }
}

/* An array of pointers after the call: each pointer described, then each of its buffers. */
static void fz_text_ptrs(struct fz_out *o, int k, const unsigned char *slots, unsigned nslots) {
  const struct fz_param *p = &fz_params[k];
  for (unsigned j = 0; j < nslots; j++) {
    unsigned char *q;
    memcpy(&q, slots + 8 * j, 8);
    fz_tprintf(o, "%s[%u] = ", p->name, j);
    const struct fz_region *s = j < FZ_PTRS ? &fz_subregion[k][j] : 0;
    if (s && q == s->base + FZ_GUARD) fz_tprintf(o, "its buffer");
    else fz_where(o, q, p->kind, 1);
    if (s) {
      fz_tprintf(o, "; its buffer ");
      if (FZ_ISCHAR(p->kind)) fz_text_string(o, s->base + FZ_GUARD, s->len);
      else {
        int kind = p->kind == FZ_VOID ? FZ_UCHAR : p->kind;
        fz_canon(kind, s->base + FZ_GUARD, s->len);
        fz_text_elems(o, kind, s->base + FZ_GUARD, s->len);
      }
      fz_tprintf(o, " #%08x", fz_fnv(s->base, s->len + 2 * FZ_GUARD));
    }
    fz_tprintf(o, "\n");
  }
}

static int fz_devnull = -1;

/* The arguments for `in`: each buffer placed exactly (for ASan) or between guard bytes. */
static void fz_args(const struct fz_input *in, int exact, union fz_val *args) {
  memset(args, 0, (FZ_NPARAMS + 1) * sizeof *args);
  fz_guarded = !exact;
  for (int k = 0; k < FZ_NPARAMS; k++) {
    const struct fz_arg *a = &in->a[k];
    if (!fz_params[k].buffer) { args[k] = a->v; continue; }
    if (!fz_params[k].ptrs) { args[k].p = fz_place(&fz_region[k], a->buf, a->len, exact); continue; }
    /* An array of pointers: FZ_PTRS of them, each to its own buffer, then NULL. */
    void *slots[FZ_PTRS + 1] = { 0 };
    fz_subregion[k] = calloc(FZ_PTRS, sizeof *fz_subregion[k]);
    for (unsigned j = 0; j < FZ_PTRS && j < a->nsub; j++) slots[j] = fz_place(&fz_subregion[k][j], a->sub[j].buf, a->sub[j].len, exact);
    args[k].p = fz_place(&fz_region[k], (unsigned char *)slots, sizeof slots, exact);
  }
}

/* The stack limit for the next call; 0 keeps the inherited one. */
static rlim_t fz_stack;

/* A CPU time limit for the call (and ten times as much wall time); 0 lifts it. */
static void fz_limit(long ms) {
  struct itimerval cpu = { { 0, 0 }, { ms / 1000, (ms % 1000) * 1000 } }, wall = { { 0, 0 }, { ms * 10 / 1000, (ms * 10 % 1000) * 1000 } };
  setitimer(ITIMER_PROF, &cpu, 0);
  setitimer(ITIMER_REAL, &wall, 0);
}

/*
 * In the child: the arguments built from `in`, the call with a CPU time limit, then its
 * results into `o`. Exits; never returns.
 */
static void fz_child(int which, const struct fz_input *in, int out_fd, long ms, struct fz_out *o) {
  union fz_val args[FZ_NPARAMS + 1], ret;
  dup2(fz_devnull, 0);
  if (out_fd >= 0) dup2(out_fd, 1), dup2(out_fd, 2);
  /* A function that reads, writes or seeks a descriptor it is given must not reach the driver's files. */
  close_range(3, ~0u, 0);
  fz_args(in, 0, args);
  unsigned char *globals = which == 0 ? fz_globals_copy() : 0;
  memset(&ret, 0, sizeof ret);
  if (fz_stack) {
    struct rlimit s;
    getrlimit(RLIMIT_STACK, &s);
    s.rlim_cur = fz_stack;
    setrlimit(RLIMIT_STACK, &s);
  }
  o->phase = 1;
#ifdef FZ_DIFF
  fz_nblocks = 0;
  fz_tracking = 1;
#endif
  fz_limit(ms);
  fz_call(which, args, &ret);
  fz_limit(0);
#ifdef FZ_DIFF
  fz_tracking = 0;
#endif
  o->phase = 2;
  o->writes_globals = 0;
  const unsigned char *lo, *hi, *r = ret.p;
  if (globals) {
    fz_ret_extent = 0;
    /* Writes to a buffer the call returns are compared through the return value: its string, or its elements up to the last byte written. */
    if (fz_globals_changed(globals, &lo, &hi)) {
      if (FZ_RET_PTR == 1 && r && lo >= r && (FZ_ISCHAR(FZ_RET) ? hi <= r + strnlen((const char *)r, 4096) : hi < r + 4096)) fz_ret_extent = FZ_ISCHAR(FZ_RET) ? 0 : ((hi - r) / fz_size[FZ_RET] + 1) * fz_size[FZ_RET];
      else o->writes_globals = 1;
    }
    o->ret_extent = fz_ret_extent;
  }
  o->data_len = 0;
  if (FZ_RET_PTR) {
    o->ret_at = o->data_len;
    fz_where(o, ret.p, FZ_RET, FZ_RET_PTR);
    if (fz_ret_extent && r) {
      unsigned char tmp[4096];
      fz_tprintf(o, " ");
      fz_text_elems(o, FZ_RET, tmp, fz_peek(tmp, r, fz_ret_extent));
    }
    o->ret_len = o->data_len - o->ret_at;
  } else if (FZ_RET != FZ_VOID) {
    fz_canon(FZ_RET, ret.bytes, fz_size[FZ_RET]);
    if (FZ_RET == FZ_LDOUBLE) memset(ret.bytes + 10, 0, 6);
    o->ret = ret;
  }
  for (int k = 0; k < FZ_NPARAMS; k++) {
    if (!fz_params[k].buffer) continue;
    struct fz_region *r = &fz_region[k];
    o->buf_at[k] = o->data_len;
    if (fz_params[k].ptrs) {
      fz_text_ptrs(o, k, r->base + FZ_GUARD, r->len / 8);
      fz_tprintf(o, "%s's guards #%08x\n", fz_params[k].name, fz_fnv(r->base, FZ_GUARD) ^ fz_fnv(r->base + FZ_GUARD + r->len, FZ_GUARD));
    } else {
      if (FZ_ISFLOAT(fz_params[k].kind)) fz_canon(fz_params[k].kind, r->base + FZ_GUARD, r->len);
      fz_put(o, r->base, r->len + 2 * FZ_GUARD);
    }
    o->buf_len[k] = o->data_len - o->buf_at[k];
  }
  fflush(0);
  o->phase = 3;
  _exit(0);
}

/* A call's outcome, as the parent sees it. */
struct fz_result {
  int phase;   /* the child's last phase */
  int status;  /* waitpid's */
  int timeout; /* killed by its time limit */
  char *output;
  unsigned output_len;
  struct fz_out *o;
};

static struct fz_out *fz_shared(void) {
  void *p = mmap(0, sizeof(struct fz_out), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
  if (p == MAP_FAILED) { perror("mmap"); exit(2); }
  return p;
}

static void fz_run(int which, const struct fz_input *in, long ms, struct fz_out *o, int out_fd, struct fz_result *r) {
  memset(o, 0, FZ_HEAD);
  if (out_fd >= 0 && ftruncate(out_fd, 0) == 0) lseek(out_fd, 0, SEEK_SET);
  fflush(0);
  int pid = fork();
  if (pid < 0) { perror("fork"); exit(2); }
  if (pid == 0) fz_child(which, in, out_fd, ms, o);
  int status = 0;
  while (waitpid(pid, &status, 0) < 0) {}
  r->phase = o->phase;
  r->status = status;
  r->timeout = WIFSIGNALED(status) && (WTERMSIG(status) == SIGPROF || WTERMSIG(status) == SIGALRM);
  r->o = o;
  r->output_len = 0;
  if (out_fd >= 0) {
    long n = lseek(out_fd, 0, SEEK_END);
    if (n > 65536) n = 65536;
    r->output = realloc(r->output, n + 1);
    r->output_len = n > 0 ? pread(out_fd, r->output, n, 0) : 0;
    r->output[r->output_len] = 0;
  }
}

/* ---- reading inputs and results ------------------------------------------- */

static void fz_show_scalar(FILE *f, int kind, const union fz_val *v) {
  if (FZ_ISFLOAT(kind)) {
    double x = fz_get_float(kind, v);
    if (x == 0 && __builtin_signbit(x)) fprintf(f, "-0.0");
    else fprintf(f, kind == FZ_FLOAT ? "%.9g" : "%.17g", x);
  } else if (kind == FZ_BOOL) fprintf(f, "%u", v->uc);
  else if (fz_signed[kind]) {
    long long x = fz_get_int(kind, v);
    fprintf(f, "%lld", x);
    if (FZ_ISCHAR(kind) && x >= 32 && x < 127) fprintf(f, " '%c'", (int)x);
  } else if (fz_size[kind] == 8) fprintf(f, "%llu", v->ull);
  else {
    unsigned long long x = (unsigned long long)fz_get_int(kind, v);
    fprintf(f, "%llu", x);
    if (FZ_ISCHAR(kind) && x >= 32 && x < 127) fprintf(f, " '%c'", (int)x);
  }
}

static void fz_show_string(FILE *f, const unsigned char *p, unsigned n) {
  fputc('"', f);
  for (unsigned i = 0; i < n && p[i]; i++) {
    if (i == 200) { fprintf(f, "..."); break; }
    if (p[i] == '"' || p[i] == '\\') fprintf(f, "\\%c", p[i]);
    else if (p[i] >= 32 && p[i] < 127) fputc(p[i], f);
    else fprintf(f, "\\x%02x", p[i]);
  }
  fputc('"', f);
}

/* Elements [from, to) of a buffer of `kind`. */
static void fz_show_elems(FILE *f, int kind, const unsigned char *p, unsigned n, unsigned from, unsigned to) {
  int size = fz_size[kind];
  unsigned count = n / size;
  if (to > count) to = count;
  fprintf(f, "{");
  if (from > 0) fprintf(f, "[%u] ", from);
  for (unsigned i = from; i < to; i++) {
    union fz_val v;
    memset(&v, 0, sizeof v);
    memcpy(&v, p + i * size, size);
    if (i > from) fprintf(f, ", ");
    if (kind == FZ_VOID) fprintf(f, "%02x", v.uc);
    else fz_show_scalar(f, kind, &v);
  }
  fprintf(f, to < count ? ", ...}" : "}");
}

static void fz_show_input(FILE *f, const struct fz_input *in) {
  for (int k = 0; k < FZ_NPARAMS; k++) {
    const struct fz_param *p = &fz_params[k];
    const struct fz_arg *a = &in->a[k];
    fprintf(f, "  %s = ", p->name);
    if (!p->buffer) fz_show_scalar(f, p->kind, &a->v);
    else if (p->ptrs) {
      fprintf(f, "{");
      for (unsigned j = 0; j < a->nsub && j < 6; j++) {
        if (j) fprintf(f, ", ");
        if (FZ_ISCHAR(p->kind)) fz_show_string(f, a->sub[j].buf, a->sub[j].len);
        else fz_show_elems(f, p->kind == FZ_VOID ? FZ_UCHAR : p->kind, a->sub[j].buf, a->sub[j].len, 0, 8);
      }
      fprintf(f, ", ...} (%u pointers, each to its own buffer, then NULL)", a->nsub);
    } else if (FZ_ISCHAR(p->kind)) {
      fz_show_string(f, a->buf, a->len);
      fprintf(f, p->constant ? "" : " (in a buffer of %u bytes, zeros after the string)", a->len);
    } else {
      fz_show_elems(f, p->kind, a->buf, a->len, 0, 16);
      fprintf(f, " (%u elements)", a->len / fz_size[p->kind]);
    }
    fprintf(f, "\n");
  }
}

static void fz_show_status(FILE *f, const struct fz_result *r) {
  if (r->timeout) fprintf(f, "did not return within its time limit");
  else if (r->phase == 3) fprintf(f, "returned");
  else if (r->phase == 2) fprintf(f, "returned, but its result could not be read (killed by signal %d)", WIFSIGNALED(r->status) ? WTERMSIG(r->status) : 0);
  else if (WIFSIGNALED(r->status)) fprintf(f, "was killed by signal %d (%s)", WTERMSIG(r->status), strsignal(WTERMSIG(r->status)));
  else fprintf(f, "exited with status %d", WEXITSTATUS(r->status));
}

/* Text the child wrote, up to `max` bytes. */
static void fz_show_text(FILE *f, const unsigned char *p, unsigned n, unsigned max) {
  fprintf(f, "%.*s%s", (int)(n < max ? n : max), (const char *)p, n > max ? "..." : "");
}

static void fz_show_return(FILE *f, const struct fz_result *r) {
  const struct fz_out *o = r->o;
  if (FZ_RET_PTR) fz_show_text(f, o->data + o->ret_at, o->ret_len, 600);
  else if (FZ_RET == FZ_VOID) fprintf(f, "(void)");
  else fz_show_scalar(f, FZ_RET, &o->ret);
}

/* ---- comparing two calls -------------------------------------------------- */

static int fz_same_return(const struct fz_out *a, const struct fz_out *b) {
  if (FZ_RET_PTR) return a->ret_len == b->ret_len && !memcmp(a->data + a->ret_at, b->data + b->ret_at, a->ret_len);
  return !memcmp(&a->ret, &b->ret, sizeof a->ret);
}

static int fz_same_buffer(const struct fz_out *a, const struct fz_out *b, int k) {
  return a->buf_len[k] == b->buf_len[k] && !memcmp(a->data + a->buf_at[k], b->data + b->buf_at[k], a->buf_len[k]);
}

/* What differs between two calls on one input, as a label ("" when nothing does). */
static const char *fz_difference(const struct fz_result *a, const struct fz_result *b, char *label, size_t n) {
  label[0] = 0;
  if (a->timeout || b->timeout) {
    if (a->timeout != b->timeout) snprintf(label, n, "hang");
    return label;
  }
  if (a->phase != b->phase || (a->phase < 3 && a->status != b->status)) return snprintf(label, n, "crash"), label;
  if (a->phase == 3) {
    if (!fz_same_return(a->o, b->o)) return snprintf(label, n, "return_value"), label;
    for (int k = 0; k < FZ_NPARAMS; k++)
      if (fz_params[k].buffer && !fz_same_buffer(a->o, b->o, k)) return snprintf(label, n, "buffer_%s", fz_params[k].name), label;
  }
  if (a->output_len != b->output_len || memcmp(a->output, b->output, a->output_len)) snprintf(label, n, "output");
  return label;
}

static void fz_show_buffer_diff(FILE *f, const struct fz_input *in, const struct fz_result *a, const struct fz_result *b, int k) {
  const struct fz_param *p = &fz_params[k];
  const unsigned char *x = a->o->data + a->o->buf_at[k], *y = b->o->data + b->o->buf_at[k];
  unsigned n = a->o->buf_len[k], len = in->a[k].len, at = 0;
  if (p->ptrs) {
    /* Described as text, one line per pointer: the first line that differs. */
    unsigned line = 0, m = b->o->buf_len[k];
    while (at < n && at < m && x[at] == y[at]) {
      if (x[at] == '\n') line = at + 1;
      at++;
    }
    unsigned ex = line, ey = line;
    while (ex < n && x[ex] != '\n') ex++;
    while (ey < m && y[ey] != '\n') ey++;
    fprintf(f, "  after the original:   "), fz_show_text(f, x + line, ex - line, 600), fprintf(f, "\n");
    fprintf(f, "  after the decompiled: "), fz_show_text(f, y + line, ey - line, 600), fprintf(f, "\n");
    return;
  }
  while (at < n && x[at] == y[at]) at++;
  if (at < FZ_GUARD) fprintf(f, "  %s differs at byte %d, before the buffer's start\n", p->name, (int)at - FZ_GUARD);
  else if (at >= FZ_GUARD + len) fprintf(f, "  %s differs at byte %u, past the buffer's end (%u bytes)\n", p->name, at - FZ_GUARD, len);
  if (FZ_ISCHAR(p->kind)) {
    fprintf(f, "  %s after the original:   ", p->name), fz_show_string(f, x + FZ_GUARD, len), fprintf(f, "\n");
    fprintf(f, "  %s after the decompiled: ", p->name), fz_show_string(f, y + FZ_GUARD, len), fprintf(f, "\n");
    if (at >= FZ_GUARD && at < FZ_GUARD + len) fprintf(f, "  first difference at byte %u: 0x%02x against 0x%02x\n", at - FZ_GUARD, x[at], y[at]);
    else fprintf(f, "  bytes %d..: original %02x %02x %02x %02x, decompiled %02x %02x %02x %02x\n", (int)at - FZ_GUARD, x[at], at + 1 < n ? x[at + 1] : 0, at + 2 < n ? x[at + 2] : 0, at + 3 < n ? x[at + 3] : 0, y[at], at + 1 < n ? y[at + 1] : 0, at + 2 < n ? y[at + 2] : 0, at + 3 < n ? y[at + 3] : 0);
    return;
  }
  int kind = p->kind == FZ_VOID ? FZ_UCHAR : p->kind, size = fz_size[kind];
  if (at >= FZ_GUARD && at < FZ_GUARD + len) {
    unsigned i = (at - FZ_GUARD) / size, from = i > 2 ? i - 2 : 0;
    fprintf(f, "  %s[%u] differs; elements from %u:\n", p->name, i, from);
    fprintf(f, "    original:   "), fz_show_elems(f, kind, x + FZ_GUARD, len, from, from + 8), fprintf(f, "\n");
    fprintf(f, "    decompiled: "), fz_show_elems(f, kind, y + FZ_GUARD, len, from, from + 8), fprintf(f, "\n");
  } else {
    fprintf(f, "    original:   %02x %02x %02x %02x\n", x[at], x[at + 1], x[at + 2], x[at + 3]);
    fprintf(f, "    decompiled: %02x %02x %02x %02x\n", y[at], y[at + 1], y[at + 2], y[at + 3]);
  }
}

static void fz_show_output(FILE *f, const char *who, const struct fz_result *r) {
  fprintf(f, "  %s printed %u bytes: ", who, r->output_len);
  fz_show_string(f, (const unsigned char *)r->output, r->output_len);
  fprintf(f, "\n");
}

static void fz_show_difference(FILE *f, const char *label, const struct fz_input *in, const struct fz_result *a, const struct fz_result *b) {
  fprintf(f, "input (%s):\n", fz_origins[in->origin & 3]);
  fz_show_input(f, in);
  fprintf(f, "the original "), fz_show_status(f, a);
  if (a->phase == 3 && !a->timeout) fprintf(f, ": "), fz_show_return(f, a);
  fprintf(f, "\nthe decompiled function "), fz_show_status(f, b);
  if (b->phase == 3 && !b->timeout) fprintf(f, ": "), fz_show_return(f, b);
  fprintf(f, "\n");
  if (!strcmp(label, "return_value") && FZ_ISFLOAT(FZ_RET) && !FZ_RET_PTR && fz_get_float(FZ_RET, &a->o->ret) == 0 && fz_get_float(FZ_RET, &b->o->ret) == 0)
    fprintf(f, "(only the sign of zero differs)\n");
  if (!strncmp(label, "buffer_", 7))
    for (int k = 0; k < FZ_NPARAMS; k++)
      if (fz_params[k].buffer && !fz_same_buffer(a->o, b->o, k)) fz_show_buffer_diff(f, in, a, b, k);
  if (!strcmp(label, "output") || a->output_len != b->output_len || memcmp(a->output, b->output, a->output_len))
    fz_show_output(f, "the original", a), fz_show_output(f, "the decompiled function", b);
}

/* ---- the modes ------------------------------------------------------------- */

static unsigned long long fz_hash_bytes(unsigned long long h, const unsigned char *p, unsigned n) {
  for (unsigned i = 0; i < n; i++) h = (h ^ p[i]) * 1099511628211ull;
  return (h ^ n) * 1099511628211ull;
}

static unsigned long long fz_hash_input(const struct fz_input *in) {
  unsigned long long h = 1469598103934665603ull;
  for (int k = 0; k < FZ_NPARAMS; k++) {
    const struct fz_arg *a = &in->a[k];
    if (fz_params[k].ptrs)
      for (unsigned j = 0; j < a->nsub; j++) h = fz_hash_bytes(h, a->sub[j].buf, a->sub[j].len);
    else if (fz_params[k].buffer) h = fz_hash_bytes(h, a->buf, a->len);
    else h = fz_hash_bytes(h, a->v.bytes, 16);
  }
  return h | 1;
}

#ifdef FZ_REC
/* A buffer the tests pass, read as the fuzzer's input: a const string up to its NUL, else fz_cap bytes. */
static void fz_record_buf(const struct fz_param *p, const unsigned char *from, struct fz_buf *b) {
  unsigned cap = FZ_ISCHAR(p->kind) && p->constant ? 4096 : fz_cap(p);
  b->buf = calloc(1, cap);
  unsigned got = from ? fz_peek(b->buf, from, cap) : 0;
  b->len = cap;
  if (FZ_ISCHAR(p->kind) && p->constant) {
    unsigned n = 0;
    while (n < got && n < cap - 1 && b->buf[n]) n++;
    b->buf[n] = 0;
    b->len = n + 1;
  }
}

/* The recorder: the tests' arguments, read as the fuzzer's inputs, appended to $FZ_SEEDS. */
static int fz_recorded;
static void fz_record(union fz_val *args) {
  const char *path = getenv("FZ_SEEDS");
  if (!path || fz_recorded++ >= 256) return;
  struct fz_input in;
  memset(&in, 0, sizeof in);
  for (int k = 0; k < FZ_NPARAMS; k++) {
    const struct fz_param *p = &fz_params[k];
    struct fz_arg *a = &in.a[k];
    if (!p->buffer) { a->v = args[k]; continue; }
    if (!args[k].p) { fz_free_input(&in); return; } /* NULL has no buffer to give */
    if (!p->ptrs) {
      struct fz_buf b;
      fz_record_buf(p, args[k].p, &b);
      a->len = b.len, a->buf = b.buf;
      continue;
    }
    /* An array of pointers: up to its first NULL or unreadable pointer; empty buffers after. */
    unsigned char *slots[FZ_PTRS];
    unsigned n = fz_peek(slots, args[k].p, sizeof slots) / 8;
    a->nsub = FZ_PTRS;
    a->sub = calloc(FZ_PTRS, sizeof *a->sub);
    int live = 1;
    for (unsigned j = 0; j < FZ_PTRS; j++) {
      unsigned char probe;
      live = live && j < n && slots[j] && fz_peek(&probe, slots[j], 1) == 1;
      fz_record_buf(p, live ? slots[j] : 0, &a->sub[j]);
    }
  }
  char *bytes = 0;
  size_t size = 0;
  FILE *m = open_memstream(&bytes, &size);
  fz_write_input(m, &in);
  fclose(m);
  int fd = open(path, O_WRONLY | O_APPEND | O_CREAT, 0644);
  if (fd >= 0) {
    if (write(fd, bytes, size) < 0) perror(path);
    close(fd);
  }
  free(bytes);
  fz_free_input(&in);
}
#endif

#ifdef FZ_SAN
/* A report's first lines are enough: no symbolizer (a process per report) and no stack trace. */
const char *__asan_default_options(void) { return "exitcode=213:detect_leaks=0:allocator_may_return_null=1:handle_abort=0:detect_odr_violation=0:print_summary=0:symbolize=0:malloc_context_size=0"; }
const char *__ubsan_default_options(void) { return "exitcode=213:halt_on_error=1:print_stacktrace=0:print_summary=0:symbolize=0"; }

/* A sanitizer report's kind: "signed integer overflow", "heap-buffer-overflow". */
static void fz_san_kind(const char *out, char *kind, size_t n) {
  const char *p;
  size_t k = 0;
  if ((p = strstr(out, "runtime error: "))) {
    p += 15;
    int quoted = 0;
    for (; *p && *p != '\n' && *p != ':' && *p != ';' && k + 1 < n; p++) {
      if (*p == '\'') { quoted = !quoted; continue; }
      if (quoted || (*p == '-' && p[1] >= '0' && p[1] <= '9')) continue;
      if (*p >= '0' && *p <= '9') {
        if (k == 0 || kind[k - 1] != 'N') kind[k++] = 'N';
        continue;
      }
      if (*p == ' ' && (k == 0 || kind[k - 1] == ' ')) continue;
      kind[k++] = *p;
    }
    while (k && kind[k - 1] == ' ') k--;
  } else if ((p = strstr(out, "AddressSanitizer: "))) {
    p += 18;
    for (; *p && *p != '\n' && strncmp(p, " on ", 4) && strncmp(p, " (", 2) && k + 1 < n; p++) kind[k++] = *p;
  }
  kind[k] = 0;
  if (!k) snprintf(kind, n, "other");
}

/*
 * Runs batch[from..n) through the original in one child, each call with a CPU time limit;
 * the child notes in *at the input it is calling. Each call in a fresh process would cost
 * an ASan fork (about 3 ms); a function whose calls change its globals is skipped by the
 * comparison anyway, except for a buffer it returns: a call that reads such a buffer
 * before it writes it (`strcat` without a reset) sees what earlier calls left there.
 */
static void fz_san_batch(struct fz_input *batch, int from, int n, long ms, int err, volatile int *at) {
  dup2(fz_devnull, 0);
  dup2(err, 1), dup2(err, 2);
  close_range(3, ~0u, 0);
  for (int i = from; i < n; i++) {
    union fz_val args[FZ_NPARAMS + 1], ret;
    *at = i;
    if (ftruncate(1, 0) == 0) lseek(1, 0, SEEK_SET);
    fz_args(&batch[i], 1, args);
    fz_limit(ms);
    fz_call(0, args, &ret);
    fz_limit(0);
  }
  *at = n;
  fflush(0);
  _exit(0);
}

enum { FZ_KEPT, FZ_SANITIZED, FZ_TIMEOUT };

int main(int argc, char **argv) {
  if (argc < 7) { fprintf(stderr, "usage: %s <seeds> <kept inputs out> <inputs> <ms per call> <seconds> <rng seed>\n", argv[0]); return 2; }
  int want = atoi(argv[3]);
  long ms = atol(argv[4]);
  double deadline = fz_now() + atof(argv[5]);
  fz_state ^= strtoull(argv[6], 0, 10);
  fz_devnull = open("/dev/null", O_RDWR);
  FILE *seeds = fopen(argv[1], "rb"), *kept = fopen(argv[2], "wb");
  volatile int *at = (volatile int *)fz_shared();
  int err = memfd_create("fz", 0);
  struct fz_input *pool = calloc(want + 1, sizeof *pool), batch[32];
  int verdict[32];
  int npool = 0, nseeds = 0, generated = 0, accepted = 0, timeouts = 0, sanitized = 0, dupes = 0, edges = 0, attempts = 0;
  struct { char kind[96]; int count; char example[240]; } kinds[32];
  int nkinds = 0;
  unsigned long long *seen = calloc(1 << 14, sizeof *seen);
  char *report = malloc(65537);
  while (generated < want && attempts < 20 * want && fz_now() < deadline) {
    /* A batch of new inputs: the seeds first, then boundary values, then mutations and random ones. */
    int nb = 0;
    while (nb < 32 && generated < want && attempts++ < 20 * want) {
      struct fz_input *in = &batch[nb];
      memset(in, 0, sizeof *in);
      if (seeds && fz_read_input(seeds, in)) in->origin = 0;
      else if (seeds) { fclose(seeds); seeds = 0; continue; }
      else if (edges++ < 96 && generated < want / 4) in->origin = 1, fz_gen_input(in, 1);
      else if (npool && fz_below(2)) { fz_copy_input(in, &pool[fz_below(nseeds ? nseeds : npool)]); in->origin = 2; fz_mutate(in); }
      else in->origin = 3, fz_gen_input(in, 0);
      unsigned long long h = fz_hash_input(in);
      unsigned slot = h & ((1 << 14) - 1);
      while (seen[slot] && seen[slot] != h) slot = (slot + 1) & ((1 << 14) - 1);
      if (seen[slot]) { dupes++; fz_free_input(in); continue; }
      seen[slot] = h;
      generated++;
      verdict[nb++] = FZ_KEPT;
    }
    if (!nb) break;
    /* Run it; a child that dies leaves its input's verdict, and the rest go to a new child. */
    for (int from = 0; from < nb;) {
      fflush(0);
      int pid = fork();
      if (pid < 0) { perror("fork"); return 2; }
      if (pid == 0) fz_san_batch(batch, from, nb, ms, err, at);
      int status = 0;
      while (waitpid(pid, &status, 0) < 0) {}
      int i = *at;
      if (i >= nb) break;
      if (WIFSIGNALED(status) && (WTERMSIG(status) == SIGPROF || WTERMSIG(status) == SIGALRM)) {
        verdict[i] = FZ_TIMEOUT;
        timeouts++;
        fz_small = timeouts >= 12 ? 8 : timeouts >= 6 ? 24 : timeouts >= 3 ? 256 : 0;
      } else if (WIFEXITED(status) && WEXITSTATUS(status) == FZ_SANEXIT) {
        verdict[i] = FZ_SANITIZED;
        sanitized++;
        long len = pread(err, report, 65536, 0);
        report[len > 0 ? len : 0] = 0;
        char kind[96];
        fz_san_kind(report, kind, sizeof kind);
        int k = 0;
        while (k < nkinds && strcmp(kinds[k].kind, kind)) k++;
        if (k == nkinds && nkinds < 32) {
          nkinds++;
          snprintf(kinds[k].kind, sizeof kinds[k].kind, "%s", kind);
          kinds[k].count = 0;
          const char *line = strstr(report, "runtime error: ");
          if (!line) line = strstr(report, "ERROR: ");
          snprintf(kinds[k].example, sizeof kinds[k].example, "%.*s", line ? (int)strcspn(line, "\n") : 0, line ? line : "");
        }
        if (k < nkinds) kinds[k].count++;
      }
      /* Any other end (an exit or abort of the function's own) is its behaviour: the comparison checks it. */
      from = i + 1;
    }
    for (int i = 0; i < nb; i++) {
      struct fz_input *in = &batch[i];
      if (verdict[i] == FZ_KEPT) {
        accepted++;
        fz_write_input(kept, in);
        if (in->origin == 0) nseeds++;
        /* Mutations start from the seeds, or from kept inputs when the tests gave none. */
        if (npool < want && (in->origin == 0 || !nseeds)) { pool[npool++] = *in; continue; }
      }
      fz_free_input(in);
    }
  }
  fclose(kept);
  printf("FZ generated %d kept %d timeout %d sanitizer %d seeds %d duplicates %d\n", generated, accepted, timeouts, sanitized, nseeds, dupes);
  for (int i = 0; i < nkinds; i++) printf("FZ san %d %s\t%s\n", kinds[i].count, kinds[i].kind, kinds[i].example);
  return 0;
}
#endif

#ifdef FZ_DIFF
/* Whether an input holds a NaN or an infinity, in a floating-point argument or buffer. */
static int fz_has_nan(const struct fz_input *in) {
  for (int k = 0; k < FZ_NPARAMS; k++) {
    const struct fz_param *p = &fz_params[k];
    if (!FZ_ISFLOAT(p->kind)) continue;
    if (!p->buffer) {
      double x = fz_get_float(p->kind, &in->a[k].v);
      if (x != x || x - x != 0) return 1;
      continue;
    }
    for (unsigned j = 0; j < (p->ptrs ? in->a[k].nsub : 1); j++) {
      const unsigned char *b = p->ptrs ? in->a[k].sub[j].buf : in->a[k].buf;
      unsigned len = p->ptrs ? in->a[k].sub[j].len : in->a[k].len;
      for (unsigned i = 0; i + fz_size[p->kind] <= len; i += fz_size[p->kind]) {
        union fz_val v;
        memset(&v, 0, sizeof v);
        memcpy(&v, b + i, fz_size[p->kind]);
        double x = fz_get_float(p->kind, &v);
        if (x != x || x - x != 0) return 1;
      }
    }
  }
  return 0;
}

int main(int argc, char **argv) {
  if (argc < 5) { fprintf(stderr, "usage: %s <inputs> <ms per call> <seconds> <examples>\n", argv[0]); return 2; }
  FILE *inputs = fopen(argv[1], "rb");
  long ms = atol(argv[2]);
  double deadline = fz_now() + atof(argv[3]);
  int examples = atoi(argv[4]);
  if (!inputs) { perror(argv[1]); return 2; }
  fz_devnull = open("/dev/null", O_RDWR);
  struct fz_out *oa = fz_shared(), *ob = fz_shared(), *oc = fz_shared();
  int fa = memfd_create("fz-a", 0), fb = memfd_create("fz-b", 0), fc = memfd_create("fz-c", 0);
  struct fz_result a = { 0 }, b = { 0 }, c = { 0 };
  int total = 0, same = 0, unstable = 0, orig_timeout = 0, globals = 0, diverged = 0, shown = 0, nans = 0;
  struct { char label[64]; int count; } labels[32];
  int nlabels = 0;
  struct fz_input in;
  char label[64], alt[64];
  while (fz_now() < deadline && fz_read_input(inputs, &in)) {
    total++;
    fz_run(0, &in, ms, oa, fa, &a);
    fz_ret_extent = a.phase == 3 ? oa->ret_extent : 0;
    if (a.timeout) { orig_timeout++; fz_free_input(&in); continue; }
    if (oa->writes_globals) globals++;
    if (getenv("FZ_SHOW")) {
      printf("input %d (%s):\n", total, fz_origins[in.origin & 3]);
      fz_show_input(stdout, &in);
      printf("the original "), fz_show_status(stdout, &a);
      if (a.phase == 3) printf(": "), fz_show_return(stdout, &a);
      printf("\n");
    }
    fz_run(2, &in, ms, ob, fb, &b);
    if (b.timeout) fz_run(2, &in, 5000, ob, fb, &b);
    /* Recursion the original survives can still exhaust the stack in a build whose frames are larger: such a crash goes away with eight times the stack. */
    else if (a.phase == 3 && WIFSIGNALED(b.status) && WTERMSIG(b.status) == SIGSEGV) {
      fz_stack = 64 << 20;
      fz_run(2, &in, ms, ob, fb, &b);
      fz_stack = 0;
    }
    if (!*fz_difference(&a, &b, label, sizeof label)) { same++; fz_free_input(&in); continue; }
    /* The second build of the original decides whether the input's result is defined. */
    fz_run(1, &in, b.timeout ? 5000 : ms, oc, fc, &c);
    if (*fz_difference(&a, &c, alt, sizeof alt)) { unstable++; fz_free_input(&in); continue; }
    diverged++;
    nans += fz_has_nan(&in);
    int i = 0;
    while (i < nlabels && strcmp(labels[i].label, label)) i++;
    if (i == nlabels && nlabels < 32) snprintf(labels[nlabels].label, 64, "%s", label), labels[nlabels++].count = 0;
    if (i < nlabels) labels[i].count++;
    if (shown < examples) {
      shown++;
      printf("FZ example %s\n", label);
      fz_show_difference(stdout, label, &in, &a, &b);
      printf("FZ end\n");
    }
    fz_free_input(&in);
  }
  printf("FZ inputs %d same %d diverged %d unstable %d orig_timeout %d writes_globals %d nan %d\n", total, same, diverged, unstable, orig_timeout, globals, nans);
  for (int i = 0; i < nlabels; i++) printf("FZ label %s %d\n", labels[i].label, labels[i].count);
  return 0;
}
#endif
