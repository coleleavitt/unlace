#!/usr/bin/env python3
"""Generate the checked-in nonlinear MBA table read by the mbaoracle option.

Writes crates/unlace-bandb-base/src/p3_dataflow/mbaoracle_table.toml. Each entry maps the
value fingerprint of a small expression over n leaves (x0..x{n-1}) to the cheapest expression
found with that function. The fingerprint is the one in mbaoracle.rs: the 2^n 0/1 points, then
16 full-width probes from a fixed splitmix64 sequence, hashed to one u64 with FNV-1a. Any
mismatch with the Rust side only makes lookups miss; every hit is still checked by the
rewrite's own gates (op count, random agreement, bit-serial proof or exhaustive check).

Usage: python3 -I tools/mba_oracle_gen.py [--max-ops N] [--out PATH]
"""
import argparse
import os
import random
import sys

M = (1 << 64) - 1
PROBE_SEED = 0x9E3779B97F4A7C15
PROBE_COUNT = 16
FNV_OFFSET = 0xCBF29CE484222325
FNV_PRIME = 0x100000001B3
MIN_LEAVES, MAX_LEAVES = 4, 6


def ev(e, lv):
    t = e[0]
    if t == 'L':
        return lv[e[1]]
    if t == 'C':
        return e[1] & M
    if t == '~':
        return ~ev(e[1], lv) & M
    if t == 'neg':
        return -ev(e[1], lv) & M
    if t == '*':
        return (ev(e[1], lv) * e[2]) & M
    a = ev(e[1], lv)
    b = ev(e[2], lv)
    if t == '+':
        return (a + b) & M
    if t == '-':
        return (a - b) & M
    if t == '^':
        return a ^ b
    if t == '&':
        return a & b
    if t == '|':
        return a | b
    raise ValueError(t)


def splitmix(state):
    state = (state + 0x9E3779B97F4A7C15) & M
    z = state
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & M
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & M
    return z ^ (z >> 31), state


def fingerprint(e, n):
    out = []
    for p in range(1 << n):
        out.append(ev(e, [(p >> i) & 1 for i in range(n)]))
    st = PROBE_SEED
    for _ in range(PROBE_COUNT):
        lv = []
        for _ in range(n):
            v, st = splitmix(st)
            lv.append(v & M)
        out.append(ev(e, lv))
    return out


def key_of(fp):
    h = FNV_OFFSET
    for v in fp:
        h ^= v
        h = (h * FNV_PRIME) & M
    return h


def ops(e):
    t = e[0]
    if t in ('L', 'C'):
        return 0
    if t in ('~', 'neg', '*'):
        return 1 + ops(e[1])
    return 1 + ops(e[1]) + ops(e[2])


def leaves(e, acc):
    if e[0] == 'L':
        acc.add(e[1])
    elif e[0] in ('C',):
        pass
    elif e[0] in ('~', 'neg', '*'):
        leaves(e[1], acc)
    else:
        leaves(e[1], acc)
        leaves(e[2], acc)
    return acc


def sx(e):
    t = e[0]
    if t == 'L':
        return 'x%d' % e[1]
    if t == 'C':
        return str(e[1])
    if t == '~':
        return '(~ %s)' % sx(e[1])
    if t == 'neg':
        return '(-u %s)' % sx(e[1])
    if t == '*':
        return '(* %s %d)' % (sx(e[1]), e[2])
    return '(%s %s %s)' % (t, sx(e[1]), sx(e[2]))


def parse_sx(src):
    toks = src.replace('(', ' ( ').replace(')', ' ) ').split()
    pos = [0]

    def take():
        t = toks[pos[0]]
        pos[0] += 1
        return t

    def at():
        t = take()
        if t != '(':
            if t.startswith('x'):
                return ('L', int(t[1:]))
            return ('C', int(t))
        op = take()
        if op == '~':
            e = ('~', at())
        elif op == '-u':
            e = ('neg', at())
        elif op == '*':
            a = at()
            e = ('*', a, int(take()))
        else:
            a = at()
            b = at()
            e = (op, a, b)
        assert take() == ')'
        return e

    e = at()
    assert pos[0] == len(toks)
    return e


def enumerate_n(n, max_ops):
    """Bottom-up enumeration over n leaves, one representative per fingerprint."""
    seen = set()
    by_ops = [[] for _ in range(max_ops + 1)]

    def add(e, k):
        kk = key_of(fingerprint(e, n))
        if kk not in seen:
            seen.add(kk)
            by_ops[k].append(e)

    for i in range(n):
        add(('L', i), 0)
    for k in range(1, max_ops + 1):
        for a in list(by_ops[k - 1]):
            add(('~', a), k)
            add(('neg', a), k)
            add(('*', a, 2), k)
        for i in range(k):
            j = k - 1 - i
            for a in list(by_ops[i]):
                for b in list(by_ops[j]):
                    for op in ('+', '-', '^', '&', '|'):
                        add((op, a, b), k)
        print('n=%d ops=%d reps=%d' % (n, k, len(by_ops[k])), file=sys.stderr)
    return by_ops


def rand_expr(rng, n, budget):
    """A random tree of exactly `budget` ops over n leaves (leaves drawn uniformly)."""
    if budget == 0:
        return ('L', rng.randrange(n))
    if rng.random() < 0.2:
        kind = rng.choice(['~', 'neg', '*'])
        a = rand_expr(rng, n, budget - 1)
        return ('*', a, 2) if kind == '*' else (kind, a)
    left = rng.randrange(budget)
    a = rand_expr(rng, n, left)
    b = rand_expr(rng, n, budget - 1 - left)
    return (rng.choice(['+', '-', '^', '&', '|']), a, b)


def sample_n(n, max_ops, count, seed, cap):
    """Random sampling for n leaves too wide to enumerate. One representative per fingerprint,
    the cheapest seen; the cap keeps the cheapest entries so the checked-in table stays small."""
    rng = random.Random(seed)
    best = {}
    for _ in range(count):
        k = rng.randint(n - 1, max_ops)
        e = rand_expr(rng, n, k)
        if len(leaves(e, set())) != n:
            continue
        kk = key_of(fingerprint(e, n))
        cur = best.get(kk)
        if cur is None or ops(e) < cur[1]:
            best[kk] = (e, ops(e))
    picked = sorted(best.items(), key=lambda kv: (kv[1][1], kv[0]))[:cap]
    print('n=%d sampled: %d unique, kept %d' % (n, len(best), len(picked)), file=sys.stderr)
    return [(k_ops, e) for _, (e, k_ops) in picked]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--max-ops', type=int, default=3)
    ap.add_argument('--sample', type=int, default=0,
                    help='random draws for each n above MIN_LEAVES (0: skip those n)')
    ap.add_argument('--sample-ops', type=int, default=5)
    ap.add_argument('--sample-cap', type=int, default=20000)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--out', default=os.path.join(
        os.path.dirname(os.path.abspath(__file__)), '..', 'crates', 'unlace-bandb-base',
        'src', 'p3_dataflow', 'mbaoracle_table.toml'))
    args = ap.parse_args()
    rows = []
    for n in range(MIN_LEAVES, MAX_LEAVES + 1):
        if n == MIN_LEAVES:
            by_ops = enumerate_n(n, args.max_ops)
            cands = [(k, e) for k, exprs in enumerate(by_ops) for e in exprs]
        elif args.sample:
            cands = sample_n(n, args.sample_ops, args.sample, args.seed + n, args.sample_cap)
        else:
            continue
        for k, e in cands:
            if len(leaves(e, set())) != n or k < n - 1:
                continue
            # Round-trip check: the text must read back to the same tree.
            back = parse_sx(sx(e))
            assert back == e, (back, e)
            rows.append((n, key_of(fingerprint(e, n)), sx(e), k))
    rows.sort()
    with open(args.out, 'w') as f:
        f.write('# Generated by tools/mba_oracle_gen.py. Do not edit by hand.\n')
        f.write('# n: leaves x0..x(n-1); key: fingerprint key (mbaoracle.rs); expr: simplest form found.\n')
        for n, kk, text, k in rows:
            f.write('\n[[entry]]\nn = %d\nkey = "0x%016x"\nexpr = "%s"\n' % (n, kk, text))
    print('wrote %d entries to %s' % (len(rows), args.out), file=sys.stderr)


if __name__ == '__main__':
    main()
