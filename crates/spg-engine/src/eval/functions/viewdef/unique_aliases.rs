//! A relation or function a subquery reads under a name an enclosing query
//! already uses is written under a name of its own, as PostgreSQL 18.6's
//! deparse writes it (`FROM a1 a1_1` in a subquery of a query over `a1`,
//! `jsonb_each(…) e_1` under `LATERAL (…) e`), its columns qualified with
//! that name.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

/// Give each such relation of `s`'s subqueries its own name.
pub(super) fn unique_aliases(s: &mut SelectStatement) {
    let mut used = Vec::new();
    level(s, &[], &[], &mut used);
}

/// The name a FROM item answers to.
fn item_name(t: &spg_sql::ast::TableRef) -> String {
    t.alias
        .clone()
        .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)))
}

fn level(
    s: &mut SelectStatement,
    enclosing: &[String],
    inherited: &[(String, String)],
    used: &mut Vec<String>,
) {
    let mut renames: Vec<(String, String)> = Vec::new();
    let mut own: Vec<String> = Vec::new();
    if let Some(from) = &mut s.from {
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            let name = item_name(t);
            // an item written with an alias an enclosing query uses is renamed too
            let derived = t.lateral_subquery.is_some() && !t.srf_wrapper;
            if !derived && enclosing.contains(&name) {
                let fresh = (1..=used.len() + 1)
                    .map(|k| format!("{name}_{k}"))
                    .find(|n| !used.contains(n))
                    .unwrap_or_default();
                t.alias = Some(fresh.clone());
                t.alias_is_written_name = false;
                renames.push((name.clone(), fresh.clone()));
                own.push(fresh.clone());
                used.push(fresh);
            } else {
                own.push(name.clone());
                used.push(name);
            }
        }
    }
    // a name this level redefines no longer means the enclosing one's
    let mut applied: Vec<(String, String)> = (inherited.iter())
        .filter(|(from, _)| !own.contains(from))
        .cloned()
        .collect();
    applied.extend(renames);
    let mut inner_enclosing: Vec<String> = enclosing.to_vec();
    inner_enclosing.extend(own);
    // a FROM subquery is a level of its own under this one's names
    if let Some(from) = &mut s.from {
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            if let Some(q) = t.lateral_subquery.as_deref_mut().filter(|_| !t.srf_wrapper) {
                level(q, &inner_enclosing, &applied, used);
            }
        }
    }
    let mut exprs: Vec<&mut Expr> = (s.items.iter_mut())
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    exprs.extend(s.where_.iter_mut().chain(s.having.iter_mut()));
    exprs.extend(s.group_by.iter_mut().flatten());
    exprs.extend(s.order_by.iter_mut().map(|o| &mut o.expr));
    if let Some(from) = &mut s.from {
        exprs.extend(from.joins.iter_mut().filter_map(|j| j.on.as_mut()));
    }
    for e in exprs {
        let _: Result<(), ()> = e.for_each_node_mut(
            &mut |n| {
                if let Expr::Column(c) = n
                    && let Some(q) = &c.qualifier
                    && let Some((_, to)) = applied.iter().find(|(from, _)| from == q)
                {
                    c.qualifier = Some(to.clone());
                }
                Ok(())
            },
            &mut |sub| {
                level(sub, &inner_enclosing, &applied, used);
                Ok(())
            },
        );
    }
}
