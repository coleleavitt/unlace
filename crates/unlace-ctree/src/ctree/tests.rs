use super::*;

#[test]
fn maturity_only_rises() {
    let mut tree = CTree::new();
    assert_eq!(tree.maturity(), CMaturity::Built);
    tree.advance(CMaturity::Rewritten);
    tree.advance(CMaturity::Statements);
    assert_eq!(tree.maturity(), CMaturity::Rewritten);
    tree.advance(CMaturity::Final);
    assert_eq!(tree.maturity().name(), "final");
}

#[test]
fn children_follow_print_order() {
    let mut tree = CTree::new();
    let pre = tree.add_stmt(StmtKind::Opaque, None);
    let then = tree.add_stmt(
        StmtKind::Return {
            value: None,
            op: None,
        },
        None,
    );
    let els = tree.add_stmt(StmtKind::Opaque, None);
    let c = tree.add_expr(ExprKind::Const { value: 1, size: 4 });
    let cond = tree.add_expr(ExprKind::Not(c));
    let stmt = tree.add_stmt(
        StmtKind::If {
            pre: Some(pre),
            cond,
            then,
            els: Some(els),
        },
        None,
    );
    let root = tree.add_stmt(StmtKind::Seq(vec![stmt]), None);
    tree.set_root(root);
    assert_eq!(tree.children(stmt), vec![pre, then, els]);
    assert_eq!(tree.children(root), vec![stmt]);
    assert_eq!(tree.stmt_count(), 5);
    assert_eq!(tree.expr_count(), 2);
    let dump = tree.dump();
    assert!(
        dump.starts_with("ctree (built)\n  seq[1]\n    if !0x1:4 else\n"),
        "{dump}"
    );
    assert!(dump.contains("      return\n"), "{dump}");
}

#[test]
fn label_node_wraps_a_leaf_in_its_parent() {
    let block = BlockId::default();
    let mut tree = CTree::new();
    let leaf = tree.add_stmt(StmtKind::Ops { leaf: block }, Some(block));
    let seq = tree.add_stmt(StmtKind::Seq(vec![leaf]), None);
    let label = tree.wrap_label(leaf);
    tree.replace_child(seq, leaf, label);
    assert_eq!(tree.children(seq), vec![label]);
    assert_eq!(tree.node_for(block), Some(label));
    assert_eq!(tree.stmt(label).origin, Some(block));
    assert_eq!(tree.stmt(label).kind, StmtKind::Label { body: leaf });
    assert_eq!(tree.children(label), vec![leaf]);
}

#[test]
fn label_node_over_a_loop_is_its_origin_node() {
    let block = BlockId::default();
    let mut tree = CTree::new();
    let body = tree.add_stmt(StmtKind::Ops { leaf: block }, None);
    let lp = tree.add_stmt(StmtKind::Loop { body }, Some(block));
    let seq = tree.add_stmt(StmtKind::Seq(vec![lp]), None);
    let label = tree.wrap_label(lp);
    tree.replace_child(seq, lp, label);
    assert_eq!(tree.children(seq), vec![label]);
    assert_eq!(tree.node_for(block), Some(label));
    assert_eq!(tree.stmt_for(block), Some(lp));
}

#[test]
fn replace_children_swaps_every_mapped_child_in_one_pass() {
    let block = BlockId::default();
    let mut tree = CTree::new();
    let a = tree.add_stmt(StmtKind::Ops { leaf: block }, None);
    let b = tree.add_stmt(StmtKind::Ops { leaf: block }, None);
    let c = tree.add_stmt(StmtKind::Ops { leaf: block }, None);
    let seq = tree.add_stmt(StmtKind::Seq(vec![a, b, c]), None);
    let (la, lc) = (tree.wrap_label(a), tree.wrap_label(c));
    tree.replace_children(seq, &|child| {
        (child == a).then_some(la).or((child == c).then_some(lc))
    });
    assert_eq!(tree.children(seq), vec![la, b, lc]);
}
