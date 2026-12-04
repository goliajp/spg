//! The WITH queries of a SELECT that nothing reads, which PostgreSQL 18.6
//! never runs, dropped once nothing in them could fail its analysis.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, SelectItem, SelectStatement, Statement};
use spg_storage::Catalog;

use super::safe;

/// Drop each WITH query of `s` that nothing reads: PostgreSQL never runs
/// one, so `WITH c AS (SELECT 1/0) SELECT 1` is 1. One that writes
/// (INSERT, UPDATE, DELETE, MERGE) runs regardless; any name its text
/// carries is taken as read.
pub(super) fn drop_unread_ctes(cat: &Catalog, s: &mut SelectStatement) {
    let mut writers: Vec<String> = Vec::new();
    for c in &s.ctes {
        let body = match &c.body {
            CteBody::Select(_) => continue,
            CteBody::Insert(i) => alloc::format!("{}", Statement::Insert((**i).clone())),
            CteBody::Update(u) => alloc::format!("{}", Statement::Update((**u).clone())),
            CteBody::Delete(d) => alloc::format!("{}", Statement::Delete((**d).clone())),
            CteBody::Merge(m) => alloc::format!("{}", Statement::Merge((**m).clone())),
        };
        writers.extend(
            body.split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .map(String::from),
        );
        writers.push(c.name.clone());
    }
    let siblings = crate::row_stars::ctes_of(s);
    loop {
        let mut read = writers.clone();
        names_read(s, &mut read);
        let before = s.ctes.len();
        s.ctes.retain(|c| {
            read.contains(&c.name)
                || !matches!(&c.body, CteBody::Select(q) if analysable(cat, q, &siblings))
        });
        if s.ctes.len() == before {
            break;
        }
    }
}

/// The relation names `s` reads, in its FROM, its subqueries, its set
/// operations and its WITH queries' bodies (a recursive one's reference
/// to itself reads nothing).
fn names_read(s: &mut SelectStatement, out: &mut Vec<String>) {
    for c in &mut s.ctes {
        if let CteBody::Select(body) = &mut c.body {
            let mut inner = Vec::new();
            names_read(body, &mut inner);
            out.extend(inner.into_iter().filter(|n| *n != c.name));
        }
    }
    if let Some(from) = &mut s.from {
        let joined = from.joins.iter_mut().map(|j| &mut j.table);
        for t in core::iter::once(&mut from.primary).chain(joined) {
            match t.lateral_subquery.as_deref_mut() {
                Some(q) => names_read(q, out),
                None => out.push(t.name.clone()),
            }
        }
    }
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        let Ok(()) =
            e.for_each_node_mut::<core::convert::Infallible>(&mut |_| Ok(()), &mut |sub| {
                names_read(sub, out);
                Ok(())
            });
        Ok(())
    });
    for (_, peer) in &mut s.unions {
        names_read(peer, out);
    }
}

/// Whether nothing in `q` can raise an error PostgreSQL's analysis would,
/// so dropping it unrun loses none: it reads only tables that are there and
/// the read-only `siblings`, through expressions [`safe`] passes.
fn analysable(cat: &Catalog, q: &SelectStatement, siblings: &crate::row_stars::Scope) -> bool {
    let branches = core::iter::once(q).chain(q.unions.iter().map(|(_, b)| b));
    branches.into_iter().all(|b| {
        let Some(scope) = crate::row_stars::from_scope(cat, b, siblings) else {
            return false;
        };
        let cols = crate::describe::columns::named(cat, b);
        // `*` reads what the FROM lists; `t.*` needs `t` in it
        let listed = b.items.iter().all(|i| match i {
            SelectItem::Expr { expr, .. } => safe(cat, expr, &[&scope], &cols),
            SelectItem::Wildcard => true,
            SelectItem::QualifiedWildcard(t) => {
                scope.iter().any(|(n, _)| n.eq_ignore_ascii_case(t))
            }
        });
        let clauses = (b.where_.iter().chain(&b.having))
            .chain(b.group_by.iter().flatten())
            .chain(b.order_by.iter().map(|o| &o.expr))
            .chain(&b.distinct_on);
        b.ctes.is_empty() && listed && clauses.into_iter().all(|e| safe(cat, e, &[&scope], &cols))
    })
}
