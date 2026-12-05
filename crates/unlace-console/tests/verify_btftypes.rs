//! End-to-end gate for the `btf_types` function prototypes: an eBPF object that carries
//! BTF and no DWARF. With the option off the functions read `a0`, `a1`; with it on each
//! global function takes the return type, parameter types and parameter names of its BTF
//! `FUNC_PROTO`. Fixture recipe: `tests/fixtures/ebpf/README.md` in `unlace-cli`.

use unlace_console::engine::{ConsoleProgram, bootstrap_from_object};
use unlace_console::ifacedecomp::{
    DECOMPILE_MODULE, IfaceDecompData, execute, register_decomp_commands,
};
use unlace_console::ifaceterm::ConsoleCommands;

use unlace_testkit::repo_root;

fn program(options: &[(&str, &str)]) -> ConsoleProgram {
    let root = repo_root();
    let spec_roots = vec![root.join("specs").to_str().unwrap().to_string()];
    let path = root
        .join("crates/unlace-cli/tests/fixtures/ebpf/bpf_btf.o")
        .to_str()
        .expect("UTF-8 fixture path")
        .to_string();
    let mut prog = bootstrap_from_object(&path, "", &spec_roots)
        .expect("bootstrap fixture with built processor specs");
    for (name, value) in options {
        prog.arch_mut()
            .set_unlace_option(name, value)
            .expect("a registered option");
    }
    prog.commit_pending_analysis()
        .expect("analysis commit succeeds");
    prog
}

fn decompile(func: &str, options: &[(&str, &str)]) -> String {
    let cmds = vec![
        format!("load function {func}"),
        "decompile".to_string(),
        "print C".to_string(),
    ];
    let count = cmds.len();
    let mut status = ConsoleCommands::into_status(cmds);
    register_decomp_commands(&mut status);
    {
        let data = status.get_data_mut(DECOMPILE_MODULE).unwrap();
        let dcp = data.as_any_mut().downcast_mut::<IfaceDecompData>().unwrap();
        dcp.conf = Some(program(options));
    }
    for _ in 0..count {
        execute(&mut status);
    }
    status.optr.clone()
}

/// The first line of the printed function: its signature.
fn signature(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

#[test]
fn btf_types_gives_the_programs_their_declared_prototypes() {
    let off = decompile("xdp_prog", &[]);
    assert_eq!(
        signature(&off),
        "unsigned long long xdp_prog(unsigned long long a0)",
        "{off}"
    );
    let on = decompile("xdp_prog", &[("btf_types", "on")]);
    assert_eq!(signature(&on), "int xdp_prog(xdp_md *ctx)", "{on}");
    let on = decompile("count_packet", &[("btf_types", "on")]);
    assert_eq!(
        signature(&on),
        "int count_packet(xdp_md *ctx,pkt_stats *st)",
        "{on}"
    );
}

/// `poke(union opaque *, unsigned int)`: a union has no unlace form, so the pointer reads
/// as a pointer to an unknown byte and the prototype stays; its `void` result is kept.
#[test]
fn btf_types_keeps_a_prototype_whose_pointer_parameter_is_a_union() {
    let on = decompile("poke", &[("btf_types", "on")]);
    assert!(signature(&on).starts_with("void poke("), "{on}");
    assert!(signature(&on).contains("slot,unsigned int n)"), "{on}");
}
