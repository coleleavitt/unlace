//! A `typedef` directive that repeats a type the platform library already holds: the
//! importcall fixture's `CreateThread` names `struct _SECURITY_ATTRIBUTES`, which the
//! built-in Windows x64 library defines (`crates/unlace-console/typelib/windows-x86_64.ktl`).
//! The same layout is accepted on both decompile surfaces; a different one is rejected,
//! saying what differs.

use crate::common::{fixture, run_unlace};

const SURFACES: [&[&str]; 2] = [&["decompile", "sub_140001000"], &["decomp_all"]];

fn decompile(surface: &[&str], typedefs: &[&str]) -> (String, i32) {
    let image = fixture("importcall_pe_x86_64.exe");
    let mut args: Vec<&str> = surface.to_vec();
    args.insert(1, &image);
    for typedef in typedefs {
        args.extend(["--assert", typedef]);
    }
    args.push("--assert-strict");
    let (_, stderr, code) = run_unlace(&args);
    (stderr, code)
}

#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "decompiles a Windows PE fixture against the Windows type library; run with --features windows-tests"
)]
fn a_library_record_restated_with_its_layout_is_accepted() {
    for surface in SURFACES {
        let (err, code) = decompile(
            surface,
            &[
                "typedef struct _SECURITY_ATTRIBUTES { unsigned int nLength; void *lpSecurityDescriptor; int bInheritHandle; };",
                "typedef struct _SECURITY_ATTRIBUTES { DWORD length; LPVOID descriptor; BOOL inherit; };",
            ],
        );
        assert_eq!(code, 0, "{surface:?}: {err}");
        assert!(!err.contains("rejected"), "{surface:?}: {err}");
    }
}

#[test]
#[cfg_attr(
    not(feature = "windows-tests"),
    ignore = "decompiles a Windows PE fixture against the Windows type library; run with --features windows-tests"
)]
fn a_library_record_restated_with_another_layout_says_what_differs() {
    for surface in SURFACES {
        let (err, code) = decompile(
            surface,
            &[
                "typedef struct _SECURITY_ATTRIBUTES { unsigned int nLength; void *lpSecurityDescriptor; long long bInheritHandle; };",
            ],
        );
        assert_eq!(code, 1, "{surface:?}: {err}");
        assert!(
            err.contains("Cannot redefine a completed record: struct _SECURITY_ATTRIBUTES: member 2 (bInheritHandle) type: int8 here, int4 in the existing type"),
            "{surface:?}: {err}"
        );
    }
}
