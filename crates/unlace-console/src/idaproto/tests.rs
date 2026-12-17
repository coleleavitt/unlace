use super::*;

fn read(decl: &str) -> String {
    rewrite(decl, &["__stdcall".to_string()]).unwrap().text
}

fn none(_: &str) -> bool {
    false
}

#[test]
fn a_convention_the_spec_lacks_is_dropped_and_one_it_has_stays() {
    assert_eq!(
        read("long long __fastcall sub_1002E70(int fd)"),
        "long long sub_1002E70(int fd)"
    );
    assert_eq!(read("int __stdcall f(int a)"), "int __stdcall f(int a)");
}

#[test]
fn ida_integer_names_are_spelled_in_c() {
    assert_eq!(
        read("__int64 __fastcall sub_AE67F(__int64 a1, unsigned __int16 *a2)"),
        "long long sub_AE67F(long long a1, unsigned short *a2)"
    );
    assert_eq!(
        read("_QWORD *__fastcall f(_DWORD a, _BYTE *b, _BOOL8 c)"),
        "unsigned long long *f(unsigned int a, unsigned char *b, long long c)"
    );
    assert_eq!(
        read("unsigned __int128 f(__int128 a, _OWORD b)"),
        "__uint128 f(__int128 a, __uint128 b)"
    );
}

#[test]
fn an_empty_parameter_list_takes_nothing() {
    assert_eq!(read("void nullsub_296()"), "void nullsub_296(void)");
    assert_eq!(read("int f(void (*cb)())"), "int f(void(*cb)(void))");
}

#[test]
fn marks_are_dropped_and_noreturn_reported() {
    let r = rewrite(
        "void __fastcall __noreturn f(__int64 a1, char *__hidden this, int *__ptr32 p)",
        &[],
    )
    .unwrap();
    assert_eq!(r.text, "void f(long long a1, char *this, int *p)");
    assert!(r.noreturn);
    assert!(!rewrite("void f(void)", &[]).unwrap().noreturn);
    assert_eq!(
        read("int f(int a) __attribute__((format(printf, 1, 2)))"),
        "int f(int a)"
    );
}

#[test]
fn usercall_locations_become_storage() {
    assert_eq!(
        read("int __usercall f@<eax>(int a@<ecx>, char *b@<edx>, int c)"),
        "int f(int a @ECX, char *b @EDX, int c) @EAX"
    );
    assert_eq!(
        read("void __usercall __spoils<rax,rcx> g(int a@<rdi>)"),
        "void g(int a @RDI)"
    );
}

#[test]
fn other_usercall_locations_stay_in_ida_spelling() {
    assert_eq!(
        read("unsigned __int64 __usercall f@<edx:eax>(__int64 a@<0:ecx, 4:^0.4>, int b@<^8>)"),
        "unsigned long long f(long long a @<0:ecx,4:^0.4>, int b @<^8>) @<edx:eax>"
    );
    let (text, storage) = crate::callproto::split_storage(&read(
        "__int64 __usercall f@<edx:eax>(__int64 a@<0:ecx, 4:edx>, int b@<ecx^1.1>)",
    ))
    .unwrap();
    assert_eq!(text, "long long f(long long a , int b ) ");
    assert_eq!(
        storage,
        vec![
            (
                crate::callproto::Place::Param(0),
                "<0:ecx,4:edx>".to_string()
            ),
            (crate::callproto::Place::Param(1), "<ecx^1.1>".to_string()),
            (crate::callproto::Place::Return, "<edx:eax>".to_string()),
        ]
    );
}

#[test]
fn ida_numbers_are_read() {
    assert_eq!(number("8"), Some(8));
    assert_eq!(number("0x10"), Some(16));
    assert_eq!(number("10h"), Some(16));
    assert_eq!(number("-4"), None);
    assert_eq!(number("eax"), None);
}

#[test]
fn a_shifted_pointer_is_named_for_its_relative_type() {
    let r = rewrite(
        "int __fastcall get(_DWORD *__shifted(S,8) p, char *__shifted(S, 0x10) q)",
        &[],
    )
    .unwrap();
    assert_eq!(
        r.text,
        "int get(unsigned_int_shifted_S_0x8 p, char_shifted_S_0x10 q)"
    );
    assert_eq!(
        r.shifted,
        vec![
            Shifted {
                name: "unsigned_int_shifted_S_0x8".into(),
                pointee: "unsigned int".into(),
                parent: "S".into(),
                delta: 8,
            },
            Shifted {
                name: "char_shifted_S_0x10".into(),
                pointee: "char".into(),
                parent: "S".into(),
                delta: 16,
            },
        ]
    );
    let r = rewrite("typedef struct S *__shifted(S,-4) PS;", &[]).unwrap();
    assert_eq!(r.text, "typedef struct_S_shifted_S_m0x4 PS;");
    assert_eq!(r.shifted[0].pointee, "struct S");
    assert_eq!(r.shifted[0].delta, -4);
    assert!(rewrite("int f(int __shifted(S,8) p)", &[]).is_err());
    assert!(rewrite("int f(int *__shifted(S) p)", &[]).is_err());
}

#[test]
fn cpp_names_and_references_fold_into_c() {
    assert_eq!(
        read("void __fastcall std::vector<int>::push_back(std::vector<int> *this, const int &x)"),
        "void std__vector_int___push_back(std__vector_int_ *this, const int *x)"
    );
    assert_eq!(
        read("bool __fastcall Foo::operator==(Foo *this, Foo *o) const"),
        "bool Foo__operator__(Foo *this, Foo *o)"
    );
    assert_eq!(
        read("void Foo::~Foo(Foo *this)"),
        "void Foo___Foo(Foo *this)"
    );
}

#[test]
fn pointed_names_are_the_types_behind_pointers() {
    assert_eq!(
        pointed_names("long long f(Foo *a, const Bar *b, struct baz *c, int *d, size_t n)"),
        vec!["Foo".to_string(), "Bar".to_string()]
    );
}

#[test]
fn comments_and_operator_words_are_read() {
    assert_eq!(
        read("void sub_38B490(/* signature unknown */)"),
        "void sub_38B490(void)"
    );
    assert_eq!(
        read("void *__fastcall operator new(unsigned __int64 a1)"),
        "void *operator_new(unsigned long long a1)"
    );
    assert_eq!(
        read("void __cdecl operator delete[](void *Block)"),
        "void operator_delete__(void *Block)"
    );
}

#[test]
fn folded_names_and_their_classes_are_the_opaque_candidates() {
    let r = rewrite(
        "void __thiscall ulp::Event::Get(ulp::Event *this, Foo *x)",
        &[],
    )
    .unwrap();
    assert!(
        r.classes.contains(&"ulp__Event".to_string()),
        "{:?}",
        r.classes
    );
    assert!(
        r.classes.contains(&"ulp__Event__Get".to_string()),
        "{:?}",
        r.classes
    );
    assert!(!r.classes.contains(&"Foo".to_string()), "{:?}", r.classes);
}

#[test]
fn on_32_bit_x86_a_convention_the_spec_lacks_is_left_for_the_grammar() {
    let models = ["__stdcall".to_string()];
    assert_eq!(
        rewrite_with("int __fastcall f(int a)", &models, true, &upper)
            .unwrap()
            .text,
        "int __fastcall f(int a)"
    );
    assert_eq!(
        rewrite_with("int __cdecl f(int a)", &models, true, &upper)
            .unwrap()
            .text,
        "int f(int a)"
    );
    assert_eq!(
        rewrite_with("int __usercall f@<eax>(int a@<ecx>)", &models, true, &upper)
            .unwrap()
            .text,
        "int f(int a @ECX) @EAX"
    );
}

#[test]
fn register_locations_are_spelled_as_the_target_names_them() {
    let lower = |name: &str| Ok(name.to_string());
    assert_eq!(
        rewrite_with("int __usercall f@<x0>(int a@<x1>)", &[], false, &lower)
            .unwrap()
            .text,
        "int f(int a @x1) @x0"
    );
    let unknown = |name: &str| Err(format!("no register {name}"));
    assert!(rewrite_with("int __usercall f(int a@<q9>)", &[], false, &unknown).is_err());
}

#[test]
fn a_callbacks_noreturn_is_not_the_functions() {
    assert!(
        !rewrite("int f(int (__noreturn *cb)(int))", &[])
            .unwrap()
            .noreturn
    );
    assert!(
        !rewrite("int f(void (*cb)(int) __attribute__((noreturn)))", &[])
            .unwrap()
            .noreturn
    );
    assert!(
        rewrite("void __noreturn f(int (*cb)(int))", &[])
            .unwrap()
            .noreturn
    );
    assert!(
        rewrite("void f(int a) __attribute__((noreturn))", &[])
            .unwrap()
            .noreturn
    );
}

#[test]
fn quoted_literals_are_kept_whole() {
    assert_eq!(
        read("enum E {SPACE = ' ', QUOTE = '\\'', AT = '@'}"),
        "enum E{SPACE=' ', QUOTE='\\'', AT='@'}"
    );
}

#[test]
fn a_type_drops_register_storage() {
    let text = read("typedef int (__usercall *cb_t)@<eax>(int a@<ecx>)");
    assert_eq!(without_storage(&text), "typedef int(*cb_t)(int a)");
    assert_eq!(without_storage("enum E{AT='@'}"), "enum E{AT='@'}");
    let text = read(
        "typedef __int64 (__usercall *pair_t)@<edx:eax>(__int64 a@<0:ecx, 4:^0.4>, int b@<^8>)",
    );
    assert_eq!(
        without_storage(&text),
        "typedef long long(*pair_t)(long long a, int b)"
    );
}

#[test]
fn a_typedef_does_not_name_its_own_type() {
    assert_eq!(type_words("typedef unsigned long u64;"), "");
    assert_eq!(type_words("typedef struct {int a;} Foo;"), "");
    assert!(!type_words("typedef struct {Bar a;} *PFoo;").contains("PFoo"));
}

#[test]
fn a_made_up_tag_skips_one_the_declaration_spells() {
    let (outer, defs) = hoist("union U {struct {int a;};struct U__1 {int b;} x;}", &none);
    assert_eq!(
        defs,
        vec![
            "struct U__2{int a;};".to_string(),
            "struct U__1{int b;};".to_string(),
        ]
    );
    assert_eq!(outer, "union U{struct U__2 anon2;struct U__1 x;}");
}

#[test]
fn declared_names_are_not_type_words() {
    assert_eq!(
        type_words("struct S {DWORD Version;BYTE Reserved[3];unsigned int f : 3;}"),
        "DWORD BYTE"
    );
    assert_eq!(type_words("int f(HANDLE Event, size_t)"), "f HANDLE size_t");
    assert_eq!(type_words("struct S1 {int a;struct T *t;}"), "struct T");
}

#[test]
fn enum_formats_and_anonymous_names_are_read() {
    assert_eq!(read("enum __dec E {A = 8}"), "enum E{A=8}");
    assert_eq!(
        read("typedef struct $A5A2C297 *LPNT_CONSOLE_PROPS"),
        "typedef struct _A5A2C297 *LPNT_CONSOLE_PROPS"
    );
}

#[test]
fn nested_records_are_defined_first() {
    let (outer, defs) = hoist(
        "union U {DWORD Flags;struct {unsigned int a : 1;unsigned int b : 31;};struct S2 {int c;} named;}",
        &none,
    );
    assert_eq!(
        defs,
        vec![
            "struct U__1{unsigned int a:1;unsigned int b:31;};".to_string(),
            "struct S2{int c;};".to_string(),
        ]
    );
    assert_eq!(
        outer,
        "union U{DWORD Flags;struct U__1 anon1;struct S2 named;}"
    );
    let (outer, defs) = hoist("struct P {union {int x;struct {int y;};};}", &none);
    assert_eq!(
        defs,
        vec![
            "struct P__1__2{int y;};".to_string(),
            "union P__1{int x;struct P__1__2 anon2;};".to_string(),
        ]
    );
    assert_eq!(outer, "struct P{union P__1 anon1;}");
    assert_eq!(hoist("struct Q {int a;}", &none).1, Vec::<String>::new());
}

#[test]
fn a_made_up_tag_skips_one_the_program_has() {
    let (outer, defs) = hoist("struct {struct {double y;} child;}", &|n| n == "anon__1");
    assert_eq!(defs, vec!["struct anon__2{double y;};".to_string()]);
    assert_eq!(outer, "struct{struct anon__2 child;}");
}

#[test]
fn an_unclosed_body_is_left_for_the_grammar() {
    for text in [
        "struct S {",
        "union U { struct {",
        "struct S { struct { int a; }",
    ] {
        let (outer, defs) = hoist(text, &none);
        assert!(defs.is_empty(), "{text}: {defs:?}");
        assert!(!outer.is_empty(), "{text}");
    }
}

#[test]
fn a_qualified_unnamed_parameter_keeps_its_type() {
    assert_eq!(type_words("int f(const u64)"), "f u64");
    assert_eq!(type_words("int f(const u64 x, struct T)"), "f u64 struct T");
}
