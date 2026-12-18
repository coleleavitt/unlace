//! (unlace `tilmacros`) The library slots whose integer constants are named by
//! macros of an IDA type library.
//!
//! An IDA library keeps the SDK's `#define`s, but no prototype says which of
//! them a parameter takes: `CreateFileW` declares `DWORD
//! dwCreationDisposition`, and `3` is `OPEN_EXISTING` there, `ERROR_PATH_NOT_FOUND`
//! as a `GetLastError` result and `MB_YESNOCANCEL` in a `MessageBoxW` style.
//! IDA groups the macros by name prefix (`MACRO_OPEN`, `MACRO_ERROR`), and a
//! group is no such set either: `MACRO_FILE` holds access rights, share modes
//! and attributes together.
//!
//! [`USES`] states, for a slot of a documented API, the set of macros it
//! takes ([`Group`]): the names alone, never a value. The value of each is the
//! library's own (`macroeval`), so a constant reads as the name the library
//! that declares the prototype gives it. A group names
//!
//! - its explicit names first, in the order listed: a value two of them share
//!   takes the first (`MB_ICONERROR` before `MB_ICONHAND`);
//! - then every macro a `PREFIX*` entry matches whose value no explicit name
//!   holds, when exactly one such macro has that value. A value two prefix
//!   matches share is named by neither: `ERROR_*` matches `ERROR_HISTORY_*`
//!   and `ERROR_INVALID_FUNCTION` at 1, so 1 takes its name only because the
//!   group lists `ERROR_INVALID_FUNCTION`.
//!
//! A group of codes ([`Group::flags`] false) names a value only by an equal
//! member; a group of flags names a value by the OR of members that make it
//! up exactly, as any enum does.

/// A slot of a prototype: its result or its parameter at this index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Ret,
    Arg(usize),
}

/// A set of macros one slot takes.
#[derive(Debug)]
pub struct Group {
    /// The enum the slot's constants are typed with (Microsoft's own name for
    /// the set where its metadata gives one).
    pub name: &'static str,
    /// Bits ORed together, not one code.
    pub flags: bool,
    /// Macro names, or `PREFIX*` for every macro starting with `PREFIX`.
    pub names: &'static [&'static str],
}

/// The functions whose `slot` takes `group`.
#[derive(Debug)]
pub struct Use {
    pub functions: &'static [&'static str],
    pub slot: Slot,
    pub group: &'static Group,
}

const WIN32_ERROR: Group = Group {
    name: "WIN32_ERROR",
    flags: false,
    names: &[
        "ERROR_SUCCESS",
        "ERROR_INVALID_FUNCTION",
        "ERROR_FILE_NOT_FOUND",
        "ERROR_PATH_NOT_FOUND",
        "ERROR_TOO_MANY_OPEN_FILES",
        "ERROR_ACCESS_DENIED",
        "ERROR_INVALID_HANDLE",
        "ERROR_NOT_ENOUGH_MEMORY",
        "ERROR_INVALID_DATA",
        "ERROR_OUTOFMEMORY",
        "ERROR_CURRENT_DIRECTORY",
        "ERROR_NOT_SAME_DEVICE",
        "ERROR_NO_MORE_FILES",
        "ERROR_INVALID_PARAMETER",
        "ERROR_INVALID_NAME",
        "ERROR_INSUFFICIENT_BUFFER",
        "ERROR_ALREADY_EXISTS",
        "ERROR_MORE_DATA",
        "ERROR_NO_MORE_ITEMS",
        "ERROR_IO_PENDING",
        "ERROR_NOT_FOUND",
        "ERROR_*",
    ],
};

const FILE_ACCESS_RIGHTS: Group = Group {
    name: "FILE_ACCESS_RIGHTS",
    flags: true,
    names: &[
        "GENERIC_READ",
        "GENERIC_WRITE",
        "GENERIC_EXECUTE",
        "GENERIC_ALL",
        "MAXIMUM_ALLOWED",
        "DELETE",
        "READ_CONTROL",
        "WRITE_DAC",
        "WRITE_OWNER",
        "SYNCHRONIZE",
        "FILE_ALL_ACCESS",
        "FILE_GENERIC_READ",
        "FILE_GENERIC_WRITE",
        "FILE_GENERIC_EXECUTE",
        "FILE_READ_DATA",
        "FILE_WRITE_DATA",
        "FILE_APPEND_DATA",
        "FILE_READ_EA",
        "FILE_WRITE_EA",
        "FILE_EXECUTE",
        "FILE_READ_ATTRIBUTES",
        "FILE_WRITE_ATTRIBUTES",
    ],
};

const FILE_SHARE_MODE: Group = Group {
    name: "FILE_SHARE_MODE",
    flags: true,
    names: &["FILE_SHARE_READ", "FILE_SHARE_WRITE", "FILE_SHARE_DELETE"],
};

const FILE_CREATION_DISPOSITION: Group = Group {
    name: "FILE_CREATION_DISPOSITION",
    flags: false,
    names: &[
        "CREATE_NEW",
        "CREATE_ALWAYS",
        "OPEN_EXISTING",
        "OPEN_ALWAYS",
        "TRUNCATE_EXISTING",
    ],
};

const FILE_FLAGS_AND_ATTRIBUTES: Group = Group {
    name: "FILE_FLAGS_AND_ATTRIBUTES",
    flags: true,
    names: &[
        "FILE_ATTRIBUTE_READONLY",
        "FILE_ATTRIBUTE_HIDDEN",
        "FILE_ATTRIBUTE_SYSTEM",
        "FILE_ATTRIBUTE_DIRECTORY",
        "FILE_ATTRIBUTE_ARCHIVE",
        "FILE_ATTRIBUTE_NORMAL",
        "FILE_ATTRIBUTE_TEMPORARY",
        "FILE_ATTRIBUTE_SPARSE_FILE",
        "FILE_ATTRIBUTE_REPARSE_POINT",
        "FILE_ATTRIBUTE_COMPRESSED",
        "FILE_ATTRIBUTE_OFFLINE",
        "FILE_ATTRIBUTE_NOT_CONTENT_INDEXED",
        "FILE_ATTRIBUTE_ENCRYPTED",
        "FILE_FLAG_WRITE_THROUGH",
        "FILE_FLAG_OVERLAPPED",
        "FILE_FLAG_NO_BUFFERING",
        "FILE_FLAG_RANDOM_ACCESS",
        "FILE_FLAG_SEQUENTIAL_SCAN",
        "FILE_FLAG_DELETE_ON_CLOSE",
        "FILE_FLAG_BACKUP_SEMANTICS",
        "FILE_FLAG_POSIX_SEMANTICS",
        "FILE_FLAG_OPEN_REPARSE_POINT",
        "FILE_FLAG_OPEN_NO_RECALL",
        "FILE_FLAG_FIRST_PIPE_INSTANCE",
    ],
};

const VIRTUAL_ALLOCATION_TYPE: Group = Group {
    name: "VIRTUAL_ALLOCATION_TYPE",
    flags: true,
    names: &[
        "MEM_COMMIT",
        "MEM_RESERVE",
        "MEM_RESET",
        "MEM_RESET_UNDO",
        "MEM_TOP_DOWN",
        "MEM_WRITE_WATCH",
        "MEM_PHYSICAL",
        "MEM_LARGE_PAGES",
    ],
};

const VIRTUAL_FREE_TYPE: Group = Group {
    name: "VIRTUAL_FREE_TYPE",
    flags: true,
    names: &["MEM_DECOMMIT", "MEM_RELEASE"],
};

const PAGE_PROTECTION_FLAGS: Group = Group {
    name: "PAGE_PROTECTION_FLAGS",
    flags: true,
    names: &[
        "PAGE_NOACCESS",
        "PAGE_READONLY",
        "PAGE_READWRITE",
        "PAGE_WRITECOPY",
        "PAGE_EXECUTE",
        "PAGE_EXECUTE_READ",
        "PAGE_EXECUTE_READWRITE",
        "PAGE_EXECUTE_WRITECOPY",
        "PAGE_GUARD",
        "PAGE_NOCACHE",
        "PAGE_WRITECOMBINE",
    ],
};

const HEAP_FLAGS: Group = Group {
    name: "HEAP_FLAGS",
    flags: true,
    names: &[
        "HEAP_NO_SERIALIZE",
        "HEAP_GENERATE_EXCEPTIONS",
        "HEAP_ZERO_MEMORY",
        "HEAP_REALLOC_IN_PLACE_ONLY",
    ],
};

const MESSAGEBOX_STYLE: Group = Group {
    name: "MESSAGEBOX_STYLE",
    flags: true,
    names: &[
        "MB_OK",
        "MB_OKCANCEL",
        "MB_ABORTRETRYIGNORE",
        "MB_YESNOCANCEL",
        "MB_YESNO",
        "MB_RETRYCANCEL",
        "MB_CANCELTRYCONTINUE",
        "MB_ICONERROR",
        "MB_ICONQUESTION",
        "MB_ICONWARNING",
        "MB_ICONINFORMATION",
        "MB_USERICON",
        "MB_DEFBUTTON2",
        "MB_DEFBUTTON3",
        "MB_DEFBUTTON4",
        "MB_SYSTEMMODAL",
        "MB_TASKMODAL",
        "MB_HELP",
        "MB_SETFOREGROUND",
        "MB_DEFAULT_DESKTOP_ONLY",
        "MB_TOPMOST",
        "MB_RIGHT",
        "MB_RTLREADING",
        "MB_SERVICE_NOTIFICATION",
    ],
};

const MESSAGEBOX_RESULT: Group = Group {
    name: "MESSAGEBOX_RESULT",
    flags: false,
    names: &[
        "IDOK",
        "IDCANCEL",
        "IDABORT",
        "IDRETRY",
        "IDIGNORE",
        "IDYES",
        "IDNO",
        "IDTRYAGAIN",
        "IDCONTINUE",
    ],
};

const WAIT_EVENT: Group = Group {
    name: "WAIT_EVENT",
    flags: false,
    names: &[
        "WAIT_OBJECT_0",
        "WAIT_ABANDONED",
        "WAIT_IO_COMPLETION",
        "WAIT_TIMEOUT",
        "WAIT_FAILED",
    ],
};

const WAIT_DURATION: Group = Group {
    name: "WAIT_DURATION",
    flags: false,
    names: &["INFINITE"],
};

const STD_HANDLE: Group = Group {
    name: "STD_HANDLE",
    flags: false,
    names: &["STD_INPUT_HANDLE", "STD_OUTPUT_HANDLE", "STD_ERROR_HANDLE"],
};

const PROCESS_ACCESS_RIGHTS: Group = Group {
    name: "PROCESS_ACCESS_RIGHTS",
    flags: true,
    names: &[
        "PROCESS_ALL_ACCESS",
        "PROCESS_TERMINATE",
        "PROCESS_CREATE_THREAD",
        "PROCESS_SET_SESSIONID",
        "PROCESS_VM_OPERATION",
        "PROCESS_VM_READ",
        "PROCESS_VM_WRITE",
        "PROCESS_DUP_HANDLE",
        "PROCESS_CREATE_PROCESS",
        "PROCESS_SET_QUOTA",
        "PROCESS_SET_INFORMATION",
        "PROCESS_QUERY_INFORMATION",
        "PROCESS_SUSPEND_RESUME",
        "PROCESS_QUERY_LIMITED_INFORMATION",
        "DELETE",
        "READ_CONTROL",
        "WRITE_DAC",
        "WRITE_OWNER",
        "SYNCHRONIZE",
    ],
};

const CREATE_TOOLHELP_SNAPSHOT_FLAGS: Group = Group {
    name: "CREATE_TOOLHELP_SNAPSHOT_FLAGS",
    flags: true,
    names: &[
        "TH32CS_SNAPALL",
        "TH32CS_SNAPHEAPLIST",
        "TH32CS_SNAPPROCESS",
        "TH32CS_SNAPTHREAD",
        "TH32CS_SNAPMODULE",
        "TH32CS_SNAPMODULE32",
        "TH32CS_INHERIT",
    ],
};

const LOAD_LIBRARY_FLAGS: Group = Group {
    name: "LOAD_LIBRARY_FLAGS",
    flags: true,
    names: &[
        "DONT_RESOLVE_DLL_REFERENCES",
        "LOAD_LIBRARY_AS_DATAFILE",
        "LOAD_WITH_ALTERED_SEARCH_PATH",
        "LOAD_IGNORE_CODE_AUTHZ_LEVEL",
        "LOAD_LIBRARY_AS_IMAGE_RESOURCE",
        "LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE",
        "LOAD_LIBRARY_REQUIRE_SIGNED_TARGET",
        "LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR",
        "LOAD_LIBRARY_SEARCH_APPLICATION_DIR",
        "LOAD_LIBRARY_SEARCH_USER_DIRS",
        "LOAD_LIBRARY_SEARCH_SYSTEM32",
        "LOAD_LIBRARY_SEARCH_DEFAULT_DIRS",
        "LOAD_LIBRARY_SAFE_CURRENT_DIRS",
    ],
};

const THREAD_ERROR_MODE: Group = Group {
    name: "THREAD_ERROR_MODE",
    flags: true,
    names: &[
        "SEM_FAILCRITICALERRORS",
        "SEM_NOGPFAULTERRORBOX",
        "SEM_NOALIGNMENTFAULTEXCEPT",
        "SEM_NOOPENFILEERRORBOX",
    ],
};

const PROCESSOR_FEATURE_ID: Group = Group {
    name: "PROCESSOR_FEATURE_ID",
    flags: false,
    names: &[
        "PF_FLOATING_POINT_PRECISION_ERRATA",
        "PF_FLOATING_POINT_EMULATED",
        "PF_COMPARE_EXCHANGE_DOUBLE",
        "PF_MMX_INSTRUCTIONS_AVAILABLE",
        "PF_PPC_MOVEMEM_64BIT_OK",
        "PF_ALPHA_BYTE_INSTRUCTIONS",
        "PF_XMMI_INSTRUCTIONS_AVAILABLE",
        "PF_3DNOW_INSTRUCTIONS_AVAILABLE",
        "PF_RDTSC_INSTRUCTION_AVAILABLE",
        "PF_PAE_ENABLED",
        "PF_XMMI64_INSTRUCTIONS_AVAILABLE",
        "PF_SSE_DAZ_MODE_AVAILABLE",
        "PF_NX_ENABLED",
        "PF_SSE3_INSTRUCTIONS_AVAILABLE",
        "PF_COMPARE_EXCHANGE128",
        "PF_COMPARE64_EXCHANGE128",
        "PF_CHANNELS_ENABLED",
        "PF_XSAVE_ENABLED",
        "PF_ARM_VFP_32_REGISTERS_AVAILABLE",
        "PF_ARM_NEON_INSTRUCTIONS_AVAILABLE",
        "PF_SECOND_LEVEL_ADDRESS_TRANSLATION",
        "PF_VIRT_FIRMWARE_ENABLED",
        "PF_RDWRFSGSBASE_AVAILABLE",
        "PF_FASTFAIL_AVAILABLE",
        "PF_ARM_DIVIDE_INSTRUCTION_AVAILABLE",
        "PF_ARM_64BIT_LOADSTORE_ATOMIC",
        "PF_ARM_EXTERNAL_CACHE_AVAILABLE",
        "PF_ARM_FMAC_INSTRUCTIONS_AVAILABLE",
        "PF_RDRAND_INSTRUCTION_AVAILABLE",
        "PF_ARM_V8_INSTRUCTIONS_AVAILABLE",
        "PF_ARM_V8_CRYPTO_INSTRUCTIONS_AVAILABLE",
        "PF_ARM_V8_CRC32_INSTRUCTIONS_AVAILABLE",
        "PF_RDTSCP_INSTRUCTION_AVAILABLE",
        "PF_RDPID_INSTRUCTION_AVAILABLE",
        "PF_ARM_V81_ATOMIC_INSTRUCTIONS_AVAILABLE",
        "PF_MONITORX_INSTRUCTION_AVAILABLE",
        "PF_SSSE3_INSTRUCTIONS_AVAILABLE",
        "PF_SSE4_1_INSTRUCTIONS_AVAILABLE",
        "PF_SSE4_2_INSTRUCTIONS_AVAILABLE",
        "PF_AVX_INSTRUCTIONS_AVAILABLE",
        "PF_AVX2_INSTRUCTIONS_AVAILABLE",
        "PF_AVX512F_INSTRUCTIONS_AVAILABLE",
    ],
};

const REG_SAM_FLAGS: Group = Group {
    name: "REG_SAM_FLAGS",
    flags: true,
    names: &[
        "KEY_ALL_ACCESS",
        "KEY_READ",
        "KEY_WRITE",
        "KEY_QUERY_VALUE",
        "KEY_SET_VALUE",
        "KEY_CREATE_SUB_KEY",
        "KEY_ENUMERATE_SUB_KEYS",
        "KEY_NOTIFY",
        "KEY_CREATE_LINK",
        "KEY_WOW64_32KEY",
        "KEY_WOW64_64KEY",
    ],
};

const SHOW_WINDOW_CMD: Group = Group {
    name: "SHOW_WINDOW_CMD",
    flags: false,
    names: &[
        "SW_HIDE",
        "SW_SHOWNORMAL",
        "SW_SHOWMINIMIZED",
        "SW_SHOWMAXIMIZED",
        "SW_SHOWNOACTIVATE",
        "SW_SHOW",
        "SW_MINIMIZE",
        "SW_SHOWMINNOACTIVE",
        "SW_SHOWNA",
        "SW_RESTORE",
        "SW_SHOWDEFAULT",
        "SW_FORCEMINIMIZE",
    ],
};

/// The registry functions, whose result is a Win32 error code (`LSTATUS`).
const REGISTRY_STATUS: &[&str] = &[
    "RegCloseKey",
    "RegCreateKeyA",
    "RegCreateKeyW",
    "RegCreateKeyExA",
    "RegCreateKeyExW",
    "RegDeleteKeyA",
    "RegDeleteKeyW",
    "RegDeleteKeyExA",
    "RegDeleteKeyExW",
    "RegDeleteValueA",
    "RegDeleteValueW",
    "RegEnumKeyExA",
    "RegEnumKeyExW",
    "RegEnumValueA",
    "RegEnumValueW",
    "RegGetValueA",
    "RegGetValueW",
    "RegOpenKeyA",
    "RegOpenKeyW",
    "RegOpenKeyExA",
    "RegOpenKeyExW",
    "RegQueryInfoKeyA",
    "RegQueryInfoKeyW",
    "RegQueryValueExA",
    "RegQueryValueExW",
    "RegSetValueExA",
    "RegSetValueExW",
];

const fn uses(functions: &'static [&'static str], slot: Slot, group: &'static Group) -> Use {
    Use {
        functions,
        slot,
        group,
    }
}

/// Every slot the option names constants in.
pub const USES: &[Use] = &[
    uses(&["GetLastError"], Slot::Ret, &WIN32_ERROR),
    uses(&["SetLastError"], Slot::Arg(0), &WIN32_ERROR),
    uses(REGISTRY_STATUS, Slot::Ret, &WIN32_ERROR),
    uses(
        &["CreateFileA", "CreateFileW", "CreateFile2"],
        Slot::Arg(1),
        &FILE_ACCESS_RIGHTS,
    ),
    uses(
        &["CreateFileA", "CreateFileW", "CreateFile2"],
        Slot::Arg(2),
        &FILE_SHARE_MODE,
    ),
    uses(
        &["CreateFileA", "CreateFileW"],
        Slot::Arg(4),
        &FILE_CREATION_DISPOSITION,
    ),
    uses(&["CreateFile2"], Slot::Arg(3), &FILE_CREATION_DISPOSITION),
    uses(
        &["CreateFileA", "CreateFileW"],
        Slot::Arg(5),
        &FILE_FLAGS_AND_ATTRIBUTES,
    ),
    uses(&["VirtualAlloc"], Slot::Arg(2), &VIRTUAL_ALLOCATION_TYPE),
    uses(&["VirtualAllocEx"], Slot::Arg(3), &VIRTUAL_ALLOCATION_TYPE),
    uses(&["VirtualAlloc"], Slot::Arg(3), &PAGE_PROTECTION_FLAGS),
    uses(&["VirtualAllocEx"], Slot::Arg(4), &PAGE_PROTECTION_FLAGS),
    uses(&["VirtualProtect"], Slot::Arg(2), &PAGE_PROTECTION_FLAGS),
    uses(&["VirtualProtectEx"], Slot::Arg(3), &PAGE_PROTECTION_FLAGS),
    uses(&["VirtualFree"], Slot::Arg(2), &VIRTUAL_FREE_TYPE),
    uses(&["VirtualFreeEx"], Slot::Arg(3), &VIRTUAL_FREE_TYPE),
    uses(
        &["HeapAlloc", "HeapReAlloc", "HeapFree", "HeapSize"],
        Slot::Arg(1),
        &HEAP_FLAGS,
    ),
    uses(
        &[
            "MessageBoxA",
            "MessageBoxW",
            "MessageBoxExA",
            "MessageBoxExW",
        ],
        Slot::Arg(3),
        &MESSAGEBOX_STYLE,
    ),
    uses(
        &[
            "MessageBoxA",
            "MessageBoxW",
            "MessageBoxExA",
            "MessageBoxExW",
        ],
        Slot::Ret,
        &MESSAGEBOX_RESULT,
    ),
    uses(
        &[
            "WaitForSingleObject",
            "WaitForSingleObjectEx",
            "WaitForMultipleObjects",
            "WaitForMultipleObjectsEx",
            "SignalObjectAndWait",
        ],
        Slot::Ret,
        &WAIT_EVENT,
    ),
    uses(
        &["WaitForSingleObject", "WaitForSingleObjectEx"],
        Slot::Arg(1),
        &WAIT_DURATION,
    ),
    uses(
        &["WaitForMultipleObjects", "WaitForMultipleObjectsEx"],
        Slot::Arg(3),
        &WAIT_DURATION,
    ),
    uses(&["Sleep", "SleepEx"], Slot::Arg(0), &WAIT_DURATION),
    uses(&["GetStdHandle", "SetStdHandle"], Slot::Arg(0), &STD_HANDLE),
    uses(&["OpenProcess"], Slot::Arg(0), &PROCESS_ACCESS_RIGHTS),
    uses(
        &["CreateToolhelp32Snapshot"],
        Slot::Arg(0),
        &CREATE_TOOLHELP_SNAPSHOT_FLAGS,
    ),
    uses(
        &["LoadLibraryExA", "LoadLibraryExW"],
        Slot::Arg(2),
        &LOAD_LIBRARY_FLAGS,
    ),
    uses(&["SetErrorMode"], Slot::Arg(0), &THREAD_ERROR_MODE),
    uses(&["SetErrorMode"], Slot::Ret, &THREAD_ERROR_MODE),
    uses(
        &["IsProcessorFeaturePresent"],
        Slot::Arg(0),
        &PROCESSOR_FEATURE_ID,
    ),
    uses(
        &["RegOpenKeyExA", "RegOpenKeyExW"],
        Slot::Arg(3),
        &REG_SAM_FLAGS,
    ),
    uses(
        &["RegCreateKeyExA", "RegCreateKeyExW"],
        Slot::Arg(5),
        &REG_SAM_FLAGS,
    ),
    uses(
        &["ShowWindow", "ShowWindowAsync"],
        Slot::Arg(1),
        &SHOW_WINDOW_CMD,
    ),
];

/// The slots of `function` the table names constants in.
pub fn slots_of(function: &str) -> impl Iterator<Item = (Slot, &'static Group)> + '_ {
    USES.iter()
        .filter(move |u| u.functions.contains(&function))
        .map(|u| (u.slot, u.group))
}

/// Whether some group names the macro `name`, by itself or by a prefix.
pub fn wanted(name: &str) -> bool {
    use std::collections::BTreeSet;
    use std::sync::OnceLock;
    static NAMES: OnceLock<(BTreeSet<&str>, Vec<&str>)> = OnceLock::new();
    let (names, prefixes) = NAMES.get_or_init(|| {
        let all = USES.iter().flat_map(|u| u.group.names.iter().copied());
        let (prefixed, plain): (Vec<&str>, Vec<&str>) = all.partition(|n| n.ends_with('*'));
        let prefixes = prefixed
            .iter()
            .filter_map(|n| n.strip_suffix('*'))
            .collect();
        (plain.into_iter().collect(), prefixes)
    });
    names.contains(name) || prefixes.iter().any(|p| name.starts_with(p))
}

impl Group {
    /// The group's constants as `(value, name)`, each value the macro's own
    /// cut to `mask`, by the rules of the module: explicit names first, then
    /// prefix matches that alone hold their value. `macros` is every macro the
    /// libraries define, in name order, with its value.
    pub fn constants<'n>(
        &self,
        macros: impl IntoIterator<Item = (&'n str, i64)> + Clone,
        mask: u64,
    ) -> Vec<(u64, &'n str)> {
        let mut out: Vec<(u64, &'n str)> = Vec::new();
        for name in self.names.iter().filter(|n| !n.ends_with('*')) {
            let found = macros.clone().into_iter().find(|(n, _)| n == name);
            if let Some((n, v)) = found {
                let v = v as u64 & mask;
                if !out.iter().any(|(held, _)| *held == v) {
                    out.push((v, n));
                }
            }
        }
        let explicit = out.len();
        let prefixes: Vec<&str> = self
            .names
            .iter()
            .filter_map(|n| n.strip_suffix('*'))
            .collect();
        let mut by_value: std::collections::BTreeMap<u64, Vec<&'n str>> = Default::default();
        for (n, v) in macros {
            let v = v as u64 & mask;
            if prefixes.iter().any(|p| n.starts_with(p))
                && !out[..explicit].iter().any(|(held, _)| *held == v)
            {
                by_value.entry(v).or_default().push(n);
            }
        }
        out.extend(
            by_value
                .into_iter()
                .filter_map(|(v, names)| match names[..] {
                    [only] => Some((v, only)),
                    _ => None,
                }),
        );
        out
    }
}

#[cfg(test)]
mod tests;
