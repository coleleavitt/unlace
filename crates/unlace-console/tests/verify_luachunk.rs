//! End-to-end gate for the `lua` load option: a real `luac` chunk of each release loads through
//! its chunk image (`loadimage_lua.rs`), names its functions and decompiles with the Lua
//! processor of its own version. Fixtures: `unlace-analysis/tests/fixtures/lua/README.md`.

use unlace_console::engine::{Bootstrap, ConsoleProgram};
use unlace_console::ifacedecomp::{
    DECOMPILE_MODULE, IfaceDecompData, execute, register_decomp_commands,
};
use unlace_console::ifaceterm::ConsoleCommands;
use unlace_decomp::loadoptions::LoadOptions;

use unlace_testkit::repo_root;

fn chunk_path(name: &str) -> String {
    repo_root()
        .join("crates/unlace-analysis/tests/fixtures/lua")
        .join(name)
        .to_str()
        .expect("UTF-8 fixture path")
        .to_string()
}

fn program(name: &str, lua: bool) -> Result<ConsoleProgram, String> {
    let specs = repo_root().join("specs").to_str().unwrap().to_string();
    let options = LoadOptions {
        lua,
        ..LoadOptions::default()
    };
    Bootstrap::new(&[specs.as_str()])
        .options(&options)
        .file(&chunk_path(name))
        .map_err(|error| error.to_string())
}

fn decompile(name: &str, func: &str) -> String {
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
        dcp.conf = Some(program(name, true).unwrap_or_else(|error| panic!("{name}: {error}")));
    }
    for _ in 0..count {
        execute(&mut status);
    }
    status.optr.clone()
}

const CHUNKS: [(&str, &str); 4] = [
    ("t-5.1.5.luac", "Lua 5.1 virtual machine"),
    ("t-5.2.4.luac", "Lua 5.2 virtual machine"),
    ("t-5.3.6.luac", "Lua 5.3 virtual machine"),
    ("t-5.4.7.luac", "Lua 5.4 virtual machine"),
];

/// `t.lua` has a main function and `inc`, the local function it defines at line 1.
#[test]
fn a_real_chunk_of_each_release_names_its_functions() {
    for (name, language) in CHUNKS {
        let prog = program(name, true).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(
            prog.description().starts_with(language),
            "{name}: {}",
            prog.description()
        );
        for function in ["lua_main", "inc"] {
            assert!(prog.lookup_symbol(function).is_some(), "{name}: {function}");
        }
    }
}

/// The route is the `lua` option's: off, a chunk is no recognized input.
#[test]
fn a_chunk_does_not_load_with_the_lua_option_off() {
    let error = program("t-5.4.7.luac", false).err().expect("not an image");
    assert!(error.contains("unrecognized input format"), "{error}");
}

#[test]
fn a_real_chunk_decompiles_its_nested_function() {
    for (name, _) in CHUNKS {
        let out = decompile(name, "inc");
        println!("== {name}\n{out}");
        assert!(
            !out.to_lowercase().contains("unimplemented"),
            "{name}\n{out}"
        );
        assert!(
            !out.to_lowercase().contains("bad instruction"),
            "{name}\n{out}"
        );
    }
}
