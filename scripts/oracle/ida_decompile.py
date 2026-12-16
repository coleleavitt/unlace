"""Decompile every function of one binary with Hex-Rays, under idalib.

    python3 ida_decompile.py <binary> <out.json>

Runs in its own process (idalib holds one database per process). Writes the
whole-binary document shape `scripts.quality` scores: `{"binary", "tool",
"functions": [{"name", "address", "code", "error"?}]}`. The `.i64` is saved beside
the binary so `unlace idb export-sqlite` can read IDA's analysis afterwards.
"""
from __future__ import annotations

import json
import sys
import warnings


def main() -> int:
    binary, out = sys.argv[1], sys.argv[2]
    import idapro

    warnings.simplefilter("ignore", DeprecationWarning)

    if idapro.open_database(binary, True) != 0:
        print(f"idalib could not open {binary}", file=sys.stderr)
        return 1
    try:
        import ida_funcs
        import ida_hexrays
        import ida_name
        import ida_segment
        import idautils

        if not ida_hexrays.init_hexrays_plugin():
            print("Hex-Rays is not available for this processor", file=sys.stderr)
            return 2
        functions = []
        for ea in idautils.Functions():
            f = ida_funcs.get_func(ea)
            seg = ida_segment.getseg(ea)
            if (f is None or f.flags & (ida_funcs.FUNC_LIB | ida_funcs.FUNC_THUNK)
                    or (seg is not None and seg.type == ida_segment.SEG_XTRN)):
                continue
            rec = {"name": ida_name.get_name(ea), "address": ea}
            try:
                cfunc = ida_hexrays.decompile(ea)
                rec["code"] = str(cfunc) if cfunc is not None else None
                if cfunc is None:
                    rec["error"] = "decompile returned nothing"
            except ida_hexrays.DecompilationFailure as e:
                rec["code"] = None
                rec["error"] = str(e)
            functions.append(rec)
        with open(out, "w") as fh:
            json.dump({"binary": binary, "tool": "ida", "functions": functions}, fh)
    finally:
        idapro.close_database(True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
