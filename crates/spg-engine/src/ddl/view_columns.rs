//! The columns a relation in a view's FROM gives its `*`.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Engine;

impl Engine {
    /// The column names `name` has as written in a FROM: a table's own, or
    /// a view's output columns, which PostgreSQL 18.6 fixes into a view
    /// over it (`CREATE VIEW vv AS SELECT * FROM v` reads back
    /// `SELECT id, x FROM v`, and keeps two columns when `v` gains a third).
    /// `None` when it names neither.
    pub(super) fn relation_column_names(&self, name: &str, qualified: bool) -> Option<Vec<String>> {
        let mysql = self.sess().speaks_mysql;
        let cat = self.active_catalog();
        if let Some(table) = cat.get_written(name, qualified) {
            return Some(
                table
                    .schema()
                    .columns
                    .iter()
                    .filter(|c| !mysql || crate::mysql_invisible::visible(c))
                    .map(|c| c.name.clone())
                    .collect(),
            );
        }
        let view = cat.view_written(name, qualified)?;
        let spg_sql::ast::Statement::Select(body) =
            spg_sql::parser::parse_stored_statement(&view.body).ok()?
        else {
            return None;
        };
        let columns = self.view_output_columns(&body, &view.columns).ok()?;
        Some(columns.into_iter().map(|(n, _)| n).collect())
    }
}

impl Engine {
    /// The columns of a relation written with a column list, `t AS x(a,
    /// b)`: its own, the leading ones renamed.
    pub(super) fn renamed_relation_columns(
        &self,
        r: &spg_sql::ast::TableRef,
    ) -> Option<Vec<String>> {
        let inner = r
            .lateral_subquery
            .as_deref()
            .filter(|_| r.renamed_relation)?;
        let t = &inner.from.as_ref()?.primary;
        let mut cols = self.relation_column_names(&t.name, t.qualified)?;
        for (c, a) in cols.iter_mut().zip(&r.unnest_column_aliases) {
            c.clone_from(a);
        }
        Some(cols)
    }
}

/// The columns of a JSON_TABLE item, its alias list renaming the first.
pub(super) fn json_table_columns(r: &spg_sql::ast::TableRef) -> Option<Vec<String>> {
    let inner = r.lateral_subquery.as_deref()?.from.as_ref()?;
    let jt = inner
        .primary
        .json_table
        .as_deref()
        .filter(|_| r.srf_wrapper)?;
    let mut cols: Vec<String> = (crate::select::json_table_schema_pub(&jt.columns).into_iter())
        .map(|c| c.name)
        .collect();
    for (c, a) in cols.iter_mut().zip(&r.unnest_column_aliases) {
        c.clone_from(a);
    }
    Some(cols)
}

/// The columns an unqualified `*` lists over `rels` (label, columns)
/// joined by `joins`, as PostgreSQL 18.6 lists them: a USING or NATURAL
/// join's shared columns once and first, then the rest of the left side,
/// then the rest of the right. Each carries the relation it is read from;
/// a FULL join's shared column carries none.
pub(super) fn star_columns(
    rels: &[(String, Vec<String>)],
    joins: &[spg_sql::ast::FromJoin],
) -> Vec<(Option<String>, String)> {
    use spg_sql::ast::JoinKind;
    let Some(((first, cols), rest)) = rels.split_first() else {
        return Vec::new();
    };
    let mut out: Vec<(Option<String>, String)> = cols
        .iter()
        .map(|c| (Some(first.clone()), c.clone()))
        .collect();
    for ((label, cols), j) in rest.iter().zip(joins) {
        let shared: Vec<String> = if j.natural {
            let mut common: Vec<String> = Vec::new();
            for (_, n) in &out {
                if cols.contains(n) && !common.contains(n) {
                    common.push(n.clone());
                }
            }
            common
        } else {
            j.using_cols.clone().unwrap_or_default()
        };
        let right = cols
            .iter()
            .filter(|c| !shared.contains(c))
            .map(|c| (Some(label.clone()), c.clone()));
        if shared.is_empty() {
            out.extend(right);
            continue;
        }
        let merged: Vec<(Option<String>, String)> = shared
            .iter()
            .map(|c| match j.kind {
                JoinKind::FullOuter => (None, c.clone()),
                JoinKind::Right => (Some(label.clone()), c.clone()),
                _ => (
                    out.iter()
                        .find(|(_, n)| n == c)
                        .and_then(|(q, _)| q.clone()),
                    c.clone(),
                ),
            })
            .collect();
        let left = out.into_iter().filter(|(_, n)| !shared.contains(n));
        out = merged.into_iter().chain(left).chain(right).collect();
    }
    out
}

/// A view over a parenthesised join on the right of an outer join: its `*`
/// and the `a.*` of a relation inside the join, each column qualified and
/// a merged one bare, as PostgreSQL stores them. Whether the FROM has one
/// (with a join USING or NATURAL beside it, its `*` is left as written).
pub(super) fn nested_join_stars(
    cat: &spg_storage::Catalog,
    body: &mut spg_sql::ast::SelectStatement,
    with: &[&spg_sql::ast::Cte],
) -> bool {
    use spg_sql::ast::{ColumnName, Expr, SelectItem, SrcToken};
    let Some(from) = &body.from else {
        return false;
    };
    let tables: Vec<&spg_sql::ast::TableRef> = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .collect();
    if !tables.iter().any(|t| t.nested_join) {
        return false;
    }
    if from
        .joins
        .iter()
        .any(|j| j.natural || j.using_cols.is_some())
    {
        return true;
    }
    let label = |t: &spg_sql::ast::TableRef| t.alias.clone().unwrap_or_else(|| t.name.clone());
    // each FROM item's columns: (qualifier, name, shown by `*`)
    let per_item: Vec<(String, Vec<(Option<String>, String, bool)>)> = (tables.iter())
        .map(|t| {
            let cols = if t.nested_join {
                crate::nested_joins::columns_for_star(cat, t, with)
            } else {
                let typing = crate::describe::Typing::Static;
                (crate::describe::relation_columns(t, cat, typing, with, 0).unwrap_or_default())
                    .into_iter()
                    .filter(|c| !crate::select::is_synthetic_group_col(&c.name))
                    .map(|c| (Some(label(t)), c.name, true))
                    .collect()
            };
            (label(t), cols)
        })
        .collect();
    let column = |qualifier: Option<String>, name: String| SelectItem::Expr {
        expr: Expr::Column(ColumnName {
            qualifier,
            name,
            token: SrcToken::default(),
        }),
        alias: None,
    };
    let mut out = Vec::with_capacity(body.items.len());
    for item in core::mem::take(&mut body.items) {
        match item {
            SelectItem::Wildcard => {
                for (_, cols) in &per_item {
                    out.extend(
                        (cols.iter().filter(|c| c.2)).map(|(q, n, _)| column(q.clone(), n.clone())),
                    );
                }
            }
            SelectItem::QualifiedWildcard(q) => {
                // a merged column read from `q` is `q`'s own once
                let mut seen: Vec<&String> = Vec::new();
                let own: Vec<SelectItem> = (per_item.iter().flat_map(|(_, cols)| cols))
                    .filter(|(r, _, _)| r.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&q)))
                    .filter(|(_, n, _)| {
                        !seen.contains(&n) && {
                            seen.push(n);
                            true
                        }
                    })
                    .map(|(r, n, _)| column(r.clone(), n.clone()))
                    .collect();
                if own.is_empty() {
                    out.push(SelectItem::QualifiedWildcard(q));
                } else {
                    out.extend(own);
                }
            }
            other => out.push(other),
        }
    }
    body.items = out;
    true
}

/// 9.0.0 (D9) — one expanded wildcard column, as PostgreSQL writes it:
/// qualified only where more than one relation is in scope.
pub(super) fn wildcard_column_item(
    qualifier: Option<String>,
    name: String,
) -> spg_sql::ast::SelectItem {
    spg_sql::ast::SelectItem::Expr {
        expr: spg_sql::ast::Expr::Column(spg_sql::ast::ColumnName {
            qualifier,
            name,
            token: spg_sql::ast::SrcToken::default(),
        }),
        alias: None,
    }
}

/// The columns a derived table `(SELECT …) d` gives its `*`; `None` when `r`
/// is not one, or its columns cannot be named apart (two of one name, or
/// none described).
pub(super) fn derived_table_columns(
    cat: &spg_storage::Catalog,
    r: &spg_sql::ast::TableRef,
    with: &[&spg_sql::ast::Cte],
) -> Option<Vec<String>> {
    if r.lateral_subquery.is_none() || r.srf_wrapper || r.nested_join || r.renamed_relation {
        return None;
    }
    let typing = crate::describe::Typing::Static;
    let cols = crate::describe::relation_columns(r, cat, typing, with, 0)?;
    let names: Vec<String> = (cols.into_iter().map(|c| c.name))
        .filter(|n| !crate::select::is_synthetic_group_col(n))
        .collect();
    let twice = (names.iter().enumerate())
        .any(|(i, n)| names[..i].iter().any(|p| p.eq_ignore_ascii_case(n)));
    (!twice).then_some(names)
}
