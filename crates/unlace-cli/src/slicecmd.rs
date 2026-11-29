//! `unlace slice <binary> <func> <0xaddr> <[space:]offset:size> [--forward] [decompile options]`:
//! the backward (default) or forward program slice of one value at one point of a decompiled
//! function. A front over `unlace decompile`: the console answers the query from the decompiled
//! SSA (see the `slice` console command), the listing goes to stderr as `[unlace slice]` lines,
//! and the decompiled text is printed exactly as `unlace decompile` prints it.

/// The `unlace slice` entry point, wired in the command table.
pub fn run(argv: &[String]) -> i32 {
    crate::args::report(query(argv))
}

const USAGE: &str = "usage: unlace slice <binary> <func> <0xaddr> <[space:]offset:size> [--forward] [decompile options]";

fn query(argv: &[String]) -> Result<i32, String> {
    if argv.len() < 4 || argv[2].starts_with("--") || argv[3].starts_with("--") {
        return Err(USAGE.into());
    }
    let (binary, func, point, varnode) = (&argv[0], &argv[1], &argv[2], &argv[3]);
    let mut forward = false;
    let mut forwarded: Vec<String> = vec![binary.clone(), func.clone()];
    let mut i = 4;
    while i < argv.len() {
        match argv[i].as_str() {
            "--forward" => forward = true,
            "--slice-query" => {
                // The query is produced here; a caller-supplied one would be a second point.
                return Err("--slice-query is set by unlace slice itself".into());
            }
            _ => forwarded.push(argv[i].clone()),
        }
        i += 1;
    }
    let direction = if forward { "forward" } else { "back" };
    forwarded.push("--slice-query".into());
    forwarded.push(format!("{direction}:{point}:{varnode}"));
    crate::decompile::main(&forwarded)
}
