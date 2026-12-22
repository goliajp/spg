//! The check that every column a statement reads exists, before any row
//! is read. A subquery is checked too, against its own sources and then
//! those of the statements around it, as a correlated name resolves.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use crate::derived_qualifiers::Source;
use crate::eval::EvalError;
use crate::from_names::{Names, Place};
use crate::{Engine, EngineError};

mod lateral_refs;
pub(crate) mod scoped;
pub(crate) use lateral_refs::reads_item_beside;
use scoped::Sources;

pub(crate) fn refuse_unbound_projection_columns(stmt: &SelectStatement) -> Result<(), EngineError> {
    let mut columns = Vec::new();
    for item in &stmt.items {
        if let SelectItem::Expr { expr, .. } = item {
            crate::select::collect_plain_column_refs(expr, &mut columns);
        }
    }
    let Some(column) = columns.into_iter().next() else {
        return Ok(());
    };
    Err(EngineError::Eval(match column.qualifier {
        Some(qualifier) => EvalError::UnknownQualifier {
            qualifier,
            column: column.name,
            token: column.token,
        },
        None => EvalError::ColumnNotFound {
            name: column.name,
            token: column.token,
        },
    }))
}

impl Engine {
    /// v7.40.11 — the same check against a NAMED catalog.
    ///
    /// The read path reaches a system view by materialising it into a
    /// catalog and re-entering itself, so by the time this check runs
    /// there the view is an ordinary table and its columns are known.
    /// Describe never re-enters, so it ran the check against a catalog
    /// where `pg_class` does not exist, took the "not a table I know"
    /// exit, and answered `nosuchcol|text` — a column it invented, with
    /// a type. Handing Describe the same catalog execution uses is what
    /// makes the two answer alike.
    pub(crate) fn validate_clause_columns_in(
        &self,
        stmt: &SelectStatement,
        cat: &spg_storage::Catalog,
    ) -> Result<(), EngineError> {
        if crate::replay_mode::older_release() {
            return self.columns_as_older_release(stmt, cat);
        }
        let names = Names {
            catalog: cat,
            mysql: self.sess().speaks_mysql,
        };
        lateral_refs::refuse_unmarked(stmt, names, Place::default())?;
        self.columns_in_scope(stmt, cat, &[])
    }

    /// The check a release before 9.2.0 made: the names the clauses write
    /// outside a subquery, where every FROM item is a table.
    fn columns_as_older_release(
        &self,
        stmt: &SelectStatement,
        cat: &spg_storage::Catalog,
    ) -> Result<(), EngineError> {
        let Some(from) = &stmt.from else {
            return Ok(());
        };
        if !stmt.ctes.is_empty() || crate::from_names::tables(stmt).any(|t| !t.names_a_relation()) {
            return Ok(());
        }
        let Sources::Known(sources) = self.clause_sources(from, cat)? else {
            return Ok(());
        };
        for (c, ctx) in &clause_references(stmt, from) {
            if !crate::select::is_system_column(&c.name) {
                self.check_clause_reference(from, &stmt.items, &sources, &[], c, ctx)?;
            }
        }
        Ok(())
    }

    /// The check for one statement, `outer` holding the sources of the
    /// statements it is a subquery of, innermost first: a name none of
    /// its own sources has may be a correlated reference to one of them.
    fn columns_in_scope<'c>(
        &self,
        stmt: &SelectStatement,
        cat: &'c spg_storage::Catalog,
        outer: &[(String, Source<'c>)],
    ) -> Result<(), EngineError> {
        // a refused qualifier is refused before any row is read
        if let Some(c) = crate::implicit_alias::first_refused(stmt) {
            return Err(crate::implicit_alias::refusal(c, self.sess().speaks_mysql));
        }
        if !self.sess().speaks_mysql {
            crate::window::reject_window_in_row_clauses(stmt)?;
            crate::aggregate::outer_aggregates::refuse_misplaced(stmt, Names::postgres(cat))?;
        }
        crate::ambiguity::refuse_ambiguous_output_name(stmt, self.sess().speaks_mysql)?;
        let Some(from) = &stmt.from else {
            return Ok(());
        };
        if !stmt.ctes.is_empty() {
            return Ok(());
        }
        let sources = match self.clause_sources(from, cat)? {
            Sources::Known(sources) => sources,
            Sources::Unknown => return Ok(()),
            Sources::Derived => return crate::derived_qualifiers::check(stmt, outer),
        };
        for (c, ctx) in &clause_references(stmt, from) {
            self.check_clause_reference(from, &stmt.items, &sources, outer, c, ctx)?;
        }
        // each subquery sees this statement's sources, then the outer ones
        let items = stmt.items.iter().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let on = from.joins.iter().filter_map(|j| j.on.as_ref());
        let mut subs: Vec<&SelectStatement> = Vec::new();
        for e in items
            .chain(&stmt.where_)
            .chain(stmt.group_by.iter().flatten())
            .chain(&stmt.having)
            .chain(stmt.order_by.iter().map(|o| &o.expr))
            .chain(on)
        {
            crate::expr_analysis::visit_expr_columns_and_subqueries(e, &mut |_| {}, &mut |q| {
                subs.push(q);
            });
        }
        if subs.is_empty() {
            return Ok(());
        }
        let mut scope = sources;
        scope.extend_from_slice(outer);
        for sub in subs {
            self.columns_in_scope(sub, cat, &scope)?;
        }
        Ok(())
    }
}

/// The columns the clauses of `stmt` name outside a subquery, each with the
/// clause it is in.
///
/// v7.39.2 — the CLAUSE travels with the reference, because MySQL
/// names it: `Unknown column 'x' in 'where clause'`, `'order
/// clause'`, `'group statement'`, `'having clause'`. Measured on
/// 9.7.2, and a driver's error handling reads the sentence as well
/// as the number. PostgreSQL says only `column "x" does not
/// exist`, with no clause, so its wording is unchanged.
///
/// This walk is the only place the clause is still known: by the
/// time a row-time resolver meets the name, the expression has
/// been detached from the statement that held it.
fn clause_references(
    stmt: &SelectStatement,
    from: &spg_sql::ast::FromClause,
) -> Vec<(spg_sql::ast::ColumnName, &'static str)> {
    let mut refs: Vec<(spg_sql::ast::ColumnName, &'static str)> = Vec::new();
    let mut push = |e: &Expr, ctx: &'static str, out: &mut Vec<_>| {
        let mut here: Vec<spg_sql::ast::ColumnName> = Vec::new();
        crate::select::collect_plain_column_refs(e, &mut here);
        out.extend(here.into_iter().map(|c| (c, ctx)));
    };
    // v7.40.11 — and the select list, which MySQL 9.7.2 calls the
    // `field list`. It was the one clause left out, so `SELECT
    // nosuchcol FROM t` reached Describe unexamined and was answered
    // with an invented column and a type. The read path already
    // refuses it at row time with this same `ColumnNotFound`; naming
    // it here is what lets Describe say so too.
    for item in &stmt.items {
        if let SelectItem::Expr { expr, .. } = item {
            push(expr, "field list", &mut refs);
        }
    }
    if let Some(w) = &stmt.where_ {
        push(w, "where clause", &mut refs);
    }
    if let Some(g) = &stmt.group_by {
        for e in g {
            push(e, "group statement", &mut refs);
        }
    }
    if let Some(h) = &stmt.having {
        push(h, "having clause", &mut refs);
    }
    for o in &stmt.order_by {
        push(&o.expr, "order clause", &mut refs);
    }
    // v7.39.2 — and the join predicates, which MySQL calls the `on
    // clause`. Measured on 9.7.2: `Unknown column 'j1.nosuch' in 'on
    // clause'`, qualifier and all.
    for j in &from.joins {
        if let Some(on) = &j.on {
            push(on, "on clause", &mut refs);
        }
    }
    refs
}
