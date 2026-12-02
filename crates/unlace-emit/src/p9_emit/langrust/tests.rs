//! Tests for the rust-language profile.

use super::*;
use crate::lang::OutLang;
use crate::lang::OutLangExt;
use crate::printc::tokens;

#[test]
fn rust_resolves_from_its_names() {
    assert_eq!(
        OutLang::from_print_name("rust-language"),
        Some(OutLang::Rust)
    );
    assert_eq!(OutLang::from_print_name("rust"), Some(OutLang::Rust));
    assert_eq!(OutLang::from_print_name("c-language"), Some(OutLang::C));
    assert_eq!(OutLang::from_print_name("not-a-language"), None);
    assert_eq!(OutLang::Rust.print_name(), "rust-language");
    assert_eq!(OutLang::Rust.profile().name, "rust-language");
    assert_eq!(OutLang::Rust.profile().file_ext, "rs");
}

/// The capability record is the whole point of the profile: each `false` here
/// disables a construct that C emits by default and Rust cannot parse.
#[test]
fn rust_caps_forbid_the_c_only_constructs() {
    let c = OutLang::Rust.profile().caps;
    assert!(!c.goto, "Rust has no goto");
    assert!(!c.do_while, "Rust has no do/while");
    assert!(!c.c_for, "Rust has no C-style for header");
    assert!(
        !c.ternary,
        "Rust has no ?: -- if/else is an expression instead"
    );
    assert!(
        !c.comma_expression,
        "no Rust form for condfold's comma operand"
    );
    assert!(!c.arrow_member, "Rust raw pointers need an explicit deref");
    assert!(
        !c.integer_promotion,
        "Rust arithmetic keeps the operand width"
    );
    assert!(!c.signed_text_byte, "a text byte spells u8");
    assert!(!c.switch_falls_through, "match arms do not fall through");
    assert!(
        !c.switch_default_optional,
        "match on an integer must be exhaustive"
    );
    assert!(c.labeled_loop_break && c.labeled_block_break);
    assert!(c.switch_multi_label, "A | B => is the multi-label form");
}

/// The three unlace rendering defaults that are ON and produce non-Rust text.
/// Each is neutralized by a capability rather than by asking an operator to flip
/// an option, which is what makes selecting Rust a single correct choice.
#[test]
fn rust_caps_neutralize_the_default_on_c_renderings() {
    let c = OutLang::Rust.profile().caps;
    assert!(
        !c.implicit_bool_conditions,
        "truthycond DIV-37 would emit `if x` on a u32"
    );
    assert!(
        !c.brace_elision,
        "braceelide DIV-38 would emit a braceless body"
    );
}

/// The hazard this record exists to close: a C `switch` captures a bare `break`,
/// which is why `unlace_scope_break` retags a goto-to-switch-exit as
/// `f_break_goto`. A Rust `match` does not, so the same flag rendered naively
/// inside a `match` arm inside a loop would break the *loop*.
#[test]
fn rust_match_does_not_capture_break() {
    assert!(crate::lang::OutLang::C.profile().caps.switch_captures_break);
    assert!(!OutLang::Rust.profile().caps.switch_captures_break);
}

/// Ghidra's BOOLEAN_XOR is the invented C spelling `^^` at precedence 20
/// (between `&&` and `||`); Rust spells logical xor `^`, which binds at the
/// bitwise tier. Keeping precedence 20 while emitting `^` would make the
/// parenthesizer omit parentheses Rust needs.
#[test]
fn rust_spells_bitwise_not_as_bang() {
    let map = OutLang::Rust.profile().map_token;
    assert_eq!(tokens::BITWISE_NOT.print1, "~");
    assert_eq!(map(&tokens::BITWISE_NOT).print1, "!");
    // Same prefix-unary tier, so nothing else in the table shifts.
    // Unary is a tier Rust does not move, so it keeps C's rank.
    assert_eq!(
        map(&tokens::BITWISE_NOT).precedence,
        tokens::BITWISE_NOT.precedence
    );
    assert_eq!(
        map(&tokens::BITWISE_NOT).token_type,
        tokens::BITWISE_NOT.token_type
    );
}

/// THE precedence hazard. C ranks `& ^ |` BELOW `== !=`; Rust ranks them ABOVE.
/// Keeping C's numbers would emit `a | b == c` for `(a | b) == c`, which Rust
/// reads as `a | (b == c)` -- a silent wrong answer, not a syntax error.
#[test]
fn rust_ranks_the_bitwise_operators_above_equality() {
    let map = OutLang::Rust.profile().map_token;
    // Both sides of each comparison are RUST ranks: equality is itself remapped,
    // so comparing against C's number would be comparing two scales.
    let rust_eq = map(&tokens::EQUAL).precedence;
    for c_tok in [
        &tokens::BITWISE_AND,
        &tokens::BITWISE_XOR,
        &tokens::BITWISE_OR,
    ] {
        assert!(
            c_tok.precedence < tokens::EQUAL.precedence,
            "C ranks `{}` below equality",
            c_tok.print1
        );
        assert!(
            map(c_tok).precedence > rust_eq,
            "Rust must rank `{}` above equality",
            c_tok.print1
        );
        assert_eq!(map(c_tok).print1, c_tok.print1, "the spelling is unchanged");
    }
    // ... and in the same order relative to each other.
    assert!(map(&tokens::BITWISE_AND).precedence > map(&tokens::BITWISE_XOR).precedence);
    assert!(map(&tokens::BITWISE_XOR).precedence > map(&tokens::BITWISE_OR).precedence);
    // Still below the shifts, which both languages rank above them.
    assert!(map(&tokens::BITWISE_AND).precedence < tokens::SHIFT_LEFT.precedence);
}

/// Rust puts every comparison at ONE non-associative level; C ranks the
/// relational operators above equality. Flattening is what parenthesises
/// `(a < b) != 0` instead of emitting the chained `a < b != 0`.
#[test]
fn rust_flattens_the_comparison_tier() {
    let map = OutLang::Rust.profile().map_token;
    assert!(
        tokens::LESS_THAN.precedence > tokens::EQUAL.precedence,
        "C ranks them apart"
    );
    let rust_eq = map(&tokens::EQUAL).precedence;
    for c_tok in [
        &tokens::LESS_THAN,
        &tokens::LESS_EQUAL,
        &tokens::GREATER_THAN,
        &tokens::GREATER_EQUAL,
        &tokens::NOT_EQUAL,
    ] {
        assert_eq!(
            map(c_tok).precedence,
            rust_eq,
            "`{}` shares the one tier",
            c_tok.print1
        );
        assert!(!map(c_tok).associative, "Rust comparisons do not chain");
        assert_eq!(map(c_tok).print1, c_tok.print1);
    }
}

/// The negate pairing survives the remap, so `!(a < b)` still folds to `a >= b`.
/// The Rust statics carry it on `OpToken::negate` rather than through the C
/// pointer table, which cannot see them.
#[test]
fn rust_comparisons_keep_their_negations() {
    let map = OutLang::Rust.profile().map_token;
    for (a, b) in [
        (&tokens::LESS_THAN, ">="),
        (&tokens::LESS_EQUAL, ">"),
        (&tokens::GREATER_THAN, "<="),
        (&tokens::GREATER_EQUAL, "<"),
    ] {
        let neg = crate::printc::token_negate(map(a)).expect("negation pair");
        assert_eq!(neg.print1, b);
    }
}

#[test]
fn rust_boolean_xor_is_the_bitwise_operator() {
    let map = OutLang::Rust.profile().map_token;
    assert_eq!(
        tokens::BOOLEAN_XOR.print1,
        "^^",
        "Ghidra's invented C spelling"
    );
    let r = map(&tokens::BOOLEAN_XOR);
    assert_eq!(r.print1, "^");
    // Rust has one `^`, so logical and bitwise xor rank together.
    assert_eq!(r.precedence, map(&tokens::BITWISE_XOR).precedence);
}

/// `x as T` binds tighter than `*`/`/` and looser than the unary operators.
#[test]
fn rust_cast_sits_between_unary_and_multiplicative() {
    let p = OutLang::Rust.profile();
    assert_eq!(p.tok_typecast.print1, " as ");
    // Both bounds are tiers Rust leaves where C put them, so C's numbers are
    // the right comparison here.
    assert!(p.tok_typecast.precedence < tokens::DEREFERENCE.precedence);
    assert!(p.tok_typecast.precedence > tokens::MULTIPLY.precedence);
}

/// A keyword with no Rust spelling is empty, and the matching capability forbids
/// the form that would emit it -- so an empty spelling can never reach output.
#[test]
fn absent_keywords_are_paired_with_a_forbidding_cap() {
    let p = OutLang::Rust.profile();
    assert!(p.kw_goto.is_empty() && !p.caps.goto);
    assert!(p.kw_do.is_empty() && !p.caps.do_while);
    assert!(p.kw_for.is_empty() && !p.caps.c_for);
    assert!(p.kw_case.is_empty() && !p.caps.switch_falls_through);
    assert_eq!(p.kw_switch, "match");
    assert_eq!(p.kw_default, "_");
}

/// The forms are the whole reason a second language does not need a second
/// emitter: each names the shape `printc/` should reach for.
#[test]
fn rust_forms_select_the_rust_shapes() {
    use crate::lang::*;
    let f = OutLang::Rust.profile().forms;
    assert_eq!(f.proto, ProtoForm::RustFnArrow);
    assert_eq!(f.decl, DeclForm::RustLetColon);
    assert_eq!(f.switch, SwitchForm::RustMatch);
    assert_eq!(f.inf_loop, InfLoopForm::RustLoop);
    assert_eq!(f.while_loop, WhileForm::RustBareWhile);
    assert_eq!(f.do_while, DoWhileForm::RustLoopBreakIf);
    assert_eq!(f.for_loop, ForLoopForm::DegradeToWhile);
    assert_eq!(f.goto, GotoForm::Unrepresentable);
    assert_eq!(f.label, LabelForm::CommentOnly);
    assert_eq!(f.member, MemberForm::RustDerefParen);
    assert_eq!(f.cast, CastForm::PostfixAs);
    assert_eq!(f.char_lit, CharForm::RustByte);
    assert_eq!(f.string_escape, StringEscape::RustEscapes);
}

/// `x as i32 < 5` parses `i32 <` as the start of generic arguments. Precedence
/// cannot express that -- `as` genuinely binds tighter than `<` -- so the token
/// carries the rule directly.
#[test]
fn the_cast_forces_parens_before_an_angle_bracket() {
    assert!(OutLang::Rust.profile().tok_typecast.paren_before_angle);
    assert!(
        (OutLang::Rust.profile().map_token)(&crate::printc::tokens::TYPECAST).paren_before_angle
    );
    assert!(!crate::printc::tokens::TYPECAST.paren_before_angle);
}

#[test]
fn rust_spells_null_as_a_raw_pointer() {
    assert_eq!(
        OutLang::Rust.profile().null_literal,
        "core::ptr::null_mut()"
    );
    assert_eq!(OutLang::C.profile().null_literal, "NULL");
}

/// Decompiled output does not follow Rust naming and does not use every binding.
#[test]
fn rust_emits_an_allow_attribute() {
    let attrs = OutLang::Rust.profile().fn_attributes;
    assert_eq!(attrs.len(), 1);
    assert!(attrs[0].starts_with("#[allow("));
    assert!(attrs[0].contains("non_snake_case"));
    assert!(attrs[0].contains("unused_parens"));
}

/// The two halves of the marker are one sentence, so a counter that matches the
/// diverging half is matching what the comment says.
#[test]
fn the_goto_marker_halves_agree() {
    assert_eq!(
        UNSTRUCTURED_GOTO_MARKER,
        format!("panic!(\"{UNSTRUCTURED_GOTO_NOTE}")
    );
}

/// One per goto, not one per half, and never one for C.
#[test]
fn unstructured_gotos_are_counted_once_each() {
    let rendered = "  if a0 <= 0 {\n    /* unlace: unstructured goto to label_1157 */ \
                    panic!(\"unlace: unstructured goto to label_1157\");\n  }\n";
    assert_eq!(count_unstructured_gotos(rendered), 1);
    assert_eq!(count_unstructured_gotos(&rendered.repeat(3)), 3);
    assert_eq!(count_unstructured_gotos("  goto label_1157;\n"), 0);
    assert_eq!(count_unstructured_gotos(""), 0);
}

/// A decompiled program's own data cannot inflate the count: the printer escapes
/// an interior quote, so the marker's `panic!("` never appears inside a literal.
#[test]
fn a_string_literal_cannot_fake_the_marker() {
    let rendered = "  v1 = \"panic!(\\\"unlace: unstructured goto to label_1157\\\")\";\n";
    assert_eq!(count_unstructured_gotos(rendered), 0);
}

/// Labeled-block lowering of the structurer's gotos (`rustgotoblocks`), on structured bodies
/// whose leaves print nothing, so the text is the jumps, the labels and the regions around them.
mod goto_lowering {
    use super::*;
    use crate::block::{BlockKind, FlowBlock, block_flags, edge_flags};
    use crate::context::ArchContext;
    use std::rc::Rc;
    use unlace_base::address::Address;
    use unlace_base::error::{UnlaceError, UnlaceResult};
    use unlace_base::space::{
        AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
    };
    use unlace_sleigh::globalcontext::ContextInternal;
    use unlace_sleigh::loadimage::LoadImage;
    use unlace_sleigh::sleigh::Sleigh;

    struct NoImage;
    impl LoadImage for NoImage {
        fn get_file_name(&self) -> &str {
            "none"
        }
        fn load_fill(&mut self, _ptr: &mut [u8], _addr: &Address) -> UnlaceResult<()> {
            Err(UnlaceError::data_unavail("none"))
        }
        fn get_arch_type(&self) -> Vec<u8> {
            Vec::new()
        }
        fn adjust_vma(&mut self, _adjust: i64) {}
    }

    /// A function body under construction: leaves over empty basic blocks, collapsed into
    /// structured blocks in the function's own structure graph.
    struct Body {
        fd: Funcdata,
        root: BlockId,
    }

    impl Body {
        fn new() -> Body {
            let mut manage = AddrSpaceManager::new();
            manage.insert_space(Rc::new(ConstantSpace::new())).unwrap();
            manage
                .insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
                .unwrap();
            let ram = Rc::new(AddrSpace::new(
                spacetype::IPTR_PROCESSOR,
                "ram",
                false,
                8,
                1,
                2,
                addrspace_flags::hasphysical,
                1,
                1,
            ));
            manage.insert_space(Rc::clone(&ram)).unwrap();
            let glb = Rc::new(ArchContext::new(manage));
            let mut fd =
                Funcdata::new("f", "f", glb, Address::new(ram, 0x1000), 0x1000, 0x20).unwrap();
            let sb = fd.sblocks_mut();
            let root = sb.arena.insert(FlowBlock::new_kind(BlockKind::Graph));
            sb.root = Some(root);
            Body { fd, root }
        }

        /// A leaf; its label is `LAB_<index>`.
        fn leaf(&mut self, index: i32) -> BlockId {
            let bbroot = self.fd.bblocks_root_pub();
            let bb = self.fd.bblocks_mut().new_block_basic(bbroot);
            let sb = self.fd.sblocks_mut();
            let leaf = sb
                .arena
                .insert(FlowBlock::new_kind(BlockKind::Copy { copy: Some(bb) }));
            sb.add_block(self.root, leaf);
            sb.block_mut(leaf).set_index(index);
            leaf
        }

        /// A goto block of type `gototype` jumping to `target`, which becomes a label.
        fn jump(&mut self, index: i32, target: BlockId, gototype: u32) -> BlockId {
            let source = self.leaf(index);
            let sb = self.fd.sblocks_mut();
            sb.add_edge(source, target);
            sb.block_mut(target)
                .set_flag(block_flags::f_unstructured_targ);
            let g = sb.new_block_goto(self.root, source);
            if let BlockKind::Goto { gototype: ty, .. } = sb.block_mut(g).kind_mut() {
                *ty = gototype;
            }
            g
        }

        fn goto(&mut self, index: i32, target: BlockId) -> BlockId {
            self.jump(index, target, block_flags::f_goto_goto)
        }

        /// `if cond { goto target }` as one if-goto block, falling through to `next`.
        fn if_goto(&mut self, index: i32, next: BlockId, target: BlockId) -> BlockId {
            let cond = self.leaf(index);
            let sb = self.fd.sblocks_mut();
            sb.add_edge(cond, next);
            sb.add_edge(cond, target);
            sb.set_out_edge_flag(cond, 1, edge_flags::f_goto_edge);
            sb.block_mut(target)
                .set_flag(block_flags::f_unstructured_targ);
            sb.new_block_if_goto(self.root, cond).unwrap()
        }

        fn list(&mut self, items: &[BlockId]) -> BlockId {
            self.fd
                .sblocks_mut()
                .new_block_list(self.root, items)
                .unwrap()
        }

        fn if_then(&mut self, index: i32, body: BlockId) -> BlockId {
            let cond = self.leaf(index);
            self.fd.sblocks_mut().new_block_if(self.root, cond, body)
        }

        fn inf_loop(&mut self, body: BlockId) -> BlockId {
            self.fd.sblocks_mut().new_block_inf_loop(self.root, body)
        }

        fn render(&self, lang: OutLang) -> String {
            let arch = crate::architecture::Architecture::new(
                "t",
                Sleigh::new(Box::new(NoImage), Box::new(ContextInternal::new())),
            );
            let mut print = PrintC::new();
            print.out_lang = lang;
            print.set_output_stream();
            print.emit_function_body(&self.fd, &arch);
            print.emit_mut().output_str().to_string()
        }
    }

    #[test]
    fn forward_goto_in_the_same_list_breaks_a_labeled_block() {
        let mut b = Body::new();
        let first = b.leaf(1);
        let target = b.leaf(4);
        let jump = b.goto(2, target);
        let skipped = b.leaf(3);
        b.list(&[first, jump, skipped, target]);
        let c = b.render(OutLang::C);
        assert!(c.contains("goto LAB_00000004;") && !c.contains('\''), "{c}");
        let out = b.render(OutLang::Rust);
        assert_eq!(
            out,
            "\n'LAB_00000004: {\n  break 'LAB_00000004;\n}\n// LAB_00000004:"
        );
    }

    #[test]
    fn forward_goto_from_a_nested_if_breaks_the_enclosing_list_block() {
        let mut b = Body::new();
        let target = b.leaf(9);
        let after = b.leaf(3);
        let jump = b.if_goto(2, after, target);
        let lead = b.leaf(1);
        let inner = b.list(&[lead, jump, after]);
        let outer_if = b.if_then(5, inner);
        let skipped = b.leaf(6);
        b.list(&[outer_if, skipped, target]);
        let out = b.render(OutLang::Rust);
        assert_eq!(
            out,
            "\n'LAB_00000009: {\n  if  {\n    if  {\n      break 'LAB_00000009;\n    }\n  }\n}\n// LAB_00000009:"
        );
    }

    #[test]
    fn forward_goto_into_an_inline_list_breaks_a_labeled_block() {
        let mut b = Body::new();
        let target = b.leaf(3);
        let jump = b.goto(1, target);
        let mid = b.leaf(2);
        let tail = b.list(&[mid, target]);
        b.list(&[jump, tail]);
        let out = b.render(OutLang::Rust);
        assert_eq!(
            out,
            "\n'LAB_00000003: {\n  break 'LAB_00000003;\n}\n// LAB_00000003:"
        );
    }

    #[test]
    fn crossing_blocks_nest() {
        let mut b = Body::new();
        let first = b.leaf(4);
        let second = b.leaf(5);
        let to_first = b.goto(1, first);
        let to_second = b.goto(2, second);
        let mid = b.leaf(3);
        b.list(&[to_first, to_second, mid, first, second]);
        let out = b.render(OutLang::Rust);
        assert_eq!(
            out,
            "\n'LAB_00000005: {\n  'LAB_00000004: {\n    break 'LAB_00000004;\n    break 'LAB_00000005;\n  }\n// LAB_00000004:\n}\n// LAB_00000005:"
        );
    }

    #[test]
    fn backward_goto_continues_a_labeled_loop() {
        let mut b = Body::new();
        let lead = b.leaf(1);
        let target = b.leaf(2);
        let mid = b.leaf(3);
        let back = b.goto(4, target);
        let tail = b.leaf(5);
        b.list(&[lead, target, mid, back, tail]);
        let out = b.render(OutLang::Rust);
        assert_eq!(
            out,
            "\n'LAB_00000002: loop {\n// LAB_00000002:\n  continue 'LAB_00000002;\n  break 'LAB_00000002;\n}"
        );
    }

    #[test]
    fn a_loop_exit_inside_a_region_names_its_loop() {
        let mut b = Body::new();
        let target = b.leaf(1);
        let exit_to = b.leaf(9);
        let exit = b.jump(2, exit_to, block_flags::f_break_goto);
        let back = b.goto(3, target);
        let body = b.list(&[target, exit, back]);
        let lp = b.inf_loop(body);
        b.list(&[lp, exit_to]);
        let out = b.render(OutLang::Rust);
        assert_eq!(
            out,
            "\n// LAB_00000001:\n'loop_LAB_00000001: loop {\n  'LAB_00000001: loop {\n// LAB_00000001:\n    break 'loop_LAB_00000001;\n    continue 'LAB_00000001;\n    break 'LAB_00000001;\n  }\n}\n// LAB_00000009:"
        );
    }

    #[test]
    fn a_loop_region_never_captures_a_break_with_no_loop() {
        let mut b = Body::new();
        let target = b.leaf(1);
        let exit_to = b.leaf(9);
        let exit = b.jump(2, exit_to, block_flags::f_break_goto);
        let back = b.goto(3, target);
        b.list(&[target, exit, back, exit_to]);
        let out = b.render(OutLang::Rust);
        assert_eq!(count_unstructured_gotos(&out), 1, "{out}");
        assert_eq!(
            out,
            "\n// LAB_00000001:\nbreak;\n/* unlace: unstructured goto to LAB_00000001 */ \
             panic!(\"unlace: unstructured goto to LAB_00000001\");\n// LAB_00000009:"
        );
    }

    #[test]
    fn goto_into_a_sibling_block_keeps_the_marker() {
        let mut b = Body::new();
        let target = b.leaf(3);
        let jump = b.goto(1, target);
        let lead = b.leaf(2);
        let inner = b.list(&[lead, target]);
        let sibling = b.if_then(4, inner);
        b.list(&[jump, sibling]);
        let out = b.render(OutLang::Rust);
        assert_eq!(count_unstructured_gotos(&out), 1, "{out}");
        assert_eq!(
            out,
            "\n/* unlace: unstructured goto to LAB_00000003 */ panic!(\"unlace: unstructured goto to LAB_00000003\");\nif  {\n// LAB_00000003:\n}"
        );
    }
}
