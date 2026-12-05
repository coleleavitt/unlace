# printc gap check: the archived master's c_printer tests against main (issue #1247)

Original: `crates/unlace-output/src/c_printer/tests.rs` on `origin/master`, 489 `#[test]` functions. Main:
the 151 tests under `crates/unlace-emit/src/p9_emit/printc/` plus the stage tests (`tests/stages`), the
datatests (`tests/datatests`), the CLI probes (`tests/cli`) and the unit tests of the crates that took over
what the master's printer did. This is a gap check, not a port: the master built `HirFunction` trees by hand and
asserted on the text of a string-repairing printer; main prints from the ctree after structuring, so a master
test is mapped to the main behaviour it checks, never to a main function of the same name (a name match
finds 10 of the 489).

## How it was done

1. Every master test was assigned to one behaviour group by name (appendix; 478 by rule, 11 by hand).
2. For each group the main side was found by what the behaviour prints: text probes over `tests/stages`,
   `tests/cli`, `tests/datatests` and the crate tests, then a read of the source for the feature.
3. Where the evidence was thin, the behaviour was run: a C file of 19 functions compiled with gcc 15.2 (-O0
   and -O2) and decompiled with a main binary on the build box. "Probed" below means that.
4. Two stage tests pin the behaviours main implements and no stage test pinned.

## Result

| group | master tests | status | main side | next |
|---|---:|---|---|---|
| hir_postpass: master HIR text post-passes (prune/depolarize/hoist/dedupe/declare_missing/rename_bare/repair_arg/recover_triangular/post_dowhile/materialized) | 74 | not applicable | master printed text from an SSA-HIR and repaired it with string passes (prune, depolarize, hoist, dedupe, declare_missing, repair_arg, post_dowhile). Main prints from the ctree (docs/architecture/ctree.md) after structuring, so none of these passes exists. What they achieved is pinned by the 675 datatest assertions and the stage tests. | none |
| frame_base: frame-base register suppression | 10 | covered by stage tests | frame-base and saved-register suppression moved from the printer into P6 (crates/unlace-bandb-base p6_variables, unlace-structure p7_regions/stackguard); 86 stage and cli files print `// stack - 0x..` slots; `alloca.toml` pins the dynamic-alloca header. | none |
| signed_flag: signed flag compare folding (OF==SF) | 16 | covered | the OF/SF folding is a P3/P5 rewrite now: `p3_dataflow/sfofxor/tests.rs` (`sign_xor_overflow_folds_to_signed_less`), `p5_types/borrowcompare/tests.rs`; the flag helpers (`CARRYn`, `SCARRYn`, `SBORROWn`) are declared in the project header prelude; `datatests/ccmp.xml` pins `__OFSUB__` idioms. | none |
| conditional_select: csel/csinc/csinv/csneg ternary | 5 | not probed | seven stage files mention csel/csinc; no test is named for the csinc/csinv/csneg false-branch shapes the master pinned. | probe an AArch64 csinc/csinv/csneg stage test when the ternary option is next touched |
| var_naming: variable role/stack-slot naming | 33 | covered by stage tests | naming and stack-slot comments are pinned in 24 stage files and `tests/cli/31-byte-buffer-copy.json`; byref annotations by `objcblocks.toml` and `datatests/switchind.xml`. | none |
| prototype: function header: params, varargs, fn-ptr, return type | 23 | covered | header shapes (varargs, noreturn, calling-convention keywords) appear in 150+ stage and cli files; `__usercall` is not printed (see the feature gaps). | see usercall below |
| casts: type casts and redundant extension elision | 33 | covered | cast elision is the `castimplied`/`castwiden`/`castnarrow` family with its own unit tests (`p9_emit/castarith/tests.rs`, `typeshadow/tests.rs`) and 348 stage files; the unsigned divide, remainder, shift and compare casts are now pinned end to end by `printc-gap-scalars.toml`. | done: tests/stages/printc-gap-scalars.toml |
| float_literals: float/NaN/Inf literal formatting | 15 | covered | `datatests/floatprint.xml`, `aarch64-fcmp-nan.toml`, and the printc unit tests `format_float_special_classes`, `float_slices_preserve_bits_in_c_and_rust`; the CLI prints `return NAN;` and `return INFINITY;` (probed). | none |
| for_loops: for-loop shapes | 5 | covered | 58 stage files print `for (`; `datatests` pin loop shapes; the loop rewrites have unit tests under `unlace-structure` and `unlace-ctree`. | none |
| try_catch: try/catch/finally and C++ destructor cleanup | 10 | thin | the exception printing exists (`printc/eh.rs`, `lift/itaniumeh.rs`, `analysis/entry/msvcseh.rs`), and the destructor-call form is the `dtorcall` option (#1809, default off). Stage coverage is the Dex/Java forms (`dex-javatry.toml`); no stage test pins a C++ `catch` or a `__finally` cleanup. | candidate: a C++ landing-pad fixture stage test (needs a g++ -O1 object; not done here) |
| unary_ops: bool/int negate, xor, tilde, bang | 8 | covered | negate, bool-negate and complement are exercised by 200 stage files and the ctree negation unit tests. | none |
| subpiece_macros: SUBPIECE byte/word/dword macros and masks | 9 | feature gap (probed) | main prints a masked byte as `a0 >> 8 & 0xff` and a low byte as a narrower parameter (`char lo_byte(char a0)`); it has no BYTEn/LOBYTE/HIDWORD spelling in x86 output. `p9_emit/partmacro` exists for other targets. | decide whether the Hex-Rays part macros are wanted (an option, default off) |
| compound_assign: compound assignment operators | 6 | partly a feature gap (probed) | main prints `v1 += v2` and `a0 -= 1` for locals (pinned by `printc-gap-scalars.toml`) but an update through a pointer prints `*a0 = *a0 + a1;` where the master printed `*a0 += a1;` (the master's `compound_assign_needs_single_destination_read`). | implement compound printing for a side-effect-free lvalue behind an option, A/B it on decbench |
| parens: parenthesization and precedence | 16 | covered | precedence and parenthesization are the ctree printer's job: `unlace/tests/tree_printer.rs`, `p9_emit/printc` unit tests, and every datatest line. | none |
| globals: global naming and RIP-relative globals | 14 | covered | 126 stage and cli files name `dat_<addr>` globals; RIP-relative globals are the P6 global naming tests. | none |
| canary: stack canary reads and reloads | 9 | covered | `p7_regions/stackguard/tests.rs`, `canaryglobal.toml` and 36 more stage files; the CLI prints the guard-free body (probed: `strcpy(s,a0)` with the canary dropped). | none |
| strings: string literals and escaping | 17 | covered | string escaping and char literals: 100 stage files; `datatests/convert.xml`; the CLI prints `'\\n'` in a comparison (pinned by `printc-gap-scalars.toml`). | done: tests/stages/printc-gap-scalars.toml |
| sizeof: sizeof/alignof emission | 3 | covered | `castindex.toml`, `arraysize.toml` and 7 more stage files print `sizeof(`. | none |
| calls: calls: symbol resolution, tail calls, return merging, forwarding comments | 43 | covered | call resolution, tail calls, return merging and forwarding comments: 171 stage and cli files, `p9_emit/callprototypes` unit tests. | none |
| arrays: array subscripts and typed struct access | 27 | covered | array subscripts and struct fields are the `elemptr`/`structsynth`/`castindex` families: `tests/stages/elemptr.toml`, `arraysize.toml`, 109 more files. | none |
| vtable_rtti: vtable calls, MSVC/Itanium RTTI, STL this-types, lambdas, demangling | 24 | thin | STL shortening is `p9_emit/cppshortnames.rs` and RTTI is `analysis/analyzers/rtti`; both have unit tests but 0 stage or cli files print a shortened `std::` name or an MSVC RTTI preamble end to end. `lambda` annotations are unit-tested only. | candidate: a g++/MSVC fixture stage test |
| callother: CALLOTHER intrinsics: x86 vector, NEON, SVE, PAC, atomics, syscall, cmov, asm | 34 | mixed | NEON spellings are covered by `middle/substrate/neonintrin/tests.rs` and AVX/AMX by `avxintrin/tests.rs` and `x86_amx.rs`; syscalls by 8 stage files. SVE intrinsic names (`svadd`) and C11 `atomic_load`/`atomic_store` for ldar/stlr do not exist in main (x86 locked updates print `__sync_*`, `atomics-x86.toml`); PAC prints as pass-through copies on purpose (`pacflow-a64.toml`). | feature gaps: SVE spellings, C11 atomics for ARM acquire/release |
| switch: switch/case shapes | 7 | covered | stacked labels are now pinned end to end by `printc-gap-switch.toml`; `datatests/ifswitch.xml` and 31 stage files cover the rest. Main prints numeric labels for a char selector (`case 0x61:`) where the master printed `case 'a':` (probed). | done: tests/stages/printc-gap-switch.toml; char-literal labels are a feature gap |
| simplify: algebraic identities (xor self, and zero, nullptr) | 12 | covered | popcount and identity folds are P3 rules with unit tests; the `POPCOUNT(a0)` print is now pinned by `printc-gap-scalars.toml`. | done: tests/stages/printc-gap-scalars.toml |
| objc: Objective-C class struct preamble | 8 | covered | ObjC class structs and categories: `objcsdk.toml` and 2 more stage files, 9 crate tests. | none |
| usercall: non-standard calling convention annotation | 6 | feature gap (verified absent in src) | no `__usercall`/`__userpurge` spelling exists outside the IDA type-library readers (`unlace-analysis/src/analyzers/protos/til.rs`, `unlace-cli/src/idb.rs`); the master's `t260_*` tests have no counterpart. | decide: print non-standard register conventions as `__usercall` (IDA material is allowed since 2026-11-23) |
| line_break: line breaking and width measure | 8 | not probed | line width and break heuristics: no main test was located for the master's width-measure and break heuristics (`should_break_*`, `measure_expr_width_*`). | probe if wrapped output ever diverges |
| comments: function/line/pre/post comments and xrefs | 3 | covered | function and line comments, xref and FLIRT notes: unit tests in `unlace-console`/`unlace-cli` (FLIRT 3 files); `// tail call` in 53 stage files. | none |
| load_folding: single-use load and call folding into the reader | 11 | not probed | master folds a single-use static/heap load or call result into its reader and keeps it named across a store; main does this in P3 (`foldcallretphi-join.toml` and the merge passes) but no test is named for the heap-load-across-store cases. | probe: a store between a load and its single use |

## What the check found

- **Not a test gap, a feature gap (verified by running main):** compound assignment through a pointer
  (`*a0 += a1`), char-literal case labels (`case 'a':`), the BYTEn/LOBYTE part macros, `__usercall` headers,
  SVE intrinsic names and C11 atomics for ARM acquire/release. A regression test cannot be ported for them
  until the printer does them; each is a readability judgement, so each would ship behind a named option and an
  A/B (AGENTS.md). Ranked by how much output they touch: compound assignment, char-literal labels, part macros.
- **Thin (implemented, unit-tested, never printed end to end):** C++ catch/finally cleanup, STL `std::`
  shortening, MSVC RTTI preamble, lambda annotations. They need g++ or MSVC fixtures; not added here.
- **Pinned in this change:** `tests/stages/printc-gap-scalars.toml` (POPCOUNT at 4 and 8 bytes, unsigned divide
  and remainder and shift and compare in one expression, a do-while with compound updates, a ternary lowered to a
  guarded assignment, a negative constant, a char literal in a comparison) and `tests/stages/printc-gap-switch.toml`
  (five stacked case labels sharing one return, single labels, the default). Each assertion was run against the
  decompiler before it was written down; none is a test of a fix, so none fails on older code.
- **A bug the probes surfaced, not part of this check:** `unsigned lo_byte(unsigned x) { return x & 0xff; }`
  decompiles to `char lo_byte(char a0) { return a0; }` (gcc -O2). A caller that reads the whole of eax sees a
  sign-extended value from a function compiled from that C. It is the cause of `conversions.zx8` in #1829
  (tools/semantic, clang -O0): `voidret` counts an argument pass-through as no use of the register, so the
  `printf("%lu", zx8(253))` that reads 8 bytes never widens the return.

## Appendix: the 489 master tests by group

### frame_base (10): frame-base register suppression

`frame_base_update_suppression_keeps_rbp_accumulator_init`, `frame_base_reg_is_size_agnostic`, `frame_base_register_is_suppressible_storage`, `return_address_load_through_rsp_is_not_printed_as_stack_carrier`, `start_stack_alignment_temp_is_not_suppressed_as_frame_setup`, `stack_arg_stack_frame_slot_is_not_declared_as_local`, `accessed_stack_arg_slot_is_not_synthesized_as_local`, `stack_param_slot_reads_print_as_the_parameter`, `store_to_stack_arg_slot_is_not_dropped`, `dynamic_alloca_header_does_not_synthesize_fixed_stack_decls`

### parens (16): parenthesization and precedence

`paren_if_non_atomic_base_wraps_casts_and_derefs`, `parens_shift_in_add`, `parens_add_in_multiply`, `parens_nested_binop`, `parens_unary_on_binop`, `parens_top_level_never_wraps`, `parens_associative_chain_no_inner_parens`, `parens_comparison_chain_always_wraps`, `parens_right_assoc_div`, `parens_mul_flat_chain`, `parens_mixed_shift_compare`, `parens_parent_strictly_tighter_always_wraps`, `parens_unary_above_binary`, `parens_bnot_under_call_postfix`, `parens_subtract_right_operand_wraps`, `parens_shift_chain_right_assoc`

### signed_flag (16): signed flag compare folding (OF==SF)

`signed_flag_compare_folds_less_than`, `signed_flag_compare_folds_less_equal`, `signed_flag_compare_folds_less_equal_parenthesized`, `signed_flag_compare_requires_operand_identity`, `signed_flag_compare_leaves_unrelated_xor`, `signed_flag_compare_handles_nested_operands`, `intcarry_emits_check`, `intscarry_emits_ofadd`, `intsborrow_emits_ofsub`, `ofadd_ofsub_in_prelude`, `t256_open_ofadd_pattern`, `t256_open_ofsub_pattern`, `b19_unsupported_helper_name_lowercases_opname`, `b19_unsupported_op_renders_helper_call_in_statement`, `b19_unsupported_op_no_output_renders_helper_statement`, `b19_unsupported_helper_call_is_valid_c`

### hir_postpass (74): master HIR text post-passes (prune/depolarize/hoist/dedupe/declare_missing/rename_bare/repair_arg/recover_triangular/post_dowhile/materialized)

`print_if_else`, `empty_then_else_prints_inverted_condition`, `depolarize_empty_negated_if_flips_to_positive`, `depolarize_empty_negated_if_leaves_nonempty_body`, `depolarize_empty_negated_if_leaves_else_chain`, `depolarize_empty_negated_if_nested_and`, `depolarize_empty_negated_if_skips_partial_negation`, `depolarize_empty_negated_if_skips_positive_guard`, `negate_condition_expr_inverts_top_level_comparison`, `simplify_condition_expr_strips_top_level_double_negation`, `simplify_double_negation_condition_lines_keeps_non_condition_text`, `prune_unused_plain_local_decls_keeps_used_and_preamble_fields`, `prune_unused_labels_drops_orphan_keeps_referenced`, `prune_fallthrough_gotos_preserves_shared_label`, `prune_unused_labels_ignores_comments_and_strings`, `parse_label_definition_matches_only_labels`, `prune_dead_plain_cond_assignment_before_decl_prune`, `prune_unused_plain_local_decls_reaches_fixpoint`, `dedupe_var_names_keeps_alias_param_versions_together`, `prune_dead_plain_assignments_keeps_versioned_arg_state`, `segment_rhs_is_pure_flag_store`, `prune_dead_plain_assignments_collapses_temp_rewrites`, `prune_unused_plain_local_decls_drops_dead_pfn_scaffold`, `prune_dead_plain_assignments_keeps_register_rewrite_liveout`, `select_parenthesizes_when_used_as_comparison_operand`, `expression_inputs_aliased_redefined_detects_same_base_redef`, `multi_use_temp_not_folded_when_operand_register_is_redefined`, `materialized_candidate_rejects_redefined_storage_before_consumer`, `prune_dead_plain_assignments_keeps_argument_register_repairs`, `declare_missing_control_v_decls_recognizes_later_typed_decl`, `declare_missing_temp_decls_handles_versioned_arg_names`, `declare_missing_temp_decls_handles_bare_arg_temp`, `declare_missing_temp_decls_reads_annotated_header_params`, `rename_bare_result_keeps_assigned_result_of_any_type`, `repair_arg_versioned_address_uses`, `recover_triangular_sum_loop`, `constant_return_renders_literal`, `void_function_return_operand_does_not_emit_result`, `post_dowhile_version_skewed_temp_return_uses_loop_copy`, `post_dowhile_compare_copy_scaffold_inlines_sources`, `print_while`, `control_condition_assignment_inlines_when_control_only`, `control_condition_inlines_latest_same_base_version`, `merged_names_drives_naming`, `hoist_merged_temp_decl_from_var_names`, `hoist_shared_merged_name_declares_once`, `hoist_plan_rejects_loop_body_decl_read_by_do_while_condition`, `hoist_plan_rejects_shared_name_with_outer_scope_touch`, `print_deterministic`, `print_compiles`, `print_goto_label`, `print_goto_keeps_non_adjacent_later_label`, `print_do_while`, `print_types`, `oword_type_for_128_bit_values`, `branchind_emits_jumpout`, `print_indentation`, `print_params`, `ssa_version_names`, `print_ternary`, `print_nested_ternary`, `ternary_over_differently_named_values_prints_as_if_else`, `print_ternary_compiles`, `foldable_expr_not_declared`, `heuristic_result_for_returned_var`, `heuristic_cond_for_comparison_output`, `heuristic_pfn_for_callind_target`, `heuristic_does_not_override_loop_counter`, `write_only_variable_not_declared`, `print_config_defaults_match_ida`, `print_ctx_custom_tab_width_drives_indent`, `print_config_format_flags_do_not_change_output`, `print_config_explicit_override_reaches_ctx`, `print_ctx_default_tab_width_is_four`

### conditional_select (5): csel/csinc/csinv/csneg ternary

`t52_csel_renders_identity_ternary`, `t52_csinc_renders_increment_false_branch`, `t52_csinv_renders_bitwise_not_false_branch`, `t52_csneg_renders_negation_false_branch`, `t52_dead_csel_and_orphan_predicate_are_suppressed`

### var_naming (33): variable role/stack-slot naming

`t227_var_role_name_overrides_default_vn`, `t227_var_role_name_overrides_generic_cn`, `t227_var_role_name_overrides_generic_argument_name`, `t227_no_roles_no_loops_falls_back_to_default`, `t230_dropped_param_shrinks_header`, `t263_dropped_param_comment_uses_dead_in_body_phrasing`, `t230_narrowed_byte_param_renders_as_int8`, `t230_finalized_return_type_drives_header`, `t227_meaningful_merged_name_beats_role_name`, `register_comment_rax`, `stack_comment`, `dwarf_local_name_used_for_stack_var`, `dwarf_v5_location_list_local_name_used_for_stack_var`, `byref_annotation_for_address_taken_stack_var`, `t232_stack_frame_emits_named_local_decls`, `t232_single_int_stack_buffer_emits_int_array_buf`, `t232_stack_frame_access_uses_recovered_name`, `t232_rsp_derived_store_uses_recovered_stack_name`, `t232_stack_lvar_annotation_supplies_name_and_decl_type`, `stack_lvar_annotations_export_pending_dwarf_aggregate_metadata`, `stack_lvar_annotations_preserve_overlapping_aggregate_identities`, `t232_aggregate_annotation_marks_buffer_decl_with_source_type`, `t232_multi_use_rsp_derived_store_uses_recovered_stack_name`, `t232_saved_register_stack_store_is_suppressed`, `t232_no_stack_frame_emits_no_decls`, `t232_array_slot_renders_as_buf`, `t233_byref_param_renders_annotation`, `t233_byref_local_renders_annotation`, `objc_block_capture_with_int_byref`, `objc_block_capture_without_byref_renders_plainly`, `stack_comment_with_rbp_offset`, `unique_temp_comment`, `register_comment_ecx`

### prototype (23): function header: params, varargs, fn-ptr, return type

`func_ptr_param_is_declared_around_its_name`, `variadic_signature_ends_header_with_ellipsis`, `dwarf_function_name_used`, `dwarf_array_declarator_uses_c_suffix_form`, `dwarf_param_names_used`, `dwarf_param_names_override_inferred`, `dwarf_return_type_used`, `debug_language_metadata_emits_final_output_comment`, `noreturn_annotation_emitted`, `noreturn_annotation_suppressed_for_main`, `noreturn_not_emitted_when_false`, `no_dwarf_falls_back`, `symbols_passed_through_pipeline_header`, `fastcall_annotation`, `sysv_no_annotation`, `unknown_convention_no_annotation`, `cdecl_annotation`, `stdcall_and_thiscall_annotation`, `params_in_c_output`, `void_return_type`, `sig_params_ida_types`, `sig_no_params_shows_void`, `sig_return_type_bool`

### arrays (27): array subscripts and typed struct access

`struct_field_access`, `typed_subscript_folds_shift_scale_and_element_offset`, `typed_struct_access_past_first_element_indexes_the_pointer`, `struct_field_store_writes_arrow_syntax`, `struct_field_no_match`, `composite_struct_on_undeclared_base_stays_raw`, `array_subscript_basic`, `array_subscript_ptradd`, `array_constant_index`, `array_negative_const_offset_not_subscript`, `array_stride_mismatch_keeps_deref`, `emit_inferred_struct_preamble_stack_struct`, `recursive_type_preamble_survives_final_c_output`, `emit_inferred_struct_preamble_array_layout`, `emit_inferred_struct_preamble_empty`, `t231_array_struct_field_offset_zero_renders_indexed`, `t231_array_struct_field_offset_eight_renders_indexed`, `t231_non_array_store_unchanged_without_layout_match`, `parse_dwarf_array_local_recovers_name_type_and_dims`, `c_primitive_type_size_covers_ida_and_stdint_spellings`, `index_term_walk_stops_on_copy_cycle`, `cpa_rewrites_typed_pointer_accesses_in_pointee_units`, `cpa_scales_typed_pointer_values_and_updates`, `cpa_typed_pointer_difference_is_taken_in_bytes`, `frame_array_of_structs_is_declared_and_indexed`, `misaligned_access_is_rebased_on_the_object`, `objects_without_a_printed_access_are_not_declared`

### casts (33): type casts and redundant extension elision

`type_casts_qword_load`, `type_casts_dword_load`, `type_casts_byte_load`, `type_casts_word_load`, `type_casts_typedefs_in_output`, `type_casts_signed_int64_cast`, `type_casts_unsigned_zext`, `type_casts_same_size_widen_elided`, `redundant_typed_extension_recognizes_already_typed_sources`, `type_casts_sign_extension_from_already_short_elided`, `type_casts_zero_extension_from_already_unsigned_short_elided`, `type_casts_compiles`, `negative_const_8byte`, `negative_const_4byte`, `negative_const_copy_minus1`, `negative_const_small_unsigned_kept`, `negative_const_comparison`, `unsigned_div_cast`, `signed_div_no_cast`, `unsigned_shift_cast`, `signed_shift_no_cast`, `unsigned_less_cast`, `signed_less_no_cast`, `unsigned_rem_cast`, `unsigned_lessequal_cast`, `unsigned_literal_suffix`, `t202_printf_int_arg_renders_with_int_cast`, `t202_scanf_renders_pointer_cast`, `t202_non_const_format_string_emits_no_casts`, `should_emit_cast_int_to_int_same_width_is_suppressed`, `should_emit_cast_sign_extend_to_wider_int_is_emitted`, `should_emit_cast_int_to_pointer_is_emitted`, `should_emit_cast_unknown_is_suppressed`

### float_literals (15): float/NaN/Inf literal formatting

`format_float_literal_nan_f32`, `format_float_literal_infinity_f32`, `format_float_literal_neg_infinity_f32`, `format_float_literal_finite_f32`, `format_float_literal_integral_f32_keeps_decimal`, `format_float_literal_nan_f64`, `format_float_literal_infinity_f64`, `format_float_literal_neg_infinity_f64`, `format_float_literal_finite_f64`, `format_float_literal_zero_f64`, `format_float_literal_negative_f64`, `format_float_literal_round_trip_f32`, `format_float_literal_round_trip_f64`, `format_float_literal_long_double_fallback`, `float_const_context_renders_double_literal`

### for_loops (5): for-loop shapes

`for_loop_simple_emit`, `for_loop_compound_step_emit`, `for_loop_nested_counter_naming`, `for_loop_decrement_emit`, `for_loop_compiles`

### try_catch (10): try/catch/finally and C++ destructor cleanup

`try_catch_c_output`, `typed_try_catch_c_output`, `typed_try_catch_binds_begin_catch_object`, `typed_try_catch_binds_get_exception_ptr_symbol`, `try_finally_c_output`, `try_finally_renders_cxx_destructor_cleanup`, `try_catch_no_landing_pads_no_output`, `try_catch_nested_indentation`, `cxa_throw_annotation`, `cxx_eh_annotation_map_handles_indirect_sites`

### unary_ops (8): bool/int negate, xor, tilde, bang

`boolxor_emits_caret`, `intnegate_emits_tilde`, `boolnegate_emits_bang`, `negate_less_to_geq`, `negate_equal_to_neq`, `negate_non_comparison_kept`, `double_boolnegate_condition_folds_to_operand`, `non_guard_double_boolnegate_preserves_nested_negation`

### subpiece_macros (9): SUBPIECE byte/word/dword macros and masks

`subpiece_lobyte`, `subpiece_byte1`, `subpiece_lodword`, `subpiece_hidword`, `subpiece_macros_in_prelude`, `t255_int_and_0xff_emits_lobyte`, `t255_shifted_mask_emits_byte1`, `t255_int_and_0xffff_emits_loword`, `shift_then_mask_emits_part_macro`

### compound_assign (6): compound assignment operators

`compound_mul_assign`, `compound_shl_assign`, `compound_and_assign`, `compound_or_assign`, `compound_sub_assign`, `compound_assign_needs_single_destination_read`

### load_folding (11): single-use load and call folding into the reader

`no_parens_same_prec_assoc`, `non_string_address_unchanged`, `single_use_static_load_inlines_into_condition`, `materialized_static_load_snapshot_is_not_reloaded_in_condition`, `materialized_stack_load_snapshot_is_not_reloaded_in_condition`, `single_use_heap_load_folds_into_its_reader`, `single_use_heap_load_stays_named_across_a_store`, `single_use_heap_load_stays_named_in_a_loop_condition`, `single_use_static_load_keeps_indirect_call_target_named`, `frame_indexed_signed_const_value_sign_extends_at_width`, `dwarf_local_summary_suppresses_materialized_array_comment`

### globals (14): global naming and RIP-relative globals

`global_dword_naming`, `global_qword_naming`, `global_with_symbol`, `global_byte_naming`, `global_word_naming`, `global_store_naming`, `rip_relative_low_global_load_uses_symbol`, `rip_relative_low_global_load_uses_fallback_name`, `rip_relative_low_global_store_uses_symbol`, `no_global_for_small_addr`, `t257_load_unknown_global_emits_memory_sigil`, `t257_load_known_section_emits_symbol`, `global_array_of_structs_prints_indexed_member`, `constant_access_into_a_scalar_array_prints_its_element`

### canary (9): stack canary reads and reloads

`fs_canary_qword_emitted_as_intrinsic`, `fs_canary_dword_emitted_as_intrinsic`, `non_canary_small_const_load_unchanged`, `canary_load_renders_as_readfsqword`, `canary_stack_spill_reload_is_suppressed`, `dropped_canary_branch_keeps_later_statement_names_in_sync`, `canary_load_macos_renders_as_stack_chk_guard`, `t259_repeated_loads_get_volatile`, `t259_single_load_no_volatile`

### strings (17): string literals and escaping

`string_inlined_in_output`, `string_escape_special_chars`, `escape_c_string_standard_singles`, `escape_c_string_hex_fallback_for_other_controls`, `escape_c_string_printable_passthrough`, `escape_c_string_single_quote_is_bare`, `escape_c_string_multibyte_utf8_byte_decomposed`, `format_char_literal_printable`, `format_char_literal_escapes`, `format_char_literal_hex_escape`, `format_char_literal_out_of_range`, `format_constant_char_context`, `format_constant_int_context_keeps_integer`, `format_constant_char_context_falls_through_when_oversized`, `format_constant_quote_and_backslash`, `case_renders_as_char_literal_when_type_is_char`, `c_printer_escapes_special_chars_in_string_comment`

### usercall (6): non-standard calling convention annotation

`t297_go_type_param_preamble_renders_go_generic_brackets`, `t298_callind_uses_go_iface_devirtualized_name_when_present`, `t258_byref_param_two_types_emits_union`, `t258_byref_param_single_type_keeps_regular_form`, `t260_nonstandard_regs_emit_usercall`, `t260_standard_regs_no_usercall`

### sizeof (3): sizeof/alignof emission

`emit_alignof_type`, `emit_sizeof_type`, `emit_sizeof_expr`

### calls (43): calls: symbol resolution, tail calls, return merging, forwarding comments

`call_with_symbol_resolved`, `direct_call_renders_recovered_string_arg`, `printf_chk_drops_hidden_fortify_arg`, `inline_group_merges_assignment_return_after_call`, `call_without_symbol_keeps_sub`, `call_with_output_resolves_symbol`, `unused_call_output_prints_bare_call`, `call_renders_forwarded_resolution_comment`, `call_renders_flirt_confidence_comment`, `call_renders_flirt_low_confidence_comment`, `t229_call_rewrites_memcpy_chk_to_memcpy`, `t229_call_rewrites_znwm_to_malloc`, `t229_unknown_call_falls_through_to_legacy_symbol_path`, `t262_aliased_libc_call_emits_origin_comment`, `t264_dwarf_source_line_emitted_as_comment`, `t264_no_debug_info_emits_no_source_comment`, `t265_callee_with_two_callers_emits_xref_comment`, `t265_uncalled_function_emits_no_xref_comment`, `t262_canonical_matching_original_emits_no_comment`, `callind_star_syntax`, `call_direct_no_star`, `callind_with_output_star_syntax`, `callind_without_vtable_annotation_still_cast`, `internal_call_resolved`, `callind_cast_with_args`, `callind_cast_void_return`, `return_with_value_merges_call`, `return_register_after_outputless_call_merges_call`, `return_low_subregister_uses_latest_covering_output`, `tail_call_named_target_non_void`, `tail_call_renders_recovered_args`, `tail_call_unknown_target_falls_back_to_sub`, `tail_call_void_parent_omits_return`, `tail_call_demangles_cpp_symbol`, `commented_pre_renders_before_statement`, `commented_post_renders_after_statement`, `commented_multiline_preserved`, `commented_wraps_return_node`, `commented_exact_render_shape`, `commented_builder_helpers_flatten`, `single_use_call_result_folds_into_its_reader`, `single_use_call_result_stays_a_statement_across_a_store`, `call_read_by_a_dead_reader_is_still_printed`

### vtable_rtti (24): vtable calls, MSVC/Itanium RTTI, STL this-types, lambdas, demangling

`vtable_call_renders_arrow_syntax`, `vtable_call_slot_index`, `vtable_tail_branch_suppresses_following_return`, `vtable_call_with_rtti_method_renders_member_call`, `demangled_cpp_function_signature`, `demangled_cpp_call_target`, `demangled_cpp_method_call_target`, `non_mangled_call_target_unchanged`, `non_mangled_dotted_call_target_is_c_identifier`, `msvc_rtti_preamble_renders`, `rtti_hierarchy_in_output`, `rtti_this_param_type`, `stl_this_param_vector`, `stl_this_param_string_libcxx`, `stl_this_param_shared_ptr`, `rtti_wins_over_stl_recognition`, `stl_vector_method_emits_typed_this`, `stl_vector_libcxx_inline_namespace_collapsed`, `stl_string_emits_collapsed_typedef`, `stl_shared_ptr_method_emits_typed_this`, `non_stl_function_does_not_get_stl_this`, `lambda_closure_emits_annotation_comment`, `clang_dollar_lambda_emits_annotation_comment`, `non_lambda_method_has_no_lambda_annotation`

### callother (34): CALLOTHER intrinsics: x86 vector, NEON, SVE, PAC, atomics, syscall, cmov, asm

`callother_resolved`, `callother_syscall_tag_resolves_per_arch`, `syscall_prints_hex_rays_helper`, `callother_unknown_annotated`, `callother_avx512_addq_resolved`, `callother_amx_dpbssd_resolved`, `callother_x87_fld_fstp_resolved`, `callother_cmov_emits_if_assignment`, `dynamic_four_input_callother_preserves_cmov_shape`, `callother_no_output_resolved`, `callother_movaps_resolved`, `callother_mulps_resolved`, `callother_neon_add_v4s_emits_vaddq_s32_t200`, `callother_neon_sub_v8h_emits_vsubq_s16_t200`, `callother_neon_mul_v4s_emits_vmulq_s32_t200`, `callother_neon_fadd_v4s_emits_vaddq_f32_t200`, `callother_aarch64_ld1_16b_emits_vld1q_u8_t200`, `callother_aarch64_st1_16b_emits_vst1q_u8_t200`, `callother_aarch64_ldar_renders_c11_atomic_t299`, `callother_aarch64_stlr_renders_c11_atomic_t299`, `callother_aarch64_lse_renders_c11_atomic_t299`, `callother_pacia_renders_as_pacia`, `callother_pacib_renders_as_pacib`, `callother_autia_renders_as_autia`, `callother_autib_renders_as_autib`, `callother_pacda_renders_as_pacda`, `callother_autdb_renders_as_autdb`, `callother_xpaci_renders_as_xpaci`, `callother_xpacd_renders_as_xpacd`, `asm_node_single_instruction`, `callother_rdpmc_renders_named_helper`, `asm_node_multiple_instructions`, `asm_node_inside_if_and_while`, `callother_sve_add_emits_svadd_s32_t300`

### simplify (12): algebraic identities (xor self, and zero, nullptr)

`xor_self_becomes_zero`, `popcount_zero_folded`, `and_zero_folded`, `or_zero_identity`, `nullptr_in_pointer_context`, `64bit_literal_suffix`, `nullptr_copy_to_pointer`, `t208_char_literal_renders_quoted`, `t208_small_byte_decimal`, `t208_power_of_two_renders_as_shift`, `t208_small_value_decimal`, `t208_large_value_hex`

### switch (7): switch/case shapes

`switch_normal_has_break`, `switch_stacked_case_labels`, `switch_return_suppresses_break`, `case_renders_as_int_when_type_is_int`, `c_printer_renders_hash_case_with_string_comment`, `c_printer_renders_unknown_hash_case_normally`, `c_printer_renders_pdb_constant_comment_for_switch_case`

### line_break (8): line breaking and width measure

`measure_expr_width_constant`, `measure_expr_width_binop`, `measure_expr_width_call`, `measure_expr_width_unary`, `should_break_same_operator_chain`, `should_break_operator_family`, `should_break_hard_floor`, `should_break_width_exceeds`

### comments (3): function/line/pre/post comments and xrefs

`function_comment_renders`, `custom_name_overrides_default`, `line_comment_at_addr`

### objc (8): Objective-C class struct preamble

`render_objc_class_struct_with_two_ivars`, `render_objc_class_struct_with_no_ivars_returns_none`, `render_objc_class_struct_handles_unknown_type_encoding`, `preamble_emits_objc_class_struct`, `preamble_omits_classes_with_no_ivars`, `preamble_emits_multiple_classes`, `preamble_emits_category_with_two_instance_methods`, `preamble_emits_category_with_no_methods_as_empty_body`

