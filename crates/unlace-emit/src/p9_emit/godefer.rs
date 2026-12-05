//! (unlace `godefer`) The Go defer chain of a function, as header comment lines.
//!
//! Go lowers `defer f(args)` on its non-open-coded path into a `runtime.deferproc(siz, fn)`
//! call at the registration point, `runtime.deferreturn` at exit, and `recover()` into
//! `runtime.gorecover`. With `option godefer` on, a function on a Go image that calls
//! `runtime.deferproc` or an open-coded defer wrapper (`<f>.deferwrap<N>`) gets header comment lines naming the defer chain: whether the frame
//! recovers, one line per distinct constant funcval, and `<opaque funcval>` for a funcval
//! that is not a constant, and one `defer <wrapper>(...)` line per open-coded defer wrapper the
//! function calls. The registration and unwind calls print as before.

use std::collections::BTreeSet;

use unlace_num::opcodes::OpCode;

use crate::architecture::Architecture;
use crate::funcdata::Funcdata;

crate::unlace_flag!(
    /// (unlace `godefer`) Name a Go function's defer chain in its header comment.
    GoDefer,
    "godefer",
    "Go defer chain",
    unset: false,
    shipped: false
);

/// Is `name` a Go open-coded defer wrapper, `<function>.deferwrap<N>`? Go 1.22 and later
/// name the closure of each defer statement this way, and an open-coded defer calls it
/// directly on each exit path.
pub(crate) fn is_defer_wrapper(name: &str) -> bool {
    let Some(at) = name.rfind(".deferwrap") else {
        return false;
    };
    let digits = &name[at + ".deferwrap".len()..];
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// The header comment lines `option godefer` adds above `fd`: none unless the option is
/// on, the image is Go, and the function calls `runtime.deferproc` or a defer wrapper.
pub(crate) fn header_lines(fd: &Funcdata, arch: &Architecture) -> Vec<String> {
    if !arch.unlace_options.get::<GoDefer>().0 || !arch.source_lang().is_go() {
        return Vec::new();
    }
    if fd.get_address().get_space().is_none() {
        return Vec::new();
    }
    let mut registered = false;
    let mut recover = false;
    let mut opaque = false;
    let mut targets = BTreeSet::new();
    let mut wrappers = BTreeSet::new();
    for id in fd.obank().iter_alive() {
        let Some(op) = fd.obank().get(id) else {
            continue;
        };
        if op.code() != OpCode::CPUI_CALL {
            continue;
        }
        let Some(index) = fd.get_call_specs_index(id) else {
            continue;
        };
        match fd.get_call_specs(index).get_name() {
            "runtime.deferproc" => {
                registered = true;
                match (if op.num_input() < 2 {
                    None
                } else {
                    op.get_in(op.num_input() - 1)
                })
                .and_then(|vn| fd.vbank().get(vn))
                .filter(|vn| vn.is_constant() && vn.get_offset() != 0)
                {
                    Some(funcval) => {
                        targets.insert(funcval.get_offset());
                    }
                    None => opaque = true,
                }
            }
            "runtime.deferprocStack" => {
                registered = true;
                match super::godefer_exits::stack_record_wrapper(
                    fd,
                    arch,
                    op.get_addr().get_offset(),
                ) {
                    Some(name) => {
                        wrappers.insert(name);
                    }
                    None => opaque = true,
                }
            }
            "runtime.gorecover" => recover = true,
            name if is_defer_wrapper(name) => {
                wrappers.insert(name.to_string());
            }
            _ => {}
        }
    }
    if !registered && wrappers.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![if !registered {
        "Go open-coded defer chain detected".to_string()
    } else if recover {
        "Go panic recovery: defer/recover chain detected".to_string()
    } else {
        "Go defer chain detected".to_string()
    }];
    for addr in targets {
        let name = super::godefer_exits::deferred_call_name(fd, arch, addr);
        lines.push(format!("defer {name}(...)"));
    }
    if opaque {
        lines.push("defer <opaque funcval>(...)".to_string());
    }
    for name in &wrappers {
        lines.push(format!("defer {name}(...)"));
    }
    if recover {
        lines.push("recover()".to_string());
    }
    lines
}
