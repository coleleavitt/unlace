//! End-to-end gate for `pdbtypes` and `pdblines`: a clang-cl `/Od /Z7` x64 PE
//! whose matching `.pdb` sits beside it. With the options off the functions are
//! named (the `pdb` pass) but untyped; with `pdbtypes` on, `rect_area` takes its
//! source parameters and its scope holds the stack array `buf` (its stores only
//! feed its own reads, so the printed C folds them away); with `pdblines` on, its
//! body carries `pdb_types.cpp:N` comments. Fixture recipe: `tests/fixtures/README.md`.

use unlace_console::engine::{ConsoleProgram, bootstrap_from_object};
use unlace_console::ifacedecomp::{
    DECOMPILE_MODULE, IfaceDecompData, execute, register_decomp_commands,
};
use unlace_console::ifaceterm::ConsoleCommands;

use unlace_testkit::repo_root;

fn program(options: &[(&str, &str)]) -> ConsoleProgram {
    let path = repo_root()
        .join("crates/unlace-analysis/tests/fixtures/pdb_types_x86_64.exe")
        .to_str()
        .expect("UTF-8 fixture path")
        .to_string();
    program_at(&path, options)
}

fn program_at(path: &str, options: &[(&str, &str)]) -> ConsoleProgram {
    let spec_roots = vec![repo_root().join("specs").to_str().unwrap().to_string()];
    let mut prog = bootstrap_from_object(path, "", &spec_roots)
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
    decompile_program(program(options), func)
}

fn decompile_program(prog: ConsoleProgram, func: &str) -> String {
    let cmds: Vec<String> = [
        format!("load function {func}"),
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
fn pdbtypes_names_parameters_and_locals() {
    let off = decompile("rect_area", &[]);
    assert!(off.contains("rect_area("), "got:\n{off}");
    assert!(
        !off.contains("scale"),
        "off has no source names, got:\n{off}"
    );
    let on = decompile("rect_area", &[("pdbtypes", "on")]);
    assert!(on.contains("scale"), "on names the parameter, got:\n{on}");

    // `sub rsp,0x28` puts `buf[0..3]` at `[rsp+0x0..0xc]`: entry SP - 40.
    let prog = program(&[("pdbtypes", "on")]);
    let entry = prog.lookup_symbol("rect_area").expect("rect_area");
    let locals = prog.dwarf_locals_for(entry.get_offset());
    let buf = locals
        .iter()
        .find(|(name, ..)| name == "buf")
        .unwrap_or_else(|| panic!("on seeds the stack array, got {locals:?}"));
    assert_eq!(buf.1.num_elements(), Some(4), "{buf:?}");
    assert_eq!(buf.1.get_size(), 16, "{buf:?}");
    assert_eq!(buf.2.get_offset(), (-40i64) as u64, "{buf:?}");
    assert!(
        program(&[]).dwarf_locals_for(entry.get_offset()).is_empty(),
        "off seeds no PDB locals"
    );
}

#[test]
fn pdblines_comments_the_body() {
    let off = decompile("rect_area", &[]);
    assert!(!off.contains("pdb_types.cpp:"), "got:\n{off}");
    let on = decompile("rect_area", &[("pdblines", "on")]);
    assert!(on.contains("pdb_types.cpp:"), "got:\n{on}");
}

/// A directory holding the fixture image and its `.pdb`, plus the sibling pair
/// when `with_sibling`: the same source built with `geo` renamed `lay`, `Rect`
/// `Frame` and `Point` `Pos`, so each struct has the layout of the image's under
/// another name. Returns the image's path in it.
fn image_dir(tag: &str, with_sibling: bool) -> String {
    let fixtures = repo_root().join("crates/unlace-analysis/tests/fixtures");
    let dir = crate::common::scratch_file(tag, "d");
    std::fs::create_dir_all(&dir).unwrap();
    let mut names = vec!["pdb_types_x86_64.exe", "pdb_types_x86_64.pdb"];
    if with_sibling {
        names.extend([
            "pdb_types_sibling_x86_64.exe",
            "pdb_types_sibling_x86_64.pdb",
        ]);
    }
    for name in names {
        std::fs::copy(fixtures.join(name), dir.join(name)).unwrap();
    }
    dir.join("pdb_types_x86_64.exe")
        .to_str()
        .unwrap()
        .to_string()
}

/// `pdbunify` renames the image's structs to the name a sibling PE's PDB gives
/// the same layout: `rect_area` takes the sibling's `lay::Frame *`, not `geo::Rect *`.
#[test]
fn pdbunify_names_an_image_struct_after_its_sibling() {
    let path = image_dir("pdbunify-sibling", true);
    let decompile_with =
        |options: &[(&str, &str)]| decompile_program(program_at(&path, options), "rect_area");
    let off = decompile_with(&[("pdbtypes", "on")]);
    assert!(
        off.contains("geo::Rect *r"),
        "off keeps the image's name:\n{off}"
    );
    let on = decompile_with(&[("pdbtypes", "on"), ("pdbunify", "on")]);
    assert!(
        on.contains("lay::Frame *r"),
        "on takes the sibling's name:\n{on}"
    );
    assert!(!on.contains("geo::Rect"), "{on}");
    assert!(
        on.contains("(r->extent).x - (r->origin).x"),
        "only the name moves, the layout and member names do not:\n{on}"
    );
}

/// With no sibling beside the image there is nothing to take a name from.
#[test]
fn pdbunify_without_a_sibling_changes_nothing() {
    let path = image_dir("pdbunify-alone", false);
    let alone = decompile_program(
        program_at(&path, &[("pdbtypes", "on"), ("pdbunify", "on")]),
        "rect_area",
    );
    assert!(alone.contains("geo::Rect *r"), "{alone}");
}
