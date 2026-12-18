//! (unlace `swiftasync`) Commit the Swift `async` chains the analysis found.
//!
//! After every other name source, each placeholder partial takes its entry's
//! name with the demangler's suffix (`<entry>.await_resume_2`,
//! `<entry>.suspend_resume_4`), so a stripped chain reads like one whose
//! symbols were kept. The chain's frame becomes one struct,
//! `<entry>.frame`: the `swift.AsyncContext` header (`parent`,
//! `resume_parent`) and a `field_0x<off>` per slot the pieces access. The
//! entry and the partials entered with the frame take the context register as
//! `frame`, of that struct; a partial entered when an awaited call returns
//! takes it as `callee_context`, an `<entry>.await_context` whose `parent` is
//! the frame. Each suspension point gets the comment `resumes in <partial>
//! after await of <callee>`, each piece a header saying where it sits in the
//! chain, and the chains go to [`AsyncChains`] for `option asyncchain`.

use unlace_analysis::pass::{AsyncAwait, AsyncChainFact};
use unlace_decomp::asyncchain::AsyncChains;
use unlace_decomp::dtype::{Datatype, TypeField, type_metatype};

use super::*;

pub(super) fn commit(
    prog: &mut ConsoleProgram,
    code_space: &Rc<AddrSpace>,
    chains: &[AsyncChainFact],
) -> UnlaceResult<()> {
    for chain in chains {
        let Some(root) = name_at(prog, code_space, chain.root) else {
            continue;
        };
        let mut pieces = vec![chain.root];
        for p in &chain.partials {
            let addr = Address::new(Rc::clone(code_space), p.addr);
            let Some((sid, _)) = prog.arch().symboltab.find_function_across_scopes(&addr) else {
                continue;
            };
            pieces.push(p.addr);
            if !is_generic_placeholder_name(prog.arch().symboltab.symbol(sid).get_name()) {
                continue;
            }
            let kind = if p.after_call { "await" } else { "suspend" };
            let base = format!("{root}.{kind}_resume_{}", p.index);
            let name = (1..)
                .map(|n| {
                    if n == 1 {
                        base.clone()
                    } else {
                        format!("{base}.{n}")
                    }
                })
                .find(|name| !thunknames::name_taken(prog, name))
                .expect("an unbounded suffix range has a free name");
            prog.arch_mut().symboltab.rename_symbol(sid, &name)?;
            prog.register_symbol(&name, addr);
        }
        let types = frame_types(prog, &root, chain);
        let mut hints = Vec::new();
        let mut comments: Vec<(u64, u64, String, bool)> = Vec::new();
        let short = |prog: &ConsoleProgram, addr: u64| -> String {
            let n = name_at(prog, code_space, addr).unwrap_or_else(|| format!("{addr:#x}"));
            match n.strip_prefix(root.as_str()) {
                Some(rest) if rest.starts_with('.') => rest.to_string(),
                _ => n,
            }
        };
        let order: Vec<String> = chain.partials.iter().map(|p| short(prog, p.addr)).collect();
        comments.push((
            chain.root,
            chain.root,
            format!(
                "swift async: the entry of {} pieces that share the frame in {}; it resumes in {}",
                chain.partials.len() + 1,
                chain.context_reg.to_ascii_lowercase(),
                order.join(", ")
            ),
            true,
        ));
        for p in &chain.partials {
            let into: Vec<String> = chain
                .sites
                .iter()
                .filter(|s| s.resume == p.addr)
                .map(|s| {
                    let from = name_at(prog, code_space, s.func).unwrap_or_default();
                    match &s.awaits {
                        AsyncAwait::Executor => {
                            format!("swift_task_switch in {from} moves to the new executor")
                        }
                        AsyncAwait::Import(name) if name.starts_with("swift_") => {
                            format!("{name} in {from} resumes")
                        }
                        other => format!(
                            "the await of {} in {from} returns",
                            awaited(prog, code_space, other)
                        ),
                    }
                })
                .collect();
            let from = if into.is_empty() {
                String::new()
            } else {
                format!(", entered when {}", into.join(" or when "))
            };
            let register = if p.after_call {
                "the awaited callee's context, whose parent is the frame"
            } else {
                "the frame"
            };
            comments.push((
                p.addr,
                p.addr,
                format!(
                    "swift async: resume point {} of {root}{from}; {} is {register}",
                    p.index,
                    chain.context_reg.to_ascii_lowercase()
                ),
                true,
            ));
        }
        let mut sites: BTreeMap<(u64, u64), Vec<&unlace_analysis::pass::AsyncSiteFact>> =
            BTreeMap::new();
        for s in &chain.sites {
            sites.entry((s.func, s.site)).or_default().push(s);
        }
        for ((func, site), list) in sites {
            let resumes: Vec<String> = list
                .iter()
                .map(|s| name_at(prog, code_space, s.resume).unwrap_or_default())
                .collect();
            let text = match &list[0].awaits {
                AsyncAwait::Executor => format!(
                    "resumes in {} on the new executor (swift_task_switch)",
                    resumes.join(" or ")
                ),
                other => format!(
                    "resumes in {} after await of {}",
                    resumes.join(" or "),
                    awaited(prog, code_space, other)
                ),
            };
            comments.push((func, site, text, false));
        }
        if let Some((frame, callee)) = types {
            hints.push(unlace_analysis::pass::InputHintFact {
                func_addr: chain.root,
                reg: chain.context_reg,
                name: "frame".to_string(),
                type_: Some(Rc::clone(&frame)),
            });
            for p in &chain.partials {
                let (name, ty) = if p.after_call {
                    ("callee_context", &callee)
                } else {
                    ("frame", &frame)
                };
                hints.push(unlace_analysis::pass::InputHintFact {
                    func_addr: p.addr,
                    reg: chain.context_reg,
                    name: name.to_string(),
                    type_: Some(Rc::clone(ty)),
                });
            }
        }
        add_hints(prog, code_space, &hints);
        for (func, at, text, header) in comments {
            let fad = Address::new(Rc::clone(code_space), func);
            let ad = Address::new(Rc::clone(code_space), at);
            let kind = if header {
                unlace_decomp::comment::comment_type::HEADER
            } else {
                unlace_decomp::comment::comment_type::USER2
            };
            prog.arch_mut()
                .commentdb
                .add_comment_no_duplicate(kind, &fad, &ad, &text);
        }
        prog.arch_mut()
            .unlace_tables
            .get_mut::<AsyncChains>()
            .insert(pieces);
    }
    Ok(())
}

fn name_at(prog: &ConsoleProgram, code_space: &Rc<AddrSpace>, addr: u64) -> Option<String> {
    prog.arch()
        .symboltab
        .function_display_name_across_scopes(&Address::new(Rc::clone(code_space), addr))
}

/// What a suspension point waits for, as its comment names it.
fn awaited(prog: &ConsoleProgram, code_space: &Rc<AddrSpace>, awaits: &AsyncAwait) -> String {
    match awaits {
        AsyncAwait::Function(addr) => {
            name_at(prog, code_space, *addr).unwrap_or_else(|| format!("{addr:#x}"))
        }
        AsyncAwait::Import(name) => name.clone(),
        AsyncAwait::Indirect => "an indirect callee".to_string(),
        AsyncAwait::Executor => "swift_task_switch".to_string(),
    }
}

/// `<root>.frame *` and `<root>.await_context *`, or `None` when the factory
/// refuses either.
fn frame_types(
    prog: &ConsoleProgram,
    root: &str,
    chain: &AsyncChainFact,
) -> Option<(Rc<Datatype>, Rc<Datatype>)> {
    let tf = prog.arch().types();
    let ptr = tf.get_size_of_pointer();
    let void = tf.get_type_void().ok()?;
    let void_ptr = tf.get_type_pointer(ptr, void, 1).ok()?;
    let header = |name: &str, parent: Rc<Datatype>| -> Option<Rc<Datatype>> {
        let shell = tf.get_type_struct(name).ok()?;
        let fields = vec![
            TypeField::new(0, 0, "parent", parent),
            TypeField::new(1, ptr, "resume_parent", Rc::clone(&void_ptr)),
        ];
        tf.set_fields_struct_raw(&shell, fields, Vec::new(), 2 * ptr, ptr, 0)
            .ok()
    };
    let context = match tf.find_by_name("swift.AsyncContext").ok().flatten() {
        Some(t) if t.get_size() == 2 * ptr => t,
        _ => header("swift.AsyncContext", Rc::clone(&void_ptr))?,
    };
    let frame_name = format!("{root}.frame");
    if tf
        .find_by_name(&frame_name)
        .ok()
        .flatten()
        .is_some_and(|t| t.get_size() > 0)
    {
        return None;
    }
    let context_ptr = tf.get_type_pointer(ptr, context, 1).ok()?;
    let mut fields = vec![
        TypeField::new(0, 0, "parent", Rc::clone(&context_ptr)),
        TypeField::new(1, ptr, "resume_parent", Rc::clone(&void_ptr)),
    ];
    let mut end = 2 * ptr;
    for &(off, size) in &chain.slots {
        let (Ok(off), Ok(size)) = (i32::try_from(off), i32::try_from(size)) else {
            continue;
        };
        if off < end {
            continue;
        }
        let (name, t) = if chain.context_slots.contains(&(off as u32)) {
            (format!("callee_context_0x{off:x}"), Rc::clone(&context_ptr))
        } else {
            (
                format!("field_0x{off:x}"),
                tf.get_base(size, type_metatype::TYPE_UNKNOWN).ok()?,
            )
        };
        fields.push(TypeField::new(fields.len() as i32, off, name, t));
        end = off + size;
    }
    let size = chain
        .context_size
        .and_then(|s| i32::try_from(s).ok())
        .filter(|&s| s >= end)
        .unwrap_or((end + 15) & !15);
    let shell = tf.get_type_struct(&frame_name).ok()?;
    let frame = tf
        .set_fields_struct_raw(&shell, fields, Vec::new(), size, 16.min(size), 0)
        .ok()?;
    let frame_ptr = tf.get_type_pointer(ptr, frame, 1).ok()?;
    let callee = header(&format!("{root}.await_context"), Rc::clone(&frame_ptr))?;
    let callee_ptr = tf.get_type_pointer(ptr, callee, 1).ok()?;
    Some((frame_ptr, callee_ptr))
}

/// Add each hint to its function's loader hints, unless a hint there already
/// names that register.
fn add_hints(
    prog: &mut ConsoleProgram,
    code_space: &Rc<AddrSpace>,
    facts: &[unlace_analysis::pass::InputHintFact],
) {
    for fact in facts {
        let Ok(loc) = prog.arch().get_register_varnode(fact.reg.as_bytes()) else {
            continue;
        };
        let Some(space) = loc.space.clone() else {
            continue;
        };
        let hint = unlace_decomp::inputhints::InputHint {
            addr: Address::new(space, loc.offset),
            size: loc.size as i32,
            name: fact.name.clone(),
            ct: fact.type_.clone(),
        };
        let entry = Address::new(Rc::clone(code_space), fact.func_addr);
        let table = &mut prog
            .arch_mut()
            .unlace_tables
            .get_mut::<unlace_decomp::inputhints::LoaderHints>()
            .0;
        let list = table.entry(entry).or_default();
        if !list.iter().any(|h| h.addr == hint.addr) {
            Rc::make_mut(list).push(hint);
        }
    }
}
