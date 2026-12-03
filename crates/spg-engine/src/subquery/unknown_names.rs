//! A bare column name in a subquery that no scope from the subquery out
//! to the statement holding it supplies. PostgreSQL 18.6 refuses it while
//! analysing (`select k, (select nosuch from t) from t` is 42703 over an
//! empty `t` too); SPG read such a subquery as correlated and evaluated it
//! per row, so no row meant no error.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement, TableRef};
use spg_storage::Catalog;

use super::scope_names::Scope;
use crate::expr_analysis::visit_expr_columns_and_subqueries;

impl crate::Engine {
    /// The 42703 for the first such name in a subquery of `stmt`'s own
    /// clauses, judged only where every scope on the way has a column list
    /// this can read. Run as a subquery of another statement, the error is
    /// the correlation its caller reads as before.
    pub(crate) fn refuse_unknown_subquery_names(
        &self,
        stmt: &SelectStatement,
    ) -> Result<(), crate::EngineError> {
        if self.sess().speaks_mysql {
            return Ok(());
        }
        match first_unknown(stmt, self.active_catalog()) {
            Some(c) => Err(crate::EngineError::Eval(
                crate::eval::EvalError::ColumnNotFound {
                    name: c.name.clone(),
                    token: c.token,
                },
            )),
            None => Ok(()),
        }
    }
}

fn first_unknown<'a>(stmt: &'a SelectStatement, cat: &Catalog) -> Option<&'a ColumnName> {
    let outer = Scope::of(stmt, cat);
    let outer_names = outer.names.as_ref()?;
    let (_, subs) = split(stmt);
    subs.into_iter()
        .filter_map(|sub| free_names(sub, cat, &with_names(stmt, &[])))
        .flatten()
        .find(|c| !known(c, outer_names, &outer))
}

/// The bare names `s` and the subqueries inside it read that `s`'s own
/// scope does not supply, or `None` when some scope cannot be read.
fn free_names<'a>(
    s: &'a SelectStatement,
    cat: &Catalog,
    with: &[&str],
) -> Option<Vec<&'a ColumnName>> {
    // a WITH query of a statement around `s` is no table of the same name
    let named = |t: &TableRef| !t.qualified && with.contains(&t.name.as_str());
    if crate::from_names::tables(s).any(|t| t.names_a_relation() && named(t)) {
        return None;
    }
    let with = &with_names(s, with);
    let scope = Scope::of(s, cat);
    let names = scope.names.as_ref()?;
    let (cols, subs) = split(s);
    let mut out = Vec::new();
    for c in cols {
        // a nameless one marks a node the walk cannot read
        if c.name.is_empty() {
            return None;
        }
        if c.qualifier.is_none() && !known(c, names, &scope) {
            out.push(c);
        }
    }
    for sub in subs {
        out.extend(
            free_names(sub, cat, with)?
                .into_iter()
                .filter(|c| !known(c, names, &scope)),
        );
    }
    // a derived table reads outward past this scope, a LATERAL one through it
    let from_items = s
        .from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
    for t in from_items {
        if let Some(body) = &t.lateral_subquery {
            let free = free_names(body, cat, with)?.into_iter();
            out.extend(free.filter(|c| !t.lateral || !known(c, names, &scope)));
        }
    }
    for (_, peer) in &s.unions {
        out.extend(free_names(peer, cat, with)?);
    }
    Some(out)
}

fn with_names<'a>(s: &'a SelectStatement, outer: &[&'a str]) -> Vec<&'a str> {
    let own = s.ctes.iter().map(|c| c.name.as_str());
    own.chain(outer.iter().copied()).collect()
}

/// A name a scope supplies: one of its columns (a table's system columns
/// among them), or one of its FROM items read as a whole row.
fn known(c: &ColumnName, names: &BTreeSet<String>, scope: &Scope) -> bool {
    names.contains(&c.name) || scope.hides(&c.name)
}

/// The column references and subqueries of the clauses that read `s`'s
/// own scope: its select list, WHERE, JOIN conditions and HAVING. ORDER BY
/// and GROUP BY may name output columns, so they are left out.
fn split(s: &SelectStatement) -> (Vec<&ColumnName>, Vec<&SelectStatement>) {
    let mut exprs: Vec<&Expr> = (s.items.iter())
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    exprs.extend(s.where_.as_ref());
    exprs.extend(
        s.from
            .iter()
            .flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref())),
    );
    exprs.extend(s.having.as_ref());
    let (mut cols, mut subs) = (Vec::new(), Vec::new());
    for e in exprs {
        let mut found = Vec::new();
        visit_expr_columns_and_subqueries(e, &mut |c| cols.push(c), &mut |sub| found.push(sub));
        subs.extend(found);
    }
    (cols, subs)
}
