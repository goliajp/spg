//! The check that every column a statement reads exists, before any row
//! is read. A subquery is checked too, against its own sources and then
//! those of the statements around it, as a correlated name resolves.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use crate::ambiguity::labels;
use crate::derived_qualifiers::Source;
use crate::eval::EvalError;
use crate::from_names::{Names, Place};
use crate::{Engine, EngineError};

mod lateral_refs;
pub(crate) use lateral_refs::reads_item_beside;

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
        let names = Names {
            catalog: cat,
            mysql: self.sess().speaks_mysql,
        };
        lateral_refs::refuse_unmarked(stmt, names, Place::default())?;
        self.columns_in_scope(stmt, cat, &[])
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
        // v7.39.2 — every source, not just the first. A join is checkable
        // for the same reason one table is: with no CTE and no
        // subquery-shaped source, a bare name has to come from one of
        // them. Refusing the check for joins left `SELECT … FROM a JOIN b
        // … WHERE nosuch = 1` labelled `'field list'` where MySQL 9.7.2
        // says `'where clause'`.
        // v7.40.10 — this closure WAS the complete list, and the only
        // complete one in the engine. It moved to the type so the other
        // fifty-five sites can ask the same question.
        let plain = |t: &spg_sql::ast::TableRef| -> bool { t.names_a_relation() };
        let mut sources: Vec<(String, Source<'c>)> = Vec::new();
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            let src = if plain(t) {
                let Some(table) = cat.get_written(&t.name, t.qualified) else {
                    return Ok(());
                };
                Source::Table(table)
            } else {
                match self.derived_columns(t)? {
                    Some(cols) => Source::Derived(cols),
                    None => return crate::derived_qualifiers::check(stmt, outer),
                }
            };
            sources.push((t.alias.clone().unwrap_or_else(|| t.name.clone()), src));
        }
        let names_source = |a: &str, c: &spg_sql::ast::ColumnName| {
            self.col_name_eq(a, &c.name)
                || (spg_sql::namespace::is_qualified(a) && spg_sql::namespace::bare_of(a) == c.name)
        };
        let known_here = |c: &spg_sql::ast::ColumnName, ctx: &str| -> bool {
            // a table has the system columns without listing them; a derived
            // table has one only when its select list does
            if crate::select::is_system_column(&c.name) {
                return sources.iter().any(|(a, t)| {
                    c.qualifier.as_ref().is_none_or(|q| labels(a, q))
                        && (t.is_table() || self.source_has(t, &c.name))
                });
            }
            // v7.40.11 — a bare name that IS one of the sources is a
            // WHOLE-ROW reference, not a column: `SELECT to_jsonb(x)
            // FROM emp x` passes the row itself. Sixteen pins said so
            // the first time the select list was checked at all — the
            // other clauses never met the shape because a whole row is
            // something you project, not something you filter on.
            if c.qualifier.is_none() && sources.iter().any(|(a, _)| names_source(a, c)) {
                return true;
            }
            if let Some(q) = &c.qualifier {
                // A qualifier must name one of this statement's sources,
                // and that source must carry the column. An alias
                // REPLACES the written name, which is PostgreSQL's rule
                // and MySQL's: `FROM pg_cast c WHERE pg_cast.oid <> 0`
                // is an error on both.
                return crate::ambiguity::named_by(&sources, q)
                    .next()
                    .is_some_and(|(_, t)| self.source_has(t, &c.name));
            }
            sources
                .iter()
                .any(|(_, t)| self.source_has(t, &c.name))
                // An output name the statement itself defines: ORDER BY,
                // GROUP BY and HAVING may all name one.
                //
                // v7.40.11 — but the SELECT LIST cannot name its own
                // output. Letting it made every unknown column in the
                // projection vouch for itself: the reference `nosuchcol`
                // matched the item `nosuchcol` and the check passed. Only
                // the clauses that are evaluated AFTER the projection get
                // this.
                || (ctx != "field list"
                    && stmt.items.iter().any(|it| match it {
                    SelectItem::Expr { expr, alias } => {
                        alias.as_deref() == Some(c.name.as_str())
                            || matches!(expr, Expr::Column(pc) if pc.name == c.name)
                    }
                    _ => false,
                }))
        };
        // a qualifier answers from the nearest scope that has it
        let in_outer = |c: &spg_sql::ast::ColumnName| {
            let has = |t: &Source<'_>| {
                self.source_has(t, &c.name)
                    || (crate::select::is_system_column(&c.name) && t.is_table())
            };
            match &c.qualifier {
                Some(q) if sources.iter().any(|(a, _)| labels(a, q)) => false,
                Some(q) => crate::ambiguity::named_by(outer, q)
                    .next()
                    .is_some_and(|(_, t)| has(t)),
                // an outer source's own name is its whole row
                None => outer.iter().any(|(a, t)| has(t) || names_source(a, c)),
            }
        };
        let known = |c: &spg_sql::ast::ColumnName, ctx: &str| known_here(c, ctx) || in_outer(c);
        // v7.39.2 — the CLAUSE travels with the reference, because MySQL
        // names it: `Unknown column 'x' in 'where clause'`, `'order
        // clause'`, `'group statement'`, `'having clause'`. Measured on
        // 9.7.2, and a driver's error handling reads the sentence as well
        // as the number. PostgreSQL says only `column "x" does not
        // exist`, with no clause, so its wording is unchanged.
        //
        // This walk is the only place the clause is still known: by the
        // time a row-time resolver meets the name, the expression has
        // been detached from the statement that held it.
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
        for (c, ctx) in &refs {
            if !known(c, ctx) {
                if self.sess().speaks_mysql {
                    // The QUALIFIER travels with it: MySQL 9.7.2 answers
                    // `Unknown column 'j1.nosuch' in 'on clause'`, not the
                    // bare name. Measured.
                    let shown = match &c.qualifier {
                        Some(q) => alloc::format!("{q}.{}", c.name),
                        None => c.name.clone(),
                    };
                    return Err(EngineError::Eval(EvalError::TypeMismatch {
                        detail: alloc::format!("Unknown column '{shown}' in '{ctx}'"),
                    }));
                }
                // a qualifier naming nothing is the missing TABLE, as on PG
                if let Some(q) = &c.qualifier
                    && !sources.iter().chain(outer).any(|(a, _)| labels(a, q))
                {
                    return Err(EngineError::Eval(EvalError::UnknownQualifier {
                        token: c.token,
                        qualifier: q.clone(),
                        column: c.name.clone(),
                    }));
                }
                // v7.39.2 — and a qualified reference whose qualifier
                // DOES resolve prints the whole thing, unquoted:
                // `column ea.no_such does not exist` (measured on PG
                // 18.6). The bare `column "no_such" does not exist` drops
                // the alias a caller matches on, which is what the
                // sqlx round-20 pin says.
                let e = EngineError::Eval(match &c.qualifier {
                    Some(q) => EvalError::QualifiedColumnNotFound {
                        qualifier: q.clone(),
                        column: c.name.clone(),
                        token: c.token,
                    },
                    None => EvalError::ColumnNotFound {
                        name: c.name.clone(),
                        token: c.token,
                    },
                });
                let mut scope = sources;
                scope.extend_from_slice(outer);
                return Err(crate::column_hint::hinted(e, &scope, c));
            }
            if self.ambiguous(from, &sources, c) {
                let detail = alloc::format!("column reference \"{}\" is ambiguous", c.name);
                return Err(EngineError::At {
                    token: c.token,
                    inner: alloc::boxed::Box::new(EngineError::Eval(EvalError::TypeMismatch {
                        detail,
                    })),
                });
            }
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
