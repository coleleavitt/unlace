//! (unlace) The c-language policy objects: the concrete half of the output-language
//! seam for C.
//!
//! [`CSpeller`] carries the declarator algorithm transcribed from
//! `PrintC::pushTypeStart` / `pushTypeEnd` (printc.cc:265/314) plus
//! `buildTypeStack` (printc.cc:143), together with the unlace `realtypes`/`ctypes`
//! relabelling (DIV-5/DIV-6). The bodies are moved verbatim out of `printc/`,
//! which now keeps only thin dispatchers so its existing free-function callers
//! and their tests are unchanged.

use crate::typequal::DatatypeQualExt;
use std::borrow::Cow;
use std::rc::Rc;

use unlace_base::types::int4;

use crate::dtype::{Datatype, type_metatype};
use crate::langtypes::{SpellCtx, TypeSpeller};

/// The c-language type speller.
pub struct CSpeller;

/// The singleton reached through `OutLang::C.speller()`.
pub static C_SPELLER: CSpeller = CSpeller;

/// The part of a C declarator that surrounds its identifier.
///
/// C's prefix (`*`) and postfix (`[]`/`()`) operators have opposite binding
/// directions.  Keeping the two halves explicit lets us add modifiers from the
/// outside of the type toward its base without losing that precedence.  In
/// particular, a postfix applied after an ungrouped pointer must wrap the WHOLE
/// declarator accumulated so far: `*a` + `[4]` becomes `(*a)[4]`, while
/// `a[4]` + `*` becomes `*a[4]`.
#[derive(Default)]
struct CDeclarator {
    front: String,
    back: String,
    /// A pointer prefix has been added since the last postfix grouped it.
    ungrouped_pointer: bool,
}

impl CDeclarator {
    fn pointer(&mut self) {
        self.front.insert(0, '*');
        self.ungrouped_pointer = true;
    }

    fn qualified_pointer(&mut self, qualifiers: u8) {
        // We are walking from the outer type toward the base.  A newly reached
        // pointer belongs nearest the base type, so it prefixes the complete
        // declarator already accumulated around the identifier.
        if qualifiers == 0 {
            self.pointer();
            return;
        }
        let text = crate::typequal::spelling(qualifiers);
        let gap = if self.front.is_empty() { "" } else { " " };
        self.front.insert_str(0, &format!("* {text}{gap}"));
        self.ungrouped_pointer = true;
    }

    fn postfix(&mut self, suffix: &str) {
        if self.ungrouped_pointer {
            // Group the complete current declarator, including any postfixes
            // already accumulated.  Closing before `self.back` would turn
            // `*a[2]` + `[3]` into `(*a)[2][3]` instead of `(*a[2])[3]`.
            self.front.insert(0, '(');
            self.back.push(')');
            self.ungrouped_pointer = false;
        }
        self.back.push_str(suffix);
    }
}

impl TypeSpeller for CSpeller {
    /// Real C name for a residual `TYPE_UNKNOWN` base, or `None` when the gate is
    /// off / the type is not unknown. Conservative on sign (multi-byte unknowns
    /// are unsigned, since the real sign is genuinely unknown); a pointer-to-
    /// unknown base relabels through the same size table as a scalar, so the
    /// pointee keeps its width and `void` is only the residual fallback.
    fn relabel(
        &self,
        cx: &SpellCtx,
        dt: &Rc<Datatype>,
        under_pointer: bool,
    ) -> Option<Cow<'static, str>> {
        if dt.get_metatype() == type_metatype::TYPE_UNKNOWN {
            // (unlace `vectorvote`) A vector type keeps its name: the intrinsic
            // headers declare it. As an Intel pointee it is the unaligned, aliasing
            // form the same headers declare (`__m128d_u *`): the program reads
            // vectors out of `double` arrays at any address, and `__m128d *` would
            // promise 16-byte alignment the recompiled load then faults on.
            if crate::vectorvote::is_named_opaque(dt) {
                return (under_pointer && dt.get_name().starts_with("__m"))
                    .then(|| Cow::Owned(format!("{}_u", dt.get_name())));
            }
            if !cx.enabled {
                return None;
            }
            return self.unknown_base(dt.get_size(), under_pointer, cx.long_is_8);
        }
        // (unlace `ctypes`) Every OTHER core type -- the named `int4`/`uint1`/
        // `float8`/`code` vocabulary -- spells as the target's own C type.
        // Restricted to core types so a user-defined or DWARF-recovered type keeps
        // the name it was declared with; that name is already C.
        if !cx.ctypes || !dt.is_core_type() {
            return None;
        }
        let spelled = crate::ctypes::core_type_spelling(
            &cx.model,
            dt.get_metatype(),
            dt.get_size(),
            dt.is_char_print(),
        )?;
        // The `char` core type is signed. Where plain `char` is unsigned a signed
        // byte value must say so; a pointee keeps `char`, the spelling text has.
        if spelled == "char"
            && !cx.model.char_signed
            && !under_pointer
            && dt.get_metatype() == type_metatype::TYPE_INT
        {
            return Some(Cow::Borrowed("signed char"));
        }
        Some(Cow::Borrowed(spelled))
    }

    fn anonymous(&self, dt: &Rc<Datatype>) -> String {
        match dt.get_metatype() {
            type_metatype::TYPE_VOID => "void".to_string(),
            _ => format!("undefined{}", dt.get_size()),
        }
    }

    /// The stack is built base-up exactly as `buildTypeStack`; pointer modifiers
    /// go on the front (`*`), array modifiers on the tail (`[N]`), and a `*`
    /// front nested inside an array tail is parenthesised -- the precedence the
    /// RPN `ptr_expr`/`array_expr` tokens encode. Stored code prototypes supply
    /// function suffixes through the same `CDeclarator::postfix` grouping rule.
    fn declarator(&self, cx: &SpellCtx, ct: &Rc<Datatype>) -> (String, String) {
        if is_va_list_object(ct) {
            return ("va_list".to_string(), String::new());
        }
        // buildTypeStack: walk to the base (named) type, recording the modifiers.
        let mut stack: Vec<(Rc<Datatype>, u8)> = Vec::new();
        let mut cur = Rc::clone(ct);
        loop {
            let qualifiers = cur.c_qualifiers();
            if let Some(base) = cur.qualified_base() {
                cur = Rc::clone(base);
            }
            stack.push((Rc::clone(&cur), qualifiers));
            if !cur.get_name().is_empty() {
                break; // base type
            }
            let next = match cur.get_metatype() {
                type_metatype::TYPE_PTR => cur.get_ptr_to(),
                type_metatype::TYPE_ARRAY => cur.get_array_base(),
                type_metatype::TYPE_CODE => cur
                    .get_code_prototype()
                    .filter(|proto| proto.has_store())
                    .and_then(|proto| proto.get_output_type().cloned()),
                _ => None, // other anonymous type: stop
            };
            match next {
                Some(n) => cur = n,
                None => break,
            }
        }
        // The base type's display name (anonymous -> `undefined<N>` / `void`).
        let (base, qualifiers) = stack.last().expect("declarator: non-empty stack");
        // (unlace) realtypes: relabel a residual TYPE_UNKNOWN base as a real C type
        // by size. Under a pointer modifier the same size table applies, so the
        // pointee width survives into the declaration; only a residual size with
        // no natural C type degrades to `void` there (the `*` chain is laid out by
        // the walk below).
        let under_pointer = stack[..stack.len() - 1]
            .iter()
            .rev()
            .map(|(m, _)| m)
            .take_while(|m| m.get_metatype() != type_metatype::TYPE_CODE)
            .any(|m| matches!(m.get_metatype(), type_metatype::TYPE_PTR));
        let definition_name = if cx.c_type_definition {
            crate::printc::c_type_definition_name(base)
        } else {
            None
        };
        let base_name = if let Some(name) = definition_name {
            name.into_owned()
        } else if let Some(n) = self.relabel(cx, base, under_pointer) {
            n.into_owned()
        } else if base.get_name().is_empty() {
            self.anonymous(base)
        } else if cx.cpp_short_names {
            crate::cppshortnames::short_type(base.get_display_name()).into_owned()
        } else {
            base.get_display_name().to_string()
        };

        let qualifier_text = crate::typequal::spelling(*qualifiers);
        let base_name = if qualifier_text.is_empty() {
            base_name
        } else {
            format!("{qualifier_text} {base_name}")
        };

        // Walk modifiers OUTERMOST-to-base (`stack[0]..stack[len-2]`).  This is
        // the order in which a C declarator is built around its identifier.  A
        // pointer followed inward by an array postfix must be grouped;
        // the mirror ordering is an array of pointers and must not be grouped.
        let mut decl = CDeclarator::default();
        for (ct_mod, qualifiers) in stack.iter().take(stack.len() - 1) {
            match ct_mod.get_metatype() {
                type_metatype::TYPE_PTR => decl.qualified_pointer(*qualifiers),
                type_metatype::TYPE_ARRAY => {
                    let n = ct_mod.num_elements().unwrap_or_else(|| {
                        let base = ct_mod
                            .get_array_base()
                            .map(|b| b.get_size())
                            .unwrap_or(1)
                            .max(1);
                        ct_mod.get_size() / base
                    });
                    decl.postfix(&format!("[{n}]"));
                }
                type_metatype::TYPE_CODE => {
                    let proto = ct_mod
                        .get_code_prototype()
                        .expect("code modifier prototype");
                    let mut params = Vec::new();
                    for i in 0..proto.num_params() {
                        let ty = proto
                            .get_param(i)
                            .and_then(|param| crate::indirectargs::source_type(proto, param));
                        let text = ty
                            .map(|ty| {
                                if is_va_list_parameter(&ty) {
                                    return "va_list".to_string();
                                }
                                let (front, back) = self.declarator(cx, &ty);
                                format!("{front}{back}")
                            })
                            .unwrap_or_else(|| "undefined1".to_string());
                        params.push(text);
                    }
                    if proto.is_dotdotdot() {
                        params.push("...".to_string());
                    } else if params.is_empty() {
                        params.push("void".to_string());
                    }
                    decl.postfix(&format!("({})", params.join(",")));
                }
                _ => {}
            }
        }
        // `<base> <front>` with a single separating space before any `*` modifiers
        // (the `type_expr_space` token); a bare base type has no trailing space
        // here (the caller adds the space before the identifier).
        let front_full = if decl.front.is_empty() {
            base_name
        } else {
            format!("{base_name} {}", decl.front)
        };
        (front_full, decl.back)
    }

    fn type_name(&self, cx: &SpellCtx, t: &Rc<Datatype>) -> (String, String) {
        if t.qualified_base().is_some() {
            return self.declarator(cx, t);
        }
        // (unlace) realtypes: a scalar residual TYPE_UNKNOWN (the named `xunknownN`
        // core type or an anonymous `undefined<N>`) becomes its real C type by size.
        if let Some(n) = self.relabel(cx, t, false) {
            return (n.into_owned(), String::new());
        }
        let name = t.get_name();
        if !name.is_empty() {
            return (name.to_string(), String::new());
        }
        match t.get_metatype() {
            // An anonymous pointer renders as `<pointee> *` (recursively), exactly
            // as `push_cast_type` does for a `(char *)` cast. `declarator` walks
            // the modifier chain to the named base and lays out both halves; a
            // pointer to an array keeps its `)[N]` suffix for after the name.
            type_metatype::TYPE_PTR | type_metatype::TYPE_CODE => self.declarator(cx, t),
            _ => (self.anonymous(t), String::new()),
        }
    }

    /// Size -> standard-C name for an unknown value. `None` for sizes with no
    /// natural single C type (3/5/6/7/10/16...), which keep the `undefined<N>`
    /// form; under a pointer those residual sizes fall back to `void` (the
    /// modifier walk adds the `*` chain), since `void *` is the only spelling that
    /// carries no width claim. A pointee whose size *does* have a natural type
    /// keeps it, so the declaration agrees with the stride the index/cast
    /// expressions were built from.
    fn unknown_base(
        &self,
        size: int4,
        under_pointer: bool,
        long_is_8: bool,
    ) -> Option<Cow<'static, str>> {
        Some(Cow::Borrowed(match size {
            1 => "char",
            2 => "unsigned short",
            4 => "unsigned int",
            8 => {
                if long_is_8 {
                    "unsigned long"
                } else {
                    "unsigned long long"
                }
            }
            _ => {
                return if under_pointer {
                    Some(Cow::Borrowed("void"))
                } else {
                    None
                };
            }
        }))
    }
}

/// The System V x86-64 `va_list` tag: `struct __va_list_tag`, 24 bytes.
fn is_va_list_tag(ct: &Datatype) -> bool {
    ct.get_metatype() == type_metatype::TYPE_STRUCT
        && ct.get_size() == 24
        && ct.get_name() == "__va_list_tag"
}

/// (unlace `vastart`) A `va_list` object, `__va_list_tag[1]`, which C spells
/// `va_list`: `<stdarg.h>` declares it, and the compiler's `va_start` and
/// `va_arg` take nothing else (the header's own `struct __va_list_tag` is a
/// different type to them).
pub(crate) fn is_va_list_object(ct: &Datatype) -> bool {
    ct.get_metatype() == type_metatype::TYPE_ARRAY
        && ct.num_elements() == Some(1)
        && ct
            .get_array_base()
            .is_some_and(|base| is_va_list_tag(&base))
}

/// (unlace `vaarg`) A parameter that is a `__va_list_tag *`: a `va_list`
/// parameter, which C adjusts to exactly that pointer, so `va_list` declares it
/// and `va_arg` accepts it.
pub(crate) fn is_va_list_parameter(ct: &Datatype) -> bool {
    ct.get_metatype() == type_metatype::TYPE_PTR
        && ct.get_ptr_to().is_some_and(|t| is_va_list_tag(&t))
}

#[cfg(test)]
mod tests;
