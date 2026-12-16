"""C type spellings and DWARF type DIEs, reduced to what the quality metrics compare.

`parse_type` turns a spelling into `{ptr, base, kind, unsigned, size}`; the TRex
score (TRex section 5.2, Figure 6) ranks a predicted spelling against a ground-truth
record; the DIE helpers resolve typedefs and pointers, read sizes, signedness and
struct layouts (RecStruct section 4.1: typedefs resolved, anonymous members expanded,
padding explicit); `header_layouts` reads the same layout back out of unlace's own
struct definitions.
"""
from __future__ import annotations

import re

POINTER_SIZE = 8

# --------------------------------------------------------------------------
# type vocabulary
# --------------------------------------------------------------------------

# name -> (class, byte size). `class` is what TRex's two primitive steps
# compare; signedness is carried separately so "sign-ignored" is a real step.
PRIMITIVES: dict[str, tuple[str, int]] = {
    "void": ("void", 0), "bool": ("bool", 1), "_Bool": ("bool", 1),
    "char": ("int", 1), "signed char": ("int", 1), "unsigned char": ("int", 1),
    "short": ("int", 2), "short int": ("int", 2), "unsigned short": ("int", 2),
    "short unsigned int": ("int", 2), "wchar_t": ("int", 4),
    "int": ("int", 4), "unsigned int": ("int", 4), "unsigned": ("int", 4),
    "long": ("int", 8), "long int": ("int", 8), "unsigned long": ("int", 8),
    "long unsigned int": ("int", 8), "long long": ("int", 8),
    "long long int": ("int", 8), "unsigned long long": ("int", 8),
    "long long unsigned int": ("int", 8),
    "float": ("float", 4), "double": ("float", 8), "long double": ("float", 16),
    "size_t": ("int", 8), "ssize_t": ("int", 8), "ptrdiff_t": ("int", 8),
    "intptr_t": ("int", 8), "uintptr_t": ("int", 8),
}
for _n, _sz in (("8", 1), ("16", 2), ("32", 4), ("64", 8)):
    PRIMITIVES[f"int{_n}_t"] = ("int", _sz)
    PRIMITIVES[f"uint{_n}_t"] = ("int", _sz)
for _n, _sz in (("8", 1), ("16", 2), ("32", 4), ("64", 8)):
    PRIMITIVES[f"__int{_n}"] = ("int", _sz)
PRIMITIVES["_BOOL"] = ("bool", 1)
for _n in (1, 2, 4, 8):
    PRIMITIVES[f"int{_n}"] = ("int", _n)
    PRIMITIVES[f"uint{_n}"] = ("int", _n)
    PRIMITIVES[f"float{_n}"] = ("float", _n)

# Width-only spellings: a type was emitted, but it commits to nothing. Matched
# case-SENSITIVELY -- IDA's family always carries the leading underscore, and
# coreutils really does typedef a struct called `Word`.
UNCOMMITTED = re.compile(
    r"^(?:undefined\d*|xunknown\d*|unknown\d*|byte|word|dword|qword|code"
    r"|_BYTE|_WORD|_DWORD|_QWORD|_OWORD)$")
UNSIGNED = re.compile(r"\bunsigned\b|^u(int|char|short|long)")
QUALIFIERS = re.compile(r"\b(const|volatile|restrict|static|extern|register|struct|union|enum)\b")


def parse_type(spelling: str) -> dict:
    """A type string -> {ptr, base, kind, unsigned, size}.

    ``kind`` is ``primitive``/``struct``/``void``/``func``/``uncommitted``/
    ``none``. Anything that is neither a known primitive nor ``void`` nor a
    function is a named composite — which is what the IsCStruct step asks.

    An array is scored as its element type on BOTH sides: ``char[3]`` parses to
    the same record as ``char``. Decaying ``T[N]`` to a pointer instead scores an
    exactly correct ``char[3]`` 1 of 6. The six predicates never ask about
    extents, so dropping them costs nothing.
    """
    text = (spelling or "").strip()
    if not text:
        return {"ptr": 0, "base": "", "kind": "none", "unsigned": False, "size": None}
    if "(*" in text or text.startswith("FUNCTION"):
        return {"ptr": text.count("*"), "base": "FUNCTION", "kind": "func",
                "unsigned": False, "size": None}
    ptr = text.count("*")
    base = re.sub(r"\[\d*\]", " ", text.replace("*", " "))
    unsigned = bool(UNSIGNED.search(base))
    base = QUALIFIERS.sub(" ", base)
    base = " ".join(base.split())
    if UNCOMMITTED.match(base):
        kind = "uncommitted"
    elif base in PRIMITIVES:
        kind = "void" if base == "void" else "primitive"
    elif base in ("", "..."):
        kind = "none"
    else:
        kind = "struct"
    size = PRIMITIVES.get(base, (None, None))[1]
    return {"ptr": ptr, "base": base, "kind": kind, "unsigned": unsigned,
            "size": POINTER_SIZE if ptr else size}


# --------------------------------------------------------------------------
# TRex Figure 6
# --------------------------------------------------------------------------

TREX_STEPS = ("defined", "is_c_pointer", "pointer_level", "is_c_struct",
              "sign_ignored_primitive", "c_primitive")


def trex_predicates(pred: dict | None, gt: dict, strict_defined: bool = False,
                    gt_sign: bool | None = None) -> tuple[list[bool], bool]:
    """The six Figure-6 predicates, in order, for one variable.

    Returns ``(passed, sign_unknown)``. ``gt_sign`` is the ground truth's
    signedness and must come from DWARF ``DW_AT_encoding`` (``die_sign``).
    When the sign is unknown the last step is not judged: it is reported as
    failed (so the mean is a lower bound) and counted separately.

    A step both sides cannot be judged on (the primitive steps when neither side
    is a primitive) passes — RecStruct §5's complaint about this metric, kept
    deliberately so the number is comparable to the published TRex ones.
    """
    if pred is None or pred["kind"] == "none":
        return [False] * 6, False
    if strict_defined and pred["kind"] == "uncommitted":
        return [False] * 6, False
    sign_unknown = False
    p = [True]
    p.append((pred["ptr"] > 0) == (gt["ptr"] > 0))
    p.append(pred["ptr"] == gt["ptr"])
    p.append((pred["kind"] == "struct") == (gt["kind"] == "struct"))
    both_primitive = pred["kind"] in ("primitive", "void") and gt["kind"] in ("primitive", "void")
    if pred["kind"] == "uncommitted" or gt["kind"] == "uncommitted":
        p += [False, False]          # a width-only spelling commits to no primitive
    elif not both_primitive:
        p += [True, True]            # not applicable on either side
    else:
        pk = PRIMITIVES.get(pred["base"])
        gk = PRIMITIVES.get(gt["base"])
        same = pk is not None and pk == gk
        p.append(same)
        sign_unknown = same and gt_sign is None
        p.append(same and gt_sign is not None and pred["unsigned"] == gt_sign)
    out = []
    alive = True
    for value in p:
        out.append(bool(value) and alive)
        alive = alive and bool(value)
    return out, sign_unknown and all(out[:5])


def trex_score(passed: list[bool]) -> int:
    """f(p1..p6) = p1*(1+p2*(1+p3*(1+p4*(1+p5*(1+p6))))), 0..6."""
    score = 0
    for value in reversed(passed):
        score = (1 + score) if value else 0
    return score

# --------------------------------------------------------------------------
# DWARF ground truth (layouts)
# --------------------------------------------------------------------------

_TRANSPARENT = ("DW_TAG_typedef", "DW_TAG_const_type", "DW_TAG_volatile_type",
                "DW_TAG_restrict_type")


def _attr(die, name):
    a = die.attributes.get(name)
    return a.value if a is not None else None


def _name(die) -> str | None:
    v = _attr(die, "DW_AT_name")
    return v.decode("utf-8", "replace") if isinstance(v, bytes) else v


def _type_die(die):
    if "DW_AT_type" not in die.attributes:
        return None
    try:
        return die.get_DIE_from_attribute("DW_AT_type")
    except Exception:  # noqa: BLE001
        return None


def _resolve(die) -> tuple[object | None, int]:
    """Strip typedefs/qualifiers and count pointer hops -> (base DIE, ptr level)."""
    ptr = 0
    seen = 0
    while die is not None and seen < 32:
        seen += 1
        if die.tag in _TRANSPARENT:
            die = _type_die(die)
        elif die.tag == "DW_TAG_pointer_type":
            ptr += 1
            die = _type_die(die)
        else:
            return die, ptr
    return die, ptr


def _die_size(die, depth: int = 0) -> int | None:
    base, ptr = _resolve(die)
    if ptr:
        return POINTER_SIZE
    if base is None or depth > 8:
        return None
    size = _attr(base, "DW_AT_byte_size")
    if size is not None:
        return size
    if base.tag == "DW_TAG_array_type":
        elem = _die_size(_type_die(base), depth + 1)
        count = None
        for sub in base.iter_children():
            n = _attr(sub, "DW_AT_upper_bound")
            if n is not None:
                count = n + 1
            elif _attr(sub, "DW_AT_count") is not None:
                count = _attr(sub, "DW_AT_count")
        return None if elem is None or count is None else elem * count
    return None


def _member_offset(die) -> int | None:
    value = _attr(die, "DW_AT_data_member_location")
    if isinstance(value, int):
        return value
    if isinstance(value, list) and value and value[0] == 0x23:  # DW_OP_plus_uconst
        out, shift = 0, 0
        for byte in value[1:]:
            out |= (byte & 0x7F) << shift
            shift += 7
            if not byte & 0x80:
                break
        return out
    return None


# DWARF base-type encodings (DWARF5 §7.8) grouped by the question the last TRex
# step actually asks: does the ground truth's own C spelling carry `unsigned`?
# `unsigned char` does and `char`, `_Bool` and `double` do not, whatever their
# representation. A pointer/struct/array base answers nothing, and neither does
# an enum with no explicit underlying type.
_UNSIGNED_ENCODINGS = {0x07, 0x08, 0x0E}         # unsigned, unsigned_char, unsigned_fixed
_SIGNED_ENCODINGS = {0x01, 0x02, 0x03, 0x04,     # address, boolean, complex, float
                     0x05, 0x06, 0x0D, 0x0F,     # signed, signed_char, signed_fixed, decimal
                     0x10, 0x11, 0x12}           # UTF, UCS, ASCII


def die_sign(die, depth: int = 0) -> bool | None:
    """Does the DWARF type a DIE resolves to spell itself ``unsigned``? Or None.

    This is the ground truth the last TRex step needs.
    """
    base, _ = _resolve(die)
    if base is None or depth > 8:
        return None
    if base.tag == "DW_TAG_enumeration_type":
        inner = _type_die(base)
        return die_sign(inner, depth + 1) if inner is not None else None
    if base.tag != "DW_TAG_base_type":
        return None
    enc = _attr(base, "DW_AT_encoding")
    enc = int(enc) if isinstance(enc, int) else None
    if enc in _UNSIGNED_ENCODINGS:
        return True
    if enc in _SIGNED_ENCODINGS:
        return False
    return None


def struct_identity(die) -> str:
    name = _name(die)
    if name:
        return name
    return f"anon@{_attr(die, 'DW_AT_byte_size')}#{len(list(die.iter_children()))}"


def struct_layout(die, depth: int = 0) -> dict | None:
    """One ``DW_TAG_structure_type`` -> the normalized binary layout.

    RecStruct §4.1: typedefs resolved, anonymous struct/union members expanded
    at their own offsets, gaps written out as explicit padding.
    """
    if die is None or die.tag not in ("DW_TAG_structure_type", "DW_TAG_class_type"):
        return None
    if depth > 8:
        return None
    size = _attr(die, "DW_AT_byte_size")
    fields: list[dict] = []
    for member in die.iter_children():
        if member.tag != "DW_TAG_member":
            continue
        offset = _member_offset(member)
        if offset is None:
            continue
        base, ptr = _resolve(_type_die(member))
        msize = _die_size(_type_die(member))
        mname = _name(member)
        anonymous = base is not None and base.tag in (
            "DW_TAG_structure_type", "DW_TAG_union_type") and not _name(base) and not ptr
        if anonymous:
            inner = struct_layout(base, depth + 1) if base.tag == "DW_TAG_structure_type" else None
            if inner:
                for field in inner["fields"]:
                    if field["kind"] == "pad":
                        continue
                    fields.append({**field, "offset": offset + field["offset"],
                                   "name": f"{mname or 'anon'}.{field['name']}"})
                continue
            # an anonymous union is one slot of its own largest member
        pointee = None
        if ptr == 1 and base is not None and base.tag in ("DW_TAG_structure_type",
                                                          "DW_TAG_class_type"):
            pointee = struct_identity(base)
        fields.append({
            "offset": offset, "size": msize, "name": mname or f"field_{offset:#x}",
            "kind": "pointer" if ptr else (
                "struct" if base is not None and base.tag in (
                    "DW_TAG_structure_type", "DW_TAG_class_type") else "scalar"),
            "ptr": ptr, "pointee": pointee,
        })
    fields.sort(key=lambda f: (f["offset"], f["size"] or 0))
    padded, cursor = [], 0
    for field in fields:
        if field["offset"] > cursor:
            padded.append({"offset": cursor, "size": field["offset"] - cursor,
                           "name": f"_pad{cursor:#x}", "kind": "pad", "ptr": 0,
                           "pointee": None})
        padded.append(field)
        if field["size"]:
            cursor = max(cursor, field["offset"] + field["size"])
    if size and cursor < size:
        padded.append({"offset": cursor, "size": size - cursor,
                       "name": f"_pad{cursor:#x}", "kind": "pad", "ptr": 0, "pointee": None})
    return {"name": struct_identity(die), "size": size, "fields": padded}


# --------------------------------------------------------------------------
# predicted layouts (unlace's own header)
# --------------------------------------------------------------------------

STRUCT_RE = re.compile(r"^struct\s+(\w+)\s*\{(.*?)^\};", re.M | re.S)
MEMBER_RE = re.compile(r"^\s*(?P<type>[\w\s]+?)\s*(?P<stars>\**)\s*(?P<name>\w+)"
                       r"(?:\[(?P<count>\d+)\])?;\s*$")
FIELD_OFFSET_RE = re.compile(r"^(?:field|_pad)_?(0x[0-9a-fA-F]+|\d+)$")


def header_layouts(header: str) -> dict:
    """Parse unlace's struct definitions (C text) into {struct name: layout}.

    Offsets come from the member names when unlace encodes them (`field_0x28`,
    `_pad4`) and from running sizes otherwise; a struct with an unsized member
    is reported with the offsets it could compute and ``complete: false``.
    """
    sizes = dict(PRIMITIVES)
    layouts: dict[str, dict] = {}
    # A pointer member may name a struct defined later in the header, or the
    # struct it belongs to; every header forward-declares them all first.
    defined = {name for name, _ in STRUCT_RE.findall(header)}
    for name, body in STRUCT_RE.findall(header):
        fields, cursor, complete = [], 0, True
        for line in body.split("\n"):
            m = MEMBER_RE.match(line)
            if not m:
                if line.strip() and not line.strip().startswith(("/*", "//", "*")):
                    complete = False
                continue
            base = " ".join(m.group("type").split())
            tag = re.sub(r"^(?:struct|union)\s+", "", base)
            ptr = len(m.group("stars"))
            size = POINTER_SIZE if ptr else sizes.get(base, (None, None))[1]
            if size is None:
                nested = layouts.get(tag)
                size = nested["size"] if nested else None
            if size is not None and m.group("count"):
                size *= int(m.group("count"))
            named = FIELD_OFFSET_RE.match(m.group("name"))
            offset = int(named.group(1), 0) if named else cursor
            if size is None:
                complete = False
            fields.append({"offset": offset, "size": size, "name": m.group("name"),
                           "kind": "pointer" if ptr else "scalar", "ptr": ptr,
                           "pointee": tag if ptr == 1 and tag in defined else None})
            cursor = offset + (size or 0)
        layouts[name] = {"name": name, "size": cursor, "fields": fields,
                         "complete": complete}
    return layouts
