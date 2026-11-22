//! A view over a set operation, laid out arm by arm.

use super::*;
use alloc::boxed::Box;

/// A set operation as PostgreSQL lays it out: each arm on lines of its own,
/// its columns named by their relation, a later arm's columns named as the
/// first arm's, an untyped string constant cast to text, and a nested
/// operation in parentheses, indented eight more: on the left unless it is
/// the same operation, on the right always.
pub(super) fn set_operation_text(
    stmt: &spg_sql::ast::SelectStatement,
    cat: Option<&spg_storage::Catalog>,
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> Option<String> {
    let mut first = stmt.clone();
    // ORDER BY, OFFSET and LIMIT on the head belong to the whole operation
    first.unions.clear();
    first.order_by.clear();
    (first.limit, first.offset) = (None, None);
    // an unaliased expression takes its implicit name, `count`, `?column?`
    let implicit = |i: &spg_sql::ast::SelectItem| match i {
        spg_sql::ast::SelectItem::Expr { expr, .. } => {
            Some(crate::select::default_output_name(expr, false))
        }
        _ => None,
    };
    let names: Vec<String> = (first.items.iter())
        .map(|i| output_name(i).or_else(|| implicit(i)))
        .collect::<Option<_>>()?;
    let tree = fold(Node::Leaf(Box::new(first)), &stmt.unions);
    let mut arm = Arm {
        names: &names,
        seen: 0,
        cat,
        qualify_in,
        pretty,
    };
    arm.render(&tree, 0)
}

enum Node {
    Leaf(Box<spg_sql::ast::SelectStatement>),
    Op(spg_sql::ast::UnionKind, Box<Node>, Box<Node>),
}

/// The chain folded from the left; a peer carrying its own chain is the
/// right operand, except a chain of the same INTERSECT, which reads the
/// same either way and is written without parentheses.
fn fold(
    mut left: Node,
    chain: &[(spg_sql::ast::UnionKind, spg_sql::ast::SelectStatement)],
) -> Node {
    use spg_sql::ast::UnionKind as K;
    for (k, peer) in chain {
        let mut head = peer.clone();
        let rest = core::mem::take(&mut head.unions);
        let flat = matches!(k, K::Intersect | K::IntersectAll) && rest.iter().all(|(r, _)| r == k);
        left = if flat {
            fold(
                Node::Op(*k, Box::new(left), Box::new(Node::Leaf(Box::new(head)))),
                &rest,
            )
        } else {
            Node::Op(
                *k,
                Box::new(left),
                Box::new(fold(Node::Leaf(Box::new(head)), &rest)),
            )
        };
    }
    left
}

struct Arm<'a> {
    names: &'a [String],
    seen: usize,
    cat: Option<&'a spg_storage::Catalog>,
    qualify_in: Option<&'a spg_storage::Catalog>,
    pretty: bool,
}

impl Arm<'_> {
    fn render(&mut self, node: &Node, indent: usize) -> Option<String> {
        use spg_sql::ast::UnionKind as K;
        let pad = " ".repeat(indent);
        let (k, l, r) = match node {
            Node::Leaf(arm) => {
                let mut arm = (**arm).clone();
                qualify_columns(&mut arm);
                cast_string_constants(&mut arm);
                let names = (self.seen > 0).then_some(self.names);
                self.seen += 1;
                let text =
                    select_text(&arm, self.cat, self.qualify_in, self.pretty, (names, false))?;
                return Some(
                    text.lines()
                        .map(|l| alloc::format!("{pad}{l}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            Node::Op(k, l, r) => (k, l, r),
        };
        let word = match k {
            K::Distinct => "UNION",
            K::All => "UNION ALL",
            K::Intersect => "INTERSECT",
            K::IntersectAll => "INTERSECT ALL",
            K::Except => "EXCEPT",
            K::ExceptAll => "EXCEPT ALL",
        };
        let mut out = match &**l {
            Node::Op(lk, ..) if lk != k => {
                alloc::format!("{pad}(\n{}\n{pad}) {word}", self.render(l, indent + 8)?)
            }
            _ => alloc::format!("{}\n{pad}{word}", self.render(l, indent)?),
        };
        match &**r {
            Node::Op(..) => out.push_str(&alloc::format!(
                " (\n{}\n{pad})",
                self.render(r, indent + 8)?
            )),
            Node::Leaf(_) => out.push_str(&alloc::format!("\n{}", self.render(r, indent)?)),
        }
        Some(out)
    }
}

/// The name an output column takes: its alias, or its column's name.
pub(super) fn output_name(item: &spg_sql::ast::SelectItem) -> Option<String> {
    match item {
        spg_sql::ast::SelectItem::Expr { alias: Some(a), .. } => Some(a.clone()),
        spg_sql::ast::SelectItem::Expr {
            expr: spg_sql::ast::Expr::Column(c),
            ..
        } => Some(c.name.clone()),
        _ => None,
    }
}

/// Name every bare column of `arm` by its one relation, as PostgreSQL does
/// in an arm of a set operation (`t.x`).
fn qualify_columns(arm: &mut spg_sql::ast::SelectStatement) {
    let Some(from) = arm.from.as_ref().filter(|f| f.joins.is_empty()) else {
        return;
    };
    let rel = from
        .primary
        .alias
        .clone()
        .unwrap_or_else(|| from.primary.name.clone());
    let mut exprs: Vec<&mut spg_sql::ast::Expr> = arm
        .items
        .iter_mut()
        .filter_map(|i| match i {
            spg_sql::ast::SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    exprs.extend(arm.where_.iter_mut().chain(arm.having.iter_mut()));
    exprs.extend(arm.group_by.iter_mut().flatten());
    for e in exprs {
        let _: Result<(), ()> = e.for_each_node_mut(
            &mut |n| {
                if let spg_sql::ast::Expr::Column(c) = n
                    && c.qualifier.is_none()
                {
                    c.qualifier = Some(rel.clone());
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    }
}

/// An output column that is an untyped string constant is text, as a set
/// operation resolves it (`'b'::text`).
fn cast_string_constants(arm: &mut spg_sql::ast::SelectStatement) {
    for item in &mut arm.items {
        if let spg_sql::ast::SelectItem::Expr { expr, .. } = item
            && matches!(
                expr,
                spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::String(_))
            )
        {
            *expr = spg_sql::ast::Expr::Cast {
                expr: alloc::boxed::Box::new(expr.clone()),
                target: spg_sql::ast::CastTarget::Text,
            };
        }
    }
}
