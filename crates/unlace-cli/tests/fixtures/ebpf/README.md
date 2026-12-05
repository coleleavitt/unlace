# eBPF fixtures

Relocatable eBPF objects for `tests/stages/ebpf-elf-map-reloc.toml`,
built from the sources beside them; clang 21.1.8 reproduces every object
byte-for-byte (the first three were first built with clang 22):

```bash
clang --target=bpf   -O2 -c bpf_map.c         -o bpf_map.o
clang --target=bpfeb -O2 -c bpf_map.c         -o bpf_map_be.o
clang --target=bpf   -O2 -c bpf_subcall.c     -o bpf_subcall.o
clang --target=bpf   -O2 -c bpf_static_call.c -o bpf_static_call.o
clang --target=bpfeb -O2 -c bpf_static_call.c -o bpf_static_call_be.o
```

`bpf_map.o` carries one `R_BPF_64_64` against the `.maps` symbol `counters`
(the `lddw` at `prog+0x20`); `bpf_subcall.o` adds an `R_BPF_64_32` subprogram
call to `helper` in `.text`. `bpf_static_call.o` calls two static functions in
`.text`; both `R_BPF_64_32` relocations name the `.text` section symbol and the
call's `imm` holds the callee's instruction index less one (`-1` for `twice`,
`2` for `plus7`).

`bpf_btf.o` (`btf_types` prototypes, `crates/unlace-console/tests/verify_btftypes.rs`) holds BTF and no DWARF: built
with `-g`, then the DWARF sections are removed (clang 18; the `-fdebug-prefix-map` keeps the build directory out of the
`.BTF.ext` line table):
```bash
clang --target=bpf -O2 -g -fdebug-prefix-map=$PWD=. -c bpf_btf.c -o full.o
llvm-objcopy --remove-section='.debug_*' --remove-section='.rel.debug_*' full.o bpf_btf.o
```
`count_packet` and `poke` are global functions whose `FUNC_PROTO`s are `int (xdp_md *, pkt_stats *)` and
`void (union opaque *, unsigned int)`; `xdp_prog` takes `xdp_md *`.
