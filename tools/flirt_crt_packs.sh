#!/usr/bin/env bash
# Build the glibc and libgcc FLIRT packs from this host's libc.a and libgcc.a
# and cache them, so UNLACE_FLIRT_SIGS can point at the cache directory.
# Usage: tools/flirt_crt_packs.sh [cache-dir]
# Env: UNLACE (binary, default unlace), LIBC_A, LIBGCC_A (override the archives).
set -euo pipefail
UNLACE=${UNLACE:-unlace}
cache=${1:-${XDG_CACHE_HOME:-$HOME/.cache}/unlace/flirt}
libc=${LIBC_A:-$(cc -print-file-name=libc.a)}
libgcc=${LIBGCC_A:-$(cc -print-libgcc-file-name)}
[ -f "$libc" ] || { echo "no libc.a at $libc (set LIBC_A)" >&2; exit 1; }
[ -f "$libgcc" ] || { echo "no libgcc.a at $libgcc (set LIBGCC_A)" >&2; exit 1; }
glibc=$(getconf GNU_LIBC_VERSION | awk '{print $2}')
gcc=$(cc -dumpfullversion)
mkdir -p "$cache"
"$UNLACE" flirt make "$libc" -o "$cache/glibc.pat" --sig "$cache/glibc.sig" --libname "glibc-$glibc"
"$UNLACE" flirt make "$libgcc" -o "$cache/libgcc.pat" --sig "$cache/libgcc.sig" --libname "libgcc-$gcc"
echo "wrote $cache/glibc.sig and $cache/libgcc.sig"
echo "export UNLACE_FLIRT_SIGS=$cache"
