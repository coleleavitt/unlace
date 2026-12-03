// IDA names map for the refexec oracle.
//   idat -A -S"ida_names.idc <in.txt> <out.tsv>" <binary>
// in.txt: "F <hex ea>" lines (the functions the reference dump decompiled, in its order),
// then "N <name>" lines (identifiers the pseudocode names). out.tsv, one line per
// resolved name: name, ea, item size, flags, segment, is-function, declaration
// (the database type printed with the name, after decompiling functions that had none),
// then END.
#include <idc.idc>

static chomp(s) {
  while (strlen(s) > 0 && (substr(s, strlen(s) - 1, -1) == "\n" || substr(s, strlen(s) - 1, -1) == "\r"))
    s = substr(s, 0, strlen(s) - 1);
  return s;
}

static decl_of(ea, name) {
  auto t = get_tinfo(ea);
  if (!t) return "";
  t.name = name;
  return t.print(PRTYPE_1LINE);
}

static main() {
  auto f = fopen(ARGV[1], "r");
  auto out = fopen(ARGV[2], "w");
  auto line, ea, name, isfunc, decl, err;
  auto_wait();
  while ((line = readstr(f)) != -1) {
    line = chomp(line);
    if (substr(line, 0, 2) == "F ") {
      // As the reference dump does: make the function if analysis did not, then decompile it.
      ea = xtol(substr(line, 2, -1));
      if (get_func_attr(ea, FUNCATTR_START) != ea) {
        add_func(ea, BADADDR);
        auto_wait();
      }
      try { decompile(ea); } catch (err) { }
      continue;
    }
    if (substr(line, 0, 2) != "N ") continue;
    name = substr(line, 2, -1);
    ea = get_name_ea_simple(name);
    if (ea == BADADDR) continue;
    isfunc = get_func_attr(ea, FUNCATTR_START) == ea;
    decl = decl_of(ea, name);
    if (decl == "" && isfunc && get_segm_name(ea) != "extern") {
      try { decompile(ea); } catch (err) { }
      decl = decl_of(ea, name);
    }
    fprintf(out, "%s\t%x\t%d\t%x\t%s\t%d\t%s\n", name, ea, get_item_size(ea), get_full_flags(ea), get_segm_name(ea), isfunc, decl);
  }
  fprintf(out, "END\n");
  fclose(out);
  qexit(0);
}
