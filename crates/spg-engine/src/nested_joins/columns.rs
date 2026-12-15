//! The columns a nested join gives the statement around it.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, FromClause, SelectItem, SelectStatement, TableRef};
use spg_storage::Catalog;

use super::alias_of;

/// One column of a nested join: the relation and column written (no
/// relation for a column USING or NATURAL merged), how the body reads it,
/// its name in the derived table, and whether `*` shows it.
#[derive(Clone)]
pub(super) struct Column {
    pub(super) relation: String,
    pub(super) name: String,
    pub(super) read: ColumnName,
    pub(super) out: String,
    pub(super) visible: bool,
}

/// The columns of the relation `t` inside a nested join: a nested join
/// among them by the columns it already carries.
fn columns_of(
    cat: &Catalog,
    t: &TableRef,
    ctes: &[&spg_sql::ast::Cte],
    nested: &BTreeMap<String, Vec<Column>>,
) -> Vec<Column> {
    let alias = alias_of(t);
    if let Some(inner) = nested.get(alias) {
        return (inner.iter())
            .map(|c| Column {
                read: qualified(alias, &c.out),
                ..c.clone()
            })
            .collect();
    }
    let typing = crate::describe::Typing::Static;
    (crate::describe::relation_columns(t, cat, typing, ctes, 0).unwrap_or_default())
        .into_iter()
        .map(|c| Column {
            relation: String::from(alias),
            read: qualified(alias, &c.name),
            out: c.name.clone(),
            name: c.name,
            visible: true,
        })
        .collect()
}

fn qualified(relation: &str, name: &str) -> ColumnName {
    ColumnName {
        qualifier: Some(String::from(relation)),
        ..ColumnName::bare(name)
    }
}

/// The columns of `from` in the order `*` lists them: a join USING or
/// NATURAL puts the columns it merged first, once, and keeps each side's
/// own copy for its qualified name only.
pub(super) fn joined(
    cat: &Catalog,
    from: &FromClause,
    ctes: &[&spg_sql::ast::Cte],
    nested: &BTreeMap<String, Vec<Column>>,
) -> Vec<Column> {
    let mut left = columns_of(cat, &from.primary, ctes, nested);
    for j in &from.joins {
        let right = columns_of(cat, &j.table, ctes, nested);
        let shown = |cols: &[Column]| -> Vec<String> {
            cols.iter()
                .filter(|c| c.visible)
                .map(|c| c.name.clone())
                .collect()
        };
        let merged: Vec<String> = match (&j.using_cols, j.natural) {
            (Some(cols), _) => cols.clone(),
            (None, true) => {
                let r = shown(&right);
                shown(&left).into_iter().filter(|n| r.contains(n)).collect()
            }
            (None, false) => Vec::new(),
        };
        // a merged column is the left side's, the right's under RIGHT JOIN,
        // both sides' under FULL JOIN
        let side = match j.kind {
            spg_sql::ast::JoinKind::Right => &right,
            _ => &left,
        };
        let read = |n: &String| match j.kind {
            spg_sql::ast::JoinKind::FullOuter => None,
            _ => (side.iter())
                .find(|c| c.visible && c.name == *n)
                .map(|c| c.read.clone()),
        };
        let mut next: Vec<Column> = (merged.iter())
            .map(|n| Column {
                relation: String::new(),
                name: n.clone(),
                read: read(n).unwrap_or_else(|| ColumnName::bare(n.as_str())),
                out: n.clone(),
                visible: true,
            })
            .collect();
        for mut c in left.into_iter().chain(right) {
            c.visible &= !merged.contains(&c.name);
            next.push(c);
        }
        left = next;
    }
    left
}

/// The columns of the nested join `t` as a view stores its `*`: each with
/// its relation, none for a merged one, and whether `*` shows it (a
/// relation's own `a.*` shows all of its own).
pub(crate) fn columns_for_star(
    cat: &Catalog,
    t: &TableRef,
    with: &[&spg_sql::ast::Cte],
) -> Vec<(Option<String>, String, bool)> {
    let Some(from) = t.lateral_subquery.as_deref().and_then(|q| q.from.as_ref()) else {
        return Vec::new();
    };
    let mut nested = BTreeMap::new();
    for inner in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        if inner.nested_join {
            let cols = columns_for_star(cat, inner, with)
                .into_iter()
                .map(|(relation, name, visible)| Column {
                    relation: relation.unwrap_or_default(),
                    read: ColumnName::bare(name.as_str()),
                    out: name.clone(),
                    name,
                    visible,
                })
                .collect();
            nested.insert(String::from(alias_of(inner)), cols);
        }
    }
    // a merged column under the relation it is read from
    (joined(cat, from, with, &nested).into_iter())
        .filter(|c| !crate::select::is_synthetic_group_col(&c.name))
        .map(|c| {
            let relation = (!c.relation.is_empty()).then_some(c.relation);
            (relation.or(c.read.qualifier), c.name, c.visible)
        })
        .collect()
}

/// A `*` over a nested join that renamed or hid a column: each FROM item's
/// columns, a nested join's those `*` shows, under their own names.
pub(super) fn spell_out_stars(s: &mut SelectStatement, nested: &BTreeMap<String, Vec<Column>>) {
    let duplicated = (nested.values().flatten()).any(|c| !c.visible || c.out != c.name);
    let Some(from) = &s.from else {
        return;
    };
    let named = |alias: &str, c: &Column| SelectItem::Expr {
        expr: Expr::Column(ColumnName {
            qualifier: Some(String::from(alias)),
            name: c.out.clone(),
            ..ColumnName::bare("")
        }),
        alias: Some(c.name.clone()),
    };
    let mut items = Vec::with_capacity(s.items.len());
    for it in s.items.drain(..) {
        match it {
            SelectItem::Wildcard if duplicated => {
                for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table))
                {
                    match nested.get(alias_of(t)) {
                        Some(cols) => items.extend(
                            cols.iter()
                                .filter(|c| c.visible)
                                .map(|c| named(alias_of(t), c)),
                        ),
                        None => {
                            items.push(SelectItem::QualifiedWildcard(String::from(alias_of(t))))
                        }
                    }
                }
            }
            // `a.*` of a relation inside a nested join
            SelectItem::QualifiedWildcard(q)
                if nested.values().flatten().any(|c| c.relation == q) =>
            {
                for (alias, cols) in nested {
                    items.extend(
                        cols.iter()
                            .filter(|c| c.relation == q)
                            .map(|c| named(alias, c)),
                    );
                }
            }
            other => items.push(other),
        }
    }
    s.items = items;
}
