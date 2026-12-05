#!/usr/bin/env python3
"""Readability measure: unlace vs IDA on a fixed sample of functions that pass in both.

  readab.py sample OUT.tsv [--gcc N] [--llvm N]   pick the sample (deterministic) from the base results
  readab.py collect SAMPLE.tsv UNLACE_BIN OUT.json  decompile each function; pair it with IDA's C
  readab.py score OUT.json [--top K]               proxy metrics, totals and per-function ratios
  readab.py cmp A.json B.json                      per-metric before/after over the same sample

The proxy counts what a reader pays for: lines, gotos, casts, compiler-named temporaries, CONCAT/SUB helper
calls, union/pointer-reinterpretation idioms, and bool/int-width noise. Lower is better; the score is
reported for unlace and for IDA on the same functions, and as the unlace/IDA ratio.
"""
import json, os, re, subprocess, sys, hashlib
from concurrent.futures import ThreadPoolExecutor

H = os.path.expanduser("~")
DS = H + "/.cache/theseus/datasets"
SCR = "/home/cole/.prime/agent/session-artifacts/01a230b0-5d4d-729a-93bd-e68785d2b8c9/scratchpad"
SPECS = os.environ.get("UNLACE_SPECS", "/home/cole/RustProjects/active/unlace-theseus/specs")


def load_jsonl(p):
    return [json.loads(l) for l in open(p) if l.strip()]


def sample(out, n_gcc=200, n_llvm=100):
    alltor = {}
    for l in open(SCR + "/alltorture.tsv"):
        i, b, a = l.rstrip("\n").split("\t")
        alltor[i] = (b, a)
    rows = []
    for ds, short, n in (("gcc_torture", "gcc", n_gcc), ("llvm_singlesource", "llvm", n_llvm)):
        base = {d["id"]: d["status"] for d in load_jsonl(f"{H}/results/base-{ds}.jsonl")}
        ida = {d["id"]: d["status"] for d in load_jsonl(f"{SCR}/torture-measure/ida_{short}.jsonl")}
        ok = []
        for k, st in base.items():
            if st == "pass" and ida.get(k) == "pass" and k in alltor:
                b, a = alltor[k]
                refs = f"{DS}/{ds}/refs/{os.path.basename(b)}.ida.json"
                try:
                    c = json.load(open(refs)).get(a)
                except Exception:
                    c = None
                # a function worth comparing: IDA's C has a body of at least 6 lines
                if c and c.count("\n") >= 7:
                    ok.append((hashlib.md5(k.encode()).hexdigest(), k, b, a))
        ok.sort()
        # stratify: every (compiler, opt) cell gets a share, by walking the hash order round-robin
        cells = {}
        for h, k, b, a in ok:
            m = re.search(r"-(gcc|clang)-(O\d)/", k)
            cells.setdefault(m.groups() if m else ("?", "?"), []).append((k, b, a))
        picked = []
        while len(picked) < n and any(cells.values()):
            for key in sorted(cells):
                if cells[key] and len(picked) < n:
                    picked.append(cells[key].pop(0))
        rows += picked
    with open(out, "w") as f:
        for k, b, a in sorted(rows):
            f.write(f"{k}\t{b}\t{a}\n")
    print(len(rows), "functions ->", out)


_ida_cache = {}


def ida_refs(path):
    if path not in _ida_cache:
        try:
            _ida_cache[path] = json.load(open(path))
        except Exception:
            _ida_cache[path] = {}
    return _ida_cache[path]


def strip_unlace(text):
    """The function body as printed, without the banner comment lines before the signature."""
    lines = text.splitlines()
    return "\n".join(lines).strip("\n")


def collect(sample_tsv, binary, out, options=()):
    rows = [l.rstrip("\n").split("\t") for l in open(sample_tsv) if l.strip()]

    def one(r):
        k, b, a = r
        try:
            p = subprocess.run([binary, "decompile", b, "--addr", a, "--sleighpath", SPECS, *options], capture_output=True, text=True, timeout=120)
            u = p.stdout
        except Exception as e:
            u = ""
        ds = k.split("/")[0]
        ida = ida_refs(f"{DS}/{ds}/refs/{os.path.basename(b)}.ida.json").get(a, "")
        return k, {"unlace": strip_unlace(u), "ida": ida, "bin": b, "addr": a}

    with ThreadPoolExecutor(48) as ex:
        res = dict(ex.map(one, rows))
    json.dump(res, open(out, "w"))
    print(len(res), "pairs ->", out)


KW = {"if", "while", "for", "switch", "return", "sizeof", "do", "else", "case", "defined", "typeof", "__asm__", "asm"}
TYPE_WORDS = r"(?:unsigned|signed|const|volatile|struct|union|enum|long|short|int|char|float|double|void|bool|_Bool|__int8|__int16|__int32|__int64|__int128|_BYTE|_WORD|_DWORD|_QWORD|_OWORD|__m128i?|__m128d|[A-Za-z_]\w*_t|undefined\d*|xunknown\d+|uint\d*|int\d+|float\d+|ulong|uchar|ushort|uint|byte|word|dword|qword|code|__fastcall|__cdecl|__noreturn|BOOL|_BOOL[1248]|u?int128)"
CAST_RE = re.compile(r"\(\s*(?:" + TYPE_WORDS + r"(?:\s+" + TYPE_WORDS + r")*)\s*(?:\*\s*(?:const\s*)?)*\)\s*(?=[\w(*&~!\-+\"'])")
# a call whose callee is a pointer-typed cast: (*(T (*)(...))x)(...)
FNPTR_CAST_RE = re.compile(r"\(\s*\*\s*\)\s*\(")
# compiler-named temporaries: IDA's v12, a1, a2, qword_..., dword_...; unlace's v12, a0, uVar, local_
TEMP_RE = re.compile(r"\b(?:v\d+|a\d+|[a-z]Var\d+|local_[0-9a-f]+|lVar\d+|tmp\d+|var_\d+|param_\d+)\b")
DAT_RE = re.compile(r"\b(?:dat|byte|word|dword|qword|off|unk|flt|dbl|xmmword|stru)_[0-9A-Fa-f]+\b")
HELPER_RE = re.compile(r"\b(?:CONCAT\d+|SUB\d+|SUBx\d+|ZEXT\d+|SEXT\d+|[LH]O(?:BYTE|WORD|DWORD|QWORD)|[LH]IBYTE|HIWORD|HIDWORD|LOWORD|LODWORD|BYTE\d|WORD\d|DWORD\d|SBYTE\d|SWORD\d|SDWORD\d|__PAIR\d+__|__SPAIR\d+__|COERCE_\w+|MEMORY\[|_mm\w+|__builtin_\w+|CARRY\d|SCARRY\d|OVERFLOW\d|PIECE\d|SLOWORD|ROL\d|ROR\d|__ROL\w+__|__ROR\w+__|__CFADD__|__CFSHL__|__OFADD__|__OFSUB__|__OFSHL__|NEG\d|ABS\d|__readfsqword|__readfsdword|__readgsqword|BYTE_HIGH|dumb_)\b")
# reinterpretation idioms: *(T *)&x, *(T *)ptr_to_other_type, unions
REINTERP_RE = re.compile(r"\*\s*\(\s*(?:" + TYPE_WORDS + r"(?:\s+" + TYPE_WORDS + r")*)\s*\*+\s*\)\s*&|\bunion\b|\.overflow_arg_area|\.reg_save_area|\.[a-z]+\d*_(?:lo|hi)\b")
# ints of the wrong shape for a boolean test: != 0 / == 0 compared on a comparison result, !! idioms, & 0xff masks
MASK_RE = re.compile(r"&\s*0x(?:ff|ffff|ffffffff)\b|&\s*(?:0xff|255)\b")
NOISE_RE = re.compile(r"\(\s*(?:" + TYPE_WORDS + r"(?:\s+" + TYPE_WORDS + r")*)\s*\)\s*\(?\s*[-\d]")


OPC = [
    ("<<", "shift"), (">>", "shift"), ("<=", "cmp"), (">=", "cmp"), ("==", "cmp"), ("!=", "cmp"), ("&&", "logic"), ("||", "logic"),
    ("<", "cmp"), (">", "cmp"), ("+", "arith"), ("-", "arith"), ("*", "arith"), ("/", "arith"), ("%", "arith"),
    ("&", "band"), ("|", "bor"), ("^", "bor"),
]
TOK = re.compile(r"0[xX][0-9a-fA-F]+[uUlL]*|\d+[uUlL.\w]*|[A-Za-z_]\w*|<<=|>>=|<<|>>|<=|>=|==|!=|&&|\|\||->|\+\+|--|[-+*/%&|^<>=!~?:;,()\[\]{}.]")
BAD_PAIRS = {frozenset(p) for p in [("arith", "shift"), ("arith", "band"), ("arith", "bor"), ("shift", "band"), ("shift", "bor"), ("band", "bor"), ("band", "cmp"), ("bor", "cmp"), ("shift", "cmp"), ("logic",)]}


def unparenthesized_mixes(code):
    """Expressions that rely on C precedence between arithmetic, shifts and bit operators (IDA parenthesizes them)."""
    n = 0
    for line in code.splitlines():
        toks = TOK.findall(line)
        stack = [set()]
        prev = ""
        for t in toks:
            if t in "([":
                stack.append(set())
            elif t in ")]":
                s = stack.pop() if len(stack) > 1 else set()
                n += mixed(s)
                if not stack:
                    stack = [set()]
            elif t in (";", ",", "?", ":", "{", "}") or t.endswith("=") and t not in ("==", "!=", "<=", ">="):
                n += mixed(stack[-1])
                stack[-1] = set()
            else:
                binary = bool(re.match(r"[\w)\]]", prev)) and prev not in ("return", "else", "case", "sizeof")
                for op, cls in OPC:
                    if t == op and binary:
                        stack[-1].add(cls)
                        break
            prev = t
        for s in stack:
            n += mixed(s)
    return n


def mixed(s):
    s = set(s)
    cnt = 0
    if "arith" in s and ("shift" in s or "band" in s or "bor" in s):
        cnt += 1
    if "shift" in s and ("band" in s or "bor" in s):
        cnt += 1
    if "band" in s and "bor" in s:
        cnt += 1
    if ("band" in s or "bor" in s) and "cmp" in s:
        cnt += 1
    if "logic" in s and len(s) > 1 and False:
        cnt += 0
    return cnt


def hex_noise(code):
    """Hex literals of a size a reader would count in decimal (not masks, not addresses)."""
    n = 0
    for m in re.finditer(r"(?<![\w.])0[xX]([0-9a-fA-F]+)[uUlL]*\b", code):
        v = int(m.group(1), 16)
        if v < 10 or v >= 0x10000:
            continue
        if (v + 1) & v == 0:  # 0xff, 0xffff: a mask
            continue
        before = code[max(0, m.start() - 4) : m.start()]
        after = code[m.end() : m.end() + 4]
        if re.search(r"[&|^~]\s*$", before) or re.match(r"\s*[&|^]", after):
            continue
        n += 1
    return n


def body_of(text):
    """Lines of code: from the signature on, without blank lines and pure-comment lines."""
    out = []
    for l in text.splitlines():
        s = l.strip()
        if not s or s.startswith("//") or s.startswith("/*"):
            continue
        out.append(l)
    return out


def metrics(text):
    lines = body_of(text)
    code = "\n".join(re.sub(r"//.*$", "", l) for l in lines)
    code = re.sub(r"\"(?:[^\"\\]|\\.)*\"", '""', code)
    decl_lines = sum(1 for l in lines if re.match(r"^\s*(?:" + TYPE_WORDS + r"(?:\s+" + TYPE_WORDS + r")*)[\s*]+[\w\[\]]+(?:\s*\[[^\]]*\])?\s*;", re.sub(r"//.*$", "", l)))
    m = {
        "lines": len(lines),
        "stmts": code.count(";"),
        "gotos": len(re.findall(r"\bgoto\b", code)),
        "labels": len(re.findall(r"^\s*\w+:\s*$", code, re.M)),
        "casts": len(CAST_RE.findall(code)),
        "temps": len(set(TEMP_RE.findall(code))),
        "helpers": len(HELPER_RE.findall(code)),
        "reinterp": len(REINTERP_RE.findall(code)),
        "derefs_addr": len(re.findall(r"\*\s*\(\s*[^()]*\*\s*\)\s*(?:&\s*)?[\w(]", code)),
        "decls": decl_lines,
        "yoda": len(re.findall(r"(?<![\w.)\]])(?:0[xX][0-9a-fA-F]+|\d+)[uUlL]*\s*(?:<=|>=|<|>)\s*[\w(*&-]", code)),
        "negadd": len(re.findall(r"[+]\s*-\s*(?:0[xX][0-9a-fA-F]+|\d)", code)),
        "prec": unparenthesized_mixes(code),
        "hexnoise": hex_noise(code),
        "narr": sum(1 for l in lines if re.search(r"\S.*//\s*(?:no-return|branch-flip|return-dupe|tail-call|early-return|jump-as-call|ternary)\b", l)),
        "regcmt": sum(1 for l in lines if re.search(r"//\s*(?:[a-z]+\d*[a-z]*\s*\|\s*)+", l)),
        "depth": max((l.count("(") for l in code.splitlines()), default=0),
        "toklen": len(re.findall(r"\w+|[^\s\w]", code)),
    }
    return m


KEYS = ["lines", "stmts", "gotos", "casts", "temps", "helpers", "reinterp", "derefs_addr", "decls", "toklen", "yoda", "negadd", "prec", "hexnoise", "regcmt", "narr"]
# the one number: a weighted sum of what makes C hard to read
W = {"lines": 1.0, "gotos": 4.0, "casts": 1.5, "temps": 0.5, "helpers": 3.0, "reinterp": 3.0, "derefs_addr": 1.0, "yoda": 1.0, "negadd": 1.0, "prec": 1.0, "hexnoise": 0.5, "regcmt": 0.5, "narr": 0.5}


def score(m):
    return sum(W[k] * m[k] for k in W)


def score_file(path, top=0):
    d = json.load(open(path))
    tot = {"unlace": {k: 0 for k in KEYS}, "ida": {k: 0 for k in KEYS}}
    per = []
    worse = 0
    n = 0
    for k, v in d.items():
        if not v["unlace"] or not v["ida"]:
            continue
        mu, mi = metrics(v["unlace"]), metrics(v["ida"])
        for key in KEYS:
            tot["unlace"][key] += mu[key]
            tot["ida"][key] += mi[key]
        su, si = score(mu), score(mi)
        per.append((su / max(si, 1.0), k, su, si))
        worse += su > si * 1.15
        n += 1
    print(f"{path}: {n} pairs; unlace worse than IDA (score >1.15x) in {worse}")
    # per function, so a few huge outliers cannot carry a total: functions where unlace spends more / less than IDA
    loss = {k: 0 for k in KEYS}
    win = {k: 0 for k in KEYS}
    for v in d.values():
        if not v["unlace"] or not v["ida"]:
            continue
        mu, mi = metrics(v["unlace"]), metrics(v["ida"])
        for k in KEYS:
            loss[k] += mu[k] > mi[k]
            win[k] += mu[k] < mi[k]
    print(f"{'metric':12} {'unlace':>8} {'ida':>8} {'ratio':>6} {'worse':>6} {'better':>6}  (functions)")
    for key in KEYS:
        u, i = tot["unlace"][key], tot["ida"][key]
        print(f"{key:12} {u:8d} {i:8d} {u / max(i, 1):6.2f} {loss[key]:6d} {win[key]:6d}")
    su = sum(p[2] for p in per)
    si = sum(p[3] for p in per)
    print(f"{'SCORE':12} {su:8.0f} {si:8.0f} {su / si:6.2f}")
    if top:
        per.sort(reverse=True)
        for r, k, su, si in per[:top]:
            print(f"  {r:5.2f} {su:6.0f} {si:6.0f} {k}")
    return tot, su, si, worse, n


def cmp(a, b):
    ta, sa, ia, wa, na = score_file(a)
    tb, sb, ib, wb, nb = score_file(b)
    print("\nbefore -> after (unlace)")
    for key in KEYS:
        print(f"{key:12} {ta['unlace'][key]:8d} -> {tb['unlace'][key]:8d}")
    print(f"{'SCORE':12} {sa:8.0f} -> {sb:8.0f}  ({(sb - sa) / sa * 100:+.1f}%)  ratio vs IDA {sa / ia:.2f} -> {sb / ib:.2f}; worse-than-IDA {wa} -> {wb}")


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[0] == "sample":
        g = int(a[a.index("--gcc") + 1]) if "--gcc" in a else 200
        l = int(a[a.index("--llvm") + 1]) if "--llvm" in a else 100
        sample(a[1], g, l)
    elif a[0] == "collect":
        opts = []
        for i, x in enumerate(a):
            if x == "--option":
                opts += ["--option", a[i + 1], a[i + 2]]
        collect(a[1], a[2], a[3], opts)
    elif a[0] == "score":
        score_file(a[1], int(a[a.index("--top") + 1]) if "--top" in a else 0)
    elif a[0] == "cmp":
        cmp(a[1], a[2])
