// Ghidra headless, many programs in one run: decompile each program's listed functions.
//   analyzeHeadless <proj> p -import <dir> -recursive -postScript DumpDecompDir.java <addrsDir> <outDir>
// For a program named N it reads <addrsDir>/N.addrs (one "0x…" address per line)
// and writes <outDir>/N.ghidra.json, a map from each address to its C.
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.*;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Program;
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
        // The addresses are the file's own (unlace's); Ghidra loads a position-independent ELF at
        // its own image base and records the file's base, so shift by the difference.
        long shift = 0;
        String original = currentProgram.getOptions(Program.PROGRAM_INFO).getString("ELF Original Image Base", null);
        if (original != null) shift = currentProgram.getImageBase().getOffset() - Long.decode(original);
        DecompInterface ifc = new DecompInterface();
        StringBuilder sb = new StringBuilder("{");
        try {
            ifc.openProgram(currentProgram);
            boolean first = true;
            for (String line : lines) {
                if (line.isBlank()) continue;
                String c;
                try {
                    Address a = currentProgram.getImageBase().getNewAddress(Long.parseUnsignedLong(line.trim().replaceFirst("^0[xX]", ""), 16) + shift);
                    Function f = getFunctionAt(a);
                    if (f == null) f = createFunction(a, null);
                    if (f == null) c = "// no function";
                    else {
                        DecompileResults r = ifc.decompileFunction(f, 120, monitor);
                        c = r.decompileCompleted() ? r.getDecompiledFunction().getC() : "// decompile failed: " + r.getErrorMessage();
                    }
                } catch (Exception e) {
                    c = "// error: " + e;
                }
                if (!first) sb.append(",");
                first = false;
                sb.append(quote(line.trim())).append(":").append(quote(c));
            }
        } finally {
            ifc.dispose();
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
