# IDA 9.5 batch: decompile the functions at the given addresses with Hex-Rays.
#   idat -A -S"dump_ida.py <addrs.txt> <out.json>" <binary>
import json, sys
import ida_auto, ida_funcs, ida_hexrays, ida_pro, idc

ida_auto.auto_wait()
addrs_path, out_path = idc.ARGV[1], idc.ARGV[2]
out = {}
ok = ida_hexrays.init_hexrays_plugin()
for line in open(addrs_path):
    ea = int(line.strip(), 16)
    try:
        if not ida_funcs.get_func(ea):
            ida_funcs.add_func(ea)
            ida_auto.auto_wait()
        cf = ida_hexrays.decompile(ea)
        out[hex(ea)] = str(cf) if cf else "// decompile failed"
    except Exception as e:
        out[hex(ea)] = f"// error: {e}"
json.dump(out, open(out_path, "w"))
ida_pro.qexit(0)
