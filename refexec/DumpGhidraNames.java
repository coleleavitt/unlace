// Ghidra headless: the decompiler's own view of the names a function's C uses.
//   analyzeHeadless <proj> p -import <dir> -recursive -postScript DumpGhidraNames.java <inDir> <outDir>
// For a program named N it reads <inDir>/N.addrs (the functions the reference dump
// decompiled) and <inDir>/N.names (the names their C uses), decompiles the
// functions again and writes <outDir>/N.ghidra-names.tsv:
//   B <image base>
//   T <addr> <String.hashCode of the C>   to check the C is the reference text
//   G <name> <addr> <size> <decl> <access size>
//        a global as the C prints it: its symbol's address, size and type, and the
//        size of the access when the C reads or writes it directly
//   F <name> <addr> <extern> <signature>
//        a function the C names, with the signature the decompiler gives it when it
//        decompiles it (the prototype for an external one)
//   END
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.*;
import ghidra.program.model.address.Address;
import ghidra.program.model.data.*;
import ghidra.program.model.listing.*;
import ghidra.program.model.pcode.*;
import ghidra.program.model.symbol.*;
import java.nio.file.*;
import java.util.*;

public class DumpGhidraNames extends GhidraScript {
    @Override
    public void run() throws Exception {
        String[] args = getScriptArgs();
        String name = currentProgram.getName();
        Path addrs = Paths.get(args[0], name + ".addrs");
        Path namesFile = Paths.get(args[0], name + ".names");
        if (!Files.exists(addrs)) return;
        DecompInterface ifc = new DecompInterface();
        ifc.openProgram(currentProgram);
        long base = currentProgram.getImageBase().getOffset();
        StringBuilder out = new StringBuilder();
        out.append("B\t").append(Long.toHexString(base)).append("\n");
        Set<String> seen = new HashSet<>();
        for (String line : Files.readAllLines(addrs)) {
            if (line.isBlank()) continue;
            long off = Long.decode(line.trim());
            Address a = currentProgram.getImageBase().getNewAddress(off < base ? base + off : off);
            Function f = getFunctionAt(a);
            if (f == null) f = createFunction(a, null);
            if (f == null) continue;
            DecompileResults r = ifc.decompileFunction(f, 120, monitor);
            if (!r.decompileCompleted()) continue;
            out.append("T\t").append(line.trim()).append("\t").append(r.getDecompiledFunction().getC().hashCode()).append("\n");
            HighFunction hf = r.getHighFunction();
            List<ClangNode> tokens = new ArrayList<>();
            r.getCCodeMarkup().flatten(tokens);
            for (ClangNode n : tokens) {
                if (!(n instanceof ClangVariableToken)) continue;
                ClangVariableToken t = (ClangVariableToken) n;
                String text = t.getText();
                if (text == null || text.isEmpty() || seen.contains(text)) continue;
                HighSymbol hs = t.getHighSymbol(hf);
                if (hs == null || !hs.isGlobal()) continue;
                seen.add(text);
                VariableStorage st = hs.getStorage();
                String at = st != null && st.isMemoryStorage() ? Long.toHexString(st.getMinAddress().getOffset()) : "";
                Varnode vn = t.getVarnode();
                String access = vn != null && vn.isAddress() ? Integer.toString(vn.getSize()) : "";
                HighVariable hv = t.getHighVariable();
                String accessDecl = hv != null && vn != null && vn.isAddress() ? decl(hv.getDataType(), text) : "";
                out.append("G\t").append(text).append("\t").append(at).append("\t").append(hs.getSize()).append("\t").append(decl(hs.getDataType(), text)).append("\t").append(access).append("\t").append(accessDecl).append("\n");
            }
        }
        if (Files.exists(namesFile)) {
            SymbolTable table = currentProgram.getSymbolTable();
            for (String n : Files.readAllLines(namesFile)) {
                n = n.trim();
                if (n.isEmpty()) continue;
                Function g = null;
                for (Symbol s : table.getGlobalSymbols(n)) {
                    if (s.getSymbolType() == SymbolType.FUNCTION) g = getFunctionAt(s.getAddress());
                }
                if (g == null && n.startsWith("FUN_")) {
                    try { g = getFunctionAt(toAddr(Long.parseLong(n.substring(4), 16))); } catch (Exception e) { }
                }
                if (g == null) continue;
                Function real = g.isThunk() ? g.getThunkedFunction(true) : g;
                boolean ext = real == null || real.isExternal();
                String sig = "";
                if (!ext) {
                    DecompileResults r = ifc.decompileFunction(g, 60, monitor);
                    if (r.decompileCompleted()) sig = r.getDecompiledFunction().getSignature().replace("\n", " ");
                } else {
                    sig = g.getSignature().getPrototypeString();
                }
                out.append("F\t").append(n).append("\t").append(Long.toHexString(g.getEntryPoint().getOffset())).append("\t").append(ext ? 1 : 0).append("\t").append(sig).append("\n");
            }
        }
        out.append("END\n");
        Files.writeString(Paths.get(args[1], name + ".ghidra-names.tsv"), out.toString());
    }

    static String decl(DataType dt, String name) {
        if (dt == null) return "undefined " + name;
        if (dt instanceof Array) {
            Array a = (Array) dt;
            return decl(a.getDataType(), name + "[" + a.getNumElements() + "]");
        }
        if (dt instanceof Pointer) {
            DataType p = ((Pointer) dt).getDataType();
            if (p == null) return "void *" + name;
            if (p instanceof FunctionDefinition) return "code *" + name;
            return decl(p, p instanceof Array ? "(*" + name + ")" : "*" + name);
        }
        if (dt instanceof AbstractStringDataType) return "char " + name + "[" + Math.max(1, dt.getLength()) + "]";
        return dt.getDisplayName() + " " + name;
    }
}
