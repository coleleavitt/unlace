//! `option dwarfondemand` keeps the ancestors of each reachable DIE, so a function is named
//! `outer::inner::Counter::bump` with the option on exactly as with it off. Without the
//! ancestors the filtered import names it `Counter::bump` and moves the qualified name into
//! the alias list. The fixture is `fixtures/dwarf_ondemand/ns.cpp` built by
//! `g++ -O0 -g -gdwarf-5 -no-pie`.
use crate::common;
use common::{repo_root, run_unlace};

fn functions(ondemand: &str) -> String {
    let bin = repo_root()
        .join("crates/unlace-cli/tests/fixtures/dwarf_ondemand/ns_x86_64")
        .to_str()
        .unwrap()
        .to_owned();
    let (stdout, stderr, code) =
        run_unlace(&["functions", &bin, "--option", "dwarfondemand", ondemand]);
    assert_eq!(code, 0, "{stderr}");
    stdout
}

#[test]
fn on_demand_import_names_namespaced_functions_like_the_eager_one() {
    let off = functions("off");
    for line in [
        "0x401136\touter::inner::Counter::bump\t(sub_401136)",
        "0x40115e\touter::inner::Counter::twice\t(sub_40115e)",
        "0x401170\touter::free_function\t(sub_401170)",
    ] {
        assert!(off.lines().any(|l| l == line), "{line}\n{off}");
    }
    assert_eq!(functions("on"), off);
}
