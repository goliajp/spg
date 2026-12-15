//! What a column name of a SELECT reads through derived tables, WITH queries
//! and views.

use alloc::boxed::Box;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement, Statement, TableRef};

use crate::mysql_origins::{Ctx, DEPTH, from_items, shown};

/// The expression `c` reads, with the SELECT that computes it, when a
/// derived table or a view among the FROM items of `s` computes it, through
/// any that only pass a column on.
pub(crate) fn computed(
    c: &ColumnName,
    s: &SelectStatement,
    cx: &Ctx<'_>,
    depth: usize,
) -> Option<(Expr, SelectStatement)> {
    if depth > DEPTH {
        return None;
    }
    let items = from_items(s);
    let candidates = items
        .iter()
        .filter(|t| (c.qualifier.as_deref()).is_none_or(|q| shown(t).eq_ignore_ascii_case(q)));
    // the first FROM item with a column of the name is the one read
    for t in candidates {
        if let Read::Present(found) = held(c, t, cx, depth) {
            return *found;
        }
    }
    None
}

/// Whether a derived table or a view has a column of a name, and if so the
/// expression that computes it, when one does.
enum Read {
    Absent,
    Present(Box<Option<(Expr, SelectStatement)>>),
}

/// What `t` reads of column `c`, as [`computed`] answers it.
fn held(c: &ColumnName, t: &TableRef, cx: &Ctx<'_>, depth: usize) -> Read {
    let body = match &t.lateral_subquery {
        Some(sub) => (**sub).clone(),
        None => match cte_body(t, cx).or_else(|| view_body(&t.name, cx)) {
            Some(body) => body,
            None => return Read::Absent,
        },
    };
    let found = body.items.iter().find_map(|item| match item {
        SelectItem::Expr { expr, alias } => {
            let name = alias.as_deref().or(match expr {
                Expr::Column(col) => Some(col.name.as_str()),
                _ => None,
            });
            name.is_some_and(|n| n.eq_ignore_ascii_case(&c.name))
                .then_some(expr)
        }
        _ => None,
    });
    Read::Present(Box::new(match found {
        Some(Expr::Column(inner)) => computed(inner, &body, cx, depth + 1),
        Some(e) => Some((e.clone(), body.clone())),
        // a `*` passes the columns of its FROM items on
        None if (body.items.iter()).any(|i| !matches!(i, SelectItem::Expr { .. })) => {
            let mut bare = c.clone();
            bare.qualifier = None;
            computed(&bare, &body, cx, depth + 1)
        }
        None => return Read::Absent,
    }))
}

/// The body of the WITH query `t` names, its items named as the query names
/// its columns.
pub(crate) fn cte_body(t: &TableRef, cx: &Ctx<'_>) -> Option<SelectStatement> {
    if t.lateral_subquery.is_some() {
        return None;
    }
    let cte = cx
        .ctes
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(&t.name))?;
    let spg_sql::ast::CteBody::Select(body) = &cte.body else {
        return None;
    };
    let mut body = body.clone();
    for (item, name) in body.items.iter_mut().zip(&cte.column_overrides) {
        if let SelectItem::Expr { alias, .. } = item {
            *alias = Some(name.clone());
        }
    }
    Some(body)
}

/// The body of the view `name`, as a SELECT. The body is stored as written
/// back out, `'\x62'::bytea` for `X'62'`, which only the stored form reads.
fn view_body(name: &str, cx: &Ctx<'_>) -> Option<SelectStatement> {
    let bare = spg_sql::namespace::bare_of(name);
    let view = cx.cat.view(name).or_else(|| cx.cat.view(bare))?;
    match spg_sql::parser::parse_stored_statement(&view.body).ok()? {
        Statement::Select(body) => Some(body),
        _ => None,
    }
}
