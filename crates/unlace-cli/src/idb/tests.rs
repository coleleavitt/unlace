use super::*;

use unlace_idb::{Comment, LocalType, TypeInfo};

fn function(start: u64, name: &str, prototype: Option<&str>) -> Function {
    Function {
        start,
        end: start + 0x10,
        name: name.to_string(),
        named: true,
        no_return: false,
        library: false,
        thunk: false,
        type_info: prototype.map(|_| TypeInfo::default()),
        prototype: prototype.map(str::to_string),
        comment: None,
        repeatable_comment: None,
        tails: Vec::new(),
        frame: Default::default(),
        regvars: Vec::new(),
        hexrays: Default::default(),
    }
}

fn local(name: &str, declaration: &str) -> LocalType {
    LocalType {
        ordinal: 0,
        name: name.to_string(),
        declaration: declaration.to_string(),
    }
}

const ALL: Selection = Selection {
    types: true,
    comments: true,
};

#[test]
fn maps_ida_processors_to_sleigh_targets() {
    assert_eq!(
        sleigh_target("metapc", 64, false).as_deref(),
        Some("x86:LE:64:default")
    );
    assert_eq!(
        sleigh_target("metapc", 32, false).as_deref(),
        Some("x86:LE:32:default")
    );
    assert_eq!(
        sleigh_target("ARM", 64, false).as_deref(),
        Some("AARCH64:LE:64:v8A")
    );
    assert_eq!(
        sleigh_target("ARM", 32, false).as_deref(),
        Some("ARM:LE:32:v8")
    );
    assert_eq!(
        sleigh_target("ARMB", 32, true).as_deref(),
        Some("ARM:BE:32:v8")
    );
    assert_eq!(
        sleigh_target("mipsb", 32, true).as_deref(),
        Some("MIPS:BE:32:default")
    );
    assert_eq!(
        sleigh_target("mipsl", 64, false).as_deref(),
        Some("MIPS:LE:64:default")
    );
    assert_eq!(
        sleigh_target("ppc", 32, true).as_deref(),
        Some("PowerPC:BE:32:default")
    );
    assert_eq!(
        sleigh_target("riscv", 64, false).as_deref(),
        Some("RISCV:LE:64:RV64GC")
    );
    assert_eq!(sleigh_target("no-such-cpu", 32, false), None);
}

#[test]
fn turns_a_database_into_directives() {
    let mut exit = function(0x2000, ".exit", Some("void _exit(int status)"));
    exit.no_return = true;
    let mut main = function(0x1000, "main", Some("int main(int argc, char **argv)"));
    main.comment = Some("entry\npoint".to_string());
    let mut custom = function(0x3000, "custom", None);
    custom.type_info = Some(TypeInfo::default());
    let db = Database {
        functions: vec![main, exit, custom],
        comments: vec![
            Comment {
                address: 0x1004,
                kind: CommentKind::Regular,
                text: "the loop".to_string(),
            },
            Comment {
                address: 0x1008,
                kind: CommentKind::Regular,
                text: "argc".to_string(),
            },
            Comment {
                address: 0x9000,
                kind: CommentKind::Regular,
                text: "outside every function".to_string(),
            },
        ],
        types: vec![local("DWORD", "typedef unsigned int DWORD;")],
        ..Database::default()
    };
    let k = knowledge(&db, ALL);
    assert_eq!(
        k.directives,
        [
            "typedef typedef unsigned int DWORD;",
            "function 0x1000-0x1010=main",
            "function 0x2000-0x2010=.exit",
            "noreturn 0x2000",
            "function 0x3000-0x3010=custom",
            "prototype 0x1000 int main(int argc, char **argv)",
            "prototype 0x2000 void _exit(int status)",
            "comment 0x1000 entry point",
            "comment 0x1004 the loop",
        ]
    );
    assert_eq!(k.noreturn, [0x2000]);
    assert_eq!(k.skipped.len(), 1);
    assert_eq!(k.skipped[0].0, "prototype 0x3000");
    for d in &k.directives {
        unlace_console::assertsyntax::parse_directive(d).unwrap_or_else(|e| panic!("{d}: {e}"));
    }
    let bare = knowledge(
        &db,
        Selection {
            types: false,
            comments: false,
        },
    );
    assert!(bare.directives.iter().all(|d| {
        ["function ", "noreturn ", "prototype "]
            .iter()
            .any(|kind| d.starts_with(kind))
    }));
}

#[test]
fn a_function_with_tails_has_no_declared_end() {
    let mut f = function(0x1000, "split", None);
    f.tails.push((0x5000, 0x5020));
    let db = Database {
        functions: vec![f],
        ..Database::default()
    };
    let k = knowledge(&db, ALL);
    assert_eq!(k.directives, ["function 0x1000=split"]);
}

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/idb/cat.i64");

/// `prepare_args` writes the fixture's directives to one file per process and
/// database name, so the tests that prepare it and delete that file take turns.
static ASSERT_FILE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn reads_the_fixture_database() {
    let db = open(FIXTURE, true).expect("the fixture opens");
    assert_eq!(db.info.processor, "metapc");
    assert_eq!(db.info.bitness, 64);
    assert_eq!(
        sleigh_target(&db.info.processor, db.info.bitness, db.info.big_endian).as_deref(),
        Some("x86:LE:64:default")
    );
    assert!(db.functions.iter().any(|f| f.name == "main"));
    let main = db.functions.iter().find(|f| f.name == "main").unwrap();
    assert!(db.memory.iter().any(|run| {
        run.perms.execute
            && run.start <= main.start
            && main.start < run.start + run.bytes.len() as u64
    }));
    let k = knowledge(&db, ALL);
    assert_eq!(k.counts["functions"], db.functions.len());
    assert!(k.counts["prototypes"] > 0);
    assert!(k.counts["types"] > 0);
    assert!(
        db.types
            .iter()
            .any(|t| t.declaration.starts_with("struct option {"))
    );
    for d in k.directives.iter().filter(|d| d.starts_with("function ")) {
        unlace_console::assertsyntax::parse_directive(d).unwrap_or_else(|e| panic!("{d}: {e}"));
    }
}

#[test]
fn info_and_list_documents() {
    let db = open(FIXTURE, false).expect("the fixture opens");
    let info = info_json(FIXTURE, &db);
    assert_eq!(info["target"], "x86:LE:64:default");
    assert_eq!(info["counts"]["functions"], db.functions.len());
    for kind in [
        "functions",
        "segments",
        "names",
        "comments",
        "types",
        "entries",
    ] {
        records(&db, kind).unwrap_or_else(|e| panic!("{kind}: {e}"));
    }
    assert!(records(&db, "bogus").is_err());
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    args.windows(2)
        .filter(|w| w[0] == flag)
        .map(|w| w[1].as_str())
        .collect()
}

#[test]
fn a_database_input_becomes_a_raw_load() {
    let _turn = ASSERT_FILE.lock().unwrap_or_else(|e| e.into_inner());
    assert!(is_database_file(FIXTURE));
    let mut args = strings(&[FIXTURE, "--json"]);
    let mut temp = Vec::new();
    prepare_args("decompile-all", &mut args, &mut temp).expect("prepares");
    assert_eq!(after(&args, "--target"), ["x86:LE:64:default"]);
    assert!(args.iter().any(|a| a == "--raw-image"));
    assert_eq!(after(&args, "--base"), ["0x400000"]);
    let db = open(FIXTURE, false).unwrap();
    assert_eq!(after(&args, "--entry").len(), db.functions.len());
    let assert_file = after(&args, "--assert");
    assert_eq!(assert_file.len(), 1);
    let path = assert_file[0].strip_prefix('@').expect("an @file");
    assert_eq!(temp, [PathBuf::from(path)]);
    let directives = std::fs::read_to_string(path).expect("written");
    assert!(
        directives
            .lines()
            .any(|l| l.starts_with("function ") && l.ends_with("=main"))
    );
    unlace_console::assertsyntax::parse_directive_flag(assert_file[0]).expect("every line parses");
    let _ = std::fs::remove_file(path);

    let mut again = args.clone();
    prepare_args("decompile-all", &mut again, &mut Vec::new()).unwrap();
    assert_eq!(again, args, "an already raw argument list is left alone");
}

#[test]
fn names_select_through_the_database() {
    let _turn = ASSERT_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let main = function_address(FIXTURE, "main").expect("main");
    assert!(main.starts_with("0x"));
    assert!(function_address(FIXTURE, "no_such_function").is_err());

    let mut args = strings(&[FIXTURE, "--functions", "main", "--json"]);
    let mut temp = Vec::new();
    prepare_args("decompile-all", &mut args, &mut temp).unwrap();
    assert!(!args.iter().any(|a| a == "--functions"));
    assert_eq!(after(&args, "--addr"), [main.as_str()]);
    assert!(after(&args, "--entry").is_empty());
    for path in temp {
        let _ = std::fs::remove_file(path);
    }

    let mut args = strings(&[FIXTURE, "main"]);
    let mut temp = Vec::new();
    prepare_args("decompile", &mut args, &mut temp).unwrap();
    assert!(after(&args, "--entry").is_empty());
    for path in temp {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn the_raw_load_maps_segments_and_no_return_functions() {
    let load = raw_load(FIXTURE).unwrap().expect("a database");
    assert!(!load.runs.is_empty());
    assert!(
        load.runs
            .windows(2)
            .all(|w| w[0].0 + w[0].1.len() as u64 <= w[1].0)
    );
    let db = open(FIXTURE, false).unwrap();
    let exit = db
        .functions
        .iter()
        .find(|f| f.no_return)
        .expect("a no-return function");
    assert!(load.noreturn.contains(&exit.start));
    let notice = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/idb/NOTICE.md");
    assert!(!is_database_file(notice));
    assert!(raw_load(notice).unwrap().is_none());
}

#[test]
fn export_publish_replaces_only_with_force() {
    let dir = tempfile::tempdir().unwrap();
    let (temp, out) = (
        dir.path().join(".out.partial"),
        dir.path().join("out.sqlite"),
    );
    std::fs::write(&temp, b"new").unwrap();
    std::fs::write(&out, b"raced in").unwrap();
    let err = export_sqlite::publish(&temp, &out, false).unwrap_err();
    assert!(err.to_string().contains("--force"), "{err}");
    assert_eq!(std::fs::read(&out).unwrap(), b"raced in");
    export_sqlite::publish(&temp, &out, true).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), b"new");
    assert!(!temp.exists());

    let fresh = dir.path().join("fresh.sqlite");
    std::fs::write(&temp, b"first").unwrap();
    export_sqlite::publish(&temp, &fresh, false).unwrap();
    assert_eq!(std::fs::read(&fresh).unwrap(), b"first");
    assert!(!temp.exists());
}

#[test]
fn the_assert_file_does_not_follow_a_planted_name() {
    let _turn = ASSERT_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let victim = dir.path().join("victim");
    std::fs::write(&victim, b"keep").unwrap();
    let planted =
        std::env::temp_dir().join(format!("unlace-idb-{}-cat.i64.assert", std::process::id()));
    let _ = std::fs::remove_file(&planted);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&victim, &planted).unwrap();
    let mut args = strings(&[FIXTURE]);
    let mut temp = Vec::new();
    prepare_args("decompile-all", &mut args, &mut temp).unwrap();
    let _ = std::fs::remove_file(&planted);
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
    assert_eq!(temp.len(), 1);
    assert_ne!(temp[0], planted);
    for path in temp {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn a_c_spelling_shared_by_two_functions_is_ambiguous() {
    let db = Database {
        functions: vec![function(0x1000, "a.b", None), function(0x2000, "a$b", None)],
        ..Database::default()
    };
    assert!(
        find_function(&db, "db", "a_b")
            .unwrap_err()
            .contains("2 functions")
    );
    assert_eq!(find_function(&db, "db", "a.b").unwrap(), 0x1000);
    assert!(find_function(&db, "db", "zzz").is_err());
}

#[test]
fn an_empty_functions_list_is_refused() {
    let _turn = ASSERT_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut args = strings(&[FIXTURE, "--functions", " , "]);
    let mut temp = Vec::new();
    assert!(prepare_args("decompile-all", &mut args, &mut temp).is_err());
    assert!(after(&args, "--entry").is_empty());
}

#[test]
fn data_pointers_follow_the_memory_model() {
    let info = |memory_model: u8, bitness: u32, size_int: u8| unlace_idb::Info {
        memory_model,
        bitness,
        size_int,
        ..unlace_idb::Info::default()
    };
    assert_eq!(data_pointer_size(&info(0x00, 16, 2)), 2);
    assert_eq!(
        data_pointer_size(&info(0x06, 16, 2)),
        4,
        "large model: far data"
    );
    assert_eq!(
        data_pointer_size(&info(0x02, 16, 2)),
        2,
        "small model: near data"
    );
    assert_eq!(data_pointer_size(&info(0x03, 32, 4)), 4);
    assert_eq!(data_pointer_size(&info(0x01, 64, 4)), 8);
}

#[test]
fn an_unreadable_type_library_is_reported() {
    let mut db = Database {
        til: Some(b"IDATIL\0garbage".to_vec()),
        ..Database::default()
    };
    render_types(&mut db);
    assert!(
        db.errors.iter().any(|e| e.starts_with("type library:")),
        "{:?}",
        db.errors
    );
}

fn input_of(bytes: &[u8], name: &str) -> unlace_idb::Info {
    let id = BinaryIdentity::of_bytes(bytes, None);
    unlace_idb::Info {
        input_file: Some(format!("C:\\work\\{name}")),
        input_size: Some(bytes.len() as u64),
        input_sha256: Some(id.sha256),
        ..Default::default()
    }
}

#[test]
fn the_input_beside_the_database_is_found_by_its_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let bytes = b"\x7fELF the input".to_vec();
    let db = Database {
        info: input_of(&bytes, "tool"),
        ..Default::default()
    };
    let db_path = dir.join("tool.i64").to_string_lossy().into_owned();
    assert_eq!(beside_binary(&db, &db_path), None, "nothing beside yet");
    std::fs::write(dir.join("tool"), b"\x7fELF another file").unwrap();
    assert_eq!(
        beside_binary(&db, &db_path),
        None,
        "a different file is not the input"
    );
    std::fs::write(dir.join("tool"), &bytes).unwrap();
    assert_eq!(beside_binary(&db, &db_path), Some(dir.join("tool")));
    std::fs::remove_file(dir.join("tool")).unwrap();
    let renamed = dir.join("renamed.i64").to_string_lossy().into_owned();
    std::fs::write(dir.join("tool"), &bytes).unwrap();
    assert_eq!(
        beside_binary(&db, &renamed),
        Some(dir.join("tool")),
        "the name IDA recorded for the input also counts"
    );
}

#[test]
fn extern_functions_bind_to_the_binary_by_name() {
    let mut getpid = function(0x9000, "getpid", Some("__pid_t getpid(void)"));
    getpid.no_return = true;
    let db = Database {
        segments: vec![unlace_idb::Segment {
            start: 0x9000,
            end: 0x9100,
            name: Some("extern".to_string()),
            class: None,
            perms: None,
            bitness: 64,
            kind: "xtrn".to_string(),
        }],
        functions: vec![function(0x1000, "main", Some("int main(void)")), getpid],
        ..Default::default()
    };
    let k = for_binary(&db, knowledge(&db, ALL));
    assert!(
        k.directives
            .contains(&"function 0x1000-0x1010=main".to_string()),
        "{:?}",
        k.directives
    );
    assert!(
        k.directives
            .contains(&"prototype getpid __pid_t getpid(void)".to_string()),
        "{:?}",
        k.directives
    );
    assert!(
        !k.directives.iter().any(|d| d.contains("0x9000")),
        "no directive names the extern segment: {:?}",
        k.directives
    );
    assert!(
        k.directives.contains(&"noreturn getpid".to_string()),
        "the no-return flag follows the import: {:?}",
        k.directives
    );
}

#[test]
fn a_tail_below_the_entry_is_noted_from_its_chunk() {
    let mut f = function(0x2000, "split", None);
    f.tails.push((0x1000, 0x1010));
    let db = Database {
        functions: vec![f],
        ..Default::default()
    };
    let note = interior_note(&db, "0x1008").expect("interior");
    assert!(note.contains("interior to split (0x1000+0x8)"), "{note}");
}

fn segment_at(start: u64, end: u64, kind: &str) -> unlace_idb::Segment {
    unlace_idb::Segment {
        start,
        end,
        name: None,
        class: None,
        perms: None,
        bitness: 64,
        kind: kind.to_string(),
    }
}

#[cfg(target_os = "linux")]
#[test]
fn only_an_object_at_the_databases_addresses_replaces_it() {
    use object::{Object, ObjectSection};
    let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let text = object::File::parse(&*bytes)
        .unwrap()
        .section_by_name(".text")
        .map(|s| (s.address(), s.address() + s.size()))
        .unwrap();
    let db = |delta: u64| Database {
        segments: vec![
            segment_at(text.0 + delta, text.1 + delta, "code"),
            segment_at(0x7fff_0000_0000, 0x7fff_0000_0100, "xtrn"),
        ],
        ..Default::default()
    };
    assert!(loads_alike(&db(0), &bytes));
    assert!(
        !loads_alike(&db(0x10_0000_0000), &bytes),
        "a database IDA rebased keeps its own segments"
    );
    assert!(
        !loads_alike(&db(0), &[0x90, 0x90, 0xc3]),
        "headerless bytes keep the database's segments"
    );
}

#[test]
fn c_spelled_selectors_name_the_entry_on_the_binary() {
    let db = Database {
        functions: vec![
            function(0x1000, "foo.bar", None),
            function(0x2000, "main", None),
        ],
        ..Default::default()
    };
    let mut args = strings(&["bin", "--functions", "foo_bar,main,other"]);
    respell_selectors(&db, "decompile-all", &mut args);
    assert_eq!(after(&args, "--functions"), ["main,other"]);
    assert_eq!(after(&args, "--addr"), ["0x1000"]);
    let mut args = strings(&["bin", "--functions", "foo_bar"]);
    respell_selectors(&db, "decompile-all", &mut args);
    assert!(after(&args, "--functions").is_empty(), "{args:?}");
    assert_eq!(after(&args, "--addr"), ["0x1000"]);
    let mut args = strings(&["bin", "foo_bar"]);
    respell_selectors(&db, "decompile", &mut args);
    assert_eq!(args, ["bin", "0x1000"]);
    let mut args = strings(&["bin", "main"]);
    respell_selectors(&db, "decompile", &mut args);
    assert_eq!(args, ["bin", "main"]);
}

#[test]
fn a_project_bound_to_the_database_keeps_its_load() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("target.i64");
    std::fs::write(&db_path, b"IDA1 the database").unwrap();
    let bound = tmp.path().join("target.i64.unlace");
    let identity = BinaryIdentity::of_file(&db_path).unwrap();
    Project::create(&bound, &identity, false).unwrap();
    let other = tmp.path().join("target.unlace");
    Project::create(
        &other,
        &BinaryIdentity::of_bytes(b"the binary", None),
        false,
    )
    .unwrap();
    let db_str = db_path.to_string_lossy().into_owned();
    let with =
        |project: &Path| strings(&[&db_str, "main", "--project", &project.to_string_lossy()]);
    assert!(project_bound_to(&with(&bound), &db_str));
    assert!(!project_bound_to(&with(&other), &db_str));
    assert!(!project_bound_to(&strings(&[&db_str, "main"]), &db_str));
}

#[test]
fn an_address_inside_a_function_is_noted() {
    let db = Database {
        functions: vec![function(0x1000, "main", None)],
        ..Default::default()
    };
    let note = interior_note(&db, "0x1008").expect("interior");
    assert!(note.contains("interior to main (0x1000+0x8)"), "{note}");
    assert_eq!(interior_note(&db, "0x1000"), None, "an entry");
    assert_eq!(interior_note(&db, "0x2000"), None, "outside every function");
    assert_eq!(interior_note(&db, "main"), None, "a name");
}

const ANNOTATED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/idb/cat-annotated.i64"
);

/// The analyst's Hex-Rays edits and operand forms land as the directives that mean
/// the same thing.
#[test]
fn hexrays_edits_become_exact_directives() {
    let db = open(ANNOTATED, false).expect("the fixture opens");
    let k = knowledge(&db, ALL);
    let has = |d: &str| k.directives.iter().any(|x| x == d);
    assert!(
        k.directives
            .iter()
            .any(|d| d == "callproto 0x4026c0::0x4026dd int __fastcall f(int a, char *b)"),
        "{:?}",
        k.directives
    );
    // Hex-Rays' hex wins over IDA's dec on the same instruction.
    assert!(has("format 0x401a40::0x401ad4 hex"));
    assert!(!has("format 0x401a40::0x401ad4 dec"));
    assert!(has("format 0x401a40::0x401add char"));
    assert!(
        !k.directives
            .iter()
            .any(|d| d.starts_with("format") && d.ends_with(" hex") && !d.contains("0x401ad4"))
    );
    assert!(
        k.directives
            .iter()
            .any(|d| d.starts_with("comment 0x401a6f ") && d.contains("hx user comment"))
    );
    assert_eq!(k.counts.get("callprotos"), Some(&1));
    assert!(!k.directives.iter().any(|d| d.starts_with("callee ")));
    assert!(!k.directives.iter().any(|d| d.starts_with("bytes ")));
}

/// A prototype naming a standard type the database does not define (`size_t`,
/// `FILE`) is stated, after declarations of those types from unlace's type library;
/// named and typed globals become `data`.
#[test]
fn standard_types_and_globals_are_declared() {
    let db = open(FIXTURE, false).expect("the fixture opens");
    let k = knowledge(&db, ALL);
    let at = |prefix: &str| k.directives.iter().position(|d| d.starts_with(prefix));
    let proto = at("prototype 0x401650 size_t ").expect("__fpending's prototype");
    let size_t = at("typedef typedef unsigned long size_t;").expect("size_t declared");
    assert!(size_t < proto);
    assert!(at("typedef typedef struct _IO_FILE FILE;").is_some_and(|i| i < proto));
    assert!(k.counts["prototypes"] > 100, "{:?}", k.counts);
    for d in &k.directives {
        unlace_console::assertsyntax::parse_directive(d).unwrap_or_else(|e| panic!("{d}: {e}"));
    }

    let db = open(ANNOTATED, false).expect("the fixture opens");
    let k = knowledge(&db, ALL);
    let has = |d: &str| k.directives.iter().any(|x| x == d);
    assert!(
        has("data 0x60b320 unsigned int g_counter"),
        "{:?}",
        k.directives
    );
    assert!(has("data 0x60b330 int g_table[4]"));
    assert!(!k.directives.iter().any(|d| d.starts_with("data 0x4089a8 ")));
}

/// `__usercall` and `__userpurge` prototypes are spelled with their locations, as
/// unlace's IDA dialect reads them.
#[test]
fn usercall_prototypes_keep_their_locations() {
    let db = open(ANNOTATED, false).expect("the fixture opens");
    let k = knowledge(&db, ALL);
    let has = |d: &str| k.directives.iter().any(|x| x == d);
    assert!(
        has(
            "prototype 0x402770 long long __usercall sub_402770@<rax>(long long a@<rcx>, int b@<^8>, char c@<ch>)"
        ),
        "{:?}",
        k.directives
            .iter()
            .filter(|d| d.starts_with("prototype 0x402"))
            .collect::<Vec<_>>()
    );
    assert!(has(
        "prototype 0x402b10 int __userpurge sub_402B10@<eax>(int a@<edi>, int b)"
    ));
    assert_eq!(
        split_parameters("int a, void (*f)(int, char), char b[2]"),
        ["int a", "void (*f)(int, char)", "char b[2]"]
    );
}

/// A Hex-Rays variable edit lands on the local it is keyed by: its storage and the
/// instruction that defines it. Hex-Rays records `hx_first` one byte into the
/// `xor r14d, r14d` at 0x401a44 that defines it; the key names the instruction.
/// The name is stated on its own too, so it holds when unlace refuses the type.
#[test]
fn hexrays_variables_are_keyed_by_storage() {
    let db = open(ANNOTATED, false).expect("the fixture opens");
    let main = db
        .functions
        .iter()
        .find(|f| f.start == 0x401a40)
        .expect("main");
    let v = &main.hexrays.variables[0];
    assert_eq!((v.definition, v.instruction), (0x401a45, 0x401a44));
    let k = knowledge(&db, ALL);
    let has = |d: &str| k.directives.iter().any(|x| x == d);
    let at = |d: &str| k.directives.iter().position(|x| x == d);
    assert!(
        has("type 0x401a40::0x401a44@%R14 long long hx_first"),
        "{:?}",
        k.directives
            .iter()
            .filter(|d| d.starts_with("type ") || d.starts_with("name "))
            .collect::<Vec<_>>()
    );
    assert!(
        at("name 0x401a40::0x401a44@%R14 hx_first")
            < at("type 0x401a40::0x401a44@%R14 long long hx_first")
    );
    assert!(has("comment 0x401a44 hx_first: hx comment on a variable"));
    for d in k.directives.iter().filter(|d| d.starts_with("type ")) {
        unlace_console::assertsyntax::parse_directive(d).unwrap_or_else(|e| panic!("{d}: {e}"));
    }
}

/// The typed members of an IDA 9 frame become stack locals at their offset from the
/// stack pointer at entry; width-only members (`_QWORD var_178`) and the return
/// address do not.
#[test]
fn frame_members_become_stack_locals() {
    let db = open(ANNOTATED, false).expect("the fixture opens");
    let k = knowledge(&db, ALL);
    let has = |d: &str| k.directives.iter().any(|x| x == d);
    let main: Vec<&String> = k
        .directives
        .iter()
        .filter(|d| d.starts_with("stack 0x401a40::"))
        .collect();
    assert!(has("stack 0x401a40::-0x178 char *saved_ptr"), "{main:?}");
    assert!(has("stack 0x401a40::-0x164 int mode"), "{main:?}");
    assert!(has("stack 0x401a40::-0x120 int argc"), "{main:?}");
    assert!(has("stack 0x401a40::-0x110 void *var_110"), "{main:?}");
    // Renamed by the analyst but left untyped: stated at its width.
    assert!(has("stack 0x401a40::-0xf8 unsigned char flag_b"), "{main:?}");
    assert!(
        !main
            .iter()
            .any(|d| d.contains("var_178"))
    );
    assert!(
        k.skipped
            .iter()
            .any(|(what, _)| what.starts_with("register variable argv_copy"))
    );
    for d in k.directives.iter().filter(|d| d.starts_with("stack ")) {
        unlace_console::assertsyntax::parse_directive(d).unwrap_or_else(|e| panic!("{d}: {e}"));
    }
}

/// A Hex-Rays variable's storage is spelled at its own width: the register of that
/// width, and a stack slot of that size, or none when its type does not say.
#[test]
fn variable_storage_has_the_variables_width() {
    let db = open(ANNOTATED, false).expect("the fixture opens");
    let main = db
        .functions
        .iter()
        .find(|f| f.start == 0x401a40)
        .expect("main");
    let r14 = &main.hexrays.variables[0].location;
    assert_eq!(
        variable_storage(&db, main, 0, r14, Some(8)).as_deref(),
        Some("%R14")
    );
    assert_eq!(
        variable_storage(&db, main, 0, r14, Some(4)).as_deref(),
        Some("%R14D")
    );
    assert_eq!(
        variable_storage(&db, main, 0, r14, None).as_deref(),
        Some("%R14")
    );
    let frame = (main.frame.locals + main.frame.saved) as i64;
    let slot = unlace_idb::VarLocation::Stack(frame - 0xc8);
    assert_eq!(
        variable_storage(&db, main, 0, &slot, Some(144)).as_deref(),
        Some("[stack,-0xc8,144]")
    );
    assert_eq!(
        variable_storage(&db, main, 0, &slot, None).as_deref(),
        Some("[stack,-0xc8]")
    );
}

/// Hex-Rays reapplies its saved offsets against the delta it computes at each
/// decompile, so a saved delta that puts the variables off the frame's members is
/// stale and none is used; one that puts them on the members is kept.
#[test]
fn a_stale_hexrays_delta_is_replaced_by_the_frames() {
    let db = open(ANNOTATED, false).expect("the fixture opens");
    let mut main = db
        .functions
        .iter()
        .find(|f| f.start == 0x401a40)
        .expect("main")
        .clone();
    let t = main.frame.type_info.clone().expect("an IDA 9 frame");
    let sizes = unlace_idb::Sizes {
        int: 4,
        bool: 1,
        enumeration: 4,
        pointer: 8,
    };
    let starts: Vec<i64> = unlace_idb::frame_members(&t.type_bytes, &t.fields, sizes, true)
        .expect("members")
        .iter()
        .filter(|m| !m.special)
        .map(|m| m.offset as i64)
        .collect();
    let variable = |hx: i64| unlace_idb::UserVariable {
        location: unlace_idb::VarLocation::Stack(hx),
        definition: 0x401a50,
        instruction: 0x401a50,
        name: String::new(),
        type_bytes: Vec::new(),
        comment: String::new(),
        flags: 0,
    };
    main.hexrays.variables = starts.iter().take(3).map(|&s| variable(s)).collect();
    main.hexrays.stack_delta = 8;
    assert_eq!(hexrays_delta(&db, &main), 0);
    main.hexrays.variables = starts.iter().take(3).map(|&s| variable(s + 8)).collect();
    assert_eq!(hexrays_delta(&db, &main), 8);
}
