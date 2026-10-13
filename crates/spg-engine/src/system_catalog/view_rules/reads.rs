//! What a view's query reads, as PostgreSQL records it against the view's
//! rule: each column of a relation a reference reaches, scoped as the
//! query resolves it, or the relation alone when none of its columns is.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement, TableRef};
use spg_storage::Catalog;

use crate::system_catalog::relation_oid;

/// A relation one level of the query reads, under the name it is read by.
struct Read {
    oid: i64,
    name: String,
    columns: Vec<(String, i32)>,
}

/// Every relation the query reads, and the `(relation, attnum)` pairs its
/// references reach.
pub(super) struct Reads {
    pub(super) relations: BTreeSet<i64>,
    pub(super) columns: BTreeSet<(i64, i32)>,
}

pub(super) fn reads(cat: &Catalog, sel: &SelectStatement) -> Reads {
    let mut out = Reads {
        relations: BTreeSet::new(),
        columns: BTreeSet::new(),
    };
    level(cat, sel, &[], &mut out);
    out
}

fn from_items(sel: &SelectStatement) -> impl Iterator<Item = &TableRef> {
    sel.from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
}

/// One SELECT: its own FROM items, then its references, innermost scope
/// first; subqueries and union branches are levels of their own.
fn level(cat: &Catalog, sel: &SelectStatement, outer: &[&[Read]], out: &mut Reads) {
    for cte in &sel.ctes {
        if let spg_sql::ast::CteBody::Select(body) = &cte.body {
            level(cat, body, outer, out);
        }
    }
    let mut here = Vec::new();
    for t in from_items(sel) {
        if let Some(sub) = &t.lateral_subquery {
            level(cat, sub, outer, out);
            continue;
        }
        if !t.names_a_relation() || sel.ctes.iter().any(|c| c.name == t.name) {
            continue;
        }
        let Some(oid) = relation_oid(cat, &t.name) else {
            continue;
        };
        out.relations.insert(oid);
        let key = super::super::relation_oids::relation_key_for_oid(cat, oid).unwrap_or_default();
        here.push(Read {
            oid,
            name: t
                .alias
                .clone()
                .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name))),
            columns: super::relation_attnums(cat, &key),
        });
    }
    let mut scopes: Vec<&[Read]> = alloc::vec![&here];
    scopes.extend_from_slice(outer);
    for item in &sel.items {
        match item {
            SelectItem::Wildcard => {
                for r in &here {
                    out.columns
                        .extend(r.columns.iter().map(|(_, n)| (r.oid, *n)));
                }
            }
            SelectItem::QualifiedWildcard(q) => {
                for r in here.iter().filter(|r| r.name.eq_ignore_ascii_case(q)) {
                    out.columns
                        .extend(r.columns.iter().map(|(_, n)| (r.oid, *n)));
                }
            }
            SelectItem::Expr { .. } => {}
        }
    }
    let exprs = sel
        .items
        .iter()
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .chain(sel.where_.iter())
        .chain(sel.having.iter())
        .chain(sel.group_by.iter().flatten())
        .chain(sel.order_by.iter().map(|o| &o.expr))
        .chain(sel.distinct_on.iter())
        .chain(
            sel.from
                .iter()
                .flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref())),
        );
    let mut subs: Vec<SelectStatement> = Vec::new();
    for e in exprs {
        let mut e = e.clone();
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                if let Expr::Column(c) = n {
                    bind(&scopes, c.qualifier.as_deref(), &c.name, &mut out.columns);
                }
                Ok(())
            },
            &mut |s| {
                subs.push(s.clone());
                Ok(())
            },
        );
    }
    for s in &subs {
        level(cat, s, &scopes, out);
    }
    for (_, branch) in &sel.unions {
        level(cat, branch, outer, out);
    }
}

/// The column a reference reaches: in the innermost scope that has it.
fn bind(scopes: &[&[Read]], q: Option<&str>, name: &str, out: &mut BTreeSet<(i64, i32)>) {
    for scope in scopes {
        let hits: Vec<(i64, i32)> = scope
            .iter()
            .filter(|r| q.is_none_or(|q| r.name.eq_ignore_ascii_case(q)))
            .filter_map(|r| {
                r.columns
                    .iter()
                    .find(|(c, _)| c.eq_ignore_ascii_case(name))
                    .map(|(_, n)| (r.oid, *n))
            })
            .collect();
        if !hits.is_empty() {
            out.extend(hits);
            return;
        }
    }
}
