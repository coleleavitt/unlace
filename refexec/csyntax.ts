// Just enough C syntax for the fix-ups: where an expression starts and ends, and
// which names a decompiled function declares itself.

/** The index of the bracket that opens the one closing at `close`. */
export function openOf(s: string, close: number): number {
  let depth = 0;
  for (let i = close; i >= 0; i--) {
    const ch = s[i];
    if (ch === ")" || ch === "]") depth++;
    else if (ch === "(" || ch === "[") {
      depth--;
      if (depth === 0) return i;
    }
  }
  return 0;
}

const STATEMENT_WORDS = new Set(["return", "if", "while", "for", "switch", "sizeof", "case", "do", "else"]);

/** Where the postfix expression ending at `end` starts: `a1[i]`, `v6->x`, `f(a, b)`, `(*(T *)p)`. */
export function exprStart(s: string, end: number): number {
  let i = end;
  const ws = (k: number) => {
    while (k > 0 && /\s/.test(s[k - 1]!)) k--;
    return k;
  };
  const ident = (k: number) => {
    let j = k;
    while (j > 0 && /\w/.test(s[j - 1]!)) j--;
    return j;
  };
  for (;;) {
    i = ws(i);
    const ch = s[i - 1];
    if (ch === ")" || ch === "]") {
      const open = openOf(s, i - 1);
      const j = ws(open);
      const prev = s[j - 1] ?? "";
      if (ch === "]" && /[\w\])]/.test(prev)) {
        i = j;
        continue;
      }
      if (ch === ")" && /\w/.test(prev)) {
        const k = ident(j);
        if (STATEMENT_WORDS.has(s.slice(k, j))) return open;
        i = k;
      } else return open;
    } else if (ch !== undefined && /\w/.test(ch)) {
      const k = ident(i);
      if (STATEMENT_WORDS.has(s.slice(k, i))) return i;
      i = k;
    } else return i;
    const j = ws(i);
    if (s[j - 1] === ".") i = j - 1;
    else if (s[j - 1] === ">" && s[j - 2] === "-") i = j - 2;
    else return i;
  }
}

/** A postfix expression whose value has no address: a call, or a parenthesized cast. */
export function isRvalue(x: string): boolean {
  if (!x.endsWith(")")) return false;
  const open = openOf(x, x.length - 1);
  if (open > 0) return /\w\s*$/.test(x.slice(0, open));
  return /^\(\s*\((?:\s*(?:const|volatile|unsigned|signed|struct|union)\s+)*\s*[A-Za-z_]\w*(?:\s+[A-Za-z_]\w*)*\s*\**\s*\)/.test(x);
}

/** Where the unary expression starting at `start` ends: the operand of a cast. */
export function unaryEnd(s: string, start: number): number {
  let i = start;
  const ws = () => {
    while (i < s.length && /\s/.test(s[i]!)) i++;
  };
  const closeOf = (open: number) => {
    let depth = 0;
    for (let k = open; k < s.length; k++) {
      if (s[k] === "(" || s[k] === "[") depth++;
      else if (s[k] === ")" || s[k] === "]") {
        depth--;
        if (depth === 0) return k;
      }
    }
    return s.length - 1;
  };
  for (;;) {
    ws();
    if (s.startsWith("++", i) || s.startsWith("--", i)) i += 2;
    else if (/[*&\-~!+]/.test(s[i] ?? "")) i++;
    else if (s[i] === "(" && /^\(\s*(?:(?:const|volatile|unsigned|signed|struct|union)\s+)*[A-Za-z_]\w*(?:\s+[A-Za-z_]\w*)*\s*\**\s*\)/.test(s.slice(i)) && !/^\(\s*[A-Za-z_]\w*\s*\)\s*(?:[;,)\]?:]|$)/.test(s.slice(i))) i = closeOf(i) + 1;
    else break;
  }
  if (s[i] === "(") i = closeOf(i) + 1;
  else if (s[i] === "\u0001") i = s.indexOf("\u0002", i) + 1;
  else {
    const m = /^(?:[A-Za-z_]\w*|(?:0[xX][0-9a-fA-F]+|\d+(?:\.\d*)?(?:[eE][-+]?\d+)?)[uUlLfF]*)/.exec(s.slice(i));
    if (m) i += m[0].length;
  }
  for (;;) {
    const j = i;
    ws();
    if (s[i] === "(" || s[i] === "[") i = closeOf(i) + 1;
    else if (s[i] === "." && /[A-Za-z_]/.test(s[i + 1] ?? "")) i = i + 1 + /^\w+/.exec(s.slice(i + 1))![0].length;
    else if (s.startsWith("->", i)) {
      i += 2;
      ws();
      i += /^\w*/.exec(s.slice(i))![0].length;
    } else if (s.startsWith("++", i) || s.startsWith("--", i)) i += 2;
    else return j;
  }
}

/** The names the function declares itself: its parameters and its locals. */
export function ownNames(code: string): { fn: string; declared: Set<string> } {
  const brace = code.search(/^\{/m);
  const sig = code.slice(0, brace);
  const fn = [...sig.matchAll(/\b([A-Za-z_]\w*)\s*\(/g)].map((m) => m[1]!).find((n) => !/^__(fastcall|cdecl|stdcall|thiscall|usercall|userpurge)$/.test(n)) ?? "";
  const declared = new Set<string>();
  const nameOf = (d: string) => {
    const fp = d.match(/\(\s*(?:__\w+\s+)*\*+\s*(?:const\s+)?([A-Za-z_]\w*)\s*\)/);
    if (fp) return fp[1];
    return d.replace(/\[[^\]]*\]/g, "").match(/([A-Za-z_]\w*)\s*$/)?.[1];
  };
  const params = sig.slice(sig.indexOf("(", sig.indexOf(fn) + fn.length) + 1, sig.lastIndexOf(")"));
  let depth = 0;
  let cur = "";
  for (const ch of params + ",") {
    if (ch === "(" || ch === "[") depth++;
    if (ch === ")" || ch === "]") depth--;
    if (ch === "," && depth === 0) {
      const n = nameOf(cur.trim());
      if (n) declared.add(n);
      cur = "";
    } else cur += ch;
  }
  // The declarations open the body, one per line; the first other line ends them.
  const plain = /^(?:(?:const|volatile|unsigned|signed|struct|union|enum)\s+)*[A-Za-z_]\w*(?:\s+[A-Za-z_]\w*)*[\s*]+(?:const\s+)?\**\s*([A-Za-z_]\w*)\s*(?:\[[^\]]*\]\s*)*;$/;
  const funcPtr = /^[A-Za-z_][\w\s*]*\(\s*(?:__\w+\s+)*\*+\s*([A-Za-z_]\w*)\s*\)\s*\(.*\)\s*;$/;
  for (const line of code.slice(brace + 1).split("\n").slice(1)) {
    const d = line.replace(/\u0001\d+\u0002/g, "").trim();
    if (d === "" && line.trim() !== "") continue;
    const m = d.match(funcPtr) ?? d.match(plain);
    if (!m || /^(return|goto|break|continue|case|default|else|do)\b/.test(d)) break;
    declared.add(m[1]!);
  }
  return { fn, declared };
}

