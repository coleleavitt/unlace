# Go map runtime calls and stack objects on amd64

`main.go` is built with Go 1.24.5 (swiss-table maps, `internal/abi.SwissMapType`) and Go 1.22.12
(bucket maps, `internal/abi.OldMapType`). `lookup`, `store` and `count` call
`runtime.mapaccess1_faststr`, `runtime.mapassign_faststr` and `runtime.mapaccess1_fast32`
with the map's `type:map[K]V` descriptor; `main` holds three address-taken pointer-bearing
locals, so its `FUNCDATA_StackObjects` table has three records. The stage harness opens the ELF
as data (`tests/stages/gh1142-gomaptypes*.toml`, `tests/stages/gh1143-gostackobjects.toml`).

```sh
for v in 1.24.5 1.22.12; do
  CGO_ENABLED=0 GOOS=linux GOARCH=amd64 GOTOOLCHAIN=local GO111MODULE=off go$v build -trimpath \
    -ldflags '-s -w' -o go$v-amd64-stripped main.go
  chmod 0644 go$v-amd64-stripped
done
```

The stack object records were checked against the compiler's own listing
(`go build -gcflags=-S`, symbol `main.main.stkobj`): on go1.24.5 the records are
`off -368 size 264 ptrdata 240 gcdata 22222222`, `off -104 size 48 ptrdata 24 gcdata 04` and
`off -48 size 48 ptrdata 24 gcdata 04`.

SHA-256 of the fixtures as built here (Go 1.24.5 and 1.22.12, linux/amd64, the toolchains from
`dl.google.com/go`):

```text
38165d52751ae6952353932a26890fee9e6449718833bcd6e0ea3b52a72a9c9a  go1.24.5-amd64-stripped
4ebaf9c57d5b4fc3ca21c0cfa8fcf792ff448de00a74338c9011144c409a382e  go1.22.12-amd64-stripped
b85a87ae492140d49fedaec0a2c4b99892aaabeba8bda160aaf6fb56ba7baaa0  main.go```
