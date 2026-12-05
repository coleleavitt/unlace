"""Source-side counters for the corpus gate: the functions a C source defines, and arity and size of a
printed function against them.

Ported from the archived master's xtask/src/corpus ("arity mismatch" and "lines/src"). The printed side
reads only text, like textmetrics.py; the source side needs no compiler or DWARF, because the corpus
programs (tests/corpus) define every function at column 0.
"""
from __future__ import annotations

import re

from . import textmetrics

_DEF_START = re.compile(r"^(?![ \t#])(?!typedef\b)[A-Za-z_][^;{}()=\n]*?\b([A-Za-z_]\w*)[ \t]*\(", re.M)
_GOTO = re.compile(r"\bgoto\s+[A-Za-z_]\w*\s*;")


def strip_comments(text: str) -> str:
    """The text with every // and /* */ comment blanked, newlines kept, string literals left alone."""
    out: list[str] = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c in "\"'":
            j = i + 1
            while j < n and text[j] != c:
                j += 2 if text[j] == "\\" else 1
            out.append(text[i:j + 1])
            i = j + 1
        elif text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
        elif text.startswith("/*", i):
            j = text.find("*/", i + 2)
            j = n if j < 0 else j + 2
            out.append("".join("\n" if ch == "\n" else " " for ch in text[i:j]))
            i = j
        else:
            out.append(c)
            i += 1
    return "".join(out)


def _match(text: str, start: int, open_c: str, close_c: str) -> int:
    """Index just past the group that opens at text[start], or -1."""
    depth, i, n = 0, start, len(text)
    while i < n:
        c = text[i]
        if c in "\"'":
            i += 1
            while i < n and text[i] != c:
                i += 2 if text[i] == "\\" else 1
        elif c == open_c:
            depth += 1
        elif c == close_c:
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return -1


def param_count(params: str) -> int:
    """Top-level parameters of a parameter list; (void) and () are none, "..." counts as one."""
    params = params.strip()
    if params in ("", "void"):
        return 0
    depth = count = 0
    for c in params:
        if c in "([":
            depth += 1
        elif c in ")]":
            depth -= 1
        elif c == "," and depth == 0:
            count += 1
    return count + 1


def source_functions(text: str) -> dict[str, dict[str, int]]:
    """{name: {"arity", "lines"}} for every function the source defines: the parameter count of its
    prototype and the count of its non-blank, non-comment lines from signature to closing brace."""
    code = strip_comments(text)
    found: dict[str, dict[str, int]] = {}
    for m in _DEF_START.finditer(code):
        open_paren = m.end() - 1
        after_params = _match(code, open_paren, "(", ")")
        if after_params < 0:
            continue
        rest = code[after_params:]
        brace = len(rest) - len(rest.lstrip())
        if not rest[brace:].startswith("{"):
            continue
        end = _match(code, after_params + brace, "{", "}")
        if end < 0:
            continue
        body = code[m.start():end]
        found[m.group(1)] = {
            "arity": param_count(code[open_paren + 1:after_params - 1]),
            "lines": sum(1 for line in body.split("\n") if line.strip()),
        }
    return found


def function_text(printed: str) -> str:
    """The printed function from its signature line on, without any type preamble above it."""
    lines = printed.split("\n")
    for i, line in enumerate(lines):
        head = line.strip()
        if "(" not in head or head.startswith(("//", "/*", "#", "typedef", "struct ", "union ", "enum ")):
            continue
        if head.endswith("{") or (i + 1 < len(lines) and lines[i + 1].strip() == "{"):
            return "\n".join(lines[i:])
    return printed


def printed_arity(printed: str) -> int:
    """Parameter count of the printed signature."""
    text = function_text(printed)
    head = text.split("{", 1)[0]
    if "(" not in head:
        return 0
    return param_count(head.split("(", 1)[1].rsplit(")", 1)[0])


def printed_lines(printed: str) -> int:
    """Non-blank, non-comment lines from the signature to the closing brace."""
    return textmetrics.code_lines(function_text(printed))


def count_gotos(printed: str) -> int:
    return len(_GOTO.findall("\n".join(line.code for line in textmetrics.split_lines(function_text(printed)))))
