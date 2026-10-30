//! `q.*` in a LATERAL subquery for a FROM item to its left.

use alloc::borrow::Cow;
use alloc::string::ToString;
use alloc::vec::Vec;

use spg_sql::ast::{SelectItem, SelectStatement};
use spg_storage::{ColumnSchema, Row};

/// `stmt` with each `q.*` among its items that names a FROM item to its
/// left, not one of its own, as that item's columns read from `row`.
fn splice(stmt: &mut SelectStatement, row: &Row<'static>, outer: &[ColumnSchema]) {
    let own: Vec<&str> = stmt
        .from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .map(|t| {
            t.alias
                .as_deref()
                .unwrap_or_else(|| spg_sql::namespace::bare_of(&t.name))
        })
        .collect();
    let mut items = Vec::new();
    for item in core::mem::take(&mut stmt.items) {
        let SelectItem::QualifiedWildcard(q) = &item else {
            items.push(item);
            continue;
        };
        let prefix = alloc::format!("{q}.");
        let spliced: Option<Vec<_>> = outer
            .iter()
            .zip(&row.values)
            .filter(|(c, _)| !own.contains(&q.as_str()) && c.name.starts_with(&prefix))
            .map(|(c, v)| {
                let expr = super::outer_value_to_expr(v.clone(), Some(c.ty), true)?;
                let alias = Some(c.name[prefix.len()..].to_string());
                Some(SelectItem::Expr { expr, alias })
            })
            .collect();
        match spliced {
            Some(cols) if !cols.is_empty() => items.extend(cols),
            _ => items.push(item),
        }
    }
    stmt.items = items;
}

/// `body` as the probe of its columns' shape reads it: each `q.*` for a
/// FROM item to its left as that item's columns, typed and NULL.
pub(super) fn probe_body<'a>(
    body: &'a SelectStatement,
    primary: (&str, &[ColumnSchema]),
    joined: &[super::JoinedPeer<'_>],
) -> Cow<'a, SelectStatement> {
    if !has_star(body) {
        return Cow::Borrowed(body);
    }
    let left =
        core::iter::once(primary).chain(joined.iter().map(|p| (p.alias.as_str(), &p.cols[..])));
    let outer: Vec<ColumnSchema> = left
        .flat_map(|(alias, cols)| {
            cols.iter().map(move |c| {
                let mut c = c.clone();
                c.name = alloc::format!("{alias}.{}", c.name);
                c
            })
        })
        .collect();
    let nulls = Row::new(alloc::vec![spg_storage::Value::Null; outer.len()]);
    let mut body = body.clone();
    splice_all(&mut body, &nulls, &outer);
    Cow::Owned(body)
}

pub(super) fn splice_all(s: &mut SelectStatement, row: &Row<'static>, outer: &[ColumnSchema]) {
    splice(s, row, outer);
    for c in &mut s.ctes {
        if let spg_sql::ast::CteBody::Select(b) = &mut c.body {
            splice_all(b, row, outer);
        }
    }
    for (_, p) in &mut s.unions {
        splice_all(p, row, outer);
    }
}

fn has_star(s: &SelectStatement) -> bool {
    s.items
        .iter()
        .any(|i| matches!(i, SelectItem::QualifiedWildcard(_)))
        || s.ctes
            .iter()
            .any(|c| matches!(&c.body, spg_sql::ast::CteBody::Select(b) if has_star(b)))
        || s.unions.iter().any(|(_, p)| has_star(p))
}
