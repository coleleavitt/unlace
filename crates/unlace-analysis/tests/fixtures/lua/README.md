# Lua `luac` chunks

`t-5.4.7.luac`, `t-5.3.6.luac`, `t-5.2.4.luac` and `t-5.1.5.luac` are `t.lua` compiled by the reference
`luac` of each release (little-endian x86-64, 8-byte `size_t`, debug information kept). They pin the container
reader (`loader/format/lua.rs`) against the real dumpers, which differ in header, string, prototype and
upvalue layout from one release to the next:

```sh
for v in 5.4.7 5.3.6 5.2.4 5.1.5; do
  curl -O https://www.lua.org/ftp/lua-$v.tar.gz && tar xf lua-$v.tar.gz
  make -C lua-$v/src liblua.a luac MYCFLAGS=-w
  lua-$v/src/luac -o t-$v.luac t.lua
done
```

`g-5.1.5.luac` .. `g-5.4.7.luac` are `g.lua` (a global function, a local function and a second local of the same
name) built the same way; they pin the function names the chunk's debug information and defining code give.
