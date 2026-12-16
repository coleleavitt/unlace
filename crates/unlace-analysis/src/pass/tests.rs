use super::*;

fn pieces(name: &str, innames: &[&str]) -> unlace_decomp::fspec::PrototypePieces {
    unlace_decomp::fspec::PrototypePieces {
        name: name.to_string(),
        outtype: None,
        intypes: Vec::new(),
        innames: innames.iter().map(|n| n.to_string()).collect(),
        first_var_arg_slot: -1,
        output_storage: None,
        input_storage: Vec::new(),
        unlace_library_names: None,
    }
}

#[test]
fn swift_declared_prototypes_are_sanitized() {
    let mut out = AnalysisOutput::default();
    out.swift_types.declared.push(SwiftDeclaredFact {
        func_addr: 0x1000,
        model: "__swiftcall",
        self_slot: None,
        self_reg: "x20",
        exploded_self: None,
        pieces: pieces("m.f(x:)", &["la\x01bel"]),
    });
    out.sanitize_names(NameChars::Ident);
    let p = &out.swift_types.declared[0].pieces;
    assert!(
        p.name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    );
    assert!(!p.innames[0].contains('\x01'));
}
