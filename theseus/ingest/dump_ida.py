# IDA 9.5 batch: decompile the functions at the given addresses with Hex-Rays.
#   idat -A -S"dump_ida.py <addrs.txt> <out.json>" <binary>
import json, sys
import ida_auto, ida_funcs, ida_hexrays, ida_pro, idc

ida_auto.auto_wait()
addrs_path, out_path = idc.ARGV[1], idc.ARGV[2]
out = {}
if not ida_hexrays.init_hexrays_plugin():
    print("dump_ida: Hex-Rays is not available", file=sys.stderr)
    ida_pro.qexit(1)
for line in open(addrs_path):
    ea = int(line.strip(), 16)
    try:
        if not ida_funcs.get_func(ea):
            ida_funcs.add_func(ea)
            ida_auto.auto_wait()
        hf = ida_hexrays.hexrays_failure_t()
        cf = ida_hexrays.decompile(ea, hf)
        out[hex(ea)] = str(cf) if cf else f"// decompile failed: {hf.desc()} (code {hf.code}) at {hex(hf.errea)}"
    except Exception as e:
        out[hex(ea)] = f"// error: {e}"
json.dump(out, open(out_path, "w"))
ida_pro.qexit(0)
