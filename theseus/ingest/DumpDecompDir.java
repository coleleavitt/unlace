// Ghidra headless, many programs in one run: decompile each program's listed functions.
//   analyzeHeadless <proj> p -import <dir> -recursive -postScript DumpDecompDir.java <addrsDir> <outDir>
// For a program named N it reads <addrsDir>/N.addrs (one "0x…" address per line)
// and writes <outDir>/N.ghidra.json, a map from each address to its C.
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.*;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import java.nio.file.*;
import java.util.*;

public class DumpDecompDir extends GhidraScript {
    @Override
    public void run() throws Exception {
        String[] args = getScriptArgs();
        String name = currentProgram.getName();
        Path addrs = Paths.get(args[0], name + ".addrs");
        if (!Files.exists(addrs)) return;
        List<String> lines = Files.readAllLines(addrs);
        DecompInterface ifc = new DecompInterface();
        ifc.openProgram(currentProgram);
        StringBuilder sb = new StringBuilder("{");
        boolean first = true;
        long base = currentProgram.getImageBase().getOffset();
        for (String line : lines) {
            if (line.isBlank()) continue;
            long off = Long.decode(line.trim());
            Address a = currentProgram.getImageBase().getNewAddress(off < base ? base + off : off);
            Function f = getFunctionAt(a);
            if (f == null) f = createFunction(a, null);
            String c;
            if (f == null) c = "// no function";
            else {
                DecompileResults r = ifc.decompileFunction(f, 120, monitor);
                c = r.decompileCompleted() ? r.getDecompiledFunction().getC() : "// decompile failed: " + r.getErrorMessage();
            }
            if (!first) sb.append(",");
            first = false;
            sb.append(quote(line.trim())).append(":").append(quote(c));
        }
        sb.append("}");
        Files.writeString(Paths.get(args[1], name + ".ghidra.json"), sb.toString());
    }

    static String quote(String s) {
        StringBuilder b = new StringBuilder("\"");
        for (char ch : s.toCharArray()) {
            switch (ch) {
                case '"': b.append("\\\""); break;
                case '\\': b.append("\\\\"); break;
                case '\n': b.append("\\n"); break;
                case '\r': b.append("\\r"); break;
                case '\t': b.append("\\t"); break;
                default:
                    if (ch < 0x20) b.append(String.format("\\u%04x", (int) ch));
                    else b.append(ch);
            }
        }
        return b.append("\"").toString();
    }
}
