//! End-to-end gate for `noreturnfde`: a function whose own FDE ends right after
//! a call, with no return on any path, is no-return for its callers.
//!
//! Fixture: `noreturnfde_x86_64.so` (`gcc -shared -nostdlib` of the `.s`
//! alongside). `fatal`'s FDE ends after `call mydie@plt`, an import unlace cannot
//! know never returns; `g` calls `fatal` on one branch. `keeps` also ends its FDE
//! at `call mydie@plt` but returns on its other branch, and `h` calls it.

use std::path::PathBuf;

use unlace_console::engine::bootstrap_from_object;
use unlace_console::ifacedecomp::{
    DECOMPILE_MODULE, IfaceDecompData, execute, register_decomp_commands,
};
use unlace_console::ifaceterm::ConsoleCommands;

fn decompile(function: &str, on: bool) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let bin = root.join("crates/unlace-analysis/tests/fixtures/noreturnfde_x86_64.so");
    let spec_roots = vec![root.join("specs").to_str().unwrap().to_string()];
    let mut prog = bootstrap_from_object(bin.to_str().unwrap(), "", &spec_roots)
        .expect("bootstrap fixture with built processor specs");
    prog.arch_mut()
        .set_unlace_option("noreturnfde", if on { "on" } else { "off" })
        .expect("noreturnfde flips");
    prog.commit_pending_analysis()
        .expect("analysis commit succeeds");
    let cmds: Vec<String> = [
        format!("load function {function}"),
        "decompile".into(),
        "print C".into(),
    ]
    .to_vec();
    let count = cmds.len();
    let mut status = ConsoleCommands::into_status(cmds);
    register_decomp_commands(&mut status);
    {
        let data = status.get_data_mut(DECOMPILE_MODULE).unwrap();
        let dcp = data.as_any_mut().downcast_mut::<IfaceDecompData>().unwrap();
        dcp.conf = Some(prog);
    }
    for _ in 0..count {
        execute(&mut status);
    }
    status.optr.clone()
}

#[test]
fn a_call_to_a_sealed_function_does_not_return() {
    let on = decompile("g", true);
    assert!(on.contains("fatal(); // no-return"), "got:\n{on}");
    let off = decompile("g", false);
    assert!(!off.contains("no-return"), "got:\n{off}");
}

#[test]
fn a_sealed_call_with_a_returning_path_proves_nothing() {
    let on = decompile("h", true);
    assert!(on.contains("keeps("), "got:\n{on}");
    assert!(!on.contains("no-return"), "got:\n{on}");
}
