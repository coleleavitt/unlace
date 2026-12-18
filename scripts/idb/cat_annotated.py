"""Make crates/unlace-cli/tests/fixtures/idb/cat-annotated.i64 with IDA's idalib (IDA 9.5):

    python3 scripts/idb/cat_annotated.py crates/unlace-cli/tests/fixtures/idb/cat.i64 \\
        crates/unlace-cli/tests/fixtures/idb/cat-annotated.i64

It opens cat.i64 (python-idb's GNU cat database, Apache-2.0, see that directory's NOTICE.md),
records one of each kind of analyst data the `unlace idb` import reads, and saves it as an
IDA 9 database: __usercall and __userpurge prototypes (a register, a stack slot, a byte
register, a register pair, scattered pieces), renamed and retyped frame members of main, a
register variable, two named and typed globals, operand representations (decimal, character,
enum), a user stack-pointer change, and Hex-Rays user data (a variable's name, type and
comment, a comment, a number format, a call prototype). Each step prints OK or FAIL.
"""
import shutil, sys, idapro

out = sys.argv[2]
shutil.copy(sys.argv[1], out)
idapro.open_database(out, run_auto_analysis=False)
import idc, ida_funcs, ida_frame, ida_typeinf, ida_hexrays, ida_bytes, ida_name, ida_nalt, ida_ua, ida_auto

log = []


def check(what, ok):
    log.append((what, bool(ok)))


def tif_of(decl):
    t = ida_typeinf.tinfo_t()
    ok = ida_typeinf.parse_decl(t, None, decl, ida_typeinf.PT_SIL) is not None
    return t if ok else None


# __usercall prototypes: a register, a stack slot, a byte register, a register pair, a scattered value
check("usercall reg", idc.SetType(0x402770, "__int64 __usercall ucall_reg@<rax>(__int64 a@<rcx>, int b@<^8>, char c@<ch>);"))
check("usercall pair", idc.SetType(0x4029F0, "__int128 __usercall ucall_pair@<rdx:rax>(__int128 p@<rsi:rdi>, __int64 q@<0:r8d, 4:^16.4>);"))
check("scattered", idc.SetType(0x402C00, "void __usercall scat(__int128 q@<0:r8, 8:^16.8>, int s@<^8.4>);"))
check("userpurge", idc.SetType(0x402B10, "int __userpurge upurge@<eax>(int a@<edi>, int b);"))

# frame members of main (0x401a40): rename and retype two
pfn = ida_funcs.get_func(0x401A40)
fr = ida_typeinf.tinfo_t()
fr.get_func_frame(pfn)
udt = ida_typeinf.udt_type_data_t()
fr.get_udt_details(udt)
for old, new, ty in (("var_178", "saved_ptr", "char *"), ("var_164", "mode", "int"), ("var_F8", "flag_b", None)):
    idx = fr.find_udm(old)
    check("rename " + old, fr.rename_udm(idx, new) == 0)
    if ty:
        check("retype " + old, fr.set_udm_type(idx, tif_of(ty + " x;")) == 0)

# a register variable over the start of main
check("regvar", ida_frame.add_regvar(pfn, 0x401A40, 0x401A90, "rbx", "argv_copy", "kept argv") == 0)

# data: a named, typed global and a named array
check("data name", ida_name.set_name(0x60B320, "g_counter"))
check("data type", idc.SetType(0x60B320, "unsigned int g_counter;"))
check("array name", ida_name.set_name(0x60B330, "g_table"))
check("array type", idc.SetType(0x60B330, "int g_table[4];"))

# operand representations in main
check("op dec", idc.op_dec(0x401AD4, 1))
check("op chr", idc.op_chr(0x401ADD, 1))
eid = idc.add_enum(-1, "lc_category", 0)
idc.add_enum_member(eid, "LC_ALL_", 6, -1)
check("op enum", idc.op_enum(0x401A6F, 1, eid, 0))

# a user stack-pointer change point
check("stkpnt", ida_frame.add_user_stkpnt(0x402B80 + 4, -8))

# Hex-Rays: user lvar name and type, a comment, a number format, a user call prototype
if ida_hexrays.init_hexrays_plugin():
    f = 0x401A40
    cf = ida_hexrays.decompile(f)
    lv = [v for v in cf.get_lvars() if not v.is_arg_var and v.name]
    tgt = lv[0]
    check("hx rename " + tgt.name, ida_hexrays.rename_lvar(f, tgt.name, "hx_first"))
    lsi = ida_hexrays.lvar_saved_info_t()
    lsi.ll = tgt
    lsi.type = tif_of("long long x;")
    lsi.cmt = "hx comment on a variable"
    check("hx retype", ida_hexrays.modify_user_lvar_info(f, ida_hexrays.MLI_TYPE | ida_hexrays.MLI_CMT, lsi))
    cf = ida_hexrays.decompile(f)
    tl = ida_hexrays.treeloc_t()
    tl.ea = 0x401A6F
    tl.itp = ida_hexrays.ITP_SEMI
    cf.set_user_cmt(tl, "hx user comment")
    cf.save_user_cmts()
    nf = ida_hexrays.user_numforms_new()
    nfmt = ida_hexrays.number_format_t()
    nfmt.flags = ida_bytes.hex_flag()
    nfmt.opnum = 1
    ida_hexrays.user_numforms_insert(nf, ida_hexrays.operand_locator_t(0x401AD4, 1), nfmt)
    ida_hexrays.save_user_numforms(f, nf)
    ud = ida_hexrays.udcall_map_new()
    uc = ida_hexrays.udcall_t()
    uc.tif = tif_of("int __fastcall f(int a, char *b);")
    uc.name = "f"
    ida_hexrays.udcall_map_insert(ud, 0x4026DD, uc)
    ida_hexrays.save_user_defined_calls(0x4026C0, ud)
    check("hexrays", True)
else:
    check("hexrays", False)

for what, ok in log:
    print("OK  " if ok else "FAIL", what)
idapro.close_database(save=True)
